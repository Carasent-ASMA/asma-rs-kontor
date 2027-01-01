import { randomBytes } from "node:crypto";
import { mkdir, open, readFile, rename, unlink } from "node:fs/promises";
import { dirname, join } from "node:path";
import { readConfig } from "./config";
import { readWorkstreamRegistry } from "./read-sources";
import {
  workstreamOwnerAdditionsSchema,
  workstreamOwnerApprovalsSchema,
  workstreamOwnerApprovalRecordSchema,
  type WorkstreamOwnerApprovalRecord,
  type WorkstreamOwnerReview,
  type WorkstreamOwnerVerification,
  type WorkstreamProposal,
  type WorkstreamRegistryOwner,
} from "../shared/workstream-assignment";
import type { WorkstreamRegistry } from "../shared/read-sources";

const OWNER_ID = "kontor-workspace-registry-owner";

export type WorkstreamOwnerPaths = {
  readonly approvalsFile: string;
  readonly additionsFile: string;
};

/** Operator-owned paths derived only from the host Paseo home, never from RPC or client input. */
export function workstreamOwnerPaths(): WorkstreamOwnerPaths {
  const home = dirname(readConfig().paseoWorktreesRoot);
  return {
    approvalsFile: join(home, "plugin-config", "kontor", "workstream-approvals.json"),
    additionsFile: join(home, "plugin-state", "kontor", "workstream-registry-owner-v1", "additions.json"),
  };
}

async function readJson(path: string): Promise<unknown | null | undefined> {
  try { return JSON.parse(await readFile(path, "utf8")); }
  catch (error) {
    if (error && typeof error === "object" && "code" in error && error.code === "ENOENT") return null;
    return undefined;
  }
}

function parseApprovals(raw: unknown): { approvals: WorkstreamOwnerApprovalRecord[]; problem: string | null } {
  if (raw === null) return { approvals: [], problem: null };
  if (raw === undefined) return { approvals: [], problem: "The operator approval file could not be read or parsed." };
  const parsed = workstreamOwnerApprovalsSchema.safeParse(raw);
  if (!parsed.success) return { approvals: [], problem: "The operator approval file does not match the documented schema." };
  return { approvals: parsed.data.approvals, problem: null };
}

function validTime(value: string, now = Date.now()): boolean {
  const parsed = Date.parse(value);
  return Number.isFinite(parsed) && parsed <= now + 60_000;
}

function approvalFor(proposal: WorkstreamProposal, approvals: readonly WorkstreamOwnerApprovalRecord[]): WorkstreamOwnerApprovalRecord | null {
  return approvals.find((entry) => entry.proposalId === proposal.proposalId
    && entry.workstreamKey === proposal.workstreamKey && entry.name.trim() === proposal.name.trim()) ?? null;
}

async function readApprovalProbe(proposal: WorkstreamProposal, paths: WorkstreamOwnerPaths): Promise<
  | { readonly ok: true; readonly record: WorkstreamOwnerApprovalRecord }
  | { readonly ok: false; readonly reason: string }
> {
  const { approvals, problem } = parseApprovals(await readJson(paths.approvalsFile));
  if (problem) return { ok: false, reason: problem };
  const record = approvalFor(proposal, approvals);
  if (!record) {
    return {
      ok: false,
      reason: `No separate operator approval is recorded for proposal ${proposal.proposalId} (${proposal.workstreamKey} “${proposal.name}”) in ${paths.approvalsFile}; nothing was approved or modified.`,
    };
  }
  if (record.approver.trim() === proposal.requestedBy.trim()) {
    return { ok: false, reason: "The proposal needs a separate approver, not its requester." };
  }
  if (!validTime(record.approvedAt)) {
    return { ok: false, reason: "The operator approval timestamp is invalid or in the future." };
  }
  return { ok: true, record };
}

async function writeAdditions(path: string, value: ReturnType<typeof workstreamOwnerAdditionsSchema.parse>): Promise<void> {
  const parsed = workstreamOwnerAdditionsSchema.parse(value);
  const directory = dirname(path);
  await mkdir(directory, { recursive: true, mode: 0o700 });
  const temporary = `${path}.${process.pid}.${randomBytes(8).toString("hex")}.tmp`;
  const handle = await open(temporary, "wx", 0o600);
  try {
    await handle.writeFile(JSON.stringify(parsed), "utf8");
    await handle.sync();
  } finally {
    await handle.close();
  }
  try { await rename(temporary, path); }
  catch (error) { await unlink(temporary).catch(() => {}); throw error; }
}

async function reviewProposal(proposal: WorkstreamProposal, paths: WorkstreamOwnerPaths): Promise<WorkstreamOwnerReview> {
  const probe = await readApprovalProbe(proposal, paths);
  if (!probe.ok) return { decision: "refused", reason: probe.reason };
  return { decision: "approved", approver: probe.record.approver, approvedAt: probe.record.approvedAt };
}

async function verifyApproval(
  proposal: WorkstreamProposal,
  approval: { proposalId: string; approver: string; approvedAt: string; decision: "approved" },
  paths: WorkstreamOwnerPaths,
): Promise<WorkstreamOwnerVerification> {
  const probe = await readApprovalProbe(proposal, paths);
  if (!probe.ok) return { verified: false, reason: probe.reason };
  if (probe.record.approver.trim() !== approval.approver.trim() || probe.record.approvedAt !== approval.approvedAt) {
    return { verified: false, reason: "The approval does not match the operator-owned approval record for this proposal." };
  }
  return { verified: true, approver: probe.record.approver };
}

/**
 * The installed operator-owned registry authority.
 *
 * It never writes the read-only workspace registry YAML. A separate operator-owned approval file
 * (`plugin-config/kontor/workstream-approvals.json`) names the approver for an exact proposal;
 * only after that review does the owner apply the addition into its own state overlay, which
 * readback merges over the workspace registry and verifies by key and name.
 */
export function createInstalledWorkstreamRegistryOwner(paths: WorkstreamOwnerPaths = workstreamOwnerPaths()): WorkstreamRegistryOwner {
  return {
    id: OWNER_ID,
    configured: true,
    reviewProposal: (proposal) => reviewProposal(proposal, paths),
    verifyApproval: (proposal, approval) => verifyApproval(proposal, approval, paths),
    async submit(approved, options) {
      const acceptedAt = new Date().toISOString();
      const receipt = {
        ownerId: OWNER_ID, proposalId: approved.proposalId, workstreamKey: approved.workstreamKey,
        acceptedAt, registryRevision: options.registryRevision, applied: false as boolean,
      };
      const base = await readWorkstreamRegistry();
      if (base.revision === null || base.revision !== options.registryRevision) return receipt;
      // The approver is verified again against the operator file at apply time; a caller-supplied
      // approval object alone can never cause an addition.
      const verification = await verifyApproval(approved, approved.approval, paths);
      if (!verification.verified) return receipt;
      if (base.workstreams[approved.workstreamKey]) return receipt;
      const raw = await readJson(paths.additionsFile);
      const current = raw === null
        ? { schema_version: 1 as const, workstreams: {} }
        : raw === undefined ? null : (() => {
            const parsed = workstreamOwnerAdditionsSchema.safeParse(raw);
            return parsed.success ? parsed.data : null;
          })();
      if (!current) return receipt;
      const next = {
        schema_version: 1 as const,
        workstreams: {
          ...current.workstreams,
          [approved.workstreamKey]: {
            name: approved.name, proposalId: approved.proposalId,
            approver: approved.approval.approver, approvedAt: approved.approval.approvedAt, acceptedAt,
          },
        },
      };
      await writeAdditions(paths.additionsFile, next);
      return { ...receipt, applied: true };
    },
    async readback(): Promise<WorkstreamRegistry> {
      return readWorkstreamRegistry();
    },
  };
}

/** Validate one operator approval record without applying it; useful for tests and typed readers. */
export function parseWorkstreamOwnerApproval(raw: unknown) {
  return workstreamOwnerApprovalRecordSchema.safeParse(raw);
}

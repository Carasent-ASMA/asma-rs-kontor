import { defineRpc } from "@getpaseo/plugin";
import { z } from "zod";
import type { WorkstreamRegistry } from "./read-sources";

/**
 * Kontor-only workstream matching for tracker roots and their children.
 *
 * A root is a tracker epic or a standalone top-level issue. Root matching reads only the
 * configured workstream registry and plan mappings: never titles, workspace names, labels or
 * guessed names. Children inherit their root's confirmed workstream. An unmatched or new
 * workstream is only a suggestion behind explicit user approval, and an approved proposal goes
 * to the configured registry owner; this module never writes a read-only source.
 */

export type WorkstreamCandidate = {
  readonly key: string;
  readonly name: string;
  readonly source: "registry" | "plan" | "declared";
  readonly registered: boolean;
};

export type WorkstreamMatch =
  | { readonly status: "inherit"; readonly workstream: string; readonly source: "parent" }
  | { readonly status: "matched"; readonly workstream: string; readonly name: string; readonly source: "registry" | "plan" | "declared" }
  | { readonly status: "conflict"; readonly candidates: readonly WorkstreamCandidate[]; readonly message: string }
  | { readonly status: "unmatched"; readonly reason: string; readonly suggestion: WorkstreamSuggestion | null };

export type WorkstreamSuggestion = {
  readonly key: string;
  readonly name: string;
  readonly reason: string;
};

export type RootWorkstreamInput = {
  readonly key: string;
  readonly kind: "epic" | "issue";
  /** Present when this issue is a child of another issue/epic. */
  readonly parentKey?: string | null;
  /** The parent root's confirmed workstream, when known. */
  readonly parentWorkstream?: string | null;
  /** An explicit registry key or name supplied by the root's owning tracker/registry declaration. */
  readonly declaredWorkstream?: string | null;
  /** Plan mappings that name this root key's workstream. */
  readonly planMappings?: readonly { readonly rootKey: string; readonly workstream: string }[];
};

export function normalizeWorkstreamKey(value: string | null | undefined): string | null {
  const term = (value ?? "").trim().toLocaleLowerCase();
  if (!term) return null;
  const key = term.replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "").replace(/-{2,}/g, "-");
  return /^[a-z][a-z0-9]*(?:-[a-z0-9]+)*$/.test(key) ? key : null;
}

type RegistryLookup =
  | { readonly kind: "none" }
  | { readonly kind: "one"; readonly candidate: WorkstreamCandidate }
  | { readonly kind: "conflict"; readonly candidates: readonly WorkstreamCandidate[] };

function isWorkstreamKey(rootKey: string): boolean {
  return /^[A-Z][A-Z0-9_]*-[1-9]\d*$/.test(rootKey.trim());
}

/** Match a declared term against the registry's keys and names. Never invents a registered key. */
export function lookupRegistryWorkstream(registry: WorkstreamRegistry | undefined, term: string): RegistryLookup {
  if (!registry) return { kind: "none" };
  const normalized = term.trim().toLocaleLowerCase();
  if (!normalized) return { kind: "none" };
  const key = normalizeWorkstreamKey(term);
  const matches: WorkstreamCandidate[] = [];
  if (key && registry.workstreams[key]) {
    matches.push({ key, name: registry.workstreams[key]!.name, source: "registry", registered: true });
  }
  for (const [entryKey, entry] of Object.entries(registry.workstreams)) {
    const name = entry.name.trim().toLocaleLowerCase();
    if (name === normalized && !matches.some((candidate) => candidate.key === entryKey)) {
      matches.push({ key: entryKey, name: entry.name, source: "registry", registered: true });
    }
  }
  if (matches.length === 1) return { kind: "one", candidate: matches[0]! };
  if (matches.length > 1) return { kind: "conflict", candidates: matches };
  return { kind: "none" };
}

function registryFor(registry: WorkstreamRegistry | undefined, term: string): { key: string; name: string; registered: boolean } | null {
  const lookup = lookupRegistryWorkstream(registry, term);
  if (lookup.kind === "one") return { key: lookup.candidate.key, name: lookup.candidate.name, registered: true };
  const key = normalizeWorkstreamKey(term);
  if (!key) return null;
  return { key, name: term.trim(), registered: !!registry?.workstreams[key] };
}

export function matchRootWorkstream(input: RootWorkstreamInput, registry?: WorkstreamRegistry): WorkstreamMatch {
  const rootKey = input.key.trim().toUpperCase();
  if (input.parentKey) {
    const inherited = (input.parentWorkstream ?? "").trim();
    return inherited
      ? { status: "inherit", workstream: inherited, source: "parent" }
      : { status: "unmatched", reason: "The parent has no confirmed workstream to inherit; match the root first.", suggestion: null };
  }
  if (!isWorkstreamKey(rootKey) || input.kind !== "epic" && input.kind !== "issue") {
    return { status: "unmatched", reason: "Only a tracker epic or standalone top-level issue is a workstream root.", suggestion: null };
  }

  const candidates: WorkstreamCandidate[] = [];
  const addCandidate = (candidate: WorkstreamCandidate) => {
    const existing = candidates.find((item) => item.key === candidate.key);
    if (!existing) candidates.push(candidate);
    else if (candidate.registered && !existing.registered) candidates[candidates.indexOf(existing)] = candidate;
  };

  if (input.declaredWorkstream?.trim()) {
    const lookup = lookupRegistryWorkstream(registry, input.declaredWorkstream);
    if (lookup.kind === "conflict") return { status: "conflict", candidates: lookup.candidates, message: `The workstream name “${input.declaredWorkstream.trim()}” names more than one registered workstream. Choose one.` };
    if (lookup.kind === "one") addCandidate(lookup.candidate);
    else {
      const fallback = registryFor(registry, input.declaredWorkstream);
      if (fallback) addCandidate({ ...fallback, source: "declared" });
    }
  }

  for (const mapping of input.planMappings ?? []) {
    if (mapping.rootKey.trim().toUpperCase() !== rootKey) continue;
    const lookup = lookupRegistryWorkstream(registry, mapping.workstream);
    if (lookup.kind === "conflict") return { status: "conflict", candidates: lookup.candidates, message: `Plan mappings for ${rootKey} use “${mapping.workstream}”, which names more than one registered workstream. Choose one.` };
    if (lookup.kind === "one") addCandidate({ ...lookup.candidate, source: "plan" });
    else {
      const fallback = registryFor(registry, mapping.workstream);
      if (fallback) addCandidate({ ...fallback, source: "plan" });
    }
  }

  if (candidates.length > 1) {
    const labels = candidates.map((candidate) => `${candidate.name} (${candidate.key})`).join(", ");
    return { status: "conflict", candidates, message: `Root ${rootKey} matches more than one workstream: ${labels}. Choose one to disambiguate.` };
  }
  const chosen = candidates[0];
  if (!chosen) {
    return { status: "unmatched", reason: `No registry entry or plan mapping names a workstream for ${rootKey}.`, suggestion: null };
  }
  if (chosen.registered) {
    return { status: "matched", workstream: chosen.key, name: chosen.name, source: chosen.source === "registry" ? "registry" : chosen.source };
  }
  if (registry) {
    return {
      status: "unmatched",
      reason: `${rootKey} declares workstream ${chosen.key}, which is not in the configured registry; creating it requires user approval.`,
      suggestion: { key: chosen.key, name: chosen.name, reason: `Plan or declaration for ${rootKey}` },
    };
  }
  // With no registry loaded, a plan mapping is still an authoritative declaration of its key.
  return { status: "matched", workstream: chosen.key, name: chosen.name, source: chosen.source === "declared" ? "declared" : "plan" };
}

/** Resolve a conflict only by choosing one of its authoritative candidates; no free-text guess. */
export function disambiguateWorkstream(match: WorkstreamMatch, choiceKey: string, registry?: WorkstreamRegistry): WorkstreamMatch {
  if (match.status !== "conflict") return match;
  const key = normalizeWorkstreamKey(choiceKey);
  const chosen = match.candidates.find((candidate) => candidate.key === key);
  if (!chosen) return match;
  if (!chosen.registered && registry) {
    return {
      status: "unmatched",
      reason: `${chosen.key} is not in the configured registry; creating it requires user approval.`,
      suggestion: { key: chosen.key, name: chosen.name, reason: "Chosen from a workstream conflict" },
    };
  }
  return { status: "matched", workstream: chosen.key, name: chosen.name, source: chosen.source };
}

/** Operator-owned separate approval records; Kontor only reads this authority file and never writes it. */
export const workstreamOwnerApprovalRecordSchema = z.object({
  proposalId: z.string().min(1).max(128),
  workstreamKey: z.string().regex(/^[a-z][a-z0-9]*(?:-[a-z0-9]+)*$/),
  name: z.string().trim().min(1).max(200),
  approver: z.string().trim().min(1).max(200),
  approvedAt: z.string().min(1).max(80),
  decision: z.literal("approved"),
}).strict();
export type WorkstreamOwnerApprovalRecord = z.infer<typeof workstreamOwnerApprovalRecordSchema>;
export const workstreamOwnerApprovalsSchema = z.object({
  schema_version: z.literal(1),
  approvals: z.array(workstreamOwnerApprovalRecordSchema).max(1000),
}).strict();

/** The installed owner's own applied additions; readback merges them over the read-only workspace registry. */
export const workstreamOwnerAdditionSchema = z.object({
  name: z.string().trim().min(1).max(200),
  proposalId: z.string().min(1).max(128),
  approver: z.string().trim().min(1).max(200),
  approvedAt: z.string().min(1).max(80),
  acceptedAt: z.string().min(1).max(80),
}).strict();
export const workstreamOwnerAdditionsSchema = z.object({
  schema_version: z.literal(1),
  workstreams: z.record(z.string().regex(/^[a-z][a-z0-9]*(?:-[a-z0-9]+)*$/), workstreamOwnerAdditionSchema),
}).strict();

export const workstreamProposalSchema = z.object({
  proposalId: z.string().min(1).max(128),
  rootKey: z.string().regex(/^[A-Z][A-Z0-9_]*-[1-9]\d*$/),
  rootKind: z.enum(["epic", "issue"]),
  workstreamKey: z.string().regex(/^[a-z][a-z0-9]*(?:-[a-z0-9]+)*$/),
  name: z.string().trim().min(1).max(200),
  requestedBy: z.string().trim().min(1).max(200),
  reason: z.string().trim().min(1).max(2000),
  baseRegistryRevision: z.string().min(1).max(200).nullable(),
  createdAt: z.string().min(1).max(80),
}).strict();
export type WorkstreamProposal = z.infer<typeof workstreamProposalSchema>;

export const workstreamApprovalSchema = z.object({
  proposalId: z.string().min(1).max(128),
  approver: z.string().trim().min(1).max(200),
  approvedAt: z.string().min(1).max(80),
  decision: z.literal("approved"),
}).strict();
export type WorkstreamApproval = z.infer<typeof workstreamApprovalSchema>;

export type ApprovedWorkstreamProposal = WorkstreamProposal & { readonly approval: WorkstreamApproval };

export type ProposalResult =
  | { readonly status: "approval-required"; readonly proposal: WorkstreamProposal }
  | { readonly status: "invalid"; readonly problem: string };

/** Creating a new workstream is never automatic: a suggestion becomes a proposal awaiting explicit approval. */
export function proposeWorkstream(input: {
  readonly proposalId: string;
  readonly rootKey: string;
  readonly rootKind: "epic" | "issue";
  readonly suggestion: WorkstreamSuggestion;
  readonly requestedBy: string;
  readonly reason?: string;
  readonly baseRegistryRevision: string | null;
  readonly createdAt: string;
}, registry?: WorkstreamRegistry): ProposalResult {
  const key = normalizeWorkstreamKey(input.suggestion.key);
  if (!key || key !== input.suggestion.key) return { status: "invalid", problem: "A new workstream needs a lowercase kebab-case key." };
  if (registry?.workstreams[key]) return { status: "invalid", problem: `Workstream ${key} is already registered; match it instead of proposing a new one.` };
  const parsed = workstreamProposalSchema.safeParse({
    proposalId: input.proposalId,
    rootKey: input.rootKey.trim().toUpperCase(),
    rootKind: input.rootKind,
    workstreamKey: key,
    name: input.suggestion.name.trim(),
    requestedBy: input.requestedBy.trim(),
    reason: (input.reason ?? input.suggestion.reason).trim(),
    baseRegistryRevision: input.baseRegistryRevision,
    createdAt: input.createdAt,
  });
  if (!parsed.success) return { status: "invalid", problem: parsed.error.issues[0]?.message ?? "The workstream proposal is invalid." };
  return { status: "approval-required", proposal: parsed.data };
}

/** Verification supplied only by the owner's authenticated review path, never inferred from a caller string. */
export type WorkstreamApprovalVerification = {
  readonly ownerId: string;
  readonly verified: true;
  readonly approver?: string;
};

/**
 * A proposal is approved only when a separate approver is named and the configured owner's authenticated
 * review path verified that approval. A caller-supplied approver string alone is never proof.
 */
export function approveWorkstreamProposal(
  proposal: WorkstreamProposal,
  approval: WorkstreamApproval,
  verification?: WorkstreamApprovalVerification | null,
): ApprovedWorkstreamProposal | null {
  const checkedProposal = workstreamProposalSchema.safeParse(proposal);
  const checkedApproval = workstreamApprovalSchema.safeParse(approval);
  if (!checkedProposal.success || !checkedApproval.success) return null;
  if (checkedProposal.data.proposalId !== checkedApproval.data.proposalId) return null;
  if (checkedApproval.data.approver.trim() === checkedProposal.data.requestedBy.trim()) return null;
  if (!verification || verification.verified !== true || !verification.ownerId.trim()) return null;
  if (verification.approver && verification.approver.trim() !== checkedApproval.data.approver.trim()) return null;
  return { ...checkedProposal.data, approval: checkedApproval.data };
}

export type WorkstreamProposalReceipt = {
  readonly ownerId: string;
  readonly proposalId: string;
  readonly workstreamKey: string;
  readonly acceptedAt: string;
  readonly registryRevision: string | null;
  readonly applied: boolean;
};

export type WorkstreamOwnerVerification =
  | { readonly verified: true; readonly approver?: string }
  | { readonly verified: false; readonly reason?: string };

export type WorkstreamOwnerReview =
  | { readonly decision: "approved"; readonly approver: string; readonly approvedAt: string }
  | { readonly decision: "refused"; readonly reason: string };

/** The only way a proposal reaches a workspace: through its configured registry owner, never a read-only source. */
export type WorkstreamRegistryOwner = {
  readonly id: string;
  readonly configured: boolean;
  /** Authenticated human owner review path: verify this exact approval was issued by an owner, not the requester or a caller. */
  verifyApproval?(proposal: WorkstreamProposal, approval: WorkstreamApproval): Promise<WorkstreamOwnerVerification | boolean>;
  /** Existing owner path alias accepted for owner implementations. */
  verifyApprover?(proposal: WorkstreamProposal, approval: WorkstreamApproval): Promise<WorkstreamOwnerVerification | boolean>;
  /** Authenticated review path the server may invoke for a pending proposal; returns an owner-issued approval or refusal. */
  reviewProposal?(proposal: WorkstreamProposal): Promise<WorkstreamOwnerReview>;
  /** The owner applies or queues the proposal; this contract never writes registry files itself. */
  submit(proposal: ApprovedWorkstreamProposal, options: { readonly registryRevision: string | null }): Promise<WorkstreamProposalReceipt>;
  /** Authoritative readback of the owner's registry after an applied submission. */
  readback?(): Promise<WorkstreamRegistry | { readonly workstreams: Record<string, { readonly name: string }>; readonly revision?: string | null } | null>;
  /** Alias for the same authoritative readback. */
  readRegistry?(): Promise<WorkstreamRegistry | { readonly workstreams: Record<string, { readonly name: string }>; readonly revision?: string | null } | null>;
};

export type SubmitProposalResult =
  | { readonly status: "submitted"; readonly receipt: WorkstreamProposalReceipt }
  | { readonly status: "refused"; readonly reason: string };

export async function verifyOwnerApproval(
  owner: WorkstreamRegistryOwner,
  proposal: WorkstreamProposal,
  approval: WorkstreamApproval,
): Promise<WorkstreamOwnerVerification> {
  const verify = owner.verifyApproval ?? owner.verifyApprover;
  if (typeof verify !== "function") {
    return { verified: false, reason: "The approver was not verified through the configured registry owner's authenticated human review path." };
  }
  try {
    const result = await verify.call(owner, proposal, approval);
    if (result === true) return { verified: true };
    if (result === false) return { verified: false, reason: "The registry owner did not verify this approver." };
    if (result && result.verified === true) return result;
    return { verified: false, reason: result?.reason ?? "The registry owner did not verify this approver." };
  } catch {
    return { verified: false, reason: "The registry owner's approval verification failed." };
  }
}

export async function submitWorkstreamProposal(
  owner: WorkstreamRegistryOwner | null | undefined,
  proposal: WorkstreamProposal,
  approval: WorkstreamApproval,
  options: { readonly registryRevision: string | null; readonly verification?: WorkstreamApprovalVerification | null },
): Promise<SubmitProposalResult> {
  if (!owner || !owner.configured || !owner.id.trim()) {
    return { status: "refused", reason: "No configured workstream registry owner is available; no source was modified." };
  }
  let verification: WorkstreamApprovalVerification | null = options.verification ?? null;
  if (verification && (verification.verified !== true || verification.ownerId.trim() !== owner.id.trim()
    || (verification.approver !== undefined && verification.approver.trim() !== approval.approver.trim()))) {
    verification = null;
  }
  if (!verification) {
    const verified = await verifyOwnerApproval(owner, proposal, approval);
    if (!verified.verified) {
      return { status: "refused", reason: `${verified.reason ?? "The approver was not verified."} No source was modified.` };
    }
    verification = { ownerId: owner.id, verified: true, ...(verified.approver ? { approver: verified.approver } : {}) };
  }
  const approved = approveWorkstreamProposal(proposal, approval, verification);
  if (!approved) return { status: "refused", reason: "The new workstream needs a separate verified user approval for this exact proposal." };
  // A stale base means the registry moved since the suggestion; the owner must review it again.
  if (proposal.baseRegistryRevision !== options.registryRevision) {
    return { status: "refused", reason: "The workstream registry changed since the proposal; review it against the current revision." };
  }
  const receipt = await owner.submit(approved, { registryRevision: options.registryRevision });
  if (!receipt || receipt.ownerId !== owner.id || receipt.proposalId !== proposal.proposalId || receipt.workstreamKey !== proposal.workstreamKey) {
    return { status: "refused", reason: "The registry owner did not return a receipt for this exact proposal; no creation is claimed." };
  }
  if (!receipt.applied) return { status: "submitted", receipt };
  // An applied claim needs the owner's authoritative readback; a receipt alone never proves the key exists.
  const read = owner.readback ?? owner.readRegistry;
  if (typeof read !== "function") {
    return { status: "refused", reason: "The registry owner reported the workstream applied without an authoritative readback path; no creation is claimed." };
  }
  let registry: Awaited<ReturnType<NonNullable<WorkstreamRegistryOwner["readback"]>>> = null;
  try {
    registry = await read.call(owner);
  } catch {
    return { status: "refused", reason: "The registry owner's authoritative readback failed; no creation is claimed." };
  }
  const snapshot = registry;
  const entry = snapshot && typeof snapshot === "object" && snapshot.workstreams && typeof snapshot.workstreams === "object"
    ? snapshot.workstreams[proposal.workstreamKey]
    : undefined;
  if (!entry) {
    return { status: "refused", reason: `The registry owner reported ${proposal.workstreamKey} applied, but authoritative readback did not confirm the workstream; no creation is claimed.` };
  }
  if (entry.name.trim() !== proposal.name.trim()) {
    return { status: "refused", reason: `Authoritative readback named ${proposal.workstreamKey} “${entry.name}”, not “${proposal.name}”; no creation is claimed.` };
  }
  const revision = snapshot && typeof snapshot.revision === "string" ? snapshot.revision : receipt.registryRevision;
  return { status: "submitted", receipt: { ...receipt, registryRevision: revision } };
}

const workstreamCandidateSchema = z.object({
  key: z.string(), name: z.string(), source: z.enum(["registry", "plan", "declared"]), registered: z.boolean(),
}).strict();
const workstreamSuggestionSchema = z.object({ key: z.string(), name: z.string(), reason: z.string() }).strict();
export const workstreamMatchSchema = z.discriminatedUnion("status", [
  z.object({ status: z.literal("inherit"), workstream: z.string(), source: z.literal("parent") }).strict(),
  z.object({
    status: z.literal("matched"), workstream: z.string(), name: z.string(),
    source: z.enum(["registry", "plan", "declared"]),
  }).strict(),
  z.object({ status: z.literal("conflict"), candidates: z.array(workstreamCandidateSchema), message: z.string() }).strict(),
  z.object({ status: z.literal("unmatched"), reason: z.string(), suggestion: workstreamSuggestionSchema.nullable() }).strict(),
]);
export const resolveRootWorkstreamRpc = defineRpc({
  name: "workstreams.resolve",
  input: z.object({
    key: z.string().min(1).max(200), kind: z.enum(["epic", "issue"]),
    parentKey: z.string().min(1).max(200).nullable().optional(),
    choice: z.string().min(1).max(200).nullable().optional(),
    declaredWorkstream: z.string().min(1).max(200).nullable().optional(),
  }).strict(),
  output: workstreamMatchSchema,
});
export const proposeRootWorkstreamRpc = defineRpc({
  name: "workstreams.propose",
  input: z.object({
    proposalId: z.string().min(1).max(128), rootKey: z.string().min(1).max(200), rootKind: z.enum(["epic", "issue"]),
    parentKey: z.string().min(1).max(200).nullable().optional(),
    declaredWorkstream: z.string().min(1).max(200).nullable().optional(),
    requestedBy: z.string().min(1).max(200), reason: z.string().min(1).max(2000).optional(),
    baseRegistryRevision: z.string().min(1).max(200).nullable(),
    createdAt: z.string().min(1).max(80),
  }).strict(),
  output: z.discriminatedUnion("status", [
    z.object({ status: z.literal("approval-required"), proposal: workstreamProposalSchema }).strict(),
    z.object({ status: z.literal("invalid"), problem: z.string() }).strict(),
  ]),
});
export const submitRootWorkstreamProposalRpc = defineRpc({
  name: "workstreams.submit-proposal",
  input: z.object({
    proposal: workstreamProposalSchema,
    approval: workstreamApprovalSchema,
    registryRevision: z.string().min(1).max(200).nullable(),
  }).strict(),
  output: z.discriminatedUnion("status", [
    z.object({
      status: z.literal("submitted"),
      receipt: z.object({
        ownerId: z.string(), proposalId: z.string(), workstreamKey: z.string(), acceptedAt: z.string(),
        registryRevision: z.string().nullable(), applied: z.boolean(),
      }).strict(),
    }).strict(),
    z.object({ status: z.literal("refused"), reason: z.string() }).strict(),
  ]),
});

/** The server asks the configured owner's authenticated human review path to approve or refuse one pending proposal. */
export const reviewRootWorkstreamProposalRpc = defineRpc({
  name: "workstreams.review-proposal",
  input: z.object({ proposalId: z.string().min(1).max(128) }).strict(),
  output: z.discriminatedUnion("status", [
    z.object({ status: z.literal("approved"), proposal: workstreamProposalSchema, approval: workstreamApprovalSchema }).strict(),
    z.object({ status: z.literal("refused"), reason: z.string() }).strict(),
    z.object({ status: z.literal("invalid"), problem: z.string() }).strict(),
  ]),
});

/** Kontor-only workstream match recorded beside a creation, never inside its strict saved request/outcome. */
export const createWorkstreamResolutionSchema = z.object({
  schema: z.literal(1),
  requestId: z.string().uuid(),
  rootKey: z.string().regex(/^[A-Z][A-Z0-9_]*-[1-9]\d*$/),
  rootKind: z.enum(["epic", "issue"]),
  parentKey: z.string().nullable(),
  status: z.enum(["matched", "inherit", "conflict", "unmatched"]),
  workstream: z.string().nullable(),
  name: z.string().nullable(),
  source: z.enum(["registry", "plan", "declared", "parent"]).nullable(),
  candidates: z.array(workstreamCandidateSchema),
  suggestion: workstreamSuggestionSchema.nullable(),
  message: z.string().nullable(),
  createdAt: z.string().min(1).max(80),
}).strict();
export type CreateWorkstreamResolution = z.infer<typeof createWorkstreamResolutionSchema>;
export const readCreateWorkstreamResolutionRpc = defineRpc({
  name: "workstreams.creation-resolution",
  input: z.object({ requestId: z.string().uuid() }).strict(),
  output: z.object({ resolution: createWorkstreamResolutionSchema.nullable() }).strict(),
});

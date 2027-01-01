import { mkdtemp, mkdir, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import type { WorkstreamRegistry } from "../shared/read-sources";
import { contributeWorkstreamAssignment, readPlanWorkstreamMappings } from "../server/workstream-assignment-service";
import { writeCreateWorkstreamResolution } from "../server/create-workstream-resolution";
import {
  proposeRootWorkstreamRpc,
  readCreateWorkstreamResolutionRpc,
  resolveRootWorkstreamRpc,
  reviewRootWorkstreamProposalRpc,
  submitRootWorkstreamProposalRpc,
  workstreamMatchSchema,
  type WorkstreamRegistryOwner,
} from "../shared/workstream-assignment";

const registry: WorkstreamRegistry = {
  path: "/fixture/config/orchestration/workstreams.yml", revision: "rev-1",
  workstreams: { kontor: { name: "Kontor" }, sessions: { name: "Sessions" } }, desks: {}, diagnostics: [],
};
const frozen = JSON.stringify(registry);
const tempDirs: string[] = [];
afterEach(async () => {
  vi.unstubAllEnvs();
  for (const dir of tempDirs.splice(0)) await rm(dir, { recursive: true, force: true });
});

function contribute(deps: Parameters<typeof contributeWorkstreamAssignment>[1]) {
  const handle = vi.fn();
  const server = { handle } as unknown as PluginServerContext;
  const stop = contributeWorkstreamAssignment(server, deps);
  const handler = (rpc: unknown) => handle.mock.calls.find(([contract]) => contract === rpc)![1] as (input: unknown) => Promise<unknown>;
  return { handle, stop, handler };
}

const proposal = {
  proposalId: "prop-1", rootKey: "ASMA-300", rootKind: "epic" as const, workstreamKey: "release-train", name: "Release Train",
  requestedBy: "operator-a", reason: "Plan or declaration for ASMA-300", baseRegistryRevision: "rev-1", createdAt: "2026-12-31T10:00:00.000Z",
};
const approval = { proposalId: "prop-1", approver: "operator-b", approvedAt: "2026-12-31T10:05:00.000Z", decision: "approved" as const };

describe("workstream assignment production handlers", () => {
  it("registers resolve, propose, review, submit and resolution-read handlers and resolves roots/children from registry and plan mappings only", async () => {
    const f = contribute({
      readRegistry: async () => registry,
      readPlanMappings: async () => [{ rootKey: "ASMA-100", workstream: "Kontor" }],
    });
    expect(f.handle).toHaveBeenCalledTimes(5);
    const resolve = f.handler(resolveRootWorkstreamRpc);
    expect(await resolve({ key: "ASMA-100", kind: "epic" })).toEqual({ status: "matched", workstream: "kontor", name: "Kontor", source: "plan" });
    expect(await resolve({ key: "ASMA-101", kind: "issue", parentKey: "ASMA-100" })).toEqual({ status: "inherit", workstream: "kontor", source: "parent" });
    expect(await resolve({ key: "ASMA-200", kind: "epic" })).toMatchObject({ status: "unmatched", reason: expect.stringContaining("No registry entry or plan mapping"), suggestion: null });
    // Only a declared term can suggest a new workstream; a title or workspace never reaches the resolver.
    expect(await resolve({ key: "ASMA-300", kind: "epic", declaredWorkstream: "Release Train" })).toMatchObject({
      status: "unmatched", suggestion: { key: "release-train", name: "Release Train" },
    });
    expect(workstreamMatchSchema.safeParse(await resolve({ key: "ASMA-300", kind: "epic" })).success).toBe(true);
    // The sidecar read handler answers null when no resolution was recorded.
    expect(await f.handler(readCreateWorkstreamResolutionRpc)({ requestId: "11111111-1111-4111-8111-111111111111" })).toEqual({ resolution: null });
    f.stop();
  });

  it("proposes a new workstream, issues approval only through the owner's review path, and submits only with a verified approval", async () => {
    const submit = vi.fn<WorkstreamRegistryOwner["submit"]>(async (proposed, options) => ({
      ownerId: "registry-owner", proposalId: proposed.proposalId, workstreamKey: proposed.workstreamKey,
      acceptedAt: "2026-12-31T11:00:00.000Z", registryRevision: options.registryRevision, applied: false,
    }));
    const reviewProposal = vi.fn<NonNullable<WorkstreamRegistryOwner["reviewProposal"]>>(async () => ({
      decision: "approved", approver: "operator-b", approvedAt: "2026-12-31T10:05:00.000Z",
    }));
    const f = contribute({
      readRegistry: async () => registry,
      readPlanMappings: async () => [],
      owner: { id: "registry-owner", configured: true, submit, reviewProposal },
    });
    const propose = f.handler(proposeRootWorkstreamRpc);
    const proposed = await propose({
      proposalId: "prop-1", rootKey: "ASMA-300", rootKind: "epic", declaredWorkstream: "Release Train",
      requestedBy: "operator-a", baseRegistryRevision: "rev-1", createdAt: "2026-12-31T10:00:00.000Z",
    });
    expect(proposed).toMatchObject({ status: "approval-required", proposal: { workstreamKey: "release-train", rootKey: "ASMA-300", baseRegistryRevision: "rev-1" } });
    // A root that is already matched does not propose a new workstream.
    expect(await propose({
      proposalId: "prop-2", rootKey: "ASMA-100", rootKind: "epic", requestedBy: "operator-a",
      baseRegistryRevision: "rev-1", createdAt: "2026-12-31T10:00:00.000Z",
    })).toMatchObject({ status: "invalid" });
    if ((proposed as { status: string }).status !== "approval-required") throw new Error("expected proposal");
    const stored = (proposed as { proposal: Parameters<WorkstreamRegistryOwner["submit"]>[0] }).proposal;

    const submitRpc = f.handler(submitRootWorkstreamProposalRpc);
    // The server reads the current registry revision instead of trusting a client snapshot.
    expect(await submitRpc({ proposal: stored, approval, registryRevision: "rev-0" })).toEqual({
      status: "refused", reason: "The workstream registry changed since the proposal; review it against the current revision.",
    });
    expect(submit).not.toHaveBeenCalled();
    // A caller-supplied approver is not proof: without review or owner verification, the submission is refused.
    expect(await submitRpc({ proposal: stored, approval, registryRevision: "rev-1" })).toMatchObject({
      status: "refused", reason: expect.stringContaining("authenticated human review path"),
    });
    expect(submit).not.toHaveBeenCalled();
    // The authenticated owner review issues the approval for this exact proposal.
    const review = f.handler(reviewRootWorkstreamProposalRpc);
    expect(await review({ proposalId: "prop-1" })).toEqual({ status: "approved", proposal: stored, approval });
    expect(reviewProposal).toHaveBeenCalledOnce();
    // A spoofed approval never matches the issued approval.
    expect(await submitRpc({ proposal: stored, approval: { ...approval, approver: "operator-c" }, registryRevision: "rev-1" })).toMatchObject({
      status: "refused", reason: expect.stringContaining("not issued through the registry owner's authenticated review path"),
    });
    expect(submit).not.toHaveBeenCalled();
    const submitted = await submitRpc({ proposal: stored, approval, registryRevision: "rev-1" });
    expect(submitted).toMatchObject({ status: "submitted", receipt: { ownerId: "registry-owner", proposalId: "prop-1", workstreamKey: "release-train", applied: false } });
    expect(submit).toHaveBeenCalledOnce();
    expect(submit.mock.calls[0]![0].approval).toEqual(approval);
    expect(JSON.stringify(registry)).toBe(frozen);
    f.stop();
  });

  it("refuses self review, unknown proposals and submission with no configured owner without writing anywhere", async () => {
    const submit = vi.fn<WorkstreamRegistryOwner["submit"]>();
    const selfReview = contribute({
      readRegistry: async () => registry,
      readPlanMappings: async () => [],
      owner: { id: "registry-owner", configured: true, submit, reviewProposal: async () => ({ decision: "approved", approver: "operator-a", approvedAt: "2026-12-31T10:05:00.000Z" }) },
    });
    await selfReview.handler(proposeRootWorkstreamRpc)({
      proposalId: "prop-1", rootKey: "ASMA-300", rootKind: "epic", declaredWorkstream: "Release Train",
      requestedBy: "operator-a", baseRegistryRevision: "rev-1", createdAt: "2026-12-31T10:00:00.000Z",
    });
    expect(await selfReview.handler(reviewRootWorkstreamProposalRpc)({ proposalId: "prop-1" })).toEqual({
      status: "refused", reason: "The proposal needs a separate approver, not its requester.",
    });
    expect(await selfReview.handler(reviewRootWorkstreamProposalRpc)({ proposalId: "missing" })).toMatchObject({ status: "invalid" });
    selfReview.stop();

    const noOwner = contribute({ readRegistry: async () => registry, readPlanMappings: async () => [] });
    const result = await noOwner.handler(submitRootWorkstreamProposalRpc)({ proposal, approval, registryRevision: "rev-1" });
    expect(result).toEqual({ status: "refused", reason: expect.stringContaining("No configured workstream registry owner") });
    expect(submit).not.toHaveBeenCalled();
    expect(await noOwner.handler(reviewRootWorkstreamProposalRpc)({ proposalId: "prop-1" })).toMatchObject({ status: "invalid" });
    noOwner.stop();
  });

  it("claims an applied workstream only after the owner's authoritative readback confirms its key and name", async () => {
    const submit = vi.fn<WorkstreamRegistryOwner["submit"]>(async (proposed, options) => ({
      ownerId: "registry-owner", proposalId: proposed.proposalId, workstreamKey: proposed.workstreamKey,
      acceptedAt: "2026-12-31T11:00:00.000Z", registryRevision: options.registryRevision, applied: true,
    }));
    const readback = vi.fn<NonNullable<WorkstreamRegistryOwner["readback"]>>(async () => ({ workstreams: { "release-train": { name: "Release Train" } }, revision: "rev-2" }));
    const f = contribute({
      readRegistry: async () => registry,
      readPlanMappings: async () => [],
      owner: { id: "registry-owner", configured: true, submit, readback, reviewProposal: async () => ({ decision: "approved", approver: "operator-b", approvedAt: "2026-12-31T10:05:00.000Z" }) },
    });
    await f.handler(proposeRootWorkstreamRpc)({
      proposalId: "prop-1", rootKey: "ASMA-300", rootKind: "epic", declaredWorkstream: "Release Train",
      requestedBy: "operator-a", baseRegistryRevision: "rev-1", createdAt: "2026-12-31T10:00:00.000Z",
    });
    await f.handler(reviewRootWorkstreamProposalRpc)({ proposalId: "prop-1" });
    readback.mockResolvedValueOnce({ workstreams: {} });
    expect(await f.handler(submitRootWorkstreamProposalRpc)({ proposal, approval, registryRevision: "rev-1" })).toEqual({
      status: "refused", reason: expect.stringContaining("did not confirm the workstream"),
    });
    const confirmed = await f.handler(submitRootWorkstreamProposalRpc)({ proposal, approval, registryRevision: "rev-1" });
    expect(confirmed).toMatchObject({ status: "submitted", receipt: { applied: true, registryRevision: "rev-2" } });
    expect(readback).toHaveBeenCalledTimes(2);
    f.stop();
  });

  it("reads plan and Jira ws mappings only from ready, non-conflicting configured sources and ignores other sources", async () => {
    const plan = { id: "plan-a", title: "Plan A", kind: "plan" as const, path: "/plans/a.md", epic: null, projectId: null, workstream: null, revisionKind: "working copy" as const };
    const jira = { ...plan, id: "jira-history", title: "Jira history", kind: "jira" as const, path: "/jira/history.json" };
    const other = { ...plan, id: "delivery", title: "Delivery", kind: "delivery" as const, path: "/delivery.json" };
    const conflict = { ...plan, id: "conflict", title: "Conflict", path: "/plans/conflict.md" };
    const unavailable = { ...plan, id: "missing", title: "Missing", path: "/plans/missing.md" };
    const base = { source: plan, status: "ready" as const, revision: "a", readAt: "2026-12-31T10:00:00Z", modifiedAt: null, content: null, graph: null, records: null, diagnostics: [] as string[] };
    const read = vi.fn(async (source: { id: string }) => source.id === "plan-a"
      ? { ...base, source, planMetadata: { workstream: "kontor", epic: "ASMA-100", diagnostics: [] } }
      : source.id === "jira-history"
        ? { ...base, source, jiraHistory: { epics: [
          { key: "ASMA-200", status: "Open", cat: "new" as const, ws: "sessions" as const, children: [] },
          { key: "ASMA-201", status: "Open", cat: "new" as const, children: [] },
        ] } }
        : source.id === "conflict"
          ? { ...base, source: conflict, diagnostics: ["Workstream conflict"] }
          : { ...base, source, status: "unavailable" as const, diagnostics: [] });
    const mappings = await readPlanWorkstreamMappings({ listPlanSources: () => [plan, jira, other, conflict, unavailable], readPlanSummary: read as never });
    expect(mappings).toEqual([
      { rootKey: "ASMA-100", workstream: "kontor" },
      { rootKey: "ASMA-200", workstream: "sessions" },
    ]);
    expect(read).toHaveBeenCalledTimes(4);
    expect(read.mock.calls.map(([source]) => source.id)).toEqual(["plan-a", "jira-history", "conflict", "missing"]);
  });

  it("reads a creation resolution from the exact sidecar path beside the strict creation state", async () => {
    const home = await mkdtemp(join(tmpdir(), "kontor-workstream-sidecar-"));
    tempDirs.push(home);
    vi.stubEnv("PASEO_HOME", home);
    const requestId = "11111111-1111-4111-8111-111111111111";
    const root = join(home, "plugin-state", "kontor", "workstream-resolutions-v1");
    await mkdir(root, { recursive: true });
    await writeCreateWorkstreamResolution(root, {
      schema: 1, requestId, rootKey: "ASMA-100", rootKind: "epic", parentKey: null, status: "conflict",
      workstream: null, name: null, source: null,
      candidates: [{ key: "kontor", name: "Kontor", source: "plan", registered: true }, { key: "sessions", name: "Sessions", source: "declared", registered: true }],
      suggestion: null, message: "Choose one.", createdAt: "2026-12-31T10:00:00.000Z",
    });
    const f = contribute({ readRegistry: async () => registry, readPlanMappings: async () => [] });
    const read = await f.handler(readCreateWorkstreamResolutionRpc)({ requestId });
    expect(read).toMatchObject({ resolution: { requestId, status: "conflict", candidates: [{ key: "kontor" }, { key: "sessions" }] } });
    // A corrupt sidecar degrades to absent and never leaks partial data or throws.
    await writeFile(join(root, `${requestId}.json`), "{not json");
    expect(await f.handler(readCreateWorkstreamResolutionRpc)({ requestId })).toEqual({ resolution: null });
    f.stop();
  });

  it("alias-accepts owner verifyApproval and refuses an applied receipt without readback", async () => {
    const submit = vi.fn<WorkstreamRegistryOwner["submit"]>(async (proposed, options) => ({
      ownerId: "registry-owner", proposalId: proposed.proposalId, workstreamKey: proposed.workstreamKey,
      acceptedAt: "2026-12-31T11:00:00.000Z", registryRevision: options.registryRevision, applied: true,
    }));
    const f = contribute({
      readRegistry: async () => registry,
      readPlanMappings: async () => [],
      owner: { id: "registry-owner", configured: true, submit, verifyApproval: async (_proposal, candidate) => candidate.approver === "operator-b" },
    });
    await f.handler(proposeRootWorkstreamRpc)({
      proposalId: "prop-1", rootKey: "ASMA-300", rootKind: "epic", declaredWorkstream: "Release Train",
      requestedBy: "operator-a", baseRegistryRevision: "rev-1", createdAt: "2026-12-31T10:00:00.000Z",
    });
    expect(await f.handler(submitRootWorkstreamProposalRpc)({ proposal, approval, registryRevision: "rev-1" })).toEqual({
      status: "refused", reason: expect.stringContaining("without an authoritative readback"),
    });
    expect(submit).toHaveBeenCalledOnce();
    f.stop();
  });
});

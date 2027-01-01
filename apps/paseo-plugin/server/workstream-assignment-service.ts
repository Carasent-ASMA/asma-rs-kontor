import type { PluginServerContext } from "@getpaseo/plugin/server";
import { readWorkstreamRegistry, sourceCatalog, readConfiguredSummary } from "./read-sources";
import { WORKSTREAM_CONFLICT, type ReadSourceSummary, type WorkstreamRegistry } from "../shared/read-sources";
import {
  disambiguateWorkstream,
  matchRootWorkstream,
  proposeWorkstream,
  submitWorkstreamProposal,
  type WorkstreamMatch,
  type WorkstreamProposal,
  type WorkstreamApproval,
  type WorkstreamRegistryOwner,
} from "../shared/workstream-assignment";
import {
  proposeRootWorkstreamRpc,
  readCreateWorkstreamResolutionRpc,
  resolveRootWorkstreamRpc,
  reviewRootWorkstreamProposalRpc,
  submitRootWorkstreamProposalRpc,
  workstreamApprovalSchema,
  workstreamMatchSchema,
  workstreamProposalSchema,
} from "../shared/workstream-assignment";
import { createWorkstreamResolutionRoot, readCreateWorkstreamResolution } from "./create-workstream-resolution";

export type RootWorkstreamInput = {
  readonly key: string;
  readonly kind: "epic" | "issue";
  readonly parentKey?: string | null;
  readonly declaredWorkstream?: string | null;
  readonly choice?: string | null;
};

export type RootWorkstreamResolution = {
  readonly match: WorkstreamMatch;
  readonly registryLoaded: boolean;
  readonly registryRevision: string | null;
};

export type RootWorkstreamDeps = {
  readonly readRegistry?: () => Promise<WorkstreamRegistry>;
  readonly readPlanMappings?: () => Promise<readonly { readonly rootKey: string; readonly workstream: string }[]>;
  readonly listPlanSources?: () => readonly ReadSourceSummary[];
  readonly readPlanSummary?: typeof readConfiguredSummary;
};

/**
 * Plan and Jira `ws:` mappings are read from the configured sources only: no session title,
 * workspace name, or guessed name contributes. A plan with conflicting catalog/frontmatter
 * workstreams links nothing.
 */
export async function readPlanWorkstreamMappings(deps: Pick<RootWorkstreamDeps, "listPlanSources" | "readPlanSummary"> = {}): Promise<readonly { readonly rootKey: string; readonly workstream: string }[]> {
  const sources = (deps.listPlanSources ?? (() => sourceCatalog().sources))().filter((source) => source.kind === "plan" || source.kind === "jira");
  const readSummary = deps.readPlanSummary ?? readConfiguredSummary;
  const mappings: { readonly rootKey: string; readonly workstream: string }[] = [];
  for (const source of sources) {
    const read = await readSummary(source);
    if (read.status !== "ready") continue;
    if (source.kind === "jira") {
      for (const epic of read.jiraHistory?.epics ?? []) {
        if (epic.ws) mappings.push({ rootKey: epic.key, workstream: epic.ws });
      }
      continue;
    }
    if (read.diagnostics.includes(WORKSTREAM_CONFLICT)) continue;
    const rootKey = read.planMetadata?.epic ?? source.epic;
    const workstream = read.planMetadata?.workstream ?? source.workstream;
    if (rootKey && workstream) mappings.push({ rootKey, workstream });
  }
  return mappings;
}

/** Match a tracker root at creation from the configured registry and plan mappings; children inherit. */
export function createRootWorkstreamResolver(deps: RootWorkstreamDeps = {}): (input: RootWorkstreamInput) => Promise<RootWorkstreamResolution> {
  const readRegistry = deps.readRegistry ?? readWorkstreamRegistry;
  const readPlanMappings = deps.readPlanMappings ?? (() => readPlanWorkstreamMappings(deps));
  return async (input) => {
    try {
      let registry: WorkstreamRegistry | undefined;
      let registryRevision: string | null = null;
      try {
        const loaded = await readRegistry();
        registryRevision = loaded.revision;
        registry = loaded.revision !== null ? loaded : undefined;
      } catch { registry = undefined; }
      const planMappings = await readPlanMappings();
      const registryLoaded = registry !== undefined;
      if (input.parentKey) {
        let parentMatch = matchRootWorkstream({ key: input.parentKey, kind: "epic", planMappings }, registry);
        if (parentMatch.status === "conflict" && input.choice) parentMatch = disambiguateWorkstream(parentMatch, input.choice, registry);
        if (parentMatch.status === "conflict") return { match: parentMatch, registryLoaded, registryRevision };
        const parentWorkstream = parentMatch.status === "matched" || parentMatch.status === "inherit" ? parentMatch.workstream : null;
        return {
          match: matchRootWorkstream({
            key: input.key, kind: input.kind, parentKey: input.parentKey, parentWorkstream,
            declaredWorkstream: input.declaredWorkstream ?? null, planMappings,
          }, registry),
          registryLoaded, registryRevision,
        };
      }
      let match = matchRootWorkstream({
        key: input.key, kind: input.kind,
        declaredWorkstream: input.declaredWorkstream ?? null, planMappings,
      }, registry);
      if (match.status === "conflict" && input.choice) match = disambiguateWorkstream(match, input.choice, registry);
      return { match, registryLoaded, registryRevision };
    } catch (error) {
      return {
        match: { status: "unmatched", reason: `Workstream matching failed: ${error instanceof Error ? error.message : String(error)}`, suggestion: null },
        registryLoaded: false, registryRevision: null,
      };
    }
  };
}

export function contributeWorkstreamAssignment(server: PluginServerContext, deps: RootWorkstreamDeps & { readonly owner?: WorkstreamRegistryOwner } = {}): () => void {
  const resolve = createRootWorkstreamResolver(deps);
  const pendingProposals = new Map<string, WorkstreamProposal>();
  const issuedApprovals = new Map<string, WorkstreamApproval>();
  let disposed = false;
  const owner = () => deps.owner ?? null;
  server.handle(resolveRootWorkstreamRpc, async (input) => {
    if (disposed) return { status: "unmatched" as const, reason: "Kontor is stopping.", suggestion: null };
    return workstreamMatchSchema.parse((await resolve(input)).match);
  });
  server.handle(proposeRootWorkstreamRpc, async (input) => {
    if (disposed) return { status: "invalid" as const, problem: "Kontor is stopping." };
    const resolved = await resolve({
      key: input.rootKey, kind: input.rootKind, parentKey: input.parentKey ?? null,
      declaredWorkstream: input.declaredWorkstream ?? null,
    });
    if (resolved.match.status !== "unmatched" || !resolved.match.suggestion) {
      return { status: "invalid" as const, problem: resolved.match.status === "unmatched" ? resolved.match.reason : `Root ${input.rootKey} is already matched (${resolved.match.status === "conflict" ? "conflict" : "matched"}); no new workstream is needed.` };
    }
    const registry = deps.readRegistry ? await deps.readRegistry().catch(() => undefined) : await readWorkstreamRegistry().catch(() => undefined);
    const proposed = proposeWorkstream({
      proposalId: input.proposalId, rootKey: input.rootKey, rootKind: input.rootKind,
      suggestion: resolved.match.suggestion, requestedBy: input.requestedBy,
      reason: input.reason, baseRegistryRevision: registry && registry.revision !== null ? registry.revision : null,
      createdAt: input.createdAt,
    }, registry && registry.revision !== null ? registry : undefined);
    if (proposed.status !== "approval-required") return { status: "invalid" as const, problem: proposed.problem };
    const existing = pendingProposals.get(proposed.proposal.proposalId);
    if (existing && JSON.stringify(existing) !== JSON.stringify(proposed.proposal)) {
      return { status: "invalid" as const, problem: `Proposal ${proposed.proposal.proposalId} already exists with different content; use a new proposal ID.` };
    }
    pendingProposals.set(proposed.proposal.proposalId, proposed.proposal);
    return { status: "approval-required" as const, proposal: proposed.proposal };
  });
  server.handle(reviewRootWorkstreamProposalRpc, async (input) => {
    if (disposed) return { status: "invalid" as const, problem: "Kontor is stopping." };
    const proposal = pendingProposals.get(input.proposalId);
    if (!proposal) return { status: "invalid" as const, problem: "No pending workstream proposal has this ID." };
    const configured = owner();
    if (!configured || !configured.configured || !configured.id.trim()) {
      return { status: "refused" as const, reason: "No configured workstream registry owner is available; no source was modified." };
    }
    const review = configured.reviewProposal ?? (configured as unknown as { review?: (proposal: WorkstreamProposal) => Promise<{ decision: "approved"; approver: string; approvedAt: string } | { decision: "refused"; reason: string }> }).review;
    if (typeof review !== "function") {
      return { status: "refused" as const, reason: "No authenticated human registry owner review path is configured; the proposal was not approved." };
    }
    try {
      const decision = await review.call(configured, proposal);
      if (!decision || decision.decision !== "approved") {
        return { status: "refused" as const, reason: decision && decision.decision === "refused" ? decision.reason : "The registry owner did not approve the proposal." };
      }
      if (decision.approver.trim() === proposal.requestedBy.trim()) {
        return { status: "refused" as const, reason: "The proposal needs a separate approver, not its requester." };
      }
      const parsed = workstreamApprovalSchema.safeParse({
        proposalId: proposal.proposalId, approver: decision.approver, approvedAt: decision.approvedAt, decision: "approved",
      });
      if (!parsed.success) return { status: "refused" as const, reason: "The registry owner returned an invalid approval." };
      issuedApprovals.set(proposal.proposalId, parsed.data);
      return { status: "approved" as const, proposal, approval: parsed.data };
    } catch {
      return { status: "refused" as const, reason: "The registry owner's review path failed; the proposal was not approved." };
    }
  });
  server.handle(submitRootWorkstreamProposalRpc, async (input) => {
    if (disposed) return { status: "refused" as const, reason: "Kontor is stopping; no source was modified." };
    const pending = pendingProposals.get(input.proposal.proposalId);
    if (pending && JSON.stringify(pending) !== JSON.stringify(input.proposal)) {
      return { status: "refused" as const, reason: "The proposal does not match the pending proposal on this host; review it again." };
    }
    const issued = issuedApprovals.get(input.approval.proposalId);
    if (issued && (issued.proposalId !== input.approval.proposalId || issued.approver !== input.approval.approver ||
      issued.approvedAt !== input.approval.approvedAt || issued.decision !== input.approval.decision)) {
      return { status: "refused" as const, reason: "The approval was not issued through the registry owner's authenticated review path for this proposal." };
    }
    const parsedProposal = workstreamProposalSchema.safeParse(input.proposal);
    if (!parsedProposal.success) return { status: "refused" as const, reason: "The proposal is invalid." };
    const current = await (deps.readRegistry ?? readWorkstreamRegistry)().catch(() => undefined);
    const registryRevision = current?.revision ?? null;
    if (input.registryRevision !== registryRevision) {
      return { status: "refused" as const, reason: "The workstream registry changed since the proposal; review it against the current revision." };
    }
    const configured = owner();
    const verification = issued && configured?.configured && configured.id.trim()
      ? { ownerId: configured.id, verified: true as const, approver: issued.approver }
      : null;
    return submitWorkstreamProposal(configured, parsedProposal.data, input.approval, { registryRevision, verification });
  });
  server.handle(readCreateWorkstreamResolutionRpc, async (input) => {
    if (disposed) return { resolution: null };
    return { resolution: await readCreateWorkstreamResolution(createWorkstreamResolutionRoot(), input.requestId) };
  });
  return () => { disposed = true; issuedApprovals.clear(); };
}

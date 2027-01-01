import type { FixtureSession } from "../fixtures/sessions";
import {
  dryRunPlacementReconciliation,
  type ReconciliationLink,
  type ReconciliationSchedule,
  type ReconciliationSession,
} from "../../../paseo-plugin/shared/placement-reconciliation";

const EPIC_KEYS = ["epic", "jira.epic", "origin.epic", "asma.epic"] as const;
const TICKET_KEYS = ["jira.issue", "task", "asma.task", "ticket", "kontor.ticket"] as const;
const KEY_TOKEN = /^[A-Z][A-Z0-9_]*-[1-9]\d*$/;

/** Conservative root link from explicit tracker labels only: aliases must agree, otherwise the link stays in conflict. */
export function fixtureRootLink(labels: Readonly<Record<string, string>> | undefined): { link: ReconciliationLink | null; conflict: string | null } {
  const source = labels ?? {};
  const group = (keys: readonly string[], kind: "epic" | "ticket"): { keys: string[]; conflict: string | null } => {
    const found = new Map<string, string[]>();
    for (const key of keys) {
      const raw = source[key]?.trim();
      if (!raw) continue;
      const normalized = raw.toUpperCase();
      if (!KEY_TOKEN.test(normalized)) return { keys: [], conflict: `Malformed ${kind} label "${raw}" is not an exact tracker key.` };
      const values = found.get(normalized) ?? [];
      values.push(`${key} label "${raw}"`);
      found.set(normalized, values);
    }
    if (found.size > 1) return { keys: [...found.keys()], conflict: `Conflicting ${kind} labels: ${[...found.values()].map((values) => values.join(" and ")).join("; ")}.` };
    return { keys: [...found.keys()], conflict: null };
  };
  const epic = group(EPIC_KEYS, "epic");
  if (epic.conflict) return { link: null, conflict: epic.conflict };
  const ticket = group(TICKET_KEYS, "ticket");
  if (ticket.conflict) return { link: null, conflict: ticket.conflict };
  const epicKey = epic.keys[0] ?? null, ticketKey = ticket.keys[0] ?? null;
  if (epicKey && ticketKey && epicKey !== ticketKey) {
    return { link: null, conflict: `Labels name both epic ${epicKey} and ticket ${ticketKey}; the linked root is ambiguous until one scope is confirmed.` };
  }
  const rootKey = epicKey ?? ticketKey;
  // Completion and tracker closure are separate authorities; the synthetic fixture supplies neither, so linked rows stay protected.
  return { link: rootKey ? { rootKey, workOwnerCompletion: null, trackerRoot: null } : null, conflict: null };
}

/**
 * Fixture-only read-only cleanup adapter. It maps the synthetic sessions through the shared dry-run
 * planner and reads the fixture state twice, the same way the production service does. It never
 * archives, edits or relabels anything.
 */
export function fixtureCleanup(get: () => FixtureSession[], hostId: string): (method: string, input: unknown) => Promise<unknown> {
  const schedule: ReconciliationSchedule = { status: "clear", hostId };
  const snapshot = (): ReconciliationSession[] => get().map(({ agent, project }) => {
    const placement: ReconciliationSession["placement"] = !agent.workspaceId ? "unresolved"
      : !project || !project.projectKey?.trim() || !project.projectName?.trim() ? "uncertain" : "resolved";
    const root = fixtureRootLink(agent.labels);
    const pendingPermissionCount = agent.pendingPermissions?.length ?? 0;
    return {
      id: agent.id,
      title: agent.title,
      status: agent.status,
      archivedAt: agent.archivedAt ?? null,
      createdAt: agent.createdAt,
      updatedAt: agent.updatedAt,
      lastUserMessageAt: agent.lastUserMessageAt ?? null,
      activeTurnStartedAt: agent.activeTurn?.startedAt ?? null,
      attentionTimestamp: agent.attentionTimestamp ?? null,
      attentionReason: agent.attentionReason ?? null,
      activeTurn: agent.activeTurn !== null && agent.activeTurn !== undefined,
      pendingPermissionCount,
      needsInput: pendingPermissionCount > 0 || agent.attentionReason === "permission",
      requiresAttention: agent.requiresAttention === true,
      ...(agent.backgroundWork ? { backgroundWork: agent.backgroundWork } : {}),
      labels: agent.labels,
      parentAgentId: agent.parentAgentId ?? null,
      workspaceId: agent.workspaceId ?? null,
      workspaceName: project?.workspaceName ?? null,
      projectKey: project?.projectKey ?? null,
      projectName: project?.projectName ?? null,
      cwd: agent.cwd || null,
      schedule,
      placement,
      placementReason: placement === "unresolved" ? "No workspace reference" : placement === "uncertain" ? "Workspace reference not found in host inventory" : null,
      linkConflictReason: root.conflict,
      link: root.link,
      // Synthetic fixture evidence: only the unmatched unlinked row carries explicit verified
      // abandonment history; every other synthetic row reports history as unverified and stays protected.
      conversationHistory: agent.id === "agt_f_unmatched"
        ? { state: "verified" as const, digest: "fixture-unmatched-abandoned", itemCount: 1, signal: "abandoned" as const, evidence: "The synthetic operator message explicitly abandons this session.", reason: null }
        : { state: "unverified" as const, digest: null, itemCount: 0, signal: null, evidence: null, reason: "Conversation history was not read in this synthetic fixture." },
    };
  });
  return async (method: string, input: unknown) => {
    if (method !== "sessions.placement-reconciliation") throw new Error(`RPC ${method} is not served by the cleanup fixture.`);
    const page = input && typeof input === "object" ? input as { eligibleOffset?: number; eligibleLimit?: number; protectedOffset?: number; protectedLimit?: number } : {};
    return dryRunPlacementReconciliation({
      now: Date.now(),
      inventoryComplete: true,
      sessions: snapshot(),
      readState: async () => snapshot(),
      ...(page.eligibleOffset !== undefined ? { eligibleOffset: page.eligibleOffset } : {}),
      ...(page.eligibleLimit !== undefined ? { eligibleLimit: page.eligibleLimit } : {}),
      ...(page.protectedOffset !== undefined ? { protectedOffset: page.protectedOffset } : {}),
      ...(page.protectedLimit !== undefined ? { protectedLimit: page.protectedLimit } : {}),
    });
  };
}

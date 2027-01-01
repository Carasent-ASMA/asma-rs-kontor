import { defineRpc } from "@getpaseo/plugin";
import { z } from "zod";

/**
 * Read-only placement and lifecycle reconciliation.
 *
 * This is a dry run: it never archives, edits, relabels or delegates an effect. It proposes a
 * manual review only from current evidence — never from a timer or age. Linked work requires an
 * authoritative work-owner completion declaration and a separately verified current tracker
 * closed root. Uncertain, initializing, attention/error, busy, waiting, scheduled, durable,
 * parent/child, running, stale, partial-inventory and missing-evidence sessions stay protected.
 * A failed or inconsistent independent second read produces zero recommendations.
 */

export type WorkOwnerCompletion = {
  readonly source: "work-owner";
  readonly authority: string;
  readonly declaredComplete: true;
  readonly authoritative: true;
  readonly completedAt: string;
  readonly evidenceId: string;
};

export type TrackerClosedRoot = {
  readonly source: "tracker";
  readonly reader: string;
  readonly rootKey: string;
  readonly rootKind: "epic" | "issue";
  readonly closed: true;
  readonly current: true;
  readonly verifiedAt: string;
  readonly evidenceId: string;
};

export type ReconciliationLink = {
  readonly rootKey: string;
  readonly workOwnerCompletion?: WorkOwnerCompletion | null;
  readonly trackerRoot?: TrackerClosedRoot | null;
};

export type ReconciliationSchedule = {
  readonly status: "clear" | "ongoing" | "unknown";
  readonly gap?: string;
  readonly hostId?: string;
};

export type ReconciliationSession = {
  readonly id: string;
  readonly title: string;
  readonly status: string;
  readonly archivedAt: string | null;
  readonly createdAt: string;
  readonly updatedAt: string;
  readonly lastUserMessageAt?: string | null;
  readonly activeTurnStartedAt?: string | null;
  readonly attentionTimestamp?: string | null;
  readonly attentionReason?: string | null;
  readonly activeTurn?: boolean;
  readonly pendingPermissionCount?: number;
  readonly needsInput?: boolean;
  readonly requiresAttention?: boolean;
  readonly backgroundWork?: { readonly count: number; readonly runningCount?: number };
  readonly goal?: { readonly waitingFor?: unknown; readonly question?: boolean; readonly scheduled?: boolean };
  readonly labels?: Readonly<Record<string, string>>;
  readonly parentAgentId?: string | null;
  readonly childSessionIds?: readonly string[];
  readonly parentBindingConflict?: boolean;
  readonly linkConflictReason?: string | null;
  readonly schedule?: ReconciliationSchedule;
  /** Explicit operator/tool protection flags; merged with the native fields above. */
  readonly scheduled?: boolean;
  readonly waitingFor?: unknown;
  readonly durable?: boolean;
  readonly cascading?: boolean;
  readonly busy?: boolean;
  readonly stale?: boolean;
  readonly workspaceKind?: string | null;
  readonly workspaceId?: string | null;
  readonly workspaceName?: string | null;
  readonly projectKey?: string | null;
  readonly projectName?: string | null;
  readonly cwd?: string | null;
  /** Placement verdict from the shared projection. */
  readonly placement: "resolved" | "unresolved" | "uncertain";
  readonly placementReason?: string | null;
  readonly link?: ReconciliationLink | null;
};

export type BlockReason =
  | "Partial inventory"
  | "Missing evidence"
  | "Uncertain placement"
  | "Busy work"
  | "Waiting work"
  | "Scheduled work"
  | "Schedule inventory unavailable"
  | "Durable work"
  | "Cascading descendants"
  | "Running work"
  | "Initializing work"
  | "Attention required"
  | "Already archived"
  | "Stale evidence"
  | "Unknown session state"
  | "Unresolved row still names linked work without completion and closure"
  | "Missing work-owner completion declaration"
  | "Work-owner completion is not authoritative"
  | "Missing tracker closed-root verification"
  | "Tracker root evidence is not from the tracker"
  | "Tracker root is not currently closed";

export type ReconciliationCandidate = {
  readonly sessionId: string;
  readonly title: string;
  readonly placement: ReconciliationSession["placement"];
  readonly latestNativeActivity: { readonly at: number; readonly source: string } | null;
  readonly eligible: boolean;
  readonly action: "none" | "review-archive-unresolved-placement" | "review-archive-linked";
  readonly blockers: readonly BlockReason[];
  readonly reasons: readonly string[];
};

export type ReconciliationReport = {
  readonly dryRun: true;
  readonly writes: readonly [];
  readonly writeCount: 0;
  readonly inventoryComplete: boolean;
  readonly evaluatedAt: number;
  readonly candidates: readonly ReconciliationCandidate[];
  readonly comparison: {
    readonly unchanged: boolean;
    readonly identityEqual: boolean;
    readonly historyEqual: boolean;
    readonly beforeIdentity: string;
    readonly afterIdentity: string;
    readonly beforeHistory: string;
    readonly afterHistory: string;
  };
  readonly blockedByInventory: boolean;
};

function parseTime(value: string | null | undefined): number | null {
  if (!value) return null;
  const parsed = Date.parse(value);
  return Number.isFinite(parsed) ? parsed : null;
}

/** Latest native activity evidence; never used as archive eligibility or an age timer. */
export function latestNativeActivity(session: Pick<ReconciliationSession, "updatedAt" | "lastUserMessageAt" | "activeTurnStartedAt" | "attentionTimestamp" | "createdAt">): { readonly at: number; readonly source: string } | null {
  // Native metadata `updatedAt` is required evidence: an unreadable value is not replaced by an
  // older createdAt or prompt. A present optional timestamp that cannot be read is also missing evidence.
  const updated = parseTime(session.updatedAt);
  if (updated === null) return null;
  const fields: readonly [string, string | null | undefined][] = [
    ["lastUserMessageAt", session.lastUserMessageAt],
    ["activeTurnStartedAt", session.activeTurnStartedAt],
    ["attentionTimestamp", session.attentionTimestamp],
    ["createdAt", session.createdAt],
  ];
  let best: { at: number; source: string } = { at: updated, source: "updatedAt" };
  for (const [source, value] of fields) {
    if (value === null || value === undefined) continue;
    const at = parseTime(value);
    if (at === null) return null;
    if (at > best.at) best = { at, source };
  }
  return best;
}

function isRunningWork(session: ReconciliationSession): boolean {
  if (session.activeTurn || session.status === "running") return true;
  const background = session.backgroundWork;
  if (background && (background.count > 0 || (background.runningCount ?? 0) > 0)) return true;
  return false;
}

function isBusyWork(session: ReconciliationSession): boolean {
  if ((session.pendingPermissionCount ?? 0) > 0 || session.needsInput || session.goal?.question
    || session.attentionReason === "permission") return true;
  const background = session.backgroundWork;
  return !!background && background.count > 0;
}

function isWaitingWork(session: ReconciliationSession): boolean {
  return session.goal?.waitingFor !== undefined || session.waitingFor !== undefined
    || session.attentionReason === "permission" || session.attentionReason === "question";
}

function isScheduledWork(session: ReconciliationSession): boolean {
  return session.scheduled === true || session.goal?.scheduled === true || session.goal?.waitingFor !== undefined
    || session.schedule?.status === "ongoing";
}

function isDurableWork(session: ReconciliationSession): boolean {
  if (session.durable === true) return true;
  const labels = session.labels ?? {};
  if (labels.desk || labels.durable === "true") return true;
  return session.workspaceKind === "durable";
}

function isAttentionWork(session: ReconciliationSession): boolean {
  if (session.status === "error" || session.attentionReason === "error") return true;
  if (session.requiresAttention === true) return true;
  if (session.attentionReason !== null && session.attentionReason !== undefined) return true;
  return false;
}

type ParentGraph = {
  readonly parentOf: ReadonlyMap<string, string>;
  readonly conflictIds: ReadonlySet<string>;
  readonly hasChildren: ReadonlySet<string>;
};

function parentGraph(sessions: readonly ReconciliationSession[]): ParentGraph {
  const parentOf = new Map<string, string>();
  const conflictIds = new Set<string>();
  const hasChildren = new Set<string>();
  for (const session of sessions) {
    if (session.parentBindingConflict === true) conflictIds.add(session.id);
    const topRaw = session.parentAgentId as unknown;
    const top = typeof topRaw === "string" ? topRaw.trim() : null;
    if (topRaw !== undefined && topRaw !== null && typeof topRaw !== "string") conflictIds.add(session.id);
    if (typeof topRaw === "string" && !top) conflictIds.add(session.id);
    const labelRaw = session.labels?.["paseo.parent-agent-id"];
    const label = typeof labelRaw === "string" ? labelRaw.trim() : null;
    if (labelRaw !== undefined && !label) conflictIds.add(session.id);
    if (top && label && top !== label) conflictIds.add(session.id);
    const parent = top ?? label ?? null;
    if (parent) {
      parentOf.set(session.id, parent);
      hasChildren.add(parent);
    }
    for (const child of session.childSessionIds ?? []) {
      if (child.trim()) hasChildren.add(session.id);
    }
  }
  return { parentOf, conflictIds, hasChildren };
}

function blockersFor(input: {
  readonly session: ReconciliationSession;
  readonly now: number;
  readonly inventoryComplete: boolean;
  readonly latest: { readonly at: number; readonly source: string } | null;
  readonly graph: ParentGraph;
}): { readonly blockers: BlockReason[]; readonly reasons: string[] } {
  const { session, now, inventoryComplete, latest, graph } = input;
  const blockers: BlockReason[] = [];
  const reasons: string[] = [];
  if (!inventoryComplete) blockers.push("Partial inventory");
  if (session.archivedAt !== null) blockers.push("Already archived");
  if (session.placement === "uncertain") blockers.push("Uncertain placement");
  if (isBusyWork(session) || session.busy === true) blockers.push("Busy work");
  if (isWaitingWork(session)) blockers.push("Waiting work");
  if (isScheduledWork(session)) blockers.push("Scheduled work");
  if (!session.schedule || session.schedule.status === "unknown") {
    blockers.push("Schedule inventory unavailable");
    reasons.push(session.schedule?.gap ?? "No complete schedule inventory was supplied, so scheduled work cannot be excluded.");
  }
  if (isDurableWork(session)) blockers.push("Durable work");
  if (isAttentionWork(session)) {
    blockers.push("Attention required");
    reasons.push("The session requires attention or is in an error awaiting attention, so it stays protected.");
  }
  if (session.status === "initializing") blockers.push("Initializing work");
  const parent = graph.parentOf.get(session.id)
    ?? (session.parentAgentId?.trim() || session.labels?.["paseo.parent-agent-id"]?.trim() || null);
  const hasChildren = graph.hasChildren.has(session.id) || (session.childSessionIds?.length ?? 0) > 0;
  if (session.cascading === true || session.parentBindingConflict === true || graph.conflictIds.has(session.id) || parent !== null || hasChildren) {
    blockers.push("Cascading descendants");
    if (graph.conflictIds.has(session.id) || session.parentBindingConflict === true) {
      reasons.push("The session's parent binding is conflicting or malformed; its parent/child relation is protected.");
    } else if (parent !== null || hasChildren) {
      reasons.push("The session is a parent or child of another session; both parents and children stay protected.");
    }
  }
  if (isRunningWork(session)) blockers.push("Running work");
  if (session.stale === true) blockers.push("Stale evidence");
  if (latest === null) {
    blockers.push("Stale evidence");
    reasons.push("The session's native activity metadata is unreadable, so its state evidence is stale or incomplete.");
  } else if (latest.at > now) {
    blockers.push("Stale evidence");
    reasons.push("The session's latest native activity timestamp is dated in the future, so its state evidence is not current.");
  }
  if (!["idle", "closed", "running", "initializing", "error"].includes(session.status)) blockers.push("Unknown session state");
  if (session.linkConflictReason?.trim()) {
    blockers.push("Missing evidence");
    reasons.push(session.linkConflictReason.trim());
  }
  if (isScheduledWork(session) && session.schedule?.status === "ongoing") {
    reasons.push("A complete schedule inventory names an ongoing schedule targeting this session.");
  }
  if (isWaitingWork(session)) reasons.push("The session is waiting for input, permission or another waiting condition.");

  if (session.placement === "unresolved") {
    const labels = session.labels ?? {};
    const hasLinkedLabels = !!(labels.task?.trim() || labels.epic?.trim() || labels["jira.issue"]?.trim() || labels.ticket?.trim()
      || labels["jira.epic"]?.trim() || labels["origin.epic"]?.trim());
    const hasRootLink = session.link !== null && session.link !== undefined;
    const titleNamesIssue = /(?:^|[^A-Z0-9_])[A-Z][A-Z0-9_]*-[1-9]\d*(?:$|[^A-Z0-9_])/.test(session.title);
    if (hasRootLink || hasLinkedLabels || titleNamesIssue) {
      blockers.push("Unresolved row still names linked work without completion and closure");
      reasons.push("The unresolved row still carries a root link, task/epic label or issue key in its title; completing and closing that work must be evidenced before review.");
    }
    if (session.placementReason) reasons.push(`Unresolved placement: ${session.placementReason}`);
  } else if (session.placement === "resolved") {
    const link = session.link;
    const completion = link?.workOwnerCompletion;
    const tracker = link?.trackerRoot;
    const linkRoot = link?.rootKey?.trim() ?? "";
    if (!linkRoot) {
      blockers.push("Missing evidence");
      reasons.push("The resolved session has no root key on its link.");
    }
    if (!completion) blockers.push("Missing work-owner completion declaration");
    else {
      const completedAt = parseTime(completion.completedAt);
      if (completion.source !== "work-owner" || completion.declaredComplete !== true || completion.authoritative !== true || !completion.authority.trim() || !completion.evidenceId.trim() || completedAt === null || completedAt > now) {
        blockers.push("Work-owner completion is not authoritative");
        if (completedAt !== null && completedAt > now) reasons.push("The work-owner completion is dated in the future.");
      }
    }
    if (!tracker) blockers.push("Missing tracker closed-root verification");
    else {
      const verifiedAt = parseTime(tracker.verifiedAt);
      if (tracker.source !== "tracker" || !tracker.reader.trim() || !tracker.rootKey.trim() || !tracker.evidenceId.trim() || verifiedAt === null || verifiedAt > now) {
        blockers.push("Tracker root evidence is not from the tracker");
        if (verifiedAt !== null && verifiedAt > now) reasons.push("The tracker root verification is dated in the future.");
      }
      if (tracker.source === "tracker" && (tracker.closed !== true || tracker.current !== true || (tracker.rootKind !== "epic" && tracker.rootKind !== "issue"))) {
        blockers.push("Tracker root is not currently closed");
      }
      if (linkRoot && tracker.rootKey.trim().toUpperCase() !== linkRoot.toUpperCase()) {
        blockers.push("Missing evidence");
        reasons.push("Tracker closed-root evidence names a different root than the session link.");
      }
    }
    if (completion && tracker && completion.authority.trim() && tracker.reader.trim() && completion.authority.trim().toLocaleLowerCase() === tracker.reader.trim().toLocaleLowerCase()) {
      // The two pieces of evidence must come from separate owners.
      blockers.push("Missing evidence");
      reasons.push("Work-owner and tracker evidence name the same owner, so they are not separate verifications.");
    }
  } else {
    blockers.push("Missing evidence");
  }
  return { blockers: [...new Set(blockers)], reasons: [...new Set(reasons)] };
}

export function sessionIdentity(session: ReconciliationSession): Record<string, unknown> {
  return { id: session.id, title: session.title, archivedAt: session.archivedAt, labels: session.labels ?? {}, parentAgentId: session.parentAgentId ?? null };
}

export function sessionHistory(session: ReconciliationSession): Record<string, unknown> {
  return {
    status: session.status, createdAt: session.createdAt, updatedAt: session.updatedAt,
    workspaceId: session.workspaceId ?? null, workspaceName: session.workspaceName ?? null,
    projectKey: session.projectKey ?? null, projectName: session.projectName ?? null, cwd: session.cwd ?? null,
    workspaceKind: session.workspaceKind ?? null,
    lastUserMessageAt: session.lastUserMessageAt ?? null, activeTurnStartedAt: session.activeTurnStartedAt ?? null,
    attentionTimestamp: session.attentionTimestamp ?? null, archivedAt: session.archivedAt,
    attentionReason: session.attentionReason ?? null, activeTurn: session.activeTurn ?? false,
    pendingPermissionCount: session.pendingPermissionCount ?? 0, needsInput: session.needsInput ?? false,
    requiresAttention: session.requiresAttention ?? false, backgroundWork: session.backgroundWork ?? null,
    goal: session.goal ?? null, childSessionIds: session.childSessionIds ?? [], schedule: session.schedule ?? null,
    scheduled: session.scheduled ?? false, waitingFor: session.waitingFor ?? null, durable: session.durable ?? false,
    cascading: session.cascading ?? false, busy: session.busy ?? false, stale: session.stale ?? false,
    placement: session.placement, placementReason: session.placementReason ?? null, link: session.link ?? null,
    parentBindingConflict: session.parentBindingConflict ?? false, linkConflictReason: session.linkConflictReason ?? null,
  };
}

function digest(rows: readonly ReconciliationSession[], select: (session: ReconciliationSession) => Record<string, unknown>): string {
  const normalized = [...rows].sort((left, right) => left.id.localeCompare(right.id)).map((session) => [session.id, select(session)]);
  return JSON.stringify(normalized);
}

function uniqueIds(rows: readonly ReconciliationSession[]): boolean {
  return new Set(rows.map((session) => session.id)).size === rows.length && rows.every((session) => typeof session.id === "string" && session.id.length > 0);
}

export function planPlacementReconciliation(input: {
  readonly now: number;
  readonly inventoryComplete: boolean;
  readonly sessions: readonly ReconciliationSession[];
}): { readonly candidates: readonly ReconciliationCandidate[] } {
  const graph = parentGraph(input.sessions);
  const candidates = input.sessions.map((session): ReconciliationCandidate => {
    const latest = latestNativeActivity(session);
    const { blockers, reasons } = blockersFor({ session, now: input.now, inventoryComplete: input.inventoryComplete, latest, graph });
    const eligible = blockers.length === 0;
    const action: ReconciliationCandidate["action"] = !eligible ? "none"
      : session.placement === "unresolved" ? "review-archive-unresolved-placement"
        : "review-archive-linked";
    if (eligible) {
      if (session.placement === "unresolved") reasons.push("Unresolved placement has no linked work and no active protection; manual review only, nothing is archived.");
      if (session.placement === "resolved") reasons.push("Work owner declared completion and the tracker separately verified the current closed root; manual review only, nothing is archived.");
    }
    return {
      sessionId: session.id,
      title: session.title,
      placement: session.placement,
      latestNativeActivity: latest,
      eligible,
      action,
      blockers,
      reasons,
    };
  });
  return { candidates };
}

/**
 * Execute the read-only dry run and compare identity/history against an independent second read
 * when supplied. A failed or inconsistent second read, duplicate IDs or changed state produces
 * zero recommendations. It returns an empty write list by construction.
 */
export async function dryRunPlacementReconciliation(input: {
  readonly now: number;
  readonly inventoryComplete: boolean;
  readonly sessions: readonly ReconciliationSession[];
  /** Optional independent read after planning, used to prove the native state did not change. */
  readonly readState?: () => Promise<readonly ReconciliationSession[]>;
}): Promise<ReconciliationReport> {
  const before = input.sessions.map((session) => structuredClone(session));
  const beforeIdentity = digest(before, sessionIdentity);
  const beforeHistory = digest(before, sessionHistory);
  const { candidates } = planPlacementReconciliation({ now: input.now, inventoryComplete: input.inventoryComplete, sessions: before });
  let after = before;
  let secondReadOk = true;
  if (input.readState) {
    try {
      after = (await input.readState()).map((session) => structuredClone(session));
    } catch {
      secondReadOk = false;
      after = before;
    }
  }
  const afterIdentity = digest(after, sessionIdentity);
  const afterHistory = digest(after, sessionHistory);
  const consistent = secondReadOk && uniqueIds(before) && uniqueIds(after)
    && before.length === after.length && beforeIdentity === afterIdentity && beforeHistory === afterHistory;
  return {
    dryRun: true,
    writes: [],
    writeCount: 0,
    inventoryComplete: input.inventoryComplete,
    evaluatedAt: input.now,
    candidates: consistent ? candidates : [],
    blockedByInventory: !input.inventoryComplete || !secondReadOk,
    comparison: {
      unchanged: consistent,
      identityEqual: beforeIdentity === afterIdentity,
      historyEqual: beforeHistory === afterHistory,
      beforeIdentity,
      afterIdentity,
      beforeHistory,
      afterHistory,
    },
  };
}

const latestActivitySchema = z.object({ at: z.number(), source: z.string() }).strict();
export const placementReconciliationCandidateSchema = z.object({
  sessionId: z.string(),
  title: z.string(),
  placement: z.enum(["resolved", "unresolved", "uncertain"]),
  latestNativeActivity: latestActivitySchema.nullable(),
  eligible: z.boolean(),
  action: z.enum(["none", "review-archive-unresolved-placement", "review-archive-linked"]),
  blockers: z.array(z.string()),
  reasons: z.array(z.string()),
}).strict();
export const placementReconciliationReportSchema = z.object({
  dryRun: z.literal(true),
  writes: z.tuple([]),
  writeCount: z.literal(0),
  inventoryComplete: z.boolean(),
  evaluatedAt: z.number(),
  candidates: z.array(placementReconciliationCandidateSchema),
  comparison: z.object({
    unchanged: z.boolean(),
    identityEqual: z.boolean(),
    historyEqual: z.boolean(),
    beforeIdentity: z.string(),
    afterIdentity: z.string(),
    beforeHistory: z.string(),
    afterHistory: z.string(),
  }).strict(),
  blockedByInventory: z.boolean(),
}).strict();

/** The production read-only dry-run report: zero writes, compared identity/history and protected rows. */
export type PlacementReconciliationReport = z.infer<typeof placementReconciliationReportSchema>;

export const readPlacementReconciliation = defineRpc({
  name: "sessions.placement-reconciliation",
  input: z.object({}).strict(),
  output: placementReconciliationReportSchema,
});

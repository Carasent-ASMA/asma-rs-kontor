import { defineRpc } from "@getpaseo/plugin";
import { z } from "zod";

/**
 * Read-only placement and lifecycle reconciliation.
 *
 * This is a dry run: it never archives, edits, relabels or delegates an effect. It proposes a
 * manual review only from positive current evidence — never from a timer or age. A session must
 * have verified conversation history explicitly marking it abandoned or superseded; references,
 * paused work, pending decisions, active dependencies and unanswered user messages stay
 * protected. Linked work additionally requires an authoritative work-owner completion
 * declaration and a separately verified current tracker closed root. Uncertain, initializing,
 * attention/error, busy, waiting, scheduled, durable, parent/child, running, stale,
 * partial-inventory, missing-history and missing-evidence sessions stay protected. A failed or
 * inconsistent independent second read produces zero recommendations. Comparison material is
 * private: only bounded equality/count fields are returned.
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

export type HistorySignal =
  | "abandoned" | "superseded"
  | "reference" | "paused" | "pending-decision" | "active-dependency"
  | "unanswered" | "no-evidence";

export type ConversationHistoryEvidence = {
  /** `verified` only when an actual bounded conversation timeline was read and compared. */
  readonly state: "verified" | "unverified";
  /** Private comparison digest of the actual message content; never copied into the report. */
  readonly digest: string | null;
  readonly itemCount: number;
  /** Latest explicit operator signal; null when history was unverified. */
  readonly signal: HistorySignal | null;
  /** Bounded, content-free explanation for display. */
  readonly evidence: string | null;
  /** Bounded reason when unverified or protected. */
  readonly reason: string | null;
};

export type ConversationMessage = {
  readonly role: "user" | "assistant" | "other";
  readonly text: string;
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
  /** Actual conversation evidence, absent only when no bounded history read was possible. */
  readonly conversationHistory?: ConversationHistoryEvidence | null;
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
  | "Conversation history unverified"
  | "No positive cleanup evidence"
  | "Conversation indicates reference"
  | "Conversation indicates paused work"
  | "Conversation indicates pending decision"
  | "Conversation indicates active dependency"
  | "Conversation has an unanswered user message"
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
  readonly history: {
    readonly state: "verified" | "unverified";
    readonly signal: HistorySignal | null;
    readonly itemCount: number;
    readonly evidence: string | null;
    readonly reason: string | null;
  };
  readonly eligible: boolean;
  readonly action: "none" | "review-archive-unresolved-placement" | "review-archive-linked";
  readonly blockers: readonly BlockReason[];
  readonly reasons: readonly string[];
};

export type PlacementReconciliationSummary = {
  readonly total: number;
  readonly eligible: number;
  readonly protected: number;
  readonly historyVerified: number;
  readonly historyUnverified: number;
  readonly eligibleOffset: number;
  readonly eligibleLimit: number;
  readonly eligibleHasMore: boolean;
  readonly protectedOffset: number;
  readonly protectedLimit: number;
  readonly protectedHasMore: boolean;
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
    readonly historyVerified: boolean;
  };
  readonly summary: PlacementReconciliationSummary;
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

export function unverifiedHistoryEvidence(reason = "No bounded conversation history could be read, so manual-cleanup evidence is unverified."): ConversationHistoryEvidence {
  return { state: "unverified", digest: null, itemCount: 0, signal: null, evidence: null, reason };
}

const POSITIVE_ABANDONED = [
  /\b(?:abandon|abandoned|abandoning)\b/,
  /\b(?:no longer (?:needed|needed anymore|relevant|required|in use)|not needed(?: anymore)?|don'?t need (?:this|it|anymore)|do not need (?:this|it))\b/,
  /\b(?:archive|close|cancel|discard|stop|delete|remove) (?:this|it)(?: session| chat| conversation| work| task)?\b/,
  /\b(?:we(?:'re| are) done with|finished with) (?:this|it)\b/,
  /\b(?:obsolete|throw (?:this|it) away|scrap (?:this|it))\b/,
  /\bno longer working (?:on|with) (?:this|it)\b/,
];
const POSITIVE_SUPERSEDED = [
  /\bsuperseded by\b/,
  /\breplaced by\b/,
  /\bduplicate of\b/,
  /\b(?:continue|moved|move|hand(?:ed)? off|pick(?:ed)? up) (?:this )?(?:in|to|by) (?:the )?(?:new )?(?:session|chat|thread|ticket|epic|lead)\b/,
  /\buse .{1,80} instead\b/,
  /\bfollow[- ]?up (?:is|in) (?:session|chat|thread|ticket|epic|lead)\b/,
];
const PROTECTIVE_REFERENCE = [
  /\breference\b/,
  /\brefer(?:ence)? to\b/,
  /\bkeep (?:this|it) (?:open|around|for|as)\b/,
  /\bkeep (?:this|it)? ?(?:for )?(?:later|next|reference|records?)\b/,
  /\b(?:next|another|future) (?:year|time|week|month|quarter|sprint)\b/,
  /\bfor later\b/,
  /\b(?:notes?|documentation) for\b/,
  /\bremember (?:this|it)\b/,
];
const PROTECTIVE_PAUSED = [/\b(?:paused?|pause|on hold|hold(?:ing)? off|postpone|postponed|defer(?:red)?|suspend(?:ed)?|come back (?:to|to this)|revisit)\b/];
const PROTECTIVE_PENDING = [
  /\b(?:pending|awaiting|waiting for) (?:a )?(?:decision|approval|review|answer|response|input|confirmation|sign[- ]?off)\b/,
  /\b(?:need|needs|must) (?:to )?(?:decide|confirm|approve|review|discuss)\b/,
  /\btbd\b|\bto be decided\b|\bopen question\b/,
  /\b(?:decision|decide)\b/,
];
const PROTECTIVE_DEPENDENCY = [
  /\b(?:depends on|dependency|blocked by|blocking|waiting (?:on|for)|depend(?:s)? upon)\b/,
  /\b(?:still working|work in progress|in progress|active work|keep working|continue working|next step|todo|to do|action item|pending task)\b/,
  /\b(?:do not|don'?t) (?:archive|close|delete|remove)\b/,
  /\b(?:keep|leave) (?:this|it) (?:active|open|running|working)\b/,
];

function matches(patterns: readonly RegExp[], text: string): boolean {
  return patterns.some((pattern) => pattern.test(text));
}

function normalizeMessageText(text: string): string {
  return text.toLocaleLowerCase().replace(/\s+/g, " ").trim();
}

function classifyText(text: string): { signal: HistorySignal; evidence: string } | null {
  const normalized = normalizeMessageText(text);
  if (!normalized) return null;
  const abandoned = matches(POSITIVE_ABANDONED, normalized);
  const superseded = matches(POSITIVE_SUPERSEDED, normalized);
  const reference = matches(PROTECTIVE_REFERENCE, normalized);
  const paused = matches(PROTECTIVE_PAUSED, normalized);
  const pending = matches(PROTECTIVE_PENDING, normalized);
  const dependency = matches(PROTECTIVE_DEPENDENCY, normalized);
  const positive = abandoned || superseded;
  const protective = reference || paused || pending || dependency;
  if (positive && protective) {
    return { signal: "no-evidence", evidence: "The latest operator message mixes cleanup wording with a protection or dependency condition, so it stays protected." };
  }
  if (positive) {
    return superseded
      ? { signal: "superseded", evidence: "The latest operator message explicitly marks this session as superseded by or moved to another place." }
      : { signal: "abandoned", evidence: "The latest operator message explicitly states the session is no longer needed or should be abandoned." };
  }
  if (reference) return { signal: "reference", evidence: "The conversation marks this session as a reference to keep." };
  if (paused) return { signal: "paused", evidence: "The conversation marks this work as paused, deferred or on hold." };
  if (pending) return { signal: "pending-decision", evidence: "The conversation names a pending decision, review or approval." };
  if (dependency) return { signal: "active-dependency", evidence: "The conversation names an active dependency, wait or continuing work." };
  return null;
}

/**
 * Classify bounded conversation messages. Only an explicit operator statement of abandonment or
 * supersession, with no protective condition and no unanswered final user message, is positive
 * manual-cleanup evidence. Everything else stays protected; age is never considered here.
 */
export function classifyConversationHistory(messages: readonly ConversationMessage[], digest: string): ConversationHistoryEvidence {
  const meaningful = messages.filter((message) => message.role !== "other" && message.text.trim().length > 0);
  const itemCount = meaningful.length;
  if (itemCount === 0) {
    return { state: "verified", digest, itemCount: 0, signal: "no-evidence", evidence: null, reason: "The verified conversation history contains no operator message establishing abandonment or supersession." };
  }
  for (let index = meaningful.length - 1; index >= 0; index -= 1) {
    const message = meaningful[index]!;
    if (message.role !== "user") continue;
    const classified = classifyText(message.text);
    if (classified) return { state: "verified", digest, itemCount, ...classified, reason: classified.signal === "no-evidence" ? classified.evidence : null };
  }
  const last = meaningful.at(-1)!;
  if (last.role === "user") {
    return { state: "verified", digest, itemCount, signal: "unanswered", evidence: "The last conversation message is an unanswered user message.", reason: "An unanswered user message stays protected until the conversation is resolved." };
  }
  return { state: "verified", digest, itemCount, signal: "no-evidence", evidence: null, reason: "No explicit operator statement of abandonment or supersession was found in the conversation history." };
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

  // Positive manual-cleanup evidence must come from actual, verified conversation history.
  const history = session.conversationHistory;
  if (!history || history.state !== "verified") {
    blockers.push("Conversation history unverified");
    reasons.push(history?.reason ?? "The conversation history was not read or verified, so cleanup stays protected.");
  } else if (history.signal === "abandoned" || history.signal === "superseded") {
    reasons.push(`${history.evidence ?? "The conversation history explicitly supports cleanup."} Manual review only; positive history evidence was verified.`);
  } else {
    switch (history.signal) {
      case "reference": blockers.push("Conversation indicates reference"); break;
      case "paused": blockers.push("Conversation indicates paused work"); break;
      case "pending-decision": blockers.push("Conversation indicates pending decision"); break;
      case "active-dependency": blockers.push("Conversation indicates active dependency"); break;
      case "unanswered": blockers.push("Conversation has an unanswered user message"); break;
      default: blockers.push("No positive cleanup evidence"); break;
    }
    if (history.evidence) reasons.push(history.evidence);
    if (history.reason) reasons.push(history.reason);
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
    conversationHistory: session.conversationHistory ?? null,
  };
}

/** Compact private digest for equality comparison; never returned in the report. */
function hashString(value: string): string {
  let first = 0x811c9dc5, second = 0x9e3779b9;
  for (let index = 0; index < value.length; index += 1) {
    const code = value.charCodeAt(index);
    first = Math.imul(first ^ code, 0x01000193) >>> 0;
    second = Math.imul(second ^ code, 0x85ebca6b) >>> 0;
  }
  return `${first.toString(16).padStart(8, "0")}${second.toString(16).padStart(8, "0")}`;
}

function digest(rows: readonly ReconciliationSession[], select: (session: ReconciliationSession) => Record<string, unknown>): string {
  const normalized = [...rows].sort((left, right) => left.id.localeCompare(right.id)).map((session) => [session.id, select(session)]);
  return hashString(JSON.stringify(normalized));
}

function uniqueIds(rows: readonly ReconciliationSession[]): boolean {
  return new Set(rows.map((session) => session.id)).size === rows.length && rows.every((session) => typeof session.id === "string" && session.id.length > 0);
}

/**
 * True only when this session has no blocker other than conversation history, so the server
 * knows it is safe to spend one bounded timeline read on it. Never used for eligibility.
 */
export function needsConversationHistory(
  input: { readonly now: number; readonly inventoryComplete: boolean; readonly sessions: readonly ReconciliationSession[] },
  session: ReconciliationSession,
): boolean {
  const provisional: ReconciliationSession = {
    ...session,
    conversationHistory: { state: "verified", digest: "probe", itemCount: 0, signal: "abandoned", evidence: "probe", reason: null },
  };
  const graph = parentGraph(input.sessions);
  const latest = latestNativeActivity(provisional);
  return blockersFor({ session: provisional, now: input.now, inventoryComplete: input.inventoryComplete, latest, graph }).blockers.length === 0;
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
      if (session.placement === "unresolved") reasons.push("Positive verified history evidence and no active protection; manual review only, nothing is archived.");
      if (session.placement === "resolved") reasons.push("Positive verified history evidence, work-owner completion and separate tracker closed root; manual review only, nothing is archived.");
    }
    const history = session.conversationHistory;
    const reason = history?.reason ?? (history?.state === "verified" ? null : "Conversation history was not verified.");
    const historyView = {
      state: history?.state === "verified" ? "verified" as const : "unverified" as const,
      signal: history?.state === "verified" ? history.signal : null,
      itemCount: history?.state === "verified" ? Math.max(0, Math.floor(history.itemCount)) : 0,
      evidence: history?.state === "verified" && history.evidence ? history.evidence.slice(0, 400) : null,
      reason: reason === null ? null : reason.slice(0, 400),
    };
    return {
      sessionId: session.id,
      title: session.title.slice(0, 200),
      placement: session.placement,
      latestNativeActivity: latest,
      history: historyView,
      eligible, action, blockers,
      reasons: reasons.map((reason) => reason.slice(0, 400)),
    };
  });
  return { candidates };
}

const DEFAULT_PAGE_SIZE = 25;
const MAX_PAGE_SIZE = 100;

function pageBounds(offset: number | undefined, limit: number | undefined): { offset: number; limit: number } {
  const safeOffset = Number.isFinite(offset) ? Math.max(0, Math.floor(offset!)) : 0;
  const safeLimit = Number.isFinite(limit) ? Math.min(MAX_PAGE_SIZE, Math.max(1, Math.floor(limit!))) : DEFAULT_PAGE_SIZE;
  return { offset: safeOffset, limit: safeLimit };
}

/**
 * Execute the read-only dry run and compare identity/history against an independent second read
 * when supplied. A failed or inconsistent second read, duplicate IDs or changed state produces
 * zero recommendations. It returns an empty write list by construction and a bounded page of
 * rows with private comparison digests reduced to equality booleans and counts.
 */
export async function dryRunPlacementReconciliation(input: {
  readonly now: number;
  readonly inventoryComplete: boolean;
  readonly sessions: readonly ReconciliationSession[];
  /** Optional independent read after planning, used to prove the native state did not change. */
  readonly readState?: () => Promise<readonly ReconciliationSession[]>;
  readonly eligibleOffset?: number;
  readonly eligibleLimit?: number;
  readonly protectedOffset?: number;
  readonly protectedLimit?: number;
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
  const historyVerified = before.length > 0 && before.every((session) => session.conversationHistory?.state === "verified");
  const eligibleAll = consistent ? candidates.filter((candidate) => candidate.eligible) : [];
  const protectedAll = consistent ? candidates.filter((candidate) => !candidate.eligible) : [];
  const eligiblePage = pageBounds(input.eligibleOffset, input.eligibleLimit);
  const protectedPage = pageBounds(input.protectedOffset, input.protectedLimit);
  const eligibleSlice = eligibleAll.slice(eligiblePage.offset, eligiblePage.offset + eligiblePage.limit);
  const protectedSlice = protectedAll.slice(protectedPage.offset, protectedPage.offset + protectedPage.limit);
  const summary: PlacementReconciliationSummary = {
    total: consistent ? candidates.length : 0,
    eligible: eligibleAll.length,
    protected: protectedAll.length,
    historyVerified: consistent ? before.filter((session) => session.conversationHistory?.state === "verified").length : 0,
    historyUnverified: consistent ? before.filter((session) => session.conversationHistory?.state !== "verified").length : 0,
    eligibleOffset: eligiblePage.offset,
    eligibleLimit: eligiblePage.limit,
    eligibleHasMore: eligiblePage.offset + eligiblePage.limit < eligibleAll.length,
    protectedOffset: protectedPage.offset,
    protectedLimit: protectedPage.limit,
    protectedHasMore: protectedPage.offset + protectedPage.limit < protectedAll.length,
  };
  return {
    dryRun: true,
    writes: [],
    writeCount: 0,
    inventoryComplete: input.inventoryComplete,
    evaluatedAt: input.now,
    candidates: [...eligibleSlice, ...protectedSlice],
    blockedByInventory: !input.inventoryComplete || !secondReadOk,
    comparison: {
      unchanged: consistent,
      identityEqual: beforeIdentity === afterIdentity,
      historyEqual: beforeHistory === afterHistory,
      historyVerified,
    },
    summary,
  };
}

const latestActivitySchema = z.object({ at: z.number(), source: z.string() }).strict();
const historySignalSchema = z.enum(["abandoned", "superseded", "reference", "paused", "pending-decision", "active-dependency", "unanswered", "no-evidence"]);
export const placementReconciliationCandidateSchema = z.object({
  sessionId: z.string(),
  title: z.string().max(200),
  placement: z.enum(["resolved", "unresolved", "uncertain"]),
  latestNativeActivity: latestActivitySchema.nullable(),
  history: z.object({
    state: z.enum(["verified", "unverified"]),
    signal: historySignalSchema.nullable(),
    itemCount: z.number().int().nonnegative(),
    evidence: z.string().max(400).nullable(),
    reason: z.string().max(400).nullable(),
  }).strict(),
  eligible: z.boolean(),
  action: z.enum(["none", "review-archive-unresolved-placement", "review-archive-linked"]),
  blockers: z.array(z.string()),
  reasons: z.array(z.string().max(400)),
}).strict();
export const placementReconciliationSummarySchema = z.object({
  total: z.number().int().nonnegative(),
  eligible: z.number().int().nonnegative(),
  protected: z.number().int().nonnegative(),
  historyVerified: z.number().int().nonnegative(),
  historyUnverified: z.number().int().nonnegative(),
  eligibleOffset: z.number().int().nonnegative(),
  eligibleLimit: z.number().int().positive(),
  eligibleHasMore: z.boolean(),
  protectedOffset: z.number().int().nonnegative(),
  protectedLimit: z.number().int().positive(),
  protectedHasMore: z.boolean(),
}).strict();
export const placementReconciliationInputSchema = z.object({
  eligibleOffset: z.number().int().min(0).optional(),
  eligibleLimit: z.number().int().min(1).max(MAX_PAGE_SIZE).optional(),
  protectedOffset: z.number().int().min(0).optional(),
  protectedLimit: z.number().int().min(1).max(MAX_PAGE_SIZE).optional(),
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
    historyVerified: z.boolean(),
  }).strict(),
  summary: placementReconciliationSummarySchema,
  blockedByInventory: z.boolean(),
}).strict();

/** The production read-only dry-run report: zero writes, compared identity/history and protected rows. */
export type PlacementReconciliationReport = z.infer<typeof placementReconciliationReportSchema>;

export const readPlacementReconciliation = defineRpc({
  name: "sessions.placement-reconciliation",
  input: placementReconciliationInputSchema,
  output: placementReconciliationReportSchema,
});

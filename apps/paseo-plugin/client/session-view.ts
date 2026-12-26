import { freshAvailability } from "../shared/session-lifecycle";
import {
  hasBackgroundWork,
  hasEarlierError,
  hasSessionAttention,
  isArchivedSession,
  isSessionRunning,
  isSessionWaiting,
  runningBackgroundWork,
  waitingOnCount,
  type DirectoryEntry,
  type DirectoryState,
  type SessionStatus,
} from "./session-directory";
import { lastActivity } from "./session-row-format";
import { sessionState } from "./session-organization";

export const ALL_STATUS_FILTER = "all" as const;

/** One exclusive state choice; runtime and attention choices may overlap on the same session. */
export type StatusFilter =
  | "recent"
  | "activity"
  | "current"
  | typeof ALL_STATUS_FILTER
  | SessionStatus
  | "waiting"
  | "needs_input"
  | "attention"
  | "earlier_error"
  | "provider_blocked"
  | "background"
  | "favorites";

/** The ten state shortcuts, Last visited first; Current and the rarer states sit under More. */
export const QUICK_STATUS_FILTERS: readonly StatusFilter[] = ["recent", "activity", "running", "waiting", "needs_input", "error", ALL_STATUS_FILTER, "idle", "attention", "favorites"];
export const MORE_STATUS_FILTERS: readonly StatusFilter[] = [
  "current",
  "background",
  "initializing",
  "closed",
  "earlier_error",
  "provider_blocked",
];

export type SessionMembership = "sessions" | "archived";

export type SessionFilters = {
  readonly query: string;
  readonly status: StatusFilter;
  /** Native inventory query scope only; never a union of ordinary sessions and archives. */
  readonly includeArchived: boolean;
  /** Absent in older views means ordinary, nonarchived sessions. */
  readonly membership?: SessionMembership;
  readonly advancedOpen: boolean;
};

/** A view read for the first time in an app session, and Reset, land on Recent, even when it is empty. */
export const DEFAULT_SESSION_FILTERS: SessionFilters = {
  query: "",
  status: "recent",
  includeArchived: false,
  membership: "sessions",
  advancedOpen: false,
};

const STATUS_FILTER_LABELS: Record<StatusFilter, string> = {
  recent: "Last visited",
  activity: "Last activity",
  current: "Current",
  all: "All",
  running: "Running",
  waiting: "Waiting",
  idle: "Idle",
  error: "Errors",
  needs_input: "Questions",
  attention: "Attention",
  earlier_error: "Earlier errors",
  provider_blocked: "Provider blocked (observed)",
  background: "Background tasks",
  favorites: "★ Favorites",
  initializing: "Starting",
  closed: "Closed",
};

export function statusFilterLabel(status: StatusFilter): string {
  return STATUS_FILTER_LABELS[status];
}

function queryTokens(query: string): string[] {
  return query
    .trim()
    .toLowerCase()
    .split(/\s+/)
    .filter((token) => token.length > 0);
}

/** Every search token must match the full original title or its workspace context. */
export function matchesQuery(entry: DirectoryEntry, query: string): boolean {
  const tokens = queryTokens(query);
  if (tokens.length === 0) {
    return true;
  }
  return tokens.every((token) => entry.searchText.includes(token));
}

/** Archive membership is chosen before state, search, scope, assignment or presentation order. */
export function matchesMembership(entry: DirectoryEntry, membership: SessionMembership = "sessions"): boolean {
  return isArchivedSession(entry) === (membership === "archived");
}

/**
 * Error follows the current native lifecycle. Earlier errors remain separately
 * reachable without inflating current Error or Attention counts. Recent is this
 * host's opened session IDs, whatever their state.
 */
export function matchesStatus(
  entry: DirectoryEntry,
  status: StatusFilter,
  favorites: readonly string[] = [],
  recent: readonly string[] = [],
): boolean {
  switch (status) {
    case "recent":
      return recent.includes(entry.id);
    case "activity":
      return lastActivity(entry) !== null;
    case "current":
      // Age and provider-history uncertainty never prove a session broken.
      return !isArchivedSession(entry) && freshAvailability(entry)?.state !== "missing" && (entry.needsInput || entry.status !== "closed" && entry.status !== "error");
    case ALL_STATUS_FILTER:
      return true;
    case "favorites":
      return favorites.includes(entry.id);
    case "running":
      return isSessionRunning(entry);
    case "waiting":
      // The rows that read Waiting: a question or an error with unfinished work has its own filter.
      return sessionState(entry) === "waiting";
    case "idle":
      return entry.status === "idle" && !isSessionWaiting(entry);
    case "background":
      // Any reported task; such a session may also show Waiting, be Running, need input or be in Error.
      return hasBackgroundWork(entry);
    case "needs_input":
      return entry.needsInput;
    case "attention":
      return hasSessionAttention(entry);
    case "error":
      return entry.status === "error";
    case "earlier_error":
      return hasEarlierError(entry);
    case "provider_blocked":
      // Exact-ID reads only: providerBlockedView supplies this choice's rows and count, never this predicate.
      return false;
    default:
      return entry.status === status;
  }
}

/**
 * A read covers ordinary membership whenever it includes archived rows; an archive-inclusive
 * read is a superset, not the other membership. Only an ordinary read fails to cover Archived.
 */
export function readCoversMembership(state: Pick<DirectoryState, "includeArchived">, includeArchived: boolean): boolean {
  return state.includeArchived || !includeArchived;
}

export function matchesFilters(
  entry: DirectoryEntry,
  filters: SessionFilters,
  favorites: readonly string[] = [],
): boolean {
  return matchesMembership(entry, filters.membership) && matchesStatus(entry, filters.status, favorites) && matchesQuery(entry, filters.query);
}

export function filterDirectoryEntries(
  entries: readonly DirectoryEntry[],
  filters: SessionFilters,
  favorites: readonly string[] = [],
): DirectoryEntry[] {
  return entries.filter((entry) => matchesFilters(entry, filters, favorites));
}

/** Counts the advanced choices, not the search text or the disclosure state. */
export function activeFilterCount(filters: SessionFilters): number {
  let count = 0;
  if (filters.status !== ALL_STATUS_FILTER) {
    count += 1;
  }
  if (filters.membership === "archived") {
    count += 1;
  }
  return count;
}

export function hasActiveView(filters: SessionFilters): boolean {
  return activeFilterCount(filters) > 0 || filters.query.trim().length > 0;
}

export function attentionLabel(entry: DirectoryEntry): string | null {
  if (entry.needsInput) {
    return "Needs input";
  }
  if (entry.status === "error") {
    return "Error";
  }
  if (!hasSessionAttention(entry)) {
    return null;
  }
  switch (entry.attentionReason) {
    case "finished":
      return "Finished";
    case "permission":
      return "Permission";
    default:
      return "Attention";
  }
}

export function archivedLabel(entry: DirectoryEntry): string | null {
  return entry.archivedAt === null ? null : "Archived";
}

export function earlierErrorLabel(entry: DirectoryEntry): string | null {
  return hasEarlierError(entry) ? `Earlier error · now ${entry.status}` : null;
}

const taskCount = (count: number) => `${count} background task${count === 1 ? "" : "s"}`;
const otherChatCount = (count: number) => `${count} other chat${count === 1 ? "" : "s"}`;

/**
 * What a row waits for or reports under it. A Waiting row names background tasks
 * and other chats from Paseo's waiting count; running and other states keep the
 * reported task total without inventing a split. Reported work with no running
 * task (a heartbeat, for example) says "none running", never "waiting".
 */
export function backgroundWorkLabel(entry: DirectoryEntry): string | null {
  if (sessionState(entry) === "waiting") {
    const total = waitingOnCount(entry);
    const otherChats = Math.max(0, total - runningBackgroundWork(entry));
    const backgroundTasks = total - otherChats;
    const parts = [
      backgroundTasks > 0 ? taskCount(backgroundTasks) : null,
      otherChats > 0 ? otherChatCount(otherChats) : null,
    ].filter((part): part is string => part !== null);
    return `Waiting for ${parts.join(" and ")}`;
  }
  const work = entry.backgroundWork;
  if (work === undefined || work.count === 0) {
    return null;
  }
  const total = taskCount(work.count);
  if (work.runningCount === undefined) {
    return total;
  }
  const running = runningBackgroundWork(entry);
  return `${total} · ${running === 0 ? "none running" : `${running} running`}`;
}

/**
 * Details keeps the exact numbers and says "Not reported" for a missing summary,
 * never a fabricated zero; the wording holds for a host and a catalog row alike.
 * Paseo omits the running split when every task counts as running (and Paseo
 * 0.16 never sends it); its own rule then counts the total.
 */
export function backgroundWorkDetail(entry: DirectoryEntry): string {
  const work = entry.backgroundWork;
  if (work === undefined) {
    return "Not reported";
  }
  if (work.count === 0) {
    return "None reported";
  }
  return work.runningCount === undefined
    ? `${work.count} reported; Paseo counts all as running`
    : `${work.count} reported, ${work.runningCount} running`;
}

export function sessionAvailabilityLabel(entry: DirectoryEntry): string | null {
  if (!entry.requiresAttention) return null;
  const evidence = freshAvailability(entry);
  if (evidence?.state === "missing") return "Native record absent · check availability to retry";
  if (evidence?.archivedAt) return "Already archived";
  if (evidence?.state === "readable") return `${entry.attentionReason === "finished" ? "Unread result · " : ""}Native record found · provider history ${evidence.providerHistory === "not-reported" ? "not reported" : "unverified"}`;
  return "Availability unknown";
}

/** Native execution and pending interaction stay obligations even after archive membership. */
export function hasNativeActiveTurn(entry: Pick<DirectoryEntry, "activeTurn" | "activeTurnStartedAt">): boolean {
  return entry.activeTurn === true || entry.activeTurnStartedAt !== null && entry.activeTurnStartedAt !== undefined;
}

export type ArchivedConflict = { readonly entry: DirectoryEntry; readonly reasons: readonly string[] };

/** An archived session with live execution or a pending interaction remains addressable and is never revived. */
export function archivedConflictReasons(entry: DirectoryEntry): readonly string[] {
  if (!isArchivedSession(entry)) return [];
  const reasons: string[] = [];
  if (entry.status === "running" || hasNativeActiveTurn(entry)) reasons.push("active native execution");
  if (entry.pendingPermissionCount > 0 || entry.attentionReason === "permission") reasons.push("pending interaction");
  return reasons;
}

export function isArchivedConflict(entry: DirectoryEntry): boolean {
  return archivedConflictReasons(entry).length > 0;
}

/** Evaluate the full raw inventory before membership, search, status or scope filtering. */
export function archivedConflicts(entries: readonly DirectoryEntry[]): readonly ArchivedConflict[] {
  return entries.flatMap((entry) => {
    const reasons = archivedConflictReasons(entry);
    return reasons.length ? [{ entry, reasons }] : [];
  });
}

export function archivedConflictIds(entries: readonly DirectoryEntry[]): ReadonlySet<string> {
  return new Set(archivedConflicts(entries).map((conflict) => conflict.entry.id));
}

/**
 * Ordinary filter matches plus every archived conflict, so a known obligation stays reachable when the normal
 * list excludes archives, a status/search/scope filter hides it, or the result is otherwise empty.
 */
export function filterDirectoryEntriesWithArchivedConflicts(entries: readonly DirectoryEntry[], filters: SessionFilters, favorites: readonly string[] = []): DirectoryEntry[] {
  const matching = filterDirectoryEntries(entries, filters, favorites), seen = new Set(matching.map((entry) => entry.id));
  for (const conflict of archivedConflicts(entries)) if (!seen.has(conflict.entry.id)) { seen.add(conflict.entry.id); matching.push(conflict.entry); }
  return matching;
}

import { refusalKind } from "../shared/provider-block";
import { freshAvailability, nativeArchiveMembership } from "../shared/session-lifecycle";
import type {
  OwnedSubscription,
  PaseoAgentListOptions,
  PaseoAgentListResult,
  PaseoAgentUpdate,
  PaseoApi,
} from "@getpaseo/client";
import type { EpicIdentity } from "../shared/read-sources";
import type { SessionAvailability } from "../shared/session-lifecycle";
import { modelPresentation, rowModel, type SessionTelemetry, type SessionUsageEntry } from "./session-usage";

export const SESSION_STATUSES = [
  "initializing",
  "idle",
  "running",
  "error",
  "closed",
] as const;

export type SessionStatus = (typeof SESSION_STATUSES)[number];

export const ATTENTION_REASONS = ["finished", "error", "permission"] as const;

export type AttentionReason = (typeof ATTENTION_REASONS)[number];

export const DIRECTORY_PAGE_LIMIT = 200;
export const DIRECTORY_MAX_PAGES = 1_000;
export const PENDING_UPDATE_LIMIT = 256;
export const DEFAULT_RETRY_DELAY_MS = 500;
export const DEFAULT_MAX_RETRY_DELAY_MS = 30_000;
export const DIRECTORY_REQUEST_TIMEOUT_MS = 30_000;

/**
 * Structured labels that carry workflow identifiers and PR references. They are
 * search text only; none of them creates hierarchy or changes native placement.
 */
export const SEARCH_LABEL_KEYS = [
  "epic",
  "workstream",
  "pr",
  "ticket",
  "jira.epic",
  "jira.issue",
  "origin.epic",
  "desk",
  "role",
  "kontor.role",
] as const;

const AGENT_SORT: NonNullable<PaseoAgentListOptions["sort"]> = [
  { key: "updated_at", direction: "desc" },
];

/**
 * The background work one Paseo host reports for a session: background shells,
 * monitors and other tasks that keep running behind a finished turn. It is live
 * runtime state, not history: the host reports only what is still there.
 * `runningCount` is the host's running split. Paseo omits it when every task counts
 * as running, and Paseo 0.16 never sends it; either way Paseo's own rule
 * counts the total as running. A heartbeat waiting for its next run is reported but
 * not running. An absent summary means the host did not report background work at
 * all, which is not the same as zero.
 */
export type BackgroundWork = {
  readonly count: number;
  readonly runningCount?: number;
};

export type DirectoryEntry = {
  /** Exact-ID read evidence; absent or probe failure is unknown, never dead by age. */
  readonly availability?: SessionAvailability;
  readonly id: string;
  readonly title: string;
  /** Raw native lifecycle. Never replaced by the derived needs-input state. */
  readonly status: SessionStatus;
  readonly requiresAttention: boolean;
  readonly attentionReason: AttentionReason | null;
  readonly attentionTimestamp: string | null;
  /** Native pending permission requests; public `pendingPermissions.length`. */
  readonly pendingPermissionCount: number;
  /** Native needs-input parity: permission wait wins over raw lifecycle. */
  readonly needsInput: boolean;
  readonly archivedAt: string | null;
  readonly createdAt: string;
  /** Paseo's last change to the session, metadata included; not activity alone (see session-time). */
  readonly updatedAt: string;
  /** When the last prompt was submitted; absent from entries built before it was read. */
  readonly lastUserMessageAt?: string | null;
  /** Native active-turn presence, including a turn whose startedAt Paseo no longer reports. */
  readonly activeTurn?: boolean;
  /** When the running turn started; Paseo loses it on a restart. */
  readonly activeTurnStartedAt?: string | null;
  /** Live background work the host reports; absent means it reported none at all. */
  readonly backgroundWork?: BackgroundWork;
  /** Paseo's waiting count: counted background tasks plus other chats whose finish it awaits. Older hosts omit it. */
  readonly waitingOn?: number;
  readonly cwd: string;
  readonly workspaceId: string | null;
  /** A display hint only. The review must read the same blocked revision. */
  readonly providerBlocked?: boolean;
  readonly provider: string;
  readonly model: string | null;
  /** The permission mode the session runs with, as Paseo reports it; null when it reports none. */
  readonly mode?: string | null;
  /** Latest native fields. No accumulated totals or inferred usage/model association. */
  readonly telemetry?: SessionTelemetry;
  readonly parentAgentId: string | null;
  readonly labels: Readonly<Record<string, string>>;
  readonly projectKey: string | null;
  readonly projectName: string | null;
  readonly workspaceName: string | null;
  /** Lower-cased haystack for search over names, workspace context and cwd. */
  readonly searchText: string;
  /** The screen's Jira capture, for epic resolution; never native. Absent means none was read. */
  readonly jira?: JiraCapture;
  /** When this row was kept only from the shared catalog, its completion instant; absent for direct or replaced rows. */
  readonly catalogCopyAt?: string | null;
};

/** Epics as the ready historical Jira captures record them: evidence of an observation time, not live Jira. */
export type JiraCapture = {
  /** A captured epic maps to itself and a captured child to its epic; null where captures disagree. */
  readonly epics: ReadonlyMap<string, string | null>;
  /** Observation time of each ready capture; empty when none is ready. */
  readonly observed: readonly string[];
  /** Current identity of the keys it covers, preferred to the captures for each of them; absent when none is read. */
  readonly identity?: EpicIdentitySource;
};

/**
 * The one current epic identity input: today the newest identity export, later the shared work catalog.
 * A key it does not cover leaves the epic to the dated captures.
 */
export type EpicIdentitySource = {
  /** When Jira was observed, and the order a later observation exceeds. */
  readonly asOf: string;
  readonly order: number;
  /** The tracker realm, the configured scope and the collector that read it. */
  readonly provenance: { readonly realm: string; readonly scope: string; readonly collector: string };
  /** The keys it was asked for and how many it answered. */
  readonly coverage: EpicIdentity["coverage"];
  /** Each observed key, or an older key Jira now returns as another, to its current issue. */
  readonly issues: ReadonlyMap<string, IdentityIssue>;
  /** Keys it looked up without an answer, with the reason, for example "Jira did not return ASMA-1". */
  readonly unanswered: ReadonlyMap<string, string>;
};

/** One issue as the identity observed it; the ID is immutable across key moves, and `epic` is null when none is above it. */
export type IdentityIssue = {
  readonly id: string; readonly key: string; readonly type: string; readonly parent: string | null;
  readonly epic: string | null; readonly updated: string; readonly observedAt: string;
};

/** An unread error notice can outlive the native error state after recovery or close. */
export function hasEarlierError(entry: DirectoryEntry): boolean {
  return entry.attentionReason === "error" && entry.status !== "error";
}

/** Only native archive metadata or a fresh exact-ID read can establish archive membership. */
export function isArchivedSession(entry: DirectoryEntry): boolean {
  return nativeArchiveMembership(entry).archived;
}

/** Retained error history does not create a current Attention signal. */
export function hasSessionAttention(entry: DirectoryEntry): boolean {
  return !isArchivedSession(entry) && freshAvailability(entry)?.state !== "missing" &&
    entry.requiresAttention && !hasEarlierError(entry);
}

export type DirectoryStatus = "idle" | "loading" | "ready" | "stale" | "error";

/** A label-derived fact is either observed or unavailable; never a bare zero that pretends to be known. */
export type Known<T> = { readonly known: true; readonly value: T } | { readonly known: false };

export function knownWhen<T>(labelsComplete: boolean | undefined, value: T): Known<T> {
  return labelsComplete === true ? { known: true, value } : { known: false };
}

export type DirectoryState = {
  readonly entries: readonly DirectoryEntry[];
  readonly status: DirectoryStatus;
  readonly live: boolean;
  readonly error: string | null;
  readonly staleReason: string | null;
  readonly pages: number;
  readonly lastUpdatedAt: number | null;
  /** Whether rows came from a walk with live updates attached; absent means unknown for older consumers. */
  readonly inventoryComplete?: boolean;
  readonly includeArchived: boolean;
  /** Which inventory supplied the rows; absent means the older direct reader. */
  readonly source?: "direct" | "catalog" | "catalog-snapshot" | "unavailable";
  /** Whether every row carries the session labels task/desk joins need; absent means unknown. */
  readonly labelsComplete?: boolean;
  /** The source completion instant the rows are as of, when a catalog supplied them. */
  readonly sourceAsOf?: string | null;
  /** The host-stamped instant through which direct was complete; absent means direct cannot prove a row absent. */
  readonly directKnownThrough?: number | null;
  readonly catalogGeneration?: number | null;
  readonly catalogRuntimeInstance?: string | null;
};

export type DirectoryClient = Pick<PaseoApi, "agents">;

export type AgentDirectoryPage = PaseoAgentListResult["entries"][number];

export interface CollectedDirectory {
  readonly entries: DirectoryEntry[];
  readonly pages: number;
}

export interface SessionDirectoryOptions {
  /** Resolved per operation so a reconnect can borrow the new host connection. */
  readonly client: () => DirectoryClient;
  readonly includeArchived: boolean;
  readonly onChange: (state: DirectoryState) => void;
  /** Delay before retrying a directory that has never completed a walk; default 500 ms. */
  readonly retryDelayMs?: number;
  /** Maximum exponential retry delay; default 30 s. */
  readonly maxRetryDelayMs?: number;
}

export function emptyDirectoryState(includeArchived = false): DirectoryState {
  return {
    entries: [],
    status: "idle",
    live: false,
    error: null,
    staleReason: null,
    pages: 0,
    lastUpdatedAt: null,
    inventoryComplete: false,
    includeArchived,
    labelsComplete: true,
    directKnownThrough: null,
  };
}

export function describeDirectoryError(error: unknown): string {
  if (error instanceof Error && error.message.trim().length > 0) {
    return error.message;
  }
  if (typeof error === "string" && error.trim().length > 0) {
    return error;
  }
  return "Paseo did not return a usable session directory.";
}

/**
 * Installed Paseo 0.11.4 `deriveAgentStateBucket` gives `needs_input` first when
 * a pending permission exists or the attention reason is permission, regardless
 * of `requiresAttention` or the raw lifecycle status.
 */
export function deriveNeedsInput(input: {
  readonly pendingPermissionCount?: number | null;
  readonly attentionReason?: AttentionReason | null;
}): boolean {
  return (
    (input.pendingPermissionCount ?? 0) > 0 ||
    input.attentionReason === "permission"
  );
}

/**
 * Paseo's own rule (its `agent-state-bucket`): a host that reports no running
 * split reports one total, so every task it reports counts as running. An absent
 * summary means the host reported no background work to count.
 */
export function runningBackgroundWork(
  entry: Pick<DirectoryEntry, "backgroundWork">,
): number {
  const work = entry.backgroundWork;
  if (work === undefined) {
    return 0;
  }
  return work.runningCount ?? work.count;
}

/** Reported background work of any kind: what the Background filter lists. */
export function hasBackgroundWork(
  entry: Pick<DirectoryEntry, "backgroundWork">,
): boolean {
  return (entry.backgroundWork?.count ?? 0) > 0;
}

/** Reported background work still running: model switch and takeover stay blocked while it runs. */
export function hasRunningBackgroundWork(
  entry: Pick<DirectoryEntry, "backgroundWork">,
): boolean {
  return runningBackgroundWork(entry) > 0;
}

/**
 * Paseo's waiting count: its reported `waitingOn` when present, else the
 * running background tasks, as Paseo's own client rule does. One helper keeps
 * the state, sort rank, filters and note from disagreeing about the number.
 */
export function waitingOnCount(
  entry: Pick<DirectoryEntry, "waitingOn" | "backgroundWork">,
): number {
  return entry.waitingOn ?? runningBackgroundWork(entry);
}

/** A native turn in progress. Waiting background work or awaited chats do not make a session Running. */
export function isSessionRunning(
  entry: Pick<DirectoryEntry, "status">,
): boolean {
  return entry.status === "running";
}

/** Paseo's waiting test: not running, and its waiting count is above zero. */
export function isSessionWaiting(
  entry: Pick<DirectoryEntry, "status" | "waitingOn" | "backgroundWork">,
): boolean {
  return !isSessionRunning(entry) && waitingOnCount(entry) > 0;
}

/** A whole, non-negative task count, as Paseo's own wire schema requires. */
function isTaskCount(value: unknown): value is number {
  return Number.isSafeInteger(value) && (value as number) >= 0;
}

/** Paseo's wire `waitingOn`: a whole, non-negative count; absent or malformed is not reported. */
function readWaitingOn(agent: unknown): number | undefined {
  const value = (agent as { waitingOn?: unknown }).waitingOn;
  return isTaskCount(value) ? value : undefined;
}

/**
 * Reads the wire summary as strictly as Paseo's own client validates it. A host
 * that does not send it, or sends any part this plugin cannot trust (a fraction,
 * a non-number split, a split larger than the total), is "not reported": the row
 * must not claim zero, or running, background work out of a field it never read.
 */
function readBackgroundWork(agent: unknown): BackgroundWork | undefined {
  const reported = (agent as { backgroundWork?: unknown }).backgroundWork;
  if (reported === null || typeof reported !== "object") {
    return undefined;
  }
  const { count, runningCount } = reported as { count?: unknown; runningCount?: unknown };
  if (!isTaskCount(count)) {
    return undefined;
  }
  if (runningCount === undefined) {
    return { count };
  }
  return isTaskCount(runningCount) && runningCount <= count ? { count, runningCount } : undefined;
}

function text(value: string | null | undefined): string | null {
  if (typeof value !== "string") {
    return null;
  }
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : null;
}

export function searchTextOf(input: {
  readonly title: string;
  readonly workspaceName: string | null;
  readonly projectName: string | null;
  readonly projectKey: string | null;
  readonly cwd: string;
  readonly labels: Readonly<Record<string, string>>;
  readonly usage: SessionUsageEntry;
}): string {
  const labelValues = SEARCH_LABEL_KEYS.map((key) => input.labels[key]).filter(
    (value): value is string => typeof value === "string" && value.trim().length > 0,
  );
  // Every model ID the session reports and what its row shows for it: the alias, the route and the provider.
  const presentation = modelPresentation(input.usage), shown = rowModel(input.usage);
  return [
    input.title,
    input.workspaceName,
    input.projectName,
    input.projectKey,
    input.cwd,
    ...labelValues,
    presentation.configured,
    presentation.selection,
    presentation.model,
    presentation.model === null ? null : shown.full,
    presentation.model === null ? null : shown.alias,
    shown.route,
    input.usage.provider,
  ]
    .filter((part): part is string => part !== null)
    .join("\n")
    .toLowerCase();
}

export function toDirectoryEntry(
  entry: { readonly agent: AgentDirectoryPage["agent"]; readonly project: AgentDirectoryPage["project"] | null },
  previous?: DirectoryEntry,
): DirectoryEntry {
  const { agent, project } = entry;
  const title = text(agent.title) ?? "Untitled session";
  const workspaceName = text(project?.workspaceName) ?? previous?.workspaceName ?? null;
  const projectName = text(project?.projectName) ?? previous?.projectName ?? null;
  const projectKey = text(project?.projectKey) ?? previous?.projectKey ?? null;
  const cwd = agent.cwd || previous?.cwd || "";
  const labels = agent.labels ?? {};
  const pendingPermissionCount = agent.pendingPermissions?.length ?? 0;
  const usage = {
    provider: agent.provider,
    model: agent.model ?? null,
    telemetry: {
      runtimeInfo: agent.runtimeInfo,
      lastUsage: agent.lastUsage,
      thinkingOptionId: agent.thinkingOptionId,
      effectiveThinkingOptionId: agent.effectiveThinkingOptionId,
    },
  };
  const attentionReason = agent.attentionReason ?? null;
  const backgroundWork = readBackgroundWork(agent);
  const waitingOn = readWaitingOn(agent);
  return {
    id: agent.id,
    title,
    status: agent.status,
    ...(!agent.archivedAt && (agent.status === "error" || agent.status === "running") && refusalKind(agent) ? { providerBlocked: true } : {}),
    requiresAttention: agent.requiresAttention === true,
    attentionReason,
    attentionTimestamp: agent.attentionTimestamp ?? null,
    pendingPermissionCount,
    needsInput: deriveNeedsInput({ pendingPermissionCount, attentionReason }),
    archivedAt: agent.archivedAt ?? null,
    createdAt: agent.createdAt,
    updatedAt: agent.updatedAt,
    lastUserMessageAt: agent.lastUserMessageAt ?? null,
    activeTurn: agent.activeTurn !== null && agent.activeTurn !== undefined,
    activeTurnStartedAt: agent.activeTurn?.startedAt ?? null,
    ...(backgroundWork === undefined ? {} : { backgroundWork }),
    ...(waitingOn === undefined ? {} : { waitingOn }),
    cwd,
    workspaceId: agent.workspaceId ?? null,
    ...usage,
    mode: (agent as { currentModeId?: string | null }).currentModeId ?? agent.runtimeInfo?.modeId ?? null,
    parentAgentId: (agent as { parentAgentId?: string | null }).parentAgentId ?? null,
    labels,
    projectKey,
    projectName,
    workspaceName,
    searchText: searchTextOf({ title, workspaceName, projectName, projectKey, cwd, labels, usage }),
  };
}

function timestampOf(value: string): number {
  const parsed = Date.parse(value);
  return Number.isNaN(parsed) ? 0 : parsed;
}

/** The newest host-stamped instant on these rows, or null when none can be read. */
function latestHostTime(rows: Iterable<{ readonly updatedAt: string; readonly createdAt: string }>): number | null {
  let latest: number | null = null;
  for (const row of rows) {
    for (const value of [row.updatedAt, row.createdAt]) {
      const parsed = Date.parse(value);
      if (!Number.isNaN(parsed) && (latest === null || parsed > latest)) latest = parsed;
    }
  }
  return latest;
}

/**
 * Current needs input, error, running, waiting, attention, then other sessions,
 * following Paseo's state order. Retained error notices stay in history and
 * never promote the current state.
 */
function stateBucketRank(entry: DirectoryEntry): number {
  if (entry.needsInput) {
    return 0;
  }
  if (entry.status === "error") {
    return 1;
  }
  if (isSessionRunning(entry)) {
    return 2;
  }
  if (isSessionWaiting(entry)) {
    return 3;
  }
  if (hasSessionAttention(entry)) {
    return 4;
  }
  return 5;
}

/** Display order only. The directory never changes a native session. */
export function compareDirectoryEntries(left: DirectoryEntry, right: DirectoryEntry): number {
  const rank = stateBucketRank(left) - stateBucketRank(right);
  if (rank !== 0) {
    return rank;
  }
  const updated = timestampOf(right.updatedAt) - timestampOf(left.updatedAt);
  if (updated !== 0) {
    return updated;
  }
  return left.id.localeCompare(right.id);
}

export function sortDirectoryEntries(entries: readonly DirectoryEntry[]): DirectoryEntry[] {
  return [...entries].sort(compareDirectoryEntries);
}

function filterOptions(includeArchived: boolean): NonNullable<PaseoAgentListOptions["filter"]> {
  return includeArchived ? { includeArchived: true } : { includeArchived: false };
}

function abortable<T>(promise: Promise<T>, signal: AbortSignal | undefined): Promise<T> {
  if (!signal) {
    return promise;
  }
  if (signal.aborted) {
    return Promise.reject(new Error("The session directory read was superseded."));
  }
  return new Promise<T>((resolve, reject) => {
    const abort = () => {
      cleanup();
      reject(new Error("The session directory read was superseded."));
    };
    const cleanup = () => signal.removeEventListener("abort", abort);
    signal.addEventListener("abort", abort, { once: true });
    promise.then(
      (value) => {
        cleanup();
        resolve(value);
      },
      (error) => {
        cleanup();
        reject(error);
      },
    );
  });
}

/**
 * Reads every page of the native agent directory. The loop never stops on a
 * visible page count and rejects a repeated or malformed cursor instead of
 * returning a silently partial inventory. `onFirstPage` gets the first page's
 * rows while more are still to be read.
 */
export async function collectDirectory(
  client: DirectoryClient,
  includeArchived: boolean,
  signal?: AbortSignal,
  onFirstPage?: (entries: readonly DirectoryEntry[]) => void,
): Promise<CollectedDirectory> {
  const entries = new Map<string, DirectoryEntry>();
  const seenCursors = new Set<string>();
  let cursor: string | undefined;
  let pages = 0;

  for (;;) {
    if (signal?.aborted) {
      throw new Error("Directory walk aborted.");
    }
    const result = await abortable(
      client.agents.list({
        filter: filterOptions(includeArchived),
        sort: AGENT_SORT,
        page: {
          limit: DIRECTORY_PAGE_LIMIT,
          ...(cursor === undefined ? {} : { cursor }),
        },
        signal,
        timeout: DIRECTORY_REQUEST_TIMEOUT_MS,
      }),
      signal,
    );
    pages += 1;
    for (const entry of result.entries) {
      if (!includeArchived && (entry.agent.archivedAt ?? null) !== null) {
        entries.delete(entry.agent.id);
        continue;
      }
      entries.set(entry.agent.id, toDirectoryEntry(entry, entries.get(entry.agent.id)));
    }

    if (!result.pageInfo.hasMore) {
      return { entries: [...entries.values()], pages };
    }
    const nextCursor = result.pageInfo.nextCursor;
    if (nextCursor === null || nextCursor.trim().length === 0) {
      throw new Error("Paseo reported more sessions but returned no next cursor.");
    }
    if (seenCursors.has(nextCursor)) {
      throw new Error("Paseo returned a repeated page cursor; the inventory is incomplete.");
    }
    if (pages >= DIRECTORY_MAX_PAGES) {
      throw new Error(`Paseo still reports more sessions after ${DIRECTORY_MAX_PAGES} pages.`);
    }
    seenCursors.add(nextCursor);
    cursor = nextCursor;
    if (pages === 1) onFirstPage?.([...entries.values()]);
  }
}

/**
 * Maintains one host's complete native session directory.
 *
 * Updates are streamed from the host. While a full page walk is in flight,
 * updates are buffered and replayed over the fresh pages so a slow inventory
 * read cannot lose a native state change. A reconnect delivers a second
 * subscription snapshot; that snapshot triggers a fresh full walk before the
 * directory is current again.
 */
export interface SessionDirectory {
  getState(): DirectoryState;
  hasPendingConnection(): boolean;
  start(): Promise<void>;
  reconnect(): Promise<void>;
  retry(): Promise<void>;
  markHostOffline(reason?: string): void;
  setIncludeArchived(includeArchived: boolean): Promise<void>;
  refresh(reason?: string): Promise<void>;
  dispose(): Promise<void>;
}

export type SessionDirectoryConstructor = new (
  options: SessionDirectoryOptions,
) => SessionDirectory;

type PendingUpdate = {
  readonly generation: number;
  readonly update: PaseoAgentUpdate;
};

/**
 * Native Paseo evaluates plugin client bundles with Hermes, where ES6 class
 * syntax is disabled. This constructor is deliberately class-free: the host
 * compiles the source with its fixed es2020 target, so classes would otherwise
 * survive into a bundle that native rejects. The returned object preserves the
 * previous `new SessionDirectory(...)` API and behavior.
 */
export const SessionDirectory: SessionDirectoryConstructor = function SessionDirectory(
  options: SessionDirectoryOptions,
): SessionDirectory {
  const entries = new Map<string, DirectoryEntry>();
  let status: DirectoryStatus = "idle";
  let live = false;
  let error: string | null = null;
  let staleReason: string | null = null;
  let pages = 0;
  let lastUpdatedAt: number | null = null;
  let directKnownThrough: number | null = null;
  let inventoryComplete = false;
  let includeArchived = options.includeArchived;
  let disposed = false;
  let generation = 0;
  let readEpoch = 0;
  let refreshing = false;
  let refreshQueued = false;
  let refreshPromise: Promise<void> | null = null;
  let subscription: OwnedSubscription<PaseoAgentListResult> | null = null;
  let unsubscribe: (() => void) | null = null;
  let subscriptionActive = false;
  let subscriptionEpoch = 0;
  /** The filter the active subscription was opened with; archive rows are only maintained while it is archive-inclusive. */
  let subscriptionIncludeArchived: boolean | null = null;
  /** Archived rows from a complete archive-inclusive inventory, kept while the ordinary scope is shown. */
  const archivedCache = new Map<string, DirectoryEntry>();
  let archivedCacheComplete = false;
  let refreshSubscriptionEpoch = -1;
  let pendingUpdates: PendingUpdate[] = [];
  let pendingOverflow = false;
  let hostOnline = false;
  let retryTimer: ReturnType<typeof setTimeout> | null = null;
  const initialRetryDelay = Math.max(
    0,
    options.retryDelayMs ?? DEFAULT_RETRY_DELAY_MS,
  );
  const maxRetryDelay = Math.max(
    initialRetryDelay,
    options.maxRetryDelayMs ?? DEFAULT_MAX_RETRY_DELAY_MS,
  );
  let retryDelay = initialRetryDelay;
  let subscriptionAttempt: {
    readonly generation: number;
    readonly promise: Promise<void>;
  } | null = null;
  let refreshAbort: AbortController | null = null;
  let subscriptionAbort: AbortController | null = null;

  function getState(): DirectoryState {
    return {
      entries: sortDirectoryEntries([...entries.values()]),
      status,
      live,
      error,
      staleReason,
      pages,
      lastUpdatedAt,
      inventoryComplete,
      includeArchived,
      labelsComplete: true,
      directKnownThrough,
    };
  }

  function emit(): void {
    if (disposed) {
      return;
    }
    options.onChange(getState());
  }

  function hasPendingConnection(): boolean {
    return !disposed && (subscriptionAttempt !== null || refreshing);
  }

  function abortRefresh(): void {
    refreshAbort?.abort();
    refreshAbort = null;
  }

  function abortSubscriptionAttempt(): void {
    subscriptionAbort?.abort();
    subscriptionAbort = null;
  }

  function clearArchivedCache(): void {
    archivedCache.clear();
    archivedCacheComplete = false;
  }

  function releaseSubscription(expectedGeneration: number = generation): void {
    if (expectedGeneration !== generation) {
      return;
    }
    subscriptionActive = false;
    subscriptionIncludeArchived = null;
    clearArchivedCache();
    const currentUnsubscribe = unsubscribe;
    unsubscribe = null;
    if (currentUnsubscribe) {
      currentUnsubscribe();
    }
    const currentSubscription = subscription;
    subscription = null;
    if (currentSubscription) {
      void currentSubscription.release().catch(() => undefined);
    }
    // Buffered updates belong to the subscription that just ended. They must
    // never be replayed over a newer connection's reconciled snapshot.
    pendingUpdates = [];
    pendingOverflow = false;
  }

  function clearRetryTimer(): void {
    if (retryTimer !== null) {
      clearTimeout(retryTimer);
      retryTimer = null;
    }
  }

  function resetRetry(): void {
    clearRetryTimer();
    retryDelay = initialRetryDelay;
  }

  /**
   * Only a directory that has never completed a walk retries. A failed routine
   * refresh keeps its last complete inventory and waits for a reconnect or an
   * explicit refresh instead of polling the host.
   */
  function scheduleRetry(): void {
    if (
      disposed ||
      !hostOnline ||
      retryTimer !== null ||
      lastUpdatedAt !== null
    ) {
      return;
    }
    const delay = retryDelay;
    retryDelay = Math.min(Math.max(retryDelay * 2, 1), maxRetryDelay);
    retryTimer = setTimeout(() => {
      retryTimer = null;
      void refresh("Retrying the session directory read.");
    }, delay);
  }

  function applyUpdate(update: PaseoAgentUpdate): void {
    if (update.kind === "remove") {
      entries.delete(update.agentId);
      archivedCache.delete(update.agentId);
      return;
    }
    if (!includeArchived && (update.agent.archivedAt ?? null) !== null) {
      // The archive event is still host-stamped evidence: the row leaves this
      // scope, but direct is known complete through its instant.
      const observed = latestHostTime([update.agent]);
      if (observed !== null) directKnownThrough = Math.max(directKnownThrough ?? observed, observed);
      if (archivedCacheComplete) {
        const previous = entries.get(update.agent.id) ?? archivedCache.get(update.agent.id);
        archivedCache.set(
          update.agent.id,
          toDirectoryEntry({ agent: update.agent, project: update.project ?? null }, previous),
        );
      }
      entries.delete(update.agent.id);
      return;
    }
    const previous = entries.get(update.agent.id) ?? archivedCache.get(update.agent.id);
    const entry = toDirectoryEntry(
      {
        agent: update.agent,
        project: update.project ?? null,
      },
      previous,
    );
    entries.set(update.agent.id, entry);
    if (!includeArchived) archivedCache.delete(update.agent.id);
    const observed = latestHostTime([entry]);
    if (observed !== null) directKnownThrough = Math.max(directKnownThrough ?? observed, observed);
  }

  function applyPendingUpdates(): void {
    const pending = pendingUpdates;
    pendingUpdates = [];
    for (const entry of pending) {
      if (entry.generation === generation) {
        applyUpdate(entry.update);
      }
    }
  }

  function receiveUpdate(update: PaseoAgentUpdate, expectedGeneration: number): void {
    if (disposed || expectedGeneration !== generation) {
      return;
    }
    if (refreshing) {
      if (pendingUpdates.length < PENDING_UPDATE_LIMIT) {
        pendingUpdates.push({ generation: expectedGeneration, update });
      } else {
        pendingOverflow = true;
        clearArchivedCache();
      }
      return;
    }
    applyUpdate(update);
    emit();
  }

  async function runRefresh(): Promise<void> {
    if (disposed) {
      return;
    }
    const runGeneration = generation;
    const runEpoch = readEpoch;
    const runSubscriptionEpoch = subscriptionEpoch;
    const walkedIncludeArchived = includeArchived;
    refreshSubscriptionEpoch = runSubscriptionEpoch;
    const controller = new AbortController();
    refreshAbort = controller;
    let collected: CollectedDirectory;
    try {
      collected = await collectDirectory(
        options.client(),
        walkedIncludeArchived,
        controller.signal,
        // The page is evidence, not a completed inventory: a cold directory shows it now, as "loading" (also after a
        // failed attempt) and with lastUpdatedAt null, until the full walk finishes.
        (firstPage) => {
          if (runGeneration !== generation || runEpoch !== readEpoch || disposed) return;
          if (entries.size > 0 || lastUpdatedAt !== null || firstPage.length === 0) return;
          for (const entry of firstPage) {
            if (!includeArchived && isArchivedSession(entry)) continue;
            entries.set(entry.id, entry);
          }
          status = "loading";
          error = null;
          emit();
        },
      );
    } catch (refreshError) {
      if (runGeneration !== generation || runEpoch !== readEpoch || disposed) {
        return;
      }
      applyPendingUpdates();
      if (pendingOverflow) {
        pendingOverflow = false;
        refreshQueued = true;
      }
      error = describeDirectoryError(refreshError);
      staleReason = entries.size > 0 ? "Could not refresh the full directory." : null;
      status = entries.size > 0 ? "stale" : "error";
      live = false;
      emit();
      scheduleRetry();
      return;
    } finally {
      if (refreshAbort === controller) {
        refreshAbort = null;
      }
    }
    if (runGeneration !== generation || runEpoch !== readEpoch || disposed) {
      return;
    }

    const observedLive = subscriptionActive && subscriptionEpoch === runSubscriptionEpoch;
    const liveArchiveSubscription = observedLive && subscriptionIncludeArchived === true;
    const keepArchivedCache =
      !walkedIncludeArchived && !includeArchived && archivedCacheComplete && liveArchiveSubscription && !pendingOverflow;
    if (!keepArchivedCache) clearArchivedCache();
    entries.clear();
    for (const entry of collected.entries) {
      // A narrowing to the ordinary scope while this archive walk ran keeps its
      // archived rows for the next widening instead of reading them all again.
      if (!includeArchived && isArchivedSession(entry)) {
        if (walkedIncludeArchived && liveArchiveSubscription) archivedCache.set(entry.id, entry);
        continue;
      }
      entries.set(entry.id, entry);
      archivedCache.delete(entry.id);
    }
    if (!includeArchived && walkedIncludeArchived && liveArchiveSubscription) {
      archivedCacheComplete = true;
    }
    applyPendingUpdates();
    pages = collected.pages;
    // The walk is complete through the newest host-stamped fact it observed.
    // Paseo does not stamp the response itself; this is a conservative host
    // lower bound, never the plugin client's Date.now().
    const walkedThrough = latestHostTime([...entries.values(), ...archivedCache.values()]);
    if (walkedThrough !== null) directKnownThrough = Math.max(directKnownThrough ?? walkedThrough, walkedThrough);
    lastUpdatedAt = Date.now();
    inventoryComplete = observedLive;
    error = null;
    staleReason = observedLive
      ? null
      : "Live updates are unavailable; the inventory may be incomplete.";
    status = "ready";
    live = observedLive;
    if (pendingOverflow) {
      pendingOverflow = false;
      refreshQueued = true;
    }
    resetRetry();
    emit();
  }

  async function openSubscription(expectedGeneration: number): Promise<void> {
    if (disposed || expectedGeneration !== generation) {
      return;
    }
    const inFlight = subscriptionAttempt;
    if (inFlight && inFlight.generation === expectedGeneration) {
      await inFlight.promise;
      return;
    }
    const promise = openSubscriptionOnce(expectedGeneration);
    subscriptionAttempt = { generation: expectedGeneration, promise };
    try {
      await promise;
    } finally {
      if (subscriptionAttempt?.promise === promise) {
        subscriptionAttempt = null;
      }
    }
  }

  function startSubscription(expectedGeneration: number): void {
    if (disposed || expectedGeneration !== generation || subscriptionActive) {
      return;
    }
    const attempt = subscriptionAttempt;
    if (attempt && attempt.generation === expectedGeneration) {
      return;
    }
    void openSubscription(expectedGeneration).catch(() => undefined);
  }

  function handleSubscriptionActivated(expectedGeneration: number): void {
    if (disposed || expectedGeneration !== generation) {
      return;
    }
    subscriptionEpoch += 1;
    if (refreshing) {
      if (refreshSubscriptionEpoch === subscriptionEpoch) {
        return;
      }
      readEpoch += 1;
      abortRefresh();
      refreshQueued = true;
      return;
    }
    if (status === "ready" && live && inventoryComplete && staleReason === null) {
      return;
    }
    void refresh("Reconciling the full session directory after live updates became available.");
  }

  async function openSubscriptionOnce(expectedGeneration: number): Promise<void> {
    if (disposed || expectedGeneration !== generation) {
      return;
    }
    releaseSubscription(expectedGeneration);
    const subscriptionArchivedScope = includeArchived;
    let result: PaseoAgentListResult & {
      subscriptionId: string;
      subscription: OwnedSubscription<PaseoAgentListResult>;
    };
    const controller = new AbortController();
    subscriptionAbort = controller;
    try {
      result = await abortable(
        options.client().agents.list({
          filter: filterOptions(subscriptionArchivedScope),
          sort: AGENT_SORT,
          // The minimal page: every row comes from the walk.
          page: { limit: 1 },
          subscribe: {},
          signal: controller.signal,
          timeout: DIRECTORY_REQUEST_TIMEOUT_MS,
        }),
        controller.signal,
      );
      if (subscriptionAbort === controller) {
        subscriptionAbort = null;
      }
    } catch (subscriptionError) {
      if (subscriptionAbort === controller) {
        subscriptionAbort = null;
      }
      if (expectedGeneration !== generation || disposed) {
        return;
      }
      subscriptionActive = false;
      live = false;
      if (entries.size === 0 && lastUpdatedAt === null && refreshAbort === null) {
        error = describeDirectoryError(subscriptionError);
        status = "error";
        staleReason = null;
      } else {
        error = null;
        staleReason = "Live updates are unavailable; the inventory may be incomplete.";
        if (status === "idle" || status === "loading") {
          status = entries.size > 0 ? "stale" : "loading";
        }
      }
      emit();
      scheduleRetry();
      return;
    }
    if (expectedGeneration !== generation || disposed) {
      await result.subscription.release().catch(() => undefined);
      return;
    }

    subscription = result.subscription;
    subscriptionActive = true;
    subscriptionIncludeArchived = subscriptionArchivedScope;
    let snapshots = 0;
    try {
      unsubscribe = result.subscription.subscribe({
        snapshot: () => {
          if (disposed || expectedGeneration !== generation) {
            return;
          }
          snapshots += 1;
          if (snapshots === 1) {
            live = status === "ready" && inventoryComplete;
            emit();
            return;
          }
          // The transport reconnected. Anything buffered from before the new
          // snapshot belongs to the previous connection and must not be replayed
          // over the reconciled inventory. The read epoch also fences a page
          // walk that started before this snapshot: it must not publish old
          // inventory as ready/live while the fresh reconciliation is pending.
          abortRefresh();
          readEpoch += 1;
          pendingUpdates = [];
          pendingOverflow = false;
          clearArchivedCache();
          status = "stale";
          staleReason = "Paseo reconnected; reconciling the full directory.";
          live = false;
          emit();
          void refresh("Reconciling the full session directory.");
        },
        update: (message) => {
          if (message.type === "agent_update") {
            receiveUpdate(message.payload, expectedGeneration);
          }
        },
        error: (subscriptionError) => {
          if (disposed || expectedGeneration !== generation) {
            return;
          }
          subscriptionActive = false;
          live = false;
          // Buffered updates belong to the subscription that just failed. A
          // walk still in flight must not replay them over its fresh rows.
          releaseSubscription(expectedGeneration);
          error = describeDirectoryError(subscriptionError);
          status = entries.size > 0 ? "stale" : "error";
          staleReason = entries.size > 0 ? "Live updates stopped." : null;
          emit();
          scheduleRetry();
        },
      });
      handleSubscriptionActivated(expectedGeneration);
    } catch (subscriptionError) {
      subscriptionActive = false;
      live = false;
      pendingUpdates = [];
      pendingOverflow = false;
      await result.subscription.release().catch(() => undefined);
      error = describeDirectoryError(subscriptionError);
      status = entries.size > 0 ? "stale" : "error";
      staleReason = entries.size > 0 ? "Live updates are unavailable." : null;
      emit();
      scheduleRetry();
    }
  }

  async function connect(options: { readonly reconcile?: "reading" } = {}): Promise<void> {
    if (disposed || !hostOnline) {
      return;
    }
    clearRetryTimer();
    // Every connection attempt gets a new generation. A queued update from the
    // previous subscription and an in-flight page walk from before the
    // reconnect are both fenced by this value.
    abortRefresh();
    abortSubscriptionAttempt();
    refreshQueued = false;
    pendingUpdates = [];
    pendingOverflow = false;
    generation += 1;
    const connectionGeneration = generation;
    releaseSubscription(connectionGeneration);
    live = false;
    inventoryComplete = false;
    error = null;
    if (entries.size === 0) {
      status = "loading";
      staleReason = null;
      error = null;
      emit();
    } else if (options.reconcile === "reading") {
      // A wider archive scope keeps the complete rows it already read while the
      // archive-inclusive reconciliation runs: reading, never stale.
      status = "loading";
      staleReason = null;
      error = null;
      emit();
    } else {
      status = "stale";
      staleReason = "Reconnected to the Paseo host; reconciling the full directory.";
      emit();
    }
    startSubscription(connectionGeneration);
    await refreshNow("Reconciling the full session directory.", connectionGeneration);
  }

  async function refreshNow(reason: string, expectedGeneration = generation): Promise<void> {
    const previous = refreshPromise;
    if (previous) {
      await previous.catch(() => undefined);
    }
    if (disposed || expectedGeneration !== generation) {
      return;
    }
    if (status === "ready" && live && inventoryComplete && staleReason === null) {
      return;
    }
    await refreshWith(reason, true);
  }

  async function refresh(reason = "Refreshing the session directory."): Promise<void> {
    await refreshWith(reason, false);
  }

  async function refreshWith(reason: string, subscriptionAttempted: boolean): Promise<void> {
    if (disposed) {
      return;
    }
    if (!hostOnline) {
      markHostOffline();
      return;
    }
    clearRetryTimer();
    if (refreshing) {
      refreshQueued = true;
      return refreshPromise ?? Promise.resolve();
    }
    refreshing = true;
    // Provisional bootstrap rows and an archive-scope reading are not stale:
    // neither has published a replaced inventory. A routine refresh of a live,
    // complete, ready directory also stays calm; every other completed state
    // keeps today's stale marking.
    if (status !== "loading" && entries.size > 0 && lastUpdatedAt !== null && !(status === "ready" && subscriptionActive && inventoryComplete && staleReason === null)) {
      status = "stale";
      staleReason = staleReason ?? reason;
      emit();
    }
    refreshPromise = (async () => {
      const refreshGeneration = generation;
      if (!subscriptionActive && !subscriptionAttempted) {
        startSubscription(refreshGeneration);
      }
      do {
        refreshQueued = false;
        await runRefresh();
      } while (refreshQueued && !disposed && refreshGeneration === generation);
    })();
    try {
      await refreshPromise;
    } finally {
      refreshing = false;
      refreshPromise = null;
    }
    if (refreshQueued && !disposed) {
      refreshQueued = false;
      await refresh(reason);
    }
  }

  async function start(): Promise<void> {
    if (disposed) {
      return;
    }
    hostOnline = true;
    await connect();
  }

  async function reconnect(): Promise<void> {
    if (disposed) {
      return;
    }
    hostOnline = true;
    await connect();
  }

  async function retry(): Promise<void> {
    if (disposed) {
      return;
    }
    if (!hostOnline) {
      markHostOffline();
      return;
    }
    await connect();
  }

  function markHostOffline(
    reason = "The Paseo host is disconnected. Showing the last inventory.",
  ): void {
    hostOnline = false;
    clearRetryTimer();
    abortRefresh();
    abortSubscriptionAttempt();
    generation += 1;
    live = false;
    subscriptionActive = false;
    releaseSubscription(generation);
    clearArchivedCache();
    if (entries.size > 0) {
      status = "stale";
      staleReason = reason;
      error = null;
    } else {
      status = "error";
      staleReason = null;
      error = reason;
    }
    emit();
  }

  async function setIncludeArchived(nextIncludeArchived: boolean): Promise<void> {
    if (disposed || nextIncludeArchived === includeArchived) {
      return;
    }
    // Narrowing to the non-archived scope is already known from the archive-inclusive
    // rows in hand: archived rows merely leave the view while live updates keep
    // arriving. A complete live archive-inclusive inventory keeps its archived rows
    // and the archive-inclusive subscription, so widening back needs no new walk.
    if (!nextIncludeArchived) {
      const cacheable =
        hostOnline &&
        status === "ready" &&
        live &&
        inventoryComplete &&
        staleReason === null &&
        subscriptionActive &&
        subscriptionIncludeArchived === true &&
        !refreshing;
      includeArchived = false;
      clearArchivedCache();
      for (const [id, entry] of entries) {
        if (isArchivedSession(entry)) {
          if (cacheable) archivedCache.set(id, entry);
          entries.delete(id);
        }
      }
      archivedCacheComplete = cacheable;
      emit();
      return;
    }
    // A complete archived cache kept live by the archive-inclusive subscription is
    // already the wider inventory: restore it without reconnecting or re-walking.
    if (
      archivedCacheComplete &&
      hostOnline &&
      status === "ready" &&
      live &&
      inventoryComplete &&
      staleReason === null &&
      subscriptionActive &&
      subscriptionIncludeArchived === true &&
      !refreshing
    ) {
      includeArchived = true;
      for (const [id, entry] of archivedCache) {
        if (!entries.has(id)) entries.set(id, entry);
      }
      clearArchivedCache();
      emit();
      return;
    }
    // Widening a directory that is still reading its first walk is not stale: it
    // keeps its provisional rows and reads the wider scope calmly.
    const calm = hostOnline && entries.size > 0 &&
      (status === "loading" || (status === "ready" && live && inventoryComplete && staleReason === null));
    includeArchived = true;
    clearRetryTimer();
    abortRefresh();
    abortSubscriptionAttempt();
    generation += 1;
    pendingUpdates = [];
    pendingOverflow = false;
    error = null;
    live = false;
    subscriptionActive = false;
    releaseSubscription(generation);
    if (hostOnline) {
      inventoryComplete = false;
      if (calm) {
        // Widening needs the archive rows read again, but the rows in hand stay a
        // complete ordinary inventory (or a loading read) instead of reporting stale.
        status = "loading";
        staleReason = null;
        emit();
        await connect({ reconcile: "reading" });
        return;
      }
      status = entries.size > 0 ? "stale" : "loading";
      staleReason = entries.size > 0 ? "Refreshing the archive scope." : null;
      emit();
      await connect();
      return;
    }
    entries.clear();
    pages = 0;
    lastUpdatedAt = null;
    directKnownThrough = null;
    inventoryComplete = false;
    status = "error";
    staleReason = null;
    error =
      "The archive filter changed while the Paseo host is offline. Reconnect to reload the directory.";
    emit();
  }

  async function dispose(): Promise<void> {
    if (disposed) {
      return;
    }
    disposed = true;
    abortRefresh();
    abortSubscriptionAttempt();
    clearRetryTimer();
    generation += 1;
    live = false;
    subscriptionActive = false;
    await releaseSubscription(generation);
    clearArchivedCache();
  }

  const directory: SessionDirectory = {
    getState,
    hasPendingConnection,
    start,
    reconnect,
    retry,
    markHostOffline,
    setIncludeArchived,
    refresh,
    dispose,
  };
  Object.setPrototypeOf(directory, SessionDirectory.prototype);
  return directory;
} as unknown as SessionDirectoryConstructor;

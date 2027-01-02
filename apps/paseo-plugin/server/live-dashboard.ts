import type { PaseoAgentListOptions } from "@getpaseo/client";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { readReportFile } from "./tokenomics";
import { parseDocument } from "yaml";
import { z } from "zod";
import {
  LIVE_DASHBOARD_MAX_CHATS,
  LIVE_DASHBOARD_MAX_DECISIONS,
  LIVE_DASHBOARD_MAX_EVENTS,
  LIVE_DASHBOARD_MAX_GAPS,
  LIVE_DASHBOARD_MAX_GOALS,
  LIVE_DASHBOARD_MAX_ROLES,
  LIVE_DASHBOARD_SCHEMA,
  LIVE_DASHBOARD_STALE_MS,
  boundLiveDashboardEvents,
  liveDashboardDecisionId,
  liveDashboardEventId,
  recordedDecisionId,
  liveDashboardGapId,
  liveDashboardQuerySchema,
  liveDashboardReadSchema,
  liveDashboardSourceState,
  liveDashboardWindow,
  readLiveDashboard as readLiveDashboardRpc,
  type DashboardScope,
  type LiveDashboardChat,
  type LiveDashboardDecision,
  type LiveDashboardDeliveryItem,
  type LiveDashboardDeliveryRecord,
  type LiveDashboardDeskRow,
  type LiveDashboardEffortRole,
  type LiveDashboardEvent,
  type LiveDashboardGap,
  type LiveDashboardGoal,
  type LiveDashboardKeeperPr,
  type LiveDashboardRead,
  type LiveDashboardReviewRecord,
  type LiveDashboardSourceCoverage,
  type LiveDashboardSourceId,
  type LiveDashboardSourceState,
} from "../shared/live-dashboard";
import { ISSUE_KEY, belongsToProject } from "../shared/tracker-key";
import { canonicalGraphSchema, type ReadSourceSummary, type SourceRead, type WorkstreamRegistry } from "../shared/read-sources";
import type { TokenomicsLive } from "../shared/tokenomics";
import { usageLedgerSchema, type UsageLedger } from "../shared/usage-ledger";
import { parseTimestamp, roleOfRaw } from "../shared/tokenomics-stages";
import { configuredRoot, parseLiveAssignment, readLiveReport } from "./tokenomics";
import { readUsageLedger } from "./usage-ledger";
import { deskDirectory as installedDeskDirectory, readDeskSnapshot } from "./pr-desk";
import { projectIdentity, type ProjectIdentity } from "./project-identity";
import { readConfiguredSource, readWorkstreamRegistry, sourceCatalog, type SourceCatalog } from "./read-sources";
import { connected, openLocal } from "./capacity-host";
import type { DeskSnapshot } from "../shared/pr-desk";

const READ_MS = 12_000;
const CONFIGURED_READ_BUDGET_MS = 8_000;
const CONFIGURED_READ_WALL_MS = 12_000;
const MAX_CONFIGURED_SOURCES = 64;
const MAX_DELIVERY_ITEMS = 1000;
const MAX_REVIEW_ITEMS = 500;
const MAX_DELIVERY_RECORDS = 500;
const MAX_KEEPER_PRS = 500;
const MAX_CHAT_PAGES = 5;
const CHAT_PAGE_LIMIT = 200;
const KEEPER_CONFIG_MAX_BYTES = 64 * 1024;
const KEEPER_STATE_MAX_BYTES = 16 * 1024 * 1024;
const EPIC_LABEL_KEYS = ["epic", "jira.epic", "origin.epic", "asma.epic"] as const;
const TASK_LABEL_KEYS = ["jira.issue", "task", "asma.task", "kontor.ticket"] as const;
const PR_REF = /^(?:[A-Za-z0-9][A-Za-z0-9_.-]*\/)?[A-Za-z0-9][A-Za-z0-9_.-]*#[1-9]\d*$/;

export type LiveChatInput = {
  id: string;
  title: string | null;
  role: string | null;
  status: string | null;
  desk: string | null;
  projectKey: string | null;
  issueKeys: string[];
  epicKeys: string[];
  prRefs: string[];
  archivedAt: string | null;
  parentChatId: string | null;
  createdAt: string | null;
  updatedAt: string | null;
  lastUserMessageAt: string | null;
};

export type LiveChatReading = {
  status: "ready" | "partial" | "absent" | "unavailable" | "invalid";
  chats: LiveChatInput[];
  truncated: boolean;
  detail: string | null;
  malformed?: number;
};

type LocalChatClient = {
  connect(): Promise<void>;
  getLastServerInfoMessage(): { serverId?: string } | null | undefined;
  fetchAgents(options: PaseoAgentListOptions): Promise<{
    entries: Array<{ agent: Record<string, unknown>; project: Record<string, unknown> | null }>;
    pageInfo: { hasMore: boolean; nextCursor?: string | null };
  }>;
  close(): Promise<void> | void;
};

type ChatOpen = () => LocalChatClient | null;

export type LiveDashboardDeps = {
  now?: () => number;
  project?: () => ProjectIdentity;
  sourceCatalog?: () => SourceCatalog;
  readConfiguredSource?: (source: ReadSourceSummary) => Promise<SourceRead>;
  readWorkstreamRegistry?: () => Promise<WorkstreamRegistry>;
  configuredRoot?: () => Promise<{ root: string | null; sourceKind: "environment" | "config" | "unconfigured" | "invalid" }>;
  readLiveReport?: (root: string) => Promise<string>;
  readUsageLedger?: (root: string) => Promise<{ data: UsageLedger; revision: string }>;
  readDeskSnapshot?: (folder: string, report: string | null, now: number) => Promise<DeskSnapshot>;
  deskDirectory?: () => string;
  readChats?: (hostId: string) => Promise<LiveChatReading>;
  openChats?: ChatOpen;
  selfHostId?: (context: unknown) => Promise<string>;
  /** Aborted when the plugin stops; in-flight reads stop opening or holding connections. */
  signal?: AbortSignal;
};

type SourceDraft = {
  status: LiveDashboardSourceState["status"];
  stale: boolean;
  partial: boolean;
  asOf: string | null;
  coverage: LiveDashboardSourceCoverage;
  detail: string | null;
};
type GapInput = Omit<LiveDashboardGap, "id">;
type RawDecision = {
  id: string;
  source: LiveDashboardDecision["source"];
  kind: LiveDashboardDecision["kind"];
  title: string;
  detail: string | null;
  state: LiveDashboardDecision["state"];
  owner: string | null;
  sourceTime: string | null;
  sourceRevision: string | null;
  deadlineAt: string | null;
  confidence: LiveDashboardDecision["confidence"];
  goalKeys: string[];
  prRef: string | null;
  explicitChatIds: string[];
};
type RawDeliveryItem = Omit<LiveDashboardDeliveryItem, "scope" | "goalId" | "goalIds" | "chatId" | "chatIds"> & {
  joinKey: string;
  fromConflict: boolean;
};
type RawReviewItem = Omit<LiveDashboardReviewRecord, "scope" | "goalId" | "goalIds" | "chatId" | "chatIds"> & {
  joinKey: string | null;
  observedIssueKeys: string[];
  suppressOwnKeys: boolean;
  suppressPrLink: boolean;
};
type RawDeskRow = Omit<LiveDashboardDeskRow, "scope" | "goalId" | "goalIds" | "chatId" | "chatIds"> & {
  joinKey: string;
};
type RawKeeperPr = Omit<LiveDashboardKeeperPr, "id" | "scope" | "chatId" | "goalId" | "goalIds" | "issueKeys"> & {
  chatId: string | null;
  joinKey: string;
  explicitChatIds: string[];
};
type RawDeliveryRecord = LiveDashboardDeliveryRecord & { sourceId: string };

const isoInstant = (ms: number): string => new Date(ms).toISOString().replace(/\.000Z$/u, "Z");
const instantTime = (value: unknown): string | null => {
  if (typeof value !== "string") return null;
  const ms = parseTimestamp(value);
  return ms === null ? null : isoInstant(ms);
};
const instantMs = (value: string | null): number | null => value === null ? null : Date.parse(value);
const cleanText = (value: unknown, max: number): string | null => {
  if (typeof value !== "string") return null;
  const cleaned = value.replace(/[\u0000-\u001f\u007f]+/gu, " ").replace(/\s+/gu, " ").trim();
  if (!cleaned) return null;
  return [...cleaned].slice(0, max).join("").trim() || null;
};
const cleanMultiline = (value: unknown, max: number): string | null => {
  if (typeof value !== "string") return null;
  const cleaned = value.replace(/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f]+/gu, " ").trim();
  if (!cleaned) return null;
  return [...cleaned].slice(0, max).join("").trim() || null;
};
const safeId = (value: unknown, max = 200): string | null => {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  return trimmed && trimmed.length <= max ? trimmed : null;
};
const boundedId = (prefix: "goal" | "row" | "rec" | "dec", parts: readonly (string | null | undefined)[], max = 160): string => {
  // Goal ids are their stable public join keys: issue:<KEY>, plan:<sourceId>[:<nodeId>].
  const text = prefix === "goal" ? parts.map((part) => part ?? "").join(":") : [prefix, ...parts.map((part) => part ?? "")].join(":");
  if (text.length <= max) return text;
  const hash = liveDashboardGapId({ source: "issues", kind: "truncated", subject: parts.join(":"), detail: "id", from: null, to: null }).replace(/^gap_/, "");
  return `${prefix === "goal" ? "" : `${prefix}:`}${hash}`.slice(0, max);
};
const roleCode = (value: unknown): string | null => {
  if (typeof value !== "string") return null;
  const normalized = value.normalize("NFC").replace(/[-_]+/gu, " ").replace(/\s+/gu, " ").trim().toUpperCase();
  return normalized && normalized.length <= 32 ? normalized : null;
};
const cleanWorkstream = (value: unknown): string | null => {
  const text = cleanText(value, 64);
  return text && /^[a-z][a-z0-9]*(?:-[a-z0-9]+)*$/u.test(text) ? text : null;
};
const deskFromProject = (projectName: unknown): string | null => {
  if (typeof projectName !== "string") return null;
  const parts = projectName.split("•");
  if (parts.length < 2 || parts[0]!.trim().toLowerCase() !== "desk") return null;
  return cleanText(parts.slice(1).join("•"), 64);
};
const labelRecord = (value: unknown): Readonly<Record<string, unknown>> => {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return {};
  return value as Record<string, unknown>;
};
const parseChatLabels = (labels: Readonly<Record<string, unknown>>) => {
  const issueKeys = new Set<string>();
  const epicKeys = new Set<string>();
  const prRefs = new Set<string>();
  const addKey = (raw: unknown) => {
    if (typeof raw !== "string") return;
    const key = raw.trim().toUpperCase();
    if (ISSUE_KEY.test(key)) issueKeys.add(key);
  };
  for (const key of EPIC_LABEL_KEYS) {
    const value = labels[key];
    addKey(value);
    if (typeof value === "string") {
      const epic = value.trim().toUpperCase();
      if (ISSUE_KEY.test(epic)) epicKeys.add(epic);
    }
  }
  for (const key of TASK_LABEL_KEYS) addKey(labels[key]);
  addKey(labels.ticket);
  for (const [key, value] of Object.entries(labels)) {
    if (key.startsWith("jira.") && !(key in { "jira.epic": 1, "jira.issue": 1 })) addKey(value);
  }
  const pr = typeof labels.pr === "string" ? labels.pr.trim() : "";
  if (PR_REF.test(pr) && pr.length <= 200) prRefs.add(pr);
  const role = roleCode(labels["kontor.role"]) ?? roleCode(labels.role);
  const desk = cleanText(labels.desk, 64) ?? cleanText(labels.workstream, 64);
  return {
    issueKeys: [...issueKeys].sort(),
    epicKeys: [...epicKeys].sort(),
    prRefs: [...prRefs].sort(),
    role,
    desk,
  };
};
const parentOfAgent = (agent: Readonly<Record<string, unknown>>, labels: Readonly<Record<string, unknown>>): string | null => {
  const top = typeof agent.parentAgentId === "string" ? agent.parentAgentId.trim() : "";
  const labelled = typeof labels["paseo.parent-agent-id"] === "string" ? labels["paseo.parent-agent-id"].trim() : "";
  if (top && labelled && top !== labelled) return null;
  const value = top || labelled;
  return value && value.length <= 200 ? value : null;
};
const projectChatEntry = (entry: { agent: Record<string, unknown>; project: Record<string, unknown> | null }): LiveChatInput | null => {
  const agent = entry.agent;
  const labels = labelRecord(agent.labels);
  const id = safeId(agent.id, 200);
  if (!id) return null;
  const parsed = parseChatLabels(labels);
  const title = cleanText(agent.title, 240);
  const status = cleanText(agent.status, 32);
  const projectDesk = deskFromProject(entry.project?.projectName);
  return {
    id,
    title,
    role: parsed.role,
    status,
    desk: parsed.desk ?? projectDesk,
    projectKey: safeId(entry.project?.projectKey, 64),
    issueKeys: parsed.issueKeys,
    epicKeys: parsed.epicKeys,
    prRefs: parsed.prRefs,
    archivedAt: instantTime(agent.archivedAt),
    parentChatId: parentOfAgent(agent, labels),
    createdAt: instantTime(agent.createdAt),
    updatedAt: instantTime(agent.updatedAt),
    lastUserMessageAt: instantTime(agent.lastUserMessageAt),
  };
};

function openSessions(): LocalChatClient | null {
  try {
    return openLocal({ clientId: "kontor-live-dashboard", capabilities: { projectless_workspaces: true } }) as unknown as LocalChatClient | null;
  } catch {
    return null;
  }
}

function abortError(): Error {
  const error = new Error("The live dashboard read was cancelled.");
  error.name = "AbortError";
  return error;
}

function throwIfAborted(signal?: AbortSignal) {
  if (signal?.aborted) throw abortError();
}

/** Races a task with an abort signal without cancelling the underlying promise. */
async function abortable<T>(task: Promise<T>, signal?: AbortSignal): Promise<T> {
  if (!signal) return task;
  throwIfAborted(signal);
  return new Promise<T>((resolve, reject) => {
    const onAbort = () => reject(abortError());
    signal.addEventListener("abort", onAbort, { once: true });
    task.then(resolve, reject).finally(() => signal.removeEventListener("abort", onAbort));
  });
}

/** Bounded native session directory read. Offline or wrong-server connections stay unavailable, never partial data. */
export async function readLiveDashboardChats(
  hostId: string,
  open: ChatOpen = openSessions,
  budgetMs = READ_MS,
  signal?: AbortSignal,
): Promise<LiveChatReading> {
  throwIfAborted(signal);
  let client: LocalChatClient | null;
  try { client = open(); } catch { client = null; }
  if (!client) return { status: "unavailable", chats: [], truncated: false, detail: "No local Paseo connection is available." };
  const activeClient = client;
  let closed = false;
  const closeOnce = () => {
    if (closed) return;
    closed = true;
    try { void Promise.resolve(activeClient.close()).catch(() => {}); } catch { /* ignore */ }
  };
  let timer: ReturnType<typeof setTimeout> | undefined;
  let onAbort: (() => void) | undefined;
  const collected = new Map<string, LiveChatInput>();
  let pages = 0;
  let truncated = false;
  let malformed = 0;
  try {
    if (signal?.aborted) throw abortError();
    const run = async () => {
      await activeClient.connect();
      throwIfAborted(signal);
      const matches = () => activeClient.getLastServerInfoMessage()?.serverId === hostId;
      if (!matches()) throw new Error("wrong host");
      let cursor: string | undefined;
      for (; pages < MAX_CHAT_PAGES; pages += 1) {
        throwIfAborted(signal);
        const page = await activeClient.fetchAgents({
          filter: { includeArchived: true },
          sort: [{ key: "updated_at", direction: "desc" }],
          page: { limit: CHAT_PAGE_LIMIT, ...(cursor === undefined ? {} : { cursor }) },
        });
        throwIfAborted(signal);
        for (const entry of page.entries) {
          const mapped = projectChatEntry(entry);
          if (!mapped) { malformed += 1; continue; }
          if (!collected.has(mapped.id) && collected.size < LIVE_DASHBOARD_MAX_CHATS) collected.set(mapped.id, mapped);
          else if (!collected.has(mapped.id)) truncated = true;
        }
        const next = typeof page.pageInfo.nextCursor === "string" && page.pageInfo.nextCursor ? page.pageInfo.nextCursor : undefined;
        if (!page.pageInfo.hasMore) {
          if (!matches()) throw new Error("wrong host");
          return;
        }
        if (!next) { truncated = true; return; }
        cursor = next;
      }
      truncated = true;
    };
    const races: Promise<unknown>[] = [run(), new Promise<never>((_, reject) => {
      timer = setTimeout(() => reject(new Error("timeout")), budgetMs);
    })];
    if (signal) {
      races.push(new Promise<never>((_, reject) => {
        onAbort = () => { closeOnce(); reject(abortError()); };
        if (signal.aborted) onAbort();
        else signal.addEventListener("abort", onAbort, { once: true });
      }));
    }
    await Promise.race(races);
  } catch (error) {
    if (signal?.aborted || (error instanceof Error && error.name === "AbortError")) throw abortError();
    if (collected.size > 0) {
      return { status: "partial", chats: [...collected.values()], truncated, malformed, detail: "The chat directory stopped before its end." };
    }
    return { status: "unavailable", chats: [], truncated: false, detail: "The local Paseo chat directory is unavailable." };
  } finally {
    if (timer !== undefined) clearTimeout(timer);
    if (signal && onAbort) signal.removeEventListener("abort", onAbort);
    closeOnce();
  }
  if (truncated) return { status: "partial", chats: [...collected.values()], truncated: true, malformed, detail: "The chat directory exceeded the bounded page or row limit." };
  if (malformed > 0) return { status: "partial", chats: [...collected.values()], truncated: false, malformed, detail: "Some native chats had no usable identity." };
  return { status: "ready", chats: [...collected.values()], truncated: false, detail: null };
}

async function withTimeout<T>(task: Promise<T>, ms: number): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    return await Promise.race([
      task,
      new Promise<never>((_, reject) => { timer = setTimeout(() => reject(new Error("timeout")), ms); }),
    ]);
  } finally {
    if (timer !== undefined) clearTimeout(timer);
  }
}

async function mapLimit<T, R>(items: readonly T[], limit: number, worker: (item: T) => Promise<R>): Promise<R[]> {
  const results = new Array<R>(items.length);
  let cursor = 0;
  const run = async () => {
    while (cursor < items.length) {
      const index = cursor++;
      results[index] = await worker(items[cursor - 1]!);
    }
  };
  await Promise.all(Array.from({ length: Math.min(limit, items.length) }, () => run()));
  return results;
}

const coverageGap = (from: string | null, to: string | null, reason: string) => ({ from, to, reason });

function windowGaps(window: { from: string; to: string }, from: string | null, to: string | null, startReason: string, endReason: string) {
  const gaps = [];
  const windowFrom = Date.parse(window.from), windowTo = Date.parse(window.to);
  if (from !== null && Date.parse(from) > windowFrom) gaps.push(coverageGap(window.from, from, startReason));
  if (to !== null && Date.parse(to) < windowTo) gaps.push(coverageGap(to, window.to, endReason));
  return gaps;
}

function sourceState(id: LiveDashboardSourceState["id"], draft: SourceDraft, checkedAt: string): LiveDashboardSourceState {
  return liveDashboardSourceState({
    id,
    status: draft.status,
    stale: draft.stale,
    partial: draft.partial,
    asOf: draft.asOf,
    checkedAt,
    coverage: draft.coverage,
    detail: draft.detail,
  });
}

export async function readLiveDashboardData(
  input: { hostId: string; hours: number; to?: string; from?: string },
  deps: LiveDashboardDeps = {},
): Promise<LiveDashboardRead> {
  const signal = deps.signal;
  throwIfAborted(signal);
  const nowFn = deps.now ?? (() => Date.now());
  const nowMs = nowFn();
  const checkedAt = isoInstant(nowMs);
  const window = liveDashboardWindow({ hours: input.hours, to: input.to, from: input.from }, nowMs);
  const project = (deps.project ?? projectIdentity)();
  const windowFromMs = Date.parse(window.from), windowToMs = Date.parse(window.to);

  const gaps: GapInput[] = [];
  const addGap = (gap: GapInput) => { gaps.push(gap); };
  const addSimpleGap = (source: GapInput["source"], kind: GapInput["kind"], subject: string | null, detail: string, from: string | null = null, to: string | null = null) => {
    addGap({ source, kind, subject, detail: detail.slice(0, 240), from, to });
  };

  // ---- Read configured sources, tokenomics root and native chats independently. ----
  let catalog: SourceCatalog;
  try { catalog = (deps.sourceCatalog ?? sourceCatalog)(); } catch { catalog = { sources: [], diagnostics: ["Configured source catalog is unavailable."] }; }
  const relevantCatalog = catalog.sources.filter((source) => source.kind === "plan" || source.kind === "jira" || source.kind === "decisions" || source.kind === "delivery");
  const sortedCatalog = [...relevantCatalog].sort((left, right) => left.id.localeCompare(right.id));
  const catalogTruncated = sortedCatalog.length > MAX_CONFIGURED_SOURCES;
  const chosenSources = sortedCatalog.slice(0, MAX_CONFIGURED_SOURCES);
  const catalogNoSources = catalog.diagnostics.some((line) => /No read sources configured/i.test(line));
  const catalogInvalid = catalog.diagnostics.length > 0 && !catalogNoSources;
  const reader = deps.readConfiguredSource ?? readConfiguredSource;
  const readDeadline = Date.now() + CONFIGURED_READ_WALL_MS;
  const configuredReads = await abortable(mapLimit(chosenSources, 4, async (source): Promise<{ source: ReadSourceSummary; read: SourceRead; timedOut: boolean }> => {
    try {
      throwIfAborted(signal);
      const remaining = readDeadline - Date.now();
      if (remaining <= 0) throw new Error("Configured source read budget exhausted");
      const read = await withTimeout(reader(source), Math.min(CONFIGURED_READ_BUDGET_MS, remaining));
      throwIfAborted(signal);
      return { source, read, timedOut: false };
    } catch {
      if (signal?.aborted) throw abortError();
      return {
        source,
        timedOut: true,
        read: {
          source, status: "unavailable", revision: null, readAt: new Date(nowMs).toISOString(), modifiedAt: null,
          content: null, graph: null, records: null, diagnostics: ["Configured source read did not complete within the plugin budget."],
        },
      };
    }
  }), signal);
  throwIfAborted(signal);

  let rootInfo: { root: string | null; sourceKind: "environment" | "config" | "unconfigured" | "invalid" };
  try { rootInfo = await abortable((deps.configuredRoot ?? configuredRoot)(), signal); }
  catch {
    if (signal?.aborted) throw abortError();
    rootInfo = { root: null, sourceKind: "invalid" };
  }
  throwIfAborted(signal);

  let liveReading: { status: "ready" | "absent" | "invalid" | "unavailable"; live: TokenomicsLive | null; detail: string | null } = { status: "absent", live: null, detail: "Tokenomics source is not configured on this host." };
  if (rootInfo.sourceKind === "invalid") liveReading = { status: "invalid", live: null, detail: "Tokenomics host configuration is invalid or unreadable." };
  else if (rootInfo.root !== null) {
    try {
      const raw = await abortable((deps.readLiveReport ?? readLiveReport)(rootInfo.root), signal);
      try {
        liveReading = { status: "ready", live: parseLiveAssignment(raw), detail: null };
      } catch {
        liveReading = { status: "invalid", live: null, detail: "The live report is malformed or outside its schema." };
      }
    } catch (error) {
      if (signal?.aborted) throw abortError();
      const code = error && typeof error === "object" && "code" in error ? String(error.code) : "";
      liveReading = code === "ENOENT"
        ? { status: "absent", live: null, detail: "No live report is present in the configured tokenomics root." }
        : { status: "unavailable", live: null, detail: "The live report is unreadable." };
    }
  }

  let usageOutcome: { state: SourceDraft; effort: LiveDashboardRead["effort"]; roleEvents: Array<{ key: string; roleKey: string; roleLabel: string; at: string; activeSeconds: number | null; tokens: number; requests: number; cost: number; unpriced: number; goalKeys: string[]; workstream: string | null; epic: string | null; projectKey: string | null }>; roleTruncated: boolean } = {
    state: { status: "absent", stale: false, partial: false, asOf: null, coverage: { basis: "none", from: null, to: null, complete: false, truncated: false, gaps: [] }, detail: "Tokenomics source is not configured on this host." },
    effort: { available: false, timed: false, roles: [], totals: null },
    roleEvents: [],
    roleTruncated: false,
  };
  if (rootInfo.sourceKind === "invalid") {
    usageOutcome = {
      ...usageOutcome,
      state: { status: "invalid", stale: false, partial: true, asOf: null, coverage: { basis: "none", from: null, to: null, complete: false, truncated: false, gaps: [] }, detail: "Tokenomics host configuration is invalid or unreadable." },
    };
    addSimpleGap("usage", "invalid", null, "Tokenomics host configuration is invalid or unreadable.");
  } else if (rootInfo.root !== null) {
    try {
      const ledger = await abortable((deps.readUsageLedger ?? readUsageLedger)(rootInfo.root), signal);
      const data = usageLedgerSchema.parse(ledger.data);
      usageOutcome = buildUsageOutcome(data, window, nowMs, addGap, project.key);
    } catch (error) {
      if (signal?.aborted) throw abortError();
      const code = error && typeof error === "object" && "code" in error ? String(error.code) : "";
      if (code === "ENOENT") {
        usageOutcome = {
          ...usageOutcome,
          state: { status: "absent", stale: false, partial: false, asOf: null, coverage: { basis: "none", from: null, to: null, complete: false, truncated: false, gaps: [] }, detail: "This host has no usage ledger yet." },
        };
        addSimpleGap("usage", "absent", null, "This host has no usage ledger yet.");
      } else {
        const invalid = error instanceof SyntaxError || (error instanceof Error && error.name === "ZodError");
        usageOutcome = {
          ...usageOutcome,
          state: { status: invalid ? "invalid" : "unavailable", stale: false, partial: invalid, asOf: null, coverage: { basis: "none", from: null, to: null, complete: false, truncated: false, gaps: [] }, detail: invalid ? "The usage ledger is malformed." : "The usage ledger is unreadable." },
        };
        addSimpleGap("usage", invalid ? "invalid" : "unavailable", null, invalid ? "The usage ledger is malformed." : "The usage ledger is unreadable.");
      }
    }
  } else {
    usageOutcome.state.detail = "Tokenomics source is not configured on this host.";
    addSimpleGap("usage", "absent", null, "Usage ledger source is not configured on this host.");
  }

  let chatReading: LiveChatReading;
  throwIfAborted(signal);
  try {
    const chatReader = deps.readChats ?? ((hostId: string) => readLiveDashboardChats(hostId, deps.openChats ?? openSessions, READ_MS, signal));
    chatReading = await abortable(chatReader(input.hostId), signal);
    throwIfAborted(signal);
  } catch (error) {
    if (signal?.aborted || (error instanceof Error && error.name === "AbortError")) throw abortError();
    chatReading = { status: "unavailable", chats: [], truncated: false, detail: "The local Paseo chat directory is unavailable." };
  }

  const rawGoals = new Map<string, LiveDashboardGoal>();
  const issueRawEvents: Array<{ key: string; at: string; status: string; summary: string; revision: string | null; goalId: string }> = [];
  const planRawEvents: Array<{ goalId: string; sourceId: string; at: string; revision: string | null; title: string }> = [];
  const historyRawEvents: Array<{ sourceId: string; at: string; revision: string | null }> = [];
  let identityAliases = new Map<string, string>();
  let goalsTruncated = false;
  const addGoal = (goal: LiveDashboardGoal) => {
    if (rawGoals.size >= LIVE_DASHBOARD_MAX_GOALS) { goalsTruncated = true; return; }
    if (rawGoals.has(goal.id)) return;
    rawGoals.set(goal.id, goal);
  };

  const issueFailureKinds = new Set<string>();
  const issueObservedAt: string[] = [];
  let issueSuccess = 0;
  let issuePartial = false;
  let issueInvalidConflict = false;
  let issueStale = false;
  let issueSourceTruncated = catalogTruncated;
  const configuredDelivery: Array<{ source: ReadSourceSummary; read: SourceRead }> = [];
  let deliveryFailureKinds = new Set<string>();
  let deliveryPartial = false;
  let deliveryObservedAt: string[] = [];
  let deliverySourceTruncated = false;

  if (catalogInvalid) {
    addSimpleGap("issues", "invalid", null, "The configured source catalog is invalid or unreadable.");
    issueFailureKinds.add("invalid");
    issuePartial = true;
  }
  if (catalogTruncated) {
    addSimpleGap("issues", "truncated", "sources", "The source catalog exceeded the bounded configured source limit.");
  }

  const identityEntries: Array<{ source: ReadSourceSummary; read: SourceRead; document: NonNullable<SourceRead["epicIdentity"]> }> = [];
  const historyEntries: Array<{ source: ReadSourceSummary; read: SourceRead; document: NonNullable<SourceRead["jiraHistory"]> }> = [];
  const planEntries: Array<{ source: ReadSourceSummary; read: SourceRead }> = [];
  const decisionEntries: Array<{ source: ReadSourceSummary; read: SourceRead }> = [];

  const classifyFailure = (source: ReadSourceSummary, read: SourceRead, timedOut: boolean) => {
    const text = read.diagnostics.join(" ");
    const mismatch = timedOut ? false : /Configured revision mismatch/i.test(text) || (!!source.expectedSha256 && read.revision !== null && source.expectedSha256 !== read.revision);
    if (mismatch) return "conflict" as const;
    if (!timedOut && /(?:invalid|malformed|unexpected|duplicate|unsupported|expected|changed during|differs|conflict|cycle|json)/i.test(text)) return "invalid" as const;
    return "unavailable" as const;
  };

  for (const entry of configuredReads) {
    const { source, timedOut } = entry;
    const sourceRevisionMismatch = !timedOut && !!source.expectedSha256 && entry.read.revision !== source.expectedSha256;
    let read = entry.read;
    if (sourceRevisionMismatch) {
      read = {
        ...read,
        status: "unavailable",
        diagnostics: [...read.diagnostics, `${source.id} (${source.path}): Configured revision mismatch: expected ${source.expectedSha256}, read ${entry.read.revision ?? "none"}`],
      };
    }
    const failure = read.status === "unavailable" ? classifyFailure(source, read, timedOut) : null;
    if (source.kind === "jira") {
      if (read.status === "ready" && read.epicIdentity) {
        identityEntries.push({ source, read, document: read.epicIdentity });
        const asOf = instantTime(read.epicIdentity.as_of);
        if (asOf === null) {
          issuePartial = true;
          addSimpleGap("issues", "missing_metadata", source.id, "Jira identity observation time is not an exact timestamp.");
        } else issueObservedAt.push(asOf);
        issueSuccess += 1;
      } else if (read.status === "ready" && read.jiraHistory) {
        historyEntries.push({ source, read, document: read.jiraHistory });
        const generated = instantTime(read.jiraHistory.generated);
        if (generated === null) {
          issuePartial = true;
          addSimpleGap("issues", "missing_metadata", source.id, "Jira capture observation time is not an exact timestamp.");
        } else issueObservedAt.push(generated);
        issueSuccess += 1;
      } else if (read.status === "ready") {
        issueFailureKinds.add("invalid");
        issuePartial = true;
        addSimpleGap("issues", "invalid", source.id, "A Jira source did not contain a recognized projection.");
      } else if (read.status === "partial") {
        issueSuccess += 1;
        issuePartial = true;
        addSimpleGap("issues", "partial", source.id, "A Jira source was only partially readable.");
      } else {
        const kind = failure ?? "unavailable";
        issueFailureKinds.add(kind);
        issuePartial = true;
        addSimpleGap("issues", kind === "conflict" ? "conflict" : kind === "invalid" ? "invalid" : "unavailable", source.id, kind === "conflict" ? "A configured Jira source failed its pinned revision check." : kind === "invalid" ? "A configured Jira source is invalid or unreadable." : "A configured Jira source is unavailable.");
      }
    } else if (source.kind === "plan") {
      if (read.status === "ready" || read.status === "partial") {
        planEntries.push({ source, read });
        issueSuccess += 1;
        const modified = instantTime(read.modifiedAt);
        if (modified !== null) issueObservedAt.push(modified);
        if (read.status === "partial") {
          issuePartial = true;
          addSimpleGap("issues", "partial", source.id, "A plan source was only partially readable.");
        }
        if (read.diagnostics.some((line) => /Catalog and frontmatter workstreams conflict/i.test(line))) {
          issuePartial = true;
          addSimpleGap("issues", "conflict", source.id, "Plan catalog and frontmatter workstreams conflict; workstream association is disabled.");
        }
      } else {
        const kind = failure ?? "unavailable";
        issueFailureKinds.add(kind);
        issuePartial = true;
        addSimpleGap("issues", kind === "conflict" ? "conflict" : kind === "invalid" ? "invalid" : "unavailable", source.id, kind === "conflict" ? "A configured plan source failed its pinned revision check." : kind === "invalid" ? "A configured plan source is invalid or unreadable." : "A configured plan source is unavailable.");
      }
    } else if (source.kind === "decisions") {
      if (read.status === "ready" || read.status === "partial") {
        if (read.records === null) {
          issueFailureKinds.add("invalid");
          issuePartial = true;
          addSimpleGap("issues", "invalid", source.id, "A decisions source contained no valid records.");
        } else {
          decisionEntries.push({ source, read });
          issueSuccess += 1;
          const modified = instantTime(read.modifiedAt) ?? instantTime(read.readAt);
          if (modified !== null) issueObservedAt.push(modified);
          if (read.status === "partial") { issuePartial = true; addSimpleGap("issues", "partial", source.id, "A decisions source was only partially readable."); }
        }
      } else {
        const kind = failure ?? "unavailable";
        issueFailureKinds.add(kind);
        issuePartial = true;
        addSimpleGap("issues", kind === "conflict" ? "conflict" : kind === "invalid" ? "invalid" : "unavailable", source.id, kind === "conflict" ? "A configured decisions source failed its pinned revision check." : kind === "invalid" ? "A configured decisions source is invalid or unreadable." : "A configured decisions source is unavailable.");
      }
    } else if (source.kind === "delivery") {
      if (read.status === "ready" || read.status === "partial") {
        if (read.records === null) {
          deliveryFailureKinds.add("invalid");
          deliveryPartial = true;
          addSimpleGap("git", "invalid", source.id, "A delivery records source contained no valid records.");
        } else {
          configuredDelivery.push({ source, read });
          const modified = instantTime(read.modifiedAt) ?? instantTime(read.readAt);
          if (modified !== null) deliveryObservedAt.push(modified);
          if (read.status === "partial") { deliveryPartial = true; addSimpleGap("git", "partial", source.id, "A delivery records source was only partially readable."); }
        }
      } else {
        const kind = failure ?? "unavailable";
        deliveryFailureKinds.add(kind);
        deliveryPartial = true;
        addSimpleGap("git", kind === "conflict" ? "conflict" : kind === "invalid" ? "invalid" : "unavailable", source.id, kind === "conflict" ? "A configured delivery source failed its pinned revision check." : kind === "invalid" ? "A configured delivery source is invalid or unreadable." : "A configured delivery source is unavailable.");
      }
    }
  }

  // ---- Jira identity is authoritative for the keys it answers when revisions agree. ----
  let chosenIdentity: typeof identityEntries[number] | null = null;
  const coveredKeys = new Set<string>();
  if (identityEntries.length > 0) {
    const maxOrder = Math.max(...identityEntries.map((entry) => entry.document.order));
    const newest = identityEntries.filter((entry) => entry.document.order === maxOrder).sort((a, b) => a.source.id.localeCompare(b.source.id));
    const signatures = new Set(newest.map((entry) => JSON.stringify(entry.document)));
    if (signatures.size > 1) {
      issueInvalidConflict = true;
      issuePartial = true;
      addSimpleGap("issues", "conflict", "identity", "Jira identity sources disagree at the newest revision order; no issue goals were taken from them.");
      addSimpleGap("issues", "invalid", "identity", "Jira identity sources conflict; issue goals and events were withheld.");
    } else {
      chosenIdentity = newest[0]!;
      const document = chosenIdentity.document;
      for (const conflict of document.conflicts) identityAliases.set(conflict.key.toUpperCase(), conflict.current.toUpperCase());
      const canonKey = (key: string): string => {
        let current = key.trim().toUpperCase();
        for (let depth = 0; depth < 4; depth += 1) {
          const next = identityAliases.get(current);
          if (!next || next === current) break;
          current = next;
        }
        return current;
      };
      const byKey = new Map(document.issues.map((issue) => [issue.key.toUpperCase(), issue] as const));
      for (const key of [...byKey.keys(), ...document.conflicts.map((conflict) => conflict.key.toUpperCase()), ...document.coverage.missing.map((key) => key.toUpperCase())]) coveredKeys.add(key);
      const epicFor = (key: string, depth = 0): string | null | undefined => {
        if (depth > 8) return undefined;
        let current = key.trim().toUpperCase();
        for (let hop = 0; hop < 4; hop += 1) { const next = identityAliases.get(current); if (!next || next === current) break; current = next; }
        const issue = byKey.get(current);
        if (!issue) return undefined;
        if (issue.level === 1) return issue.key;
        if (issue.parent === null) return null;
        return epicFor(issue.parent, depth + 1);
      };
      const workstreamOf = (labels: readonly string[]): string | null => {
        for (const label of labels) {
          if (label.startsWith("ws:")) {
            const value = label.slice(3);
            if (/^[a-z][a-z0-9]*(?:-[a-z0-9]+)*$/.test(value) && value.length <= 64) return value;
          }
        }
        return null;
      };
      const asOf = instantTime(document.as_of);
      if (asOf !== null && (nowMs - Date.parse(asOf) > LIVE_DASHBOARD_STALE_MS || Date.parse(asOf) > nowMs + 300_000)) issueStale = true;
      const missingCount = document.coverage.missing.length;
      if (missingCount > 0) addSimpleGap("issues", "missing_metadata", "jira", `${missingCount} declared Jira key(s) were not returned; no goals or events were created for them.`);
      if (document.coverage.unresolved.length > 0) {
        issuePartial = true;
        addSimpleGap("issues", "missing_metadata", "jira", `${document.coverage.unresolved.length} Jira key(s) were unresolved; no goals or events were created for them.`);
      }
      for (const issue of document.issues) {
        if (!ISSUE_KEY.test(issue.key) || !belongsToProject(issue.key, project.key)) continue;
        const updated = instantTime(issue.updated);
        if (updated === null) {
          issuePartial = true;
          addSimpleGap("issues", "missing_metadata", issue.key, "Issue has no exact update timestamp; no work event was created.");
        }
        const epic = epicFor(issue.key);
        if (epic === undefined) {
          issuePartial = true;
          addSimpleGap("issues", "missing_metadata", issue.key, "Issue parent was not observed; its epic is unknown.");
        }
        const epicIssue = epic ? byKey.get(epic) : undefined;
        const workstream = workstreamOf(issue.labels) ?? (epicIssue ? workstreamOf(epicIssue.labels) : null);
        let parentGoalId: string | null = null;
        if (issue.parent !== null) {
          const parentResolved = canonKey(issue.parent);
          if (belongsToProject(parentResolved, project.key) && byKey.has(parentResolved)) parentGoalId = boundedId("goal", ["issue", parentResolved]);
        }
        const goalId = boundedId("goal", ["issue", issue.key]);
        addGoal({
          id: goalId, kind: "issue", key: issue.key, title: cleanText(issue.summary, 240) ?? issue.key,
          status: cleanText(issue.status, 120), state: issue.cat, scope: { projectKey: project.key, workstream, epic: epic ?? null },
          source: "issues", sourceTime: updated, revision: chosenIdentity.read.revision,
          parentGoalId, chatIds: [], prRefs: [],
        });
        if (updated !== null) {
          issueRawEvents.push({ key: issue.key, at: updated, status: cleanText(issue.status, 120) ?? issue.status.slice(0, 120), summary: cleanText(issue.summary, 240) ?? issue.key, revision: chosenIdentity.read.revision, goalId });
        }
        coveredKeys.add(issue.key.toUpperCase());
      }
    }
  }
  // Jira history is a fallback for keys the current identity did not answer (and the only source for history-only hosts).
  const historyCandidates = new Map<string, Array<{ generated: string | null; generatedMs: number; status: string; cat: "new" | "indeterminate" | "done"; epicKey: string; ws: string | null; revision: string | null }>>();
  const sortedHistory = [...historyEntries].sort((a, b) => (instantTime(b.document.generated) ?? "").localeCompare(instantTime(a.document.generated) ?? "") || a.source.id.localeCompare(b.source.id));
  for (const entry of sortedHistory) {
    const generated = instantTime(entry.document.generated);
    if (generated !== null) {
      historyRawEvents.push({ sourceId: entry.source.id, at: generated, revision: entry.read.revision });
      if (nowMs - Date.parse(generated) > LIVE_DASHBOARD_STALE_MS || Date.parse(generated) > nowMs + 300_000) issueStale = true;
    }
    const generatedMs = generated === null ? -1 : Date.parse(generated);
    for (const epic of entry.document.epics) {
      const ws = cleanWorkstream(epic.ws ?? null);
      const epicKey = issueKeyCanonical(epic.key, project, identityAliases);
      if (!epicKey) continue;
      for (const issue of [epic, ...epic.children]) {
        const key = issueKeyCanonical(issue.key, project, identityAliases);
        if (!key || coveredKeys.has(key)) continue;
        const list = historyCandidates.get(key) ?? [];
        list.push({ generated, generatedMs, status: issue.status, cat: issue.cat, epicKey, ws, revision: entry.read.revision });
        historyCandidates.set(key, list);
      }
    }
  }
  for (const [key, candidates] of [...historyCandidates.entries()].sort((a, b) => a[0].localeCompare(b[0]))) {
    const newestMs = Math.max(...candidates.map((candidate) => candidate.generatedMs));
    const newest = candidates.filter((candidate) => candidate.generatedMs === newestMs);
    const signatures = new Set(newest.map((candidate) => `${candidate.status}\u241f${candidate.cat}\u241f${candidate.epicKey}`));
    const chosen = newest[0]!;
    const conflict = signatures.size > 1;
    if (conflict) {
      issuePartial = true;
      addSimpleGap("issues", "conflict", key, "Jira captures conflict at the same observation time; the issue state is unknown.");
    }
    const epicKey = chosen.epicKey;
    const goalId = boundedId("goal", ["issue", key]);
    addGoal({
      id: goalId, kind: "issue", key, title: key, status: conflict ? null : cleanText(chosen.status, 120),
      state: conflict ? "unknown" : chosen.cat, scope: { projectKey: project.key, workstream: chosen.ws, epic: epicKey },
      source: "issues", sourceTime: conflict ? null : chosen.generated, revision: chosen.revision,
      parentGoalId: conflict ? null : epicKey !== key ? boundedId("goal", ["issue", epicKey]) : null,
      chatIds: [], prRefs: [],
    });
  }

  // ---- Plans. ----
  for (const { source, read } of planEntries) {
    const graph = read.graph ? canonicalGraphSchema.safeParse(read.graph) : null;
    const parsedGraph = graph?.success ? graph.data : null;
    const epicKeyRaw = parsedGraph?.epic.jira ?? source.epic ?? null;
    const epicKey = epicKeyRaw && ISSUE_KEY.test(epicKeyRaw) && belongsToProject(epicKeyRaw, project.key) ? epicKeyRaw : null;
    const workstreamConflict = read.diagnostics.some((line) => /Catalog and frontmatter workstreams conflict/i.test(line));
    const workstream = workstreamConflict ? null : cleanWorkstream(read.planMetadata?.workstream ?? source.workstream ?? null);
    const modified = instantTime(read.modifiedAt);
    if (modified === null) {
      issuePartial = true;
      addSimpleGap("issues", "missing_metadata", source.id, "Plan source has no exact modification time; no plan event was created.");
    }
    const rootId = boundedId("goal", ["plan", source.id]);
    addGoal({
      id: rootId, kind: "plan", key: epicKey, title: cleanText(source.title, 240) ?? source.id,
      status: cleanText(source.revisionKind, 120), state: read.status === "ready" ? "active" : "unknown",
      scope: { projectKey: project.key, workstream, epic: epicKey },
      source: "issues", sourceTime: modified, revision: read.revision, parentGoalId: null, chatIds: [], prRefs: [],
    });
    if (modified !== null) planRawEvents.push({ goalId: rootId, sourceId: source.id, at: modified, revision: read.revision, title: cleanText(source.title, 240) ?? source.id });
    if (parsedGraph) {
      for (const node of parsedGraph.nodes) {
        if (rawGoals.size >= LIVE_DASHBOARD_MAX_GOALS) { goalsTruncated = true; break; }
        const nodeKey = node.jira && ISSUE_KEY.test(node.jira) && belongsToProject(node.jira, project.key) ? node.jira : null;
        const nodeId = boundedId("goal", ["plan", source.id, node.id]);
        addGoal({
          id: nodeId, kind: "plan", key: nodeKey, title: cleanText(node.title, 240) ?? node.id,
          status: cleanText(node.phase, 120), state: "unknown",
          scope: { projectKey: project.key, workstream, epic: epicKey },
          source: "issues", sourceTime: modified, revision: read.revision, parentGoalId: rootId, chatIds: [], prRefs: [],
        });
      }
    }
  }

  // ---- Recorded decisions and delivery records. ----
  const rawDecisions: RawDecision[] = [];
  const rawDeliveryRecords: RawDeliveryRecord[] = [];
  const recordEventSeeds: Array<{ record: LiveDashboardDeliveryRecord; at: string; sourceId: string; detail: string }> = [];
  let decisionRecordsTruncated = false;
  for (const { source, read } of decisionEntries) {
    const decisions = read.records?.decisions ?? [];
    if (decisions.length > 1000) decisionRecordsTruncated = true;
    const sourceTime = instantTime(read.modifiedAt);
    if (sourceTime === null) {
      issuePartial = true;
      addSimpleGap("issues", "missing_metadata", source.id, "Decisions source has no exact modification time; decision timestamps are unknown.");
    }
    const decisionConfidence: LiveDashboardDecision["confidence"] =
      read.status === "partial" ? "partial" : sourceTime === null ? "unknown" : "confirmed";
    for (const record of decisions.slice(0, 1000)) {
      const id = recordedDecisionId(source.id, record.id);
      rawDecisions.push({
        id, source: "issues", kind: "recorded", title: cleanText(record.title, 160) ?? record.id.slice(0, 80),
        detail: cleanMultiline(record.detail, 240), state: record.state, owner: cleanText(record.owner, 120),
        sourceTime, sourceRevision: read.revision, deadlineAt: null, confidence: decisionConfidence,
        goalKeys: source.epic && ISSUE_KEY.test(source.epic) && belongsToProject(source.epic, project.key) ? [source.epic] : [],
        prRef: null, explicitChatIds: [],
      });
    }
  }
  if (decisionRecordsTruncated) addSimpleGap("issues", "truncated", "decisions", "Recorded decisions exceeded the bounded input limit.");

  const deliveryRecordIds = new Map<string, string>();
  for (const { source, read } of configuredDelivery) {
    const records = read.records?.delivery ?? [];
    if (records.length > MAX_DELIVERY_RECORDS * 2) deliverySourceTruncated = true;
    for (const record of records.slice(0, MAX_DELIVERY_RECORDS * 2)) {
      if (rawDeliveryRecords.length >= MAX_DELIVERY_RECORDS) { deliverySourceTruncated = true; break; }
      const id = record.id.length <= 200 ? record.id : boundedId("rec", ["delivery", record.id]);
      const previous = deliveryRecordIds.get(id);
      if (previous !== undefined) {
        if (previous !== JSON.stringify(record)) {
          deliveryPartial = true;
          addSimpleGap("git", "conflict", id, "Delivery records repeat an id with different content; the later record was not merged.");
        }
        continue;
      }
      deliveryRecordIds.set(id, JSON.stringify(record));
      const scopeKey = source.epic && ISSUE_KEY.test(source.epic) && belongsToProject(source.epic, project.key) ? [source.epic] : [];
      const recordedAt = instantTime(record.recordedAt);
      const subjectId = `${source.id}:${record.id}`.length <= 200 ? `${source.id}:${record.id}` : boundedId("rec", ["delivery", source.id, record.id]);
      const finalRecord: LiveDashboardDeliveryRecord = {
        id, title: cleanText(record.title, 160) ?? id.slice(0, 120), kind: record.kind, state: cleanText(record.state, 120) ?? "unknown",
        scope: { projectKey: scopeKey.length ? project.key : null, workstream: cleanWorkstream(source.workstream), epic: scopeKey[0] ?? null },
        recordedAt, goalId: null, goalIds: [], chatId: null, chatIds: [], issueKeys: scopeKey, prRef: null,
      };
      rawDeliveryRecords.push({ ...finalRecord, sourceId: source.id });
      if (recordedAt === null) {
        deliveryPartial = true;
        addSimpleGap("git", "missing_metadata", subjectId, "A recorded delivery has no exact recorded time; no event was created.");
      } else {
        recordEventSeeds.push({ record: finalRecord, at: recordedAt, sourceId: source.id, detail: `${record.kind} · ${cleanText(record.state, 120) ?? "unknown"}` });
      }
    }
  }
  if (deliverySourceTruncated) addSimpleGap("git", "truncated", "records", "Configured delivery records exceeded the bounded limit.");
  if (configuredDelivery.length > 0 || deliveryFailureKinds.size > 0) {
    // source / record source failures are already in gaps; nothing else to add here
  }

  // ---- Live review and Git/delivery history. ----
  const liveReview = liveReading.status === "ready" ? liveReading.live?.review ?? null : null;
  const liveDelivery = liveReading.status === "ready" ? liveReading.live?.delivery ?? null : null;
  const rawReviewItems: RawReviewItem[] = [];
  const rawDeliveryItems: RawDeliveryItem[] = [];
  /** Delivery link evidence for every observed PR, including PRs outside the reporting window. */
  const deliveryLinkInfo = new Map<string, { issueKeys: string[]; conflict: boolean }>();
  /** PRs whose link evidence is contradictory or conflicting; fail closed everywhere. */
  const blockedPrKeys = new Set<string>();
  const reviewStateDraft: SourceDraft = {
    status: "absent", stale: false, partial: false, asOf: null,
    coverage: { basis: "none", from: null, to: null, complete: false, truncated: false, gaps: [] },
    detail: null,
  };
  const gitStateDraft: SourceDraft = {
    status: "absent", stale: false, partial: false, asOf: null,
    coverage: { basis: "none", from: null, to: null, complete: false, truncated: false, gaps: [] },
    detail: null,
  };
  let reviewMalformed = 0;
  let reviewTruncated = false;
  let deliveryTimeInvalid = false;
  let deliveryErrors = false;

  if (liveReading.status !== "ready") {
    reviewStateDraft.status = liveReading.status;
    reviewStateDraft.partial = liveReading.status === "invalid";
    reviewStateDraft.detail = liveReading.detail;
    addSimpleGap("review", liveReading.status === "absent" ? "absent" : liveReading.status === "invalid" ? "invalid" : "unavailable", null, liveReading.detail ?? "Review history is unavailable.");
  } else if (liveReview === null) {
    reviewStateDraft.status = "absent";
    reviewStateDraft.detail = "The live report has no collected review history.";
    addSimpleGap("review", "absent", null, "The live report has no collected review history.");
  } else if (liveReview.org.trim().toLowerCase() !== project.organization.trim().toLowerCase()) {
    reviewStateDraft.status = "invalid";
    reviewStateDraft.partial = true;
    reviewStateDraft.detail = "Review report belongs to a different organization; review history was not used.";
    addSimpleGap("review", "invalid", "organization", "Review report belongs to a different organization; review history was not used.");
  } else {
    const asOf = instantTime(liveReview.asOf);
    if (asOf === null) {
      reviewStateDraft.partial = true;
      addSimpleGap("review", "missing_metadata", null, "Review history has no exact observation time; review events were not created.");
    } else {
      reviewStateDraft.asOf = asOf;
      if (nowMs - Date.parse(asOf) > LIVE_DASHBOARD_STALE_MS || Date.parse(asOf) > nowMs + 300_000) {
        reviewStateDraft.stale = true;
        addSimpleGap("review", "stale", null, "Review history is older than 48 hours or has a future observation time.");
      }
    }
    const since = instantTime(liveReview.since);
    if (since !== null && asOf !== null) {
      const gapsForWindow = windowGaps(window, since, asOf, "Review history starts after the requested window.", "Review history does not cover the rest of the requested window.");
      const complete = gapsForWindow.length === 0 && !reviewStateDraft.stale;
      reviewStateDraft.coverage = { basis: "history", from: since, to: asOf, complete, truncated: false, gaps: gapsForWindow.map((gap) => coverageGap(gap.from, gap.to, gap.reason)) };
      for (const gap of gapsForWindow) {
        reviewStateDraft.partial = reviewStateDraft.partial || true;
        addSimpleGap("review", "partial", "window", gap.reason, gap.from, gap.to);
      }
    } else {
      reviewStateDraft.coverage = { basis: asOf ? "snapshot" : "none", from: asOf, to: asOf, complete: false, truncated: false, gaps: [] };
      if (asOf !== null && liveReview.since !== undefined && liveReview.since !== null && since === null) {
        addSimpleGap("review", "missing_metadata", "window", "Review history start is date-only or not an exact timestamp; period coverage is snapshot-only.");
      }
    }
    const itemEntries = Object.entries(liveReview.prs);
    const sorted = itemEntries.sort((a, b) => a[0].localeCompare(b[0]));
    const counts = new Map<string, { total: number; open: number; fixed: number; rejected: number; merged: number; noAnswer: number; fixes: number }>();
    const countFor = (ref: string) => {
      let count = counts.get(ref);
      if (!count) { count = { total: 0, open: 0, fixed: 0, rejected: 0, merged: 0, noAnswer: 0, fixes: 0 }; counts.set(ref, count); }
      return count;
    };
    const includedRefs = new Set<string>();
    for (const [refRaw, record] of sorted) {
      const ref = refRaw.trim();
      if (!PR_REF.test(ref) || ref.length > 200) { reviewMalformed += 1; continue; }
      const keyRaw = typeof record.key === "string" ? record.key.trim().toUpperCase() : "";
      if (keyRaw && ISSUE_KEY.test(keyRaw) && !belongsToProject(keyRaw, project.key)) continue;
      const canonicalKey = keyRaw && ISSUE_KEY.test(keyRaw) && belongsToProject(keyRaw, project.key)
        ? canonicalSelectedIssueKey(keyRaw, project, identityAliases) : null;
      // The review's own repo and number must agree with its map reference and belong to this organization.
      const parts = parsePrRefParts(ref);
      const repoText = typeof record.repo === "string" ? record.repo.trim() : "";
      const repoParts = repoText.split("/");
      const repoOwner = repoParts.length === 2 ? repoParts[0]!.toLowerCase() : "";
      const repoName = repoParts.length === 2 ? repoParts[1]!.toLowerCase() : "";
      const identityOk = parts !== null && repoParts.length === 2 &&
        repoOwner === project.organization.toLowerCase() &&
        (parts.owner === null || parts.owner === repoOwner) &&
        repoName === parts.repo && String(record.n) === parts.number;
      if (!identityOk) {
        reviewStateDraft.partial = true;
        addSimpleGap("review", "conflict", ref, "Review repository or number contradicts its pull request reference; review links are withheld.");
      }
      includedRefs.add(ref);
      if (rawReviewItems.length >= MAX_REVIEW_ITEMS) { reviewTruncated = true; continue; }
      const issueKeys = canonicalKey ? [canonicalKey] : [];
      rawReviewItems.push({
        id: boundedId("rec", ["review", ref]), ref, title: cleanText(record.title, 200),
        status: cleanText(record.status, 40), draft: typeof record.draft === "boolean" ? record.draft : null,
        findings: { total: 0, open: 0, fixed: 0, rejected: 0, merged: 0, noAnswer: 0 }, fixes: 0,
        issueKeys: [], observedIssueKeys: identityOk ? issueKeys : [], suppressOwnKeys: !identityOk, suppressPrLink: !identityOk,
        joinKey: prJoinKey(ref, project),
      });
    }
    for (const finding of liveReview.findings) {
      if (!includedRefs.has(finding.pr)) continue;
      const count = countFor(finding.pr);
      count.total += 1;
      if (finding.out === "open") count.open += 1;
      else if (finding.out === "fixed") count.fixed += 1;
      else if (finding.out === "rejected") count.rejected += 1;
      else if (finding.out === "merged") count.merged += 1;
      else if (finding.out === "noanswer") count.noAnswer += 1;
    }
    for (const fix of liveReview.fixes) if (includedRefs.has(fix.pr)) countFor(fix.pr).fixes += 1;
    for (const item of rawReviewItems) {
      const count = counts.get(item.ref);
      if (count) item.findings = { total: count.total, open: count.open, fixed: count.fixed, rejected: count.rejected, merged: count.merged, noAnswer: count.noAnswer };
      item.fixes = count?.fixes ?? 0;
    }
    if (liveReview.findings.length > 0 || liveReview.fixes.length > 0) {
      addSimpleGap("review", "missing_metadata", "findings", "Review findings and fixes carry date-only dates; finding-level events were not created.");
    }
    if (reviewMalformed > 0 || reviewTruncated) {
      reviewStateDraft.partial = true;
      reviewStateDraft.coverage = { ...reviewStateDraft.coverage, truncated: reviewTruncated || reviewStateDraft.coverage.truncated };
      addSimpleGap("review", reviewMalformed > 0 ? "invalid" : "truncated", null, reviewMalformed > 0 ? "Some review entries had no valid pull request reference." : "Review history exceeded the bounded row limit.");
    }
    reviewStateDraft.status = reviewStateDraft.stale ? "stale" : reviewStateDraft.partial ? "partial" : "ready";
    reviewStateDraft.detail = reviewStateDraft.status === "stale" ? "Review history is stale." : reviewStateDraft.status === "partial" ? "Review history is partial." : null;
  }

  if (liveReading.status !== "ready") {
    gitStateDraft.status = liveReading.status;
    gitStateDraft.partial = liveReading.status === "invalid";
    gitStateDraft.detail = liveReading.detail;
  } else if (liveDelivery === null) {
    gitStateDraft.status = "absent";
    gitStateDraft.detail = "The live report has no collected delivery snapshot.";
    addSimpleGap("git", "absent", "delivery", "The live report has no collected delivery snapshot.");
  } else if (liveDelivery.org.trim().toLowerCase() !== project.organization.trim().toLowerCase()) {
    gitStateDraft.status = "invalid";
    gitStateDraft.partial = true;
    gitStateDraft.detail = "Delivery report belongs to a different organization; delivery history was not used.";
    addSimpleGap("git", "invalid", "organization", "Delivery report belongs to a different organization; delivery history was not used.");
  } else {
    const delivery = liveDelivery;
    const asOf = instantTime(delivery.asOf);
    if (asOf === null) {
      deliveryTimeInvalid = true;
      gitStateDraft.partial = true;
      addSimpleGap("git", "missing_metadata", "delivery", "Delivery history has no exact observation time; delivery timestamps remain unverified.");
    } else {
      gitStateDraft.asOf = asOf;
      if (nowMs - Date.parse(asOf) > LIVE_DASHBOARD_STALE_MS || Date.parse(asOf) > nowMs + 300_000) {
        gitStateDraft.stale = true;
        addSimpleGap("git", "stale", "delivery", "Delivery history is older than 48 hours or has a future observation time.");
      }
    }
    deliveryErrors = !delivery.jira || delivery.errors.length > 0;
    if (deliveryErrors) {
      gitStateDraft.partial = true;
      addSimpleGap("git", "partial", "delivery", "Delivery collection is incomplete; issue links and delivery totals may be missing.");
    }
    const since = instantTime(delivery.since);
    if (since !== null && asOf !== null) {
      const gapsForWindow = windowGaps(window, since, asOf, "Delivery history starts after the requested window.", "Delivery history does not cover the rest of the requested window.");
      const complete = gapsForWindow.length === 0 && !deliveryErrors && !gitStateDraft.stale;
      gitStateDraft.coverage = { basis: "history", from: since, to: asOf, complete, truncated: false, gaps: gapsForWindow.map((gap) => coverageGap(gap.from, gap.to, gap.reason)) };
      for (const gap of gapsForWindow) { gitStateDraft.partial = true; addSimpleGap("git", "partial", "window", gap.reason, gap.from, gap.to); }
    } else {
      gitStateDraft.coverage = { basis: asOf ? "snapshot" : "none", from: asOf, to: asOf, complete: false, truncated: false, gaps: [] };
      if (asOf !== null) addSimpleGap("git", "missing_metadata", "window", "Delivery history start is date-only or not an exact timestamp; period coverage is snapshot-only.");
    }
    const bots = new Set(delivery.bots);
    const grouped = new Map<string, { joinKey: string; ref: string; records: Array<{ pr: typeof delivery.prs[number]; ref: string; issueKeys: string[]; openedAt: string | null; merged: LiveDashboardDeliveryItem["merged"]; }> }>();
    for (const pr of delivery.prs) {
      if (bots.has(pr.a)) continue;
      const ref = pr.ref.trim();
      if (!PR_REF.test(ref) || ref.length > 200) {
        gitStateDraft.partial = true;
        addSimpleGap("git", "invalid", "delivery", "A delivery PR entry has an invalid reference.");
        continue;
      }
      const joinKey = prJoinKey(ref, project);
      if (joinKey === null) continue;
      const keys = [...new Set(pr.keys.map((key) => canonicalSelectedIssueKey(key, project, identityAliases)).filter((key): key is string => key !== null))].sort().slice(0, 64);
      if (pr.keys.length > 0 && keys.length === 0) continue;
      const openedAt = instantTime(pr.hc);
      if (openedAt === null) {
        gitStateDraft.partial = true;
        addSimpleGap("git", "missing_metadata", ref, "PR has no exact open timestamp; no open milestone was created.");
      }
      let merged: LiveDashboardDeliveryItem["merged"];
      if (pr.st === "merged") {
        const hm = instantTime(pr.hm);
        if (hm !== null && openedAt !== null && Date.parse(hm) < Date.parse(openedAt)) {
          merged = { state: "unknown", at: null };
          addSimpleGap("git", "conflict", ref, "PR merge time precedes its open time; merge is not proven.");
        } else if (hm === null) {
          merged = { state: "unknown", at: null };
          addSimpleGap("git", "missing_metadata", ref, "Merged PR has no exact merge timestamp; merge is not proven.");
        } else {
          merged = { state: "merged", at: hm };
        }
      } else {
        merged = { state: pr.st === "open" || pr.st === "closed" ? "not_merged" : "unknown", at: null };
      }
      const group = grouped.get(joinKey) ?? { joinKey, ref, records: [] };
      group.records.push({ pr, ref, issueKeys: keys, openedAt, merged });
      grouped.set(joinKey, group);
    }
    for (const group of [...grouped.values()].sort((a, b) => a.ref.localeCompare(b.ref))) {
      const records = group.records.sort((a, b) => JSON.stringify(a).localeCompare(JSON.stringify(b)));
      const signature = (entry: typeof records[number]) => JSON.stringify({ st: entry.pr.st, hc: entry.pr.hc, hm: entry.pr.hm, keys: entry.issueKeys, openedAt: entry.openedAt, merged: entry.merged });
      const conflict = records.length > 1 && new Set(records.map(signature)).size > 1;
      if (conflict) {
        gitStateDraft.partial = true;
        addSimpleGap("git", "conflict", records[0]!.ref, "Duplicate PR entries in the live delivery report disagree; delivery evidence is not merged.");
      }
      const first = records[0]!;
      let openedAt = conflict ? null : first.openedAt;
      let merged = conflict ? { state: "unknown" as const, at: null } : first.merged;
      const keys = conflict ? [] : first.issueKeys;
      deliveryLinkInfo.set(group.joinKey, { issueKeys: keys, conflict });
      if (conflict) blockedPrKeys.add(group.joinKey);
      if (!conflict) {
        const mergedMs = merged.at ? Date.parse(merged.at) : null;
        const openedMs = openedAt ? Date.parse(openedAt) : null;
        if (openedMs !== null && (openedMs < windowFromMs || openedMs >= windowToMs)) openedAt = null;
        if (mergedMs !== null && (mergedMs < windowFromMs || mergedMs >= windowToMs)) merged = { ...merged, at: null };
        // An item is in the requested window only when a proven milestone falls inside it.
        if (openedAt === null && merged.at === null) {
          if (first.openedAt !== null || first.merged.at !== null) continue;
        }
      } else {
        const anyInWindow = records.some((entry) => {
          const opened = entry.openedAt ? Date.parse(entry.openedAt) : null;
          const mergedAt = entry.merged.at ? Date.parse(entry.merged.at) : null;
          return (opened !== null && opened >= windowFromMs && opened < windowToMs) || (mergedAt !== null && mergedAt >= windowFromMs && mergedAt < windowToMs);
        });
        if (!anyInWindow) continue;
      }
      const status = conflict ? null : cleanText(first.pr.st, 40);
      const item: RawDeliveryItem = {
        id: boundedId("rec", ["delivery", group.joinKey]), ref: first.ref, title: cleanText(first.pr.t, 200), state: status,
        issueKeys: keys, openedAt, merged, qualified: { state: "unknown", at: null }, released: { state: "unknown", at: null }, deployed: { state: "unknown", at: null },
        joinKey: group.joinKey, fromConflict: conflict,
      };
      if (rawDeliveryItems.length < MAX_DELIVERY_ITEMS) rawDeliveryItems.push(item);
      else { gitStateDraft.coverage = { ...gitStateDraft.coverage, truncated: true }; addSimpleGap("git", "truncated", "delivery", "Delivery history exceeded the bounded pull request limit."); }
    }
    if (delivery.direct.length > 0) {
      gitStateDraft.partial = true;
      addSimpleGap("git", "missing_metadata", "direct", "Direct commits carry date-only timestamps; no Git commit events were created.");
    }
    addSimpleGap("git", "unsupported", null, "Qualification, release and deployment evidence are not supplied by the reported readers; those stages stay unknown.");
    rawDeliveryItems.sort((left, right) => {
      const latest = (item: RawDeliveryItem) => Math.max(instantMs(item.openedAt) ?? 0, instantMs(item.merged.at) ?? 0);
      return latest(right) - latest(left) || left.ref.localeCompare(right.ref) || left.joinKey.localeCompare(right.joinKey);
    });
    gitStateDraft.coverage = { ...gitStateDraft.coverage, truncated: gitStateDraft.coverage.truncated || rawDeliveryItems.length > MAX_DELIVERY_ITEMS };
    gitStateDraft.partial = gitStateDraft.partial || deliveryTimeInvalid || gitStateDraft.coverage.truncated || rawDeliveryItems.some((item) => item.fromConflict || (item.merged.state === "unknown" && item.state === "merged"));
    gitStateDraft.status = gitStateDraft.stale ? "stale" : gitStateDraft.partial ? "partial" : "ready";
    gitStateDraft.detail = gitStateDraft.status === "stale" ? "Delivery history is stale." : gitStateDraft.status === "partial" ? "Delivery history is partial." : null;
  }

  // ---- Reconcile review links against duplicate reviews and delivery evidence. ----
  {
    const reviewGroups = new Map<string, RawReviewItem[]>();
    for (const item of rawReviewItems) {
      if (!item.joinKey || item.suppressPrLink) continue;
      const list = reviewGroups.get(item.joinKey) ?? [];
      list.push(item);
      reviewGroups.set(item.joinKey, list);
    }
    const reviewSignature = (item: RawReviewItem) => JSON.stringify({
      title: item.title, status: item.status, draft: item.draft, keys: [...item.observedIssueKeys].sort(),
    });
    for (const [joinKey, items] of reviewGroups) {
      const disagree = items.length > 1 && new Set(items.map(reviewSignature)).size > 1;
      if (disagree) {
        reviewStateDraft.partial = true;
        blockedPrKeys.add(joinKey);
        addSimpleGap("review", "conflict", items[0]!.ref, "Duplicate review entries for one pull request disagree; review links are withheld.");
        for (const item of items) item.suppressOwnKeys = true;
        continue;
      }
      if (blockedPrKeys.has(joinKey)) {
        for (const item of items) item.suppressOwnKeys = true;
        continue;
      }
      const reviewKeys = [...new Set(items.flatMap((item) => item.observedIssueKeys))].sort();
      const delivery = deliveryLinkInfo.get(joinKey);
      if (delivery && !delivery.conflict && delivery.issueKeys.length > 0 && reviewKeys.length > 0) {
        const deliveryKeys = [...new Set(delivery.issueKeys)].sort();
        const agrees = deliveryKeys.length === reviewKeys.length && deliveryKeys.every((key, index) => key === reviewKeys[index]);
        if (!agrees) {
          reviewStateDraft.partial = true;
          addSimpleGap("review", "conflict", items[0]!.ref, "Delivery and review issue keys disagree; the delivery link is kept and the review key is not linked.");
          for (const item of items) item.suppressOwnKeys = true;
        }
      }
    }
    for (const item of rawReviewItems) {
      item.issueKeys = item.suppressOwnKeys ? [] : [...new Set(item.observedIssueKeys)].sort().slice(0, 64);
    }
  }

  // ---- Desk. ----
  let deskSnapshot: DeskSnapshot | null = null;
  let deskStatus: SourceDraft = {
    status: "absent", stale: false, partial: false, asOf: null,
    coverage: { basis: "none", from: null, to: null, complete: false, truncated: false, gaps: [] },
    detail: null,
  };
  try {
    const folder = (deps.deskDirectory ?? installedDeskDirectory)();
    const reportRoot = rootInfo.root;
    try {
      const snapshot = await abortable((deps.readDeskSnapshot ?? readDeskSnapshot)(folder, reportRoot, nowMs), signal);
      deskSnapshot = snapshot;
      const asOf = instantTime(snapshot.asOf);
      const partial = !snapshot.alertsAvailable;
      deskStatus = {
        status: snapshot.stale ? "stale" : partial ? "partial" : "ready",
        stale: snapshot.stale,
        partial,
        asOf,
        coverage: { basis: asOf ? "snapshot" : "none", from: asOf, to: asOf, complete: false, truncated: false, gaps: [] },
        detail: snapshot.stale ? "PR desk snapshot is stale." : partial ? "PR desk alerts are unavailable; alert counts are unknown." : null,
      };
      if (snapshot.stale) addSimpleGap("desk", "stale", null, "PR desk snapshot is stale.");
      if (partial) addSimpleGap("desk", "partial", null, "PR desk alerts are unavailable; alert counts are unknown.");
    } catch (error) {
      if (signal?.aborted) throw abortError();
      const code = error && typeof error === "object" && "code" in error ? String(error.code) : "";
      const invalid = error instanceof SyntaxError || (error instanceof Error && error.name === "ZodError");
      if (code === "ENOENT") {
        deskStatus.status = "absent";
        deskStatus.detail = "This host has no PR desk state yet.";
        addSimpleGap("desk", "absent", null, "This host has no PR desk state yet.");
      } else {
        deskStatus.status = invalid ? "invalid" : "unavailable";
        deskStatus.partial = invalid;
        deskStatus.detail = invalid ? "The PR desk state is malformed." : "The PR desk state is unreadable.";
        addSimpleGap("desk", invalid ? "invalid" : "unavailable", null, deskStatus.detail);
      }
    }
  } catch {
    deskStatus.status = "invalid";
    deskStatus.partial = true;
    deskStatus.detail = "The PR desk directory is invalid.";
    addSimpleGap("desk", "invalid", null, deskStatus.detail);
  }

  // ---- Keeper. ----
  const keeperRead = await abortable(readKeeperEvidence(deps, nowMs), signal);
  if (keeperRead.gaps.length > 0) for (const gap of keeperRead.gaps) addGap(gap);
  throwIfAborted(signal);
  if (keeperRead.reading.status === "absent") addSimpleGap("keeper", "absent", null, keeperRead.reading.detail ?? "Keeper configuration or state is absent.");
  else if (keeperRead.reading.status === "invalid") { addSimpleGap("keeper", "invalid", null, keeperRead.reading.detail ?? "Keeper configuration or state is invalid."); for (const gap of keeperRead.detailGaps) addGap(gap); }
  else if (keeperRead.reading.status === "unavailable") addSimpleGap("keeper", "unavailable", null, keeperRead.reading.detail ?? "Keeper state is unavailable.");
  else {
    if (keeperRead.reading.status === "partial") addSimpleGap("keeper", "partial", null, keeperRead.reading.detail ?? "Keeper state is partial.");
  }

  // ---- Build chat candidates and link maps. ----
  const rawChats = chatReading.chats.map((chat) => {
    const issueKeys = [...new Set(chat.issueKeys.map((key) => canonicalSelectedIssueKey(key, project, identityAliases)).filter((key): key is string => key !== null))].sort();
    const epicKeys = [...new Set(chat.epicKeys.map((key) => canonicalSelectedIssueKey(key, project, identityAliases)).filter((key): key is string => key !== null))].sort();
    const prRefs = [...new Set(chat.prRefs.filter((ref) => PR_REF.test(ref) && ref.length <= 200))].sort();
    if (issueKeys.length > 64) addSimpleGap("chats", "truncated", chat.id, "Chat issue links exceeded the bounded limit.");
    if (prRefs.length > 32) addSimpleGap("chats", "truncated", chat.id, "Chat PR links exceeded the bounded limit.");
    const desk = cleanText(chat.desk, 64);
    const canonicalChat: LiveDashboardChat = {
      id: chat.id, title: cleanText(chat.title, 240), role: roleCode(chat.role), status: cleanText(chat.status, 32), desk,
      scope: { projectKey: null, workstream: desk, epic: null }, archivedAt: instantTime(chat.archivedAt), parentChatId: safeId(chat.parentChatId, 200),
      issueKeys: issueKeys.slice(0, 64), goalIds: [], prRefs: prRefs.slice(0, 32),
      createdAt: instantTime(chat.createdAt), updatedAt: instantTime(chat.updatedAt), lastUserMessageAt: instantTime(chat.lastUserMessageAt),
    };
    return { chat: canonicalChat, epicKeys };
  });
  const goalsById = new Map(rawGoals);
  const goalIdsByKey = new Map<string, string[]>();
  for (const goal of rawGoals.values()) {
    if (!goal.key) continue;
    const list = goalIdsByKey.get(goal.key) ?? [];
    list.push(goal.id);
    goalIdsByKey.set(goal.key, list);
  }
  for (const list of goalIdsByKey.values()) list.sort();
  const canonicalKeyForGoal = (key: string): string | null => canonicalSelectedIssueKey(key, project, identityAliases);
  const prMeta = new Map<string, { issueKeys: Set<string>; goalIds: Set<string>; chatIds: Set<string> }>();
  const metaFor = (joinKey: string) => {
    let meta = prMeta.get(joinKey);
    if (!meta) { meta = { issueKeys: new Set(), goalIds: new Set(), chatIds: new Set() }; prMeta.set(joinKey, meta); }
    return meta;
  };
  const addKeyGoalLinks = (meta: ReturnType<typeof metaFor>, keys: readonly string[]) => {
    for (const key of keys) {
      const canonical = canonicalKeyForGoal(key);
      if (!canonical) continue;
      meta.issueKeys.add(canonical);
      for (const goalId of goalIdsByKey.get(canonical) ?? []) meta.goalIds.add(goalId);
    }
  };
  for (const [joinKey, info] of deliveryLinkInfo) {
    if (blockedPrKeys.has(joinKey) || info.conflict) continue;
    const meta = metaFor(joinKey); addKeyGoalLinks(meta, info.issueKeys);
  }
  for (const item of rawReviewItems) {
    if (!item.joinKey || blockedPrKeys.has(item.joinKey) || item.suppressPrLink) continue;
    const meta = metaFor(item.joinKey); addKeyGoalLinks(meta, item.issueKeys);
  }
  const rawDeskRows: RawDeskRow[] = [];
  if (deskSnapshot) {
    for (const row of deskSnapshot.rows) {
      const joinKey = prJoinKey(row.ref, project);
      if (joinKey === null) continue;
      const key = row.key && ISSUE_KEY.test(row.key) && belongsToProject(row.key, project.key) ? canonicalSelectedIssueKey(row.key, project, identityAliases) : null;
      rawDeskRows.push({
        id: boundedId("row", ["desk", row.ref]), ref: row.ref, key,
        prVerified: row.prVerified, head: row.head || null, github: row.github || null, stage: row.stage, ready: row.ready,
        takeover: row.takeover, reviewExhausted: row.reviewExhausted, correctionExhausted: row.correctionExhausted,
        blockers: row.blockers, alerts: row.alerts, ci: row.ci, changed: row.changed, flagged: row.flagged,
        attempts: row.attempts, setup: row.setup, mergeIssue: row.mergeIssue, round: row.round, coverageMissing: row.coverageMissing,
        since: instantTime(row.since), minutes: row.minutes, limit: row.limit ? { spent: row.limit.spent, allowed: row.limit.allowed, at: instantTime(row.limit.at) } : null,
        reviewedAt: instantTime(row.reviewedAt), completedAt: instantTime(row.completedAt),
        events: row.events.flatMap((event) => { const at = instantTime(event.at); const label = cleanText(event.label, 40); return at && label ? [{ at, label }] : []; }).slice(0, 4),
        joinKey,
      });
      const meta = metaFor(joinKey);
      if (key && !row.changed && row.prVerified && !blockedPrKeys.has(joinKey)) addKeyGoalLinks(meta, [key]);
      if (row.changed) {
        addSimpleGap("desk", "conflict", row.ref, "PR desk head differs from GitHub head; review evidence is not merged.");
      }
    }
  }
  const rawKeeperPrs: RawKeeperPr[] = [];
  if (keeperRead.state) {
    for (const pr of keeperRead.state.prs) {
      const joinKey = prJoinKey(pr.ref, project);
      if (joinKey === null) continue;
      const explicitChatIds = [...new Set([
        pr.chatId, pr.selected?.chatId ?? null, pr.pending?.chatId ?? null, pr.creation?.confirmedChatId ?? null,
        ...pr.retiredChatIds,
      ].filter((value): value is string => typeof value === "string" && value.length > 0))].sort().slice(0, 64);
      rawKeeperPrs.push({
        ref: pr.ref, chatId: pr.chatId, chatIds: [], admitted: pr.admitted, active: pr.active, handedAt: pr.handedAt,
        undelivered: pr.undelivered, deskHanded: pr.deskHanded, trouble: pr.trouble, started: pr.started,
        startFailures: pr.startFailures, startUnconfirmed: pr.startUnconfirmed, refusals: pr.refusals,
        lookupUnknownSince: pr.lookupUnknownSince, retiredChatIds: pr.retiredChatIds, creation: pr.creation,
        ownerAsk: pr.ownerAsk, pending: pr.pending, selected: pr.selected, joinKey, explicitChatIds,
      });
    }
  }
  const chatsById = new Map<string, LiveDashboardChat>();
  const chatsByGoal = new Map<string, Set<string>>();
  const prChats = new Map<string, Set<string>>();
  for (const { chat, epicKeys } of rawChats) {
    const directGoalIds = new Set<string>();
    for (const key of chat.issueKeys) for (const goalId of goalIdsByKey.get(key) ?? []) directGoalIds.add(goalId);
    const joinKeys = chat.prRefs.map((ref) => prJoinKey(ref, project)).filter((key): key is string => key !== null);
    for (const joinKey of joinKeys) {
      const meta = prMeta.get(joinKey);
      if (meta) for (const goalId of meta.goalIds) directGoalIds.add(goalId);
    }
    const goalIds = [...directGoalIds].sort();
    if (goalIds.length > 64) addSimpleGap("chats", "truncated", chat.id, "Chat goal links exceeded the bounded limit.");
    chat.goalIds = goalIds.slice(0, 64);
    const goalScopes = chat.goalIds.map((goalId) => goalsById.get(goalId)).filter((goal): goal is LiveDashboardGoal => goal !== undefined);
    const epicCandidates = new Set<string>(epicKeys);
    for (const key of chat.issueKeys) {
      for (const goalId of goalIdsByKey.get(key) ?? []) {
        const goal = goalsById.get(goalId);
        if (goal?.scope.epic) epicCandidates.add(goal.scope.epic);
      }
    }
    for (const goal of goalScopes) if (goal.scope.epic) epicCandidates.add(goal.scope.epic);
    let epic: string | null = null;
    if (epicCandidates.size === 1) epic = [...epicCandidates][0]!;
    else if (epicCandidates.size > 1) addSimpleGap("chats", "conflict", chat.id, "Chat scope labels disagree on the epic; the epic is unknown.");
    const workstream = chat.desk ?? (() => {
      const values = new Set(goalScopes.map((goal) => goal.scope.workstream).filter((value): value is string => value !== null));
      return values.size === 1 ? [...values][0]! : null;
    })();
    const projectKey = chat.issueKeys.length > 0 || goalScopes.some((goal) => goal.scope.projectKey === project.key) ? project.key : null;
    chat.scope = { projectKey, workstream, epic };
    chatsById.set(chat.id, chat);
    for (const goalId of chat.goalIds) {
      const set = chatsByGoal.get(goalId) ?? new Set<string>();
      set.add(chat.id);
      chatsByGoal.set(goalId, set);
    }
    for (const joinKey of joinKeys) {
      const set = prChats.get(joinKey) ?? new Set<string>();
      set.add(chat.id);
      prChats.set(joinKey, set);
    }
    if (chat.createdAt === null && chat.updatedAt === null && chat.archivedAt === null && chat.lastUserMessageAt === null) {
      addSimpleGap("chats", "missing_metadata", chat.id, "Chat has no exact source timestamp; no chat events were created.");
    }
    if (chatReading.malformed && chatReading.malformed > 0) {
      // One source-level gap, bounded, never one per malformed native record.
    }
  }
  if (chatReading.malformed && chatReading.malformed > 0) addSimpleGap("chats", "missing_metadata", null, `${chatReading.malformed} native chat(s) had no usable identity and were omitted.`);
  if (chatReading.truncated) addSimpleGap("chats", "truncated", null, "The chat directory exceeded the bounded limit.");

  const chatIdsForGoals = (goalIds: readonly string[]): string[] => {
    const set = new Set<string>();
    for (const goalId of goalIds) for (const chatId of chatsByGoal.get(goalId) ?? []) set.add(chatId);
    return [...set].sort();
  };
  const linksFor = (input: { issueKeys?: readonly string[]; prRef?: string | null; explicitChatIds?: readonly string[]; goalKeys?: readonly string[] }) => {
    const keys = new Set<string>();
    const joinKey = input.prRef ? prJoinKey(input.prRef, project) : null;
    const prBlocked = joinKey !== null && blockedPrKeys.has(joinKey);
    if (!prBlocked) {
      for (const key of [...(input.issueKeys ?? []), ...(input.goalKeys ?? [])]) {
        const canonical = canonicalKeyForGoal(key);
        if (canonical) keys.add(canonical);
      }
    }
    const meta = joinKey && !prBlocked ? prMeta.get(joinKey) : undefined;
    if (meta) {
      for (const key of meta.issueKeys) keys.add(key);
      for (const chatId of meta.chatIds) if (input.explicitChatIds?.includes(chatId)) { /* no-op, kept for clarity */ }
    }
    const goalIds = new Set<string>();
    for (const key of keys) for (const goalId of goalIdsByKey.get(key) ?? []) goalIds.add(goalId);
    if (meta) for (const goalId of meta.goalIds) goalIds.add(goalId);
    const explicitChats = (input.explicitChatIds ?? []).filter((id) => typeof id === "string" && id.length > 0);
    for (const chatId of explicitChats) {
      const chat = chatsById.get(chatId);
      if (chat) for (const goalId of chat.goalIds) goalIds.add(goalId);
    }
    const goals = [...goalIds].sort();
    const chats = new Set<string>(explicitChats);
    for (const goalId of goals) for (const chatId of chatsByGoal.get(goalId) ?? []) chats.add(chatId);
    for (const chatId of prChats.get(joinKey ?? "") ?? []) chats.add(chatId);
    const sortedChats = [...chats].sort();
    if (goals.length > 64) addSimpleGap("issues", "truncated", input.prRef ?? null, "Linked goals exceeded the bounded limit.");
    if (sortedChats.length > 64) addSimpleGap("chats", "truncated", input.prRef ?? null, "Linked chats exceeded the bounded limit.");
    const linkedGoals = goals.slice(0, 64).map((goalId) => goalsById.get(goalId)).filter((goal): goal is LiveDashboardGoal => goal !== undefined);
    const projectKeys = new Set(linkedGoals.map((goal) => goal.scope.projectKey).filter((value): value is string => value !== null));
    const workstreams = new Set(linkedGoals.map((goal) => goal.scope.workstream).filter((value): value is string => value !== null));
    const epics = new Set(linkedGoals.map((goal) => goal.scope.epic).filter((value): value is string => value !== null));
    const scope: DashboardScope = {
      projectKey: projectKeys.size ? project.key : null,
      workstream: workstreams.size === 1 ? [...workstreams][0]! : null,
      epic: epics.size === 1 ? [...epics][0]! : null,
    };
    return {
      issueKeys: [...keys].sort().slice(0, 64),
      goalIds: goals.slice(0, 64),
      goalId: goals[0] ?? null,
      chatIds: sortedChats.slice(0, 64),
      chatId: explicitChats[0] ?? sortedChats[0] ?? null,
      scope,
      joinKey,
    };
  };

  // Finalize chats are already in rawChats objects (chatsById), with goalIds/scope.
  const finalChats: LiveDashboardChat[] = [...chatsById.values()].sort((left, right) => {
    const leftTime = left.updatedAt ? Date.parse(left.updatedAt) : 0, rightTime = right.updatedAt ? Date.parse(right.updatedAt) : 0;
    return rightTime - leftTime || left.id.localeCompare(right.id);
  }).slice(0, LIVE_DASHBOARD_MAX_CHATS);
  let chatsTruncated = rawChats.length > LIVE_DASHBOARD_MAX_CHATS || chatReading.truncated;
  if (rawChats.length > LIVE_DASHBOARD_MAX_CHATS) addSimpleGap("chats", "truncated", "chats", "Chat records exceeded the bounded limit.");

  // Finalize delivery items.
  const finalDeliveryItems: LiveDashboardDeliveryItem[] = rawDeliveryItems.slice(0, MAX_DELIVERY_ITEMS).map((raw) => {
    const links = linksFor({ issueKeys: blockedPrKeys.has(raw.joinKey) ? [] : raw.issueKeys, prRef: raw.ref });
    return {
      id: raw.id, ref: raw.ref, title: raw.title, state: raw.state, scope: links.scope,
      goalId: links.goalId, goalIds: links.goalIds, chatId: links.chatId, chatIds: links.chatIds, issueKeys: links.issueKeys,
      openedAt: raw.openedAt, merged: raw.merged, qualified: raw.qualified, released: raw.released, deployed: raw.deployed,
    };
  });
  const finalDeliveryRecords: LiveDashboardDeliveryRecord[] = rawDeliveryRecords.map(({ sourceId: _sourceId, ...record }) => {
    const links = linksFor({ issueKeys: record.issueKeys });
    const hasRecordScope = record.scope.projectKey !== null || record.scope.workstream !== null || record.scope.epic !== null;
    return {
      ...record,
      scope: hasRecordScope ? record.scope : links.scope,
      goalId: links.goalId,
      goalIds: links.goalIds,
      chatId: links.chatId,
      chatIds: links.chatIds,
      issueKeys: links.issueKeys.length > 0 ? links.issueKeys : record.issueKeys,
    };
  });
  const deliveryTruncated = rawDeliveryItems.length > MAX_DELIVERY_ITEMS || gitStateDraft.coverage.truncated;
  if (deliveryTruncated && !gaps.some((gap) => gap.source === "git" && gap.kind === "truncated")) addSimpleGap("git", "truncated", "delivery", "Delivery history exceeded the bounded limit.");

  // Finalize review items.
  const finalReviewItems: LiveDashboardReviewRecord[] = rawReviewItems.map((raw) => {
    const ref = raw.ref;
    const links = linksFor({ issueKeys: raw.suppressOwnKeys ? [] : raw.issueKeys, prRef: raw.suppressPrLink ? null : ref });
    return {
      id: raw.id, ref, title: raw.title, status: raw.status, draft: raw.draft, scope: links.scope,
      findings: raw.findings, fixes: raw.fixes, goalId: links.goalId, goalIds: links.goalIds, chatId: links.chatId, chatIds: links.chatIds,
      issueKeys: links.issueKeys,
    };
  }).sort((left, right) => left.ref.localeCompare(right.ref)).slice(0, MAX_REVIEW_ITEMS);
  if (finalReviewItems.length < rawReviewItems.length) reviewTruncated = true;

  // Finalize desk rows and decisions.
  const finalDeskRows: LiveDashboardDeskRow[] = [];
  for (const raw of rawDeskRows) {
    const links = raw.prVerified
      ? linksFor({ issueKeys: raw.key && !raw.changed ? [raw.key] : [], prRef: raw.ref })
      : linksFor({});
    const scope = raw.prVerified && links.scope.projectKey === null ? { ...links.scope, projectKey: project.key } : links.scope;
    const { joinKey: _joinKey, ...rowFields } = raw;
    finalDeskRows.push({ ...rowFields, scope, goalId: links.goalId, goalIds: links.goalIds, chatId: links.chatId, chatIds: links.chatIds });
  }
  const finalDesk = {
    available: deskSnapshot !== null,
    asOf: deskStatus.asOf,
    stale: deskStatus.stale,
    alertsAvailable: deskSnapshot?.alertsAvailable ?? false,
    rows: finalDeskRows,
  };

  // Finalize keeper PRs.
  const finalKeeperPrs: LiveDashboardKeeperPr[] = [];
  for (const raw of rawKeeperPrs.slice(0, MAX_KEEPER_PRS)) {
    const links = linksFor({ prRef: raw.ref, explicitChatIds: raw.explicitChatIds });
    const issueKeys = links.issueKeys;
    finalKeeperPrs.push({
      id: boundedId("row", ["keeper", raw.ref]), ref: raw.ref, scope: links.scope,
      chatId: raw.chatId,
      chatIds: [...new Set([...links.chatIds, ...raw.explicitChatIds])].sort().slice(0, 64),
      goalId: links.goalId, goalIds: links.goalIds, issueKeys,
      admitted: raw.admitted, active: raw.active, handedAt: raw.handedAt, undelivered: raw.undelivered, deskHanded: raw.deskHanded,
      trouble: raw.trouble, started: raw.started, startFailures: raw.startFailures, startUnconfirmed: raw.startUnconfirmed, refusals: raw.refusals,
      lookupUnknownSince: raw.lookupUnknownSince, retiredChatIds: raw.retiredChatIds, creation: raw.creation,
      ownerAsk: raw.ownerAsk, pending: raw.pending, selected: raw.selected,
    });
  }
  const keeperTruncated = rawKeeperPrs.length > MAX_KEEPER_PRS || (keeperRead.state?.truncated ?? false);
  if (keeperRead.state?.truncated && keeperRead.state.truncated) addSimpleGap("keeper", "truncated", null, "Keeper state exceeded the bounded PR limit.");
  if (keeperRead.detailGaps) for (const gap of keeperRead.detailGaps) if (!gaps.some((existing) => JSON.stringify(existing) === JSON.stringify(gap))) addGap(gap);

  // Finalize goals with chat and PR links.
  const goalPrRefs = new Map<string, Set<string>>();
  for (const item of finalDeliveryItems) for (const goalId of item.goalIds) { const set = goalPrRefs.get(goalId) ?? new Set(); set.add(item.ref); goalPrRefs.set(goalId, set); }
  for (const item of finalReviewItems) for (const goalId of item.goalIds) { const set = goalPrRefs.get(goalId) ?? new Set(); set.add(item.ref); goalPrRefs.set(goalId, set); }
  for (const row of finalDeskRows) for (const goalId of row.goalIds) { const set = goalPrRefs.get(goalId) ?? new Set(); set.add(row.ref); goalPrRefs.set(goalId, set); }
  for (const pr of finalKeeperPrs) for (const goalId of pr.goalIds) { const set = goalPrRefs.get(goalId) ?? new Set(); set.add(pr.ref); goalPrRefs.set(goalId, set); }
  for (const chat of finalChats) for (const ref of chat.prRefs) for (const goalId of chat.goalIds) { const set = goalPrRefs.get(goalId) ?? new Set(); set.add(ref); goalPrRefs.set(goalId, set); }
  const finalGoals: LiveDashboardGoal[] = [];
  for (const goal of rawGoals.values()) {
    const chatIds = [...(chatsByGoal.get(goal.id) ?? [])].sort();
    const prRefs = [...(goalPrRefs.get(goal.id) ?? [])].sort();
    if (chatIds.length > 128) addSimpleGap("issues", "truncated", goal.id, "Goal chat links exceeded the bounded limit.");
    if (prRefs.length > 128) addSimpleGap("issues", "truncated", goal.id, "Goal PR links exceeded the bounded limit.");
    finalGoals.push({ ...goal, chatIds: chatIds.slice(0, 128), prRefs: prRefs.slice(0, 128) });
  }
  finalGoals.sort((left, right) => left.id.localeCompare(right.id));
  const finalGoalsBounded = finalGoals.slice(0, LIVE_DASHBOARD_MAX_GOALS);
  if (finalGoals.length > LIVE_DASHBOARD_MAX_GOALS) { goalsTruncated = true; addSimpleGap("issues", "truncated", "goals", "Goal records exceeded the bounded limit."); }
  if (goalsTruncated && !gaps.some((gap) => gap.kind === "truncated" && (gap.subject === "goals" || gap.subject === "sources"))) addSimpleGap("issues", "truncated", "goals", "Goal records exceeded the bounded limit.");

  // Re-link chats with final PR/goal state (raw chat objects were mutated in place).
  // Finalize recorded and desk/Keeper decisions with stable source confidence.
  const issueStateDraft = computeIssueState({
    issueSuccess, issuePartial, issueInvalidConflict, issueStale, issueFailureKinds, observed: issueObservedAt,
    truncated: issueSourceTruncated, catalogInvalid, catalogNoSources, hadRelevantSources: chosenSources.some((source) => source.kind === "plan" || source.kind === "jira" || source.kind === "decisions"),
    goalsTruncated,
  });
  const chatDraft = computeChatState(chatReading, checkedAt);
  const desksState = sourceState("desk", deskStatus, checkedAt);
  const keeperState = sourceState("keeper", computeKeeperState(keeperRead), checkedAt);
  const usageState = sourceState("usage", usageOutcome.state, checkedAt);
  const usageGaps = usageOutcome.state.coverage.gaps;
  for (const gap of usageGaps) addSimpleGap("usage", "partial", "usage", gap.reason, gap.from, gap.to);
  const reviewState = sourceState("review", reviewStateDraft, checkedAt);
  const gitDraft = combineGitState(gitStateDraft, configuredDelivery, deliveryFailureKinds, deliveryPartial, deliveryObservedAt, deliverySourceTruncated);
  const gitState = sourceState("git", gitDraft, checkedAt);
  const finalIssueState = sourceState("issues", issueStateDraft, checkedAt);
  const finalChatState = sourceState("chats", chatDraft, checkedAt);
  const sourceOrder: LiveDashboardSourceId[] = ["issues", "chats", "usage", "git", "review", "desk", "keeper"];
  const statesById: Record<string, LiveDashboardSourceState> = {
    issues: finalIssueState, chats: finalChatState, usage: usageState, git: gitState, review: reviewState, desk: desksState, keeper: keeperState,
  };
  for (const id of sourceOrder) {
    const state = statesById[id]!;
    if ((state.status === "absent" || state.status === "invalid" || state.status === "unavailable" || state.status === "partial" || state.status === "stale") && state.detail) {
      // Specific gaps were generally added during reading; add one only when a source state has none yet.
      const hasGap = gaps.some((gap) => gap.source === id);
      if (!hasGap) addSimpleGap(id, state.status, null, state.detail);
    }
  }

  const issueState = finalIssueState;
  const finalRecordDecisions = rawDecisions.map((raw) => finalizeDecision(raw, linksFor({ goalKeys: raw.goalKeys, prRef: raw.prRef, explicitChatIds: raw.explicitChatIds }), raw.confidence));

  // Build decision list with final links for Keeper (using linksFor was already done above) and stable sort.
  const finalDecisions = collectDecisions(finalRecordDecisions, rawDeskRows, finalKeeperPrs, linksFor, deskStatus, keeperState.confidence, project)
    .slice(0, LIVE_DASHBOARD_MAX_DECISIONS);
  const rawDecisionCount = rawDecisions.length + rawDeskRows.filter((row) => !row.changed).reduce((sum, row) => sum + Number(row.takeover) + Number(row.reviewExhausted) + Number(row.correctionExhausted), 0) + finalKeeperPrs.filter((pr) => pr.ownerAsk).length;
  const decisionsTruncated = rawDecisionCount > LIVE_DASHBOARD_MAX_DECISIONS;
  if (decisionsTruncated) addSimpleGap("issues", "truncated", "decisions", "Decisions exceeded the bounded limit.");

  // ---- Usage-derived effort and role events. ----
  const roleEvents: LiveDashboardEvent[] = [];
  for (const role of usageOutcome.roleEvents) {
    const atMs = Date.parse(role.at);
    if (atMs < windowFromMs || atMs >= windowToMs) continue;
    const goalIdsSet = new Set<string>();
    for (const key of role.goalKeys) for (const goalId of goalIdsByKey.get(canonicalKeyForGoal(key) ?? "") ?? []) goalIdsSet.add(goalId);
    const goalIds = [...goalIdsSet].sort();
    roleEvents.push(finalizeEvent({
      source: "usage", kind: "role", type: "role.active", at: role.at, revision: null,
      subject: { kind: "role", id: role.roleKey }, title: `Role ${role.roleLabel} active`,
      detail: role.activeSeconds === null ? `${role.tokens} tokens · ${role.requests} requests` : `${role.activeSeconds}s active · ${role.tokens} tokens · ${role.requests} requests`,
      confidence: usageState.confidence, goalIds, chatIds: chatIdsForGoals(goalIds).slice(0, 64),
      scope: {
        projectKey: goalIds.length ? project.key : role.projectKey,
        workstream: role.workstream, epic: role.epic,
      },
      discriminator: role.key,
    }));
  }

  // ---- Event generation from final linked entities. ----
  const events: LiveDashboardEvent[] = [];
  for (const raw of issueRawEvents) {
    const goalIds = linksFor({ issueKeys: [raw.key] }).goalIds;
    events.push(finalizeEvent({
      source: "issues", kind: "work", type: "issue.updated", at: raw.at, revision: raw.revision,
      subject: { kind: "issue", id: raw.key }, title: `Issue updated: ${raw.key}`, detail: raw.status,
      confidence: issueState.confidence, goalIds, chatIds: chatIdsForGoals(goalIds), scope: goalScopeForGoalIds(goalIds, goalsById, project, raw.key),
    }));
  }
  for (const raw of planRawEvents) {
    const links = linksFor({ goalKeys: [] });
    const scope = goalsById.get(raw.goalId)?.scope ?? { projectKey: project.key, workstream: null, epic: null };
    events.push(finalizeEvent({
      source: "issues", kind: "work", type: "plan.revised", at: raw.at, revision: raw.revision,
      subject: { kind: "goal", id: raw.goalId }, title: `Plan revised: ${raw.title}`, detail: null,
      confidence: issueState.confidence, goalIds: [raw.goalId], chatIds: chatIdsForGoals([raw.goalId]), scope,
    }));
    void links;
  }
  for (const raw of historyRawEvents) {
    events.push(finalizeEvent({
      source: "issues", kind: "work", type: "jira.capture_observed", at: raw.at, revision: raw.revision,
      subject: { kind: "record", id: raw.sourceId }, title: "Jira capture observed", detail: null,
      confidence: issueState.confidence, goalIds: [], chatIds: [], scope: { projectKey: project.key, workstream: null, epic: null },
    }));
  }
  for (const chat of finalChats) {
    const confidence = finalChatState.confidence;
    const chatScope = chat.scope;
    const links = { goalIds: chat.goalIds, chatIds: [chat.id] };
    const addChatEvent = (type: string, at: string | null) => {
      if (!at) return;
      events.push(finalizeEvent({
        source: "chats", kind: "chat", type, at, revision: null, subject: { kind: "chat", id: chat.id },
        title: `Chat ${type === "chat.created" ? "created" : type === "chat.archived" ? "archived" : type === "chat.message" ? "updated" : "updated"}: ${chat.title ?? chat.id}`,
        detail: null, confidence, goalIds: links.goalIds, chatIds: links.chatIds, scope: chatScope,
      }));
    };
    addChatEvent("chat.created", chat.createdAt);
    addChatEvent("chat.message", chat.lastUserMessageAt);
    const distinct = new Set([chat.createdAt, chat.lastUserMessageAt, chat.archivedAt]);
    if (chat.updatedAt && !distinct.has(chat.updatedAt)) addChatEvent("chat.updated", chat.updatedAt);
    addChatEvent("chat.archived", chat.archivedAt);
  }
  const gitConfidence = gitState.confidence;
  for (const item of finalDeliveryItems) {
    if (item.openedAt) events.push(finalizeEvent({
      source: "git", kind: "delivery", type: "pr.opened", at: item.openedAt, revision: null, subject: { kind: "pr", id: item.ref },
      title: `PR opened: ${item.ref}`, detail: item.title, confidence: gitConfidence, goalIds: item.goalIds, chatIds: item.chatIds, scope: item.scope,
    }));
    if (item.merged.state === "merged" && item.merged.at) events.push(finalizeEvent({
      source: "git", kind: "delivery", type: "pr.merged", at: item.merged.at, revision: null, subject: { kind: "pr", id: item.ref },
      title: `PR merged: ${item.ref}`, detail: item.title, confidence: gitConfidence, goalIds: item.goalIds, chatIds: item.chatIds, scope: item.scope,
    }));
  }
  for (const raw of recordEventSeeds) {
    const final = rawDeliveryRecords.find((record) => record.id === raw.record.id && record.sourceId === raw.sourceId);
    if (!final) continue;
    const links = linksFor({ issueKeys: final.issueKeys });
    events.push(finalizeEvent({
      source: "git", kind: "delivery", type: "delivery.recorded", at: raw.at, revision: null,
      subject: { kind: "record", id: `${raw.sourceId}:${final.id}`.slice(0, 200) },
      title: `Delivery record: ${final.title}`, detail: raw.detail, confidence: gitConfidence,
      goalIds: links.goalIds, chatIds: links.chatIds, scope: links.scope,
    }));
  }
  if (reviewStateDraft.asOf) {
    const reviewConfidence = reviewState.confidence;
    for (const item of finalReviewItems) {
      events.push(finalizeEvent({
        source: "review", kind: "review", type: "review.observed", at: reviewStateDraft.asOf, revision: null,
        subject: { kind: "pr", id: item.ref }, title: `Review state: ${item.ref} · ${item.status ?? "unknown"}`,
        detail: `${item.findings.total} findings, ${item.findings.open} open, ${item.fixes} fixes`, confidence: reviewConfidence,
        goalIds: item.goalIds, chatIds: item.chatIds, scope: item.scope,
      }));
    }
  }
  const deskConfidence = desksState.confidence;
  for (const row of finalDeskRows) {
    if (row.changed) continue;
    for (const event of row.events) {
      const type = `desk.${event.label.toLowerCase().replace(/[^a-z0-9]+/g, "_").replace(/^_+|_+$/g, "").slice(0, 48)}`;
      events.push(finalizeEvent({
        source: "desk", kind: "desk", type, at: event.at, revision: row.head,
        subject: { kind: "pr", id: row.ref }, title: `${event.label}: ${row.ref}`, detail: null, confidence: deskConfidence,
        goalIds: row.goalIds, chatIds: row.chatIds, scope: row.scope,
      }));
    }
    if (row.completedAt) events.push(finalizeEvent({
      source: "desk", kind: "desk", type: "desk.review_completed", at: row.completedAt, revision: row.head,
      subject: { kind: "pr", id: row.ref }, title: `Review completed: ${row.ref}`, detail: null, confidence: deskConfidence,
      goalIds: row.goalIds, chatIds: row.chatIds, scope: row.scope,
    }));
  }
  const keeperAt = keeperRead.state?.stateTime ?? null;
  void keeperAt;
  for (const pr of finalKeeperPrs) {
    const base = {
      source: "keeper" as const, kind: "keeper" as const, confidence: keeperState.confidence,
      goalIds: pr.goalIds, chatIds: pr.chatIds, scope: pr.scope,
    };
    if (pr.handedAt) events.push(finalizeEvent({ ...base, type: "keeper.comments_handed", at: pr.handedAt, revision: null, subject: { kind: "pr", id: pr.ref }, title: `Comments handed over: ${pr.ref}`, detail: `${pr.active} active comment(s)` }));
    if (pr.ownerAsk) events.push(finalizeEvent({ ...base, type: "keeper.owner_asked", at: pr.ownerAsk.at, revision: null, subject: { kind: "pr", id: pr.ref }, title: `Owner asked: ${pr.ref}`, detail: `Keeper reason: ${pr.ownerAsk.reason}` }));
    if (pr.pending?.at) events.push(finalizeEvent({ ...base, type: "keeper.pending", at: pr.pending.at, revision: null, subject: { kind: "pr", id: pr.ref }, title: `Keeper message pending: ${pr.ref}`, detail: pr.pending.kind }));
    if (pr.pending?.unknownSince) events.push(finalizeEvent({ ...base, type: "keeper.delivery_unknown", at: pr.pending.unknownSince, revision: null, subject: { kind: "pr", id: pr.ref }, title: `Keeper delivery unknown: ${pr.ref}`, detail: pr.pending.kind }));
    if (pr.creation?.unresolvedSince) events.push(finalizeEvent({ ...base, type: "keeper.start_unresolved", at: pr.creation.unresolvedSince, revision: null, subject: { kind: "pr", id: pr.ref }, title: `Keeper start unresolved: ${pr.ref}`, detail: null }));
    if (pr.lookupUnknownSince) events.push(finalizeEvent({ ...base, type: "keeper.lookup_unknown", at: pr.lookupUnknownSince, revision: null, subject: { kind: "pr", id: pr.ref }, title: `Keeper chat lookup unknown: ${pr.ref}`, detail: null }));
  }
  if (keeperRead.state?.startedAt) events.push(finalizeEvent({
    source: "keeper", kind: "keeper", type: "keeper.started", at: keeperRead.state.startedAt, revision: null,
    subject: { kind: "keeper", id: "keeper" }, title: "PR keeper started", detail: keeperRead.state.lost ? "History before this start was lost" : null,
    confidence: keeperState.confidence, goalIds: [], chatIds: [], scope: { projectKey: null, workstream: null, epic: null },
  }));
  events.push(...roleEvents);

  // Event dedupe/window/bound before gaps are finalized so event conflicts stay visible.
  const boundedEvents = boundLiveDashboardEvents(events, window, LIVE_DASHBOARD_MAX_EVENTS);
  for (const conflictId of boundedEvents.conflicts) addSimpleGap("join", "conflict", conflictId, "Two events share an id with different content; one deterministic payload was kept.");
  const eventsTruncated = boundedEvents.truncated;
  if (eventsTruncated) addSimpleGap("join", "truncated", "events", "Events exceeded the bounded limit; the newest events were kept.");

  // Deduplicate gaps and bound them.
  const dedupedGaps = new Map<string, LiveDashboardGap>();
  for (const gap of gaps) {
    const full: LiveDashboardGap = { ...gap, id: liveDashboardGapId(gap) };
    if (!dedupedGaps.has(full.id)) dedupedGaps.set(full.id, full);
  }
  const sortedGaps = [...dedupedGaps.values()].sort((left, right) => left.source.localeCompare(right.source) || left.kind.localeCompare(right.kind) || (left.subject ?? "").localeCompare(right.subject ?? "") || left.id.localeCompare(right.id));
  const gapsTruncated = sortedGaps.length > LIVE_DASHBOARD_MAX_GAPS;
  const finalGaps = sortedGaps.slice(0, LIVE_DASHBOARD_MAX_GAPS);

  const finalKeeper = {
    available: keeperRead.state !== null,
    startedAt: keeperRead.state?.startedAt ?? null,
    lost: keeperRead.state?.lost ?? false,
    stateTime: keeperRead.state?.stateTime ?? null,
    truncated: keeperTruncated,
    prs: finalKeeperPrs,
  };

  const result: LiveDashboardRead = {
    schema: LIVE_DASHBOARD_SCHEMA,
    hostId: input.hostId,
    readAt: checkedAt,
    window,
    scope: { project: { key: project.key, organization: project.organization, site: project.site } },
    sources: sourceOrder.map((id) => statesById[id]!),
    goals: finalGoalsBounded,
    chats: finalChats,
    decisions: finalDecisions,
    events: boundedEvents.events,
    goalsTruncated,
    chatsTruncated,
    decisionsTruncated,
    eventsTruncated,
    gapsTruncated,
    gaps: finalGaps,
    delivery: { items: finalDeliveryItems, truncated: deliveryTruncated, records: finalDeliveryRecords },
    review: { asOf: reviewStateDraft.asOf, items: finalReviewItems, truncated: reviewTruncated },
    desk: finalDesk,
    keeper: finalKeeper,
    effort: usageOutcome.effort,
  };
  return liveDashboardReadSchema.parse(result);
}

// ---------------------------------------------------------------------------
// Helpers kept below for state and keeper file parsing.

function parsePrRefParts(ref: string): { owner: string | null; repo: string; number: string } | null {
  const match = /^(?:([A-Za-z0-9][A-Za-z0-9_.-]*)\/)?([A-Za-z0-9][A-Za-z0-9_.-]*)#([1-9]\d*)$/.exec(ref);
  if (!match) return null;
  return { owner: match[1] ? match[1].toLowerCase() : null, repo: match[2]!.toLowerCase(), number: match[3]! };
}

function prJoinKey(ref: string, project: ProjectIdentity): string | null {
  const parts = parsePrRefParts(ref);
  if (!parts) return null;
  const owner = parts.owner;
  if (owner && owner !== project.organization.toLowerCase()) return `full:${owner}/${parts.repo}#${parts.number}`;
  return `bare:${parts.repo}#${parts.number}`;
}

function canonicalSelectedIssueKey(key: string, project: ProjectIdentity, aliases: Map<string, string>): string | null {
  let current = key.trim().toUpperCase();
  for (let depth = 0; depth < 4; depth += 1) {
    const next = aliases.get(current);
    if (!next || next === current) break;
    current = next;
  }
  return ISSUE_KEY.test(current) && belongsToProject(current, project.key) ? current : null;
}
const issueKeyCanonical = canonicalSelectedIssueKey;

function buildUsageOutcome(data: UsageLedger, window: { from: string; to: string }, nowMs: number, addGap: (gap: GapInput) => void, projectKey: string) {
  const generated = instantTime(data.generated), newest = instantTime(data.newest), since = instantTime(data.since);
  const windowFrom = Date.parse(window.from), windowTo = Date.parse(window.to);
  const stale = generated !== null && (nowMs - Date.parse(generated) > LIVE_DASHBOARD_STALE_MS || Date.parse(generated) > nowMs + 300_000);
  const timed = data.active !== undefined;
  const gapsList: Array<{ from: string | null; to: string | null; reason: string }> = [];
  let complete = false;
  if (since !== null && generated !== null) {
    for (const [fromRaw, toRaw] of data.gaps) {
      const from = instantTime(fromRaw), to = instantTime(toRaw);
      if (from === null || to === null) continue;
      if (Date.parse(to) <= windowFrom || Date.parse(from) >= windowTo) continue;
      gapsList.push({ from, to, reason: "Usage ledger has a collection gap." });
    }
    const windowMissing = windowGaps(window, since, generated, "Usage ledger starts after the requested window.", "Usage ledger has not checked the rest of the requested window.");
    for (const gap of windowMissing) gapsList.push({ from: gap.from, to: gap.to, reason: gap.reason });
    complete = gapsList.length === 0 && !stale;
  }
  const partial = !timed || !complete;
  const coverageGaps = gapsList.slice(0, 64).map((gap) => coverageGap(gap.from, gap.to, gap.reason));
  const state = {
    status: stale ? "stale" as const : partial ? "partial" as const : "ready" as const,
    stale,
    partial,
    asOf: generated ?? newest,
    coverage: { basis: since !== null && generated !== null ? "history" as const : "snapshot" as const, from: since ?? generated, to: generated, complete, truncated: gapsList.length > 64, gaps: coverageGaps },
    detail: stale ? "Usage ledger is stale." : partial ? "Usage ledger coverage is incomplete or untimed." : null,
  };
  if (stale) addGap({ source: "usage", kind: "stale", subject: null, detail: "Usage ledger is stale.", from: null, to: null });
  for (const gap of gapsList.slice(0, 32)) addGap({ source: "usage", kind: "partial", subject: "usage", detail: gap.reason, from: gap.from, to: gap.to });
  if (!timed) addGap({ source: "usage", kind: "partial", subject: "role-time", detail: "The usage ledger has no recorded active seconds; role active time is unknown.", from: null, to: null });
  if (gapsList.length > 64) addGap({ source: "usage", kind: "truncated", subject: "usage", detail: "Usage coverage gaps exceeded the bounded list.", from: null, to: null });

  const roles = new Map<string, { key: string; label: string; active: number | null; tokens: number; requests: number; cost: number; unpriced: number }>();
  type EffortAcc = { tokens: number; activeSeconds: number | null; requests: number; cost: number; unpriced: number };
  const newAcc = (): EffortAcc => ({ tokens: 0, activeSeconds: timed ? 0 : null, requests: 0, cost: 0, unpriced: 0 });
  const addAcc = (acc: EffortAcc, tokens: number, activeSeconds: number | null, requests: number, cost: number, unpriced: number) => {
    acc.tokens += tokens; acc.requests += requests; acc.cost += cost; acc.unpriced += unpriced;
    if (acc.activeSeconds !== null && activeSeconds !== null) acc.activeSeconds += activeSeconds;
  };
  const workstreams = new Map<string, { name: string; kind: string }>();
  for (const entry of data.workstreams) workstreams.set(entry[0], { name: entry[1], kind: entry[2] });
  const attribution = new Map<"keeper" | "pr_desk" | "unattributed" | "other", EffortAcc>([
    ["keeper", newAcc()], ["pr_desk", newAcc()], ["unattributed", newAcc()], ["other", newAcc()],
  ]);
  const attributionKey = (roleRaw: string, session: UsageLedger["sessions"][number]): "keeper" | "pr_desk" | "unattributed" | "other" => {
    const role = roleRaw.trim().toLowerCase();
    const ws = session[5] ? workstreams.get(session[5]) : undefined;
    const wsLabel = (ws?.name ?? session[5] ?? "").trim().toLowerCase();
    const wsKind = (ws?.kind ?? "").trim().toLowerCase();
    if (role.includes("keeper") || wsLabel.includes("keeper")) return "keeper";
    if (role === "pr desk" || role.includes("pr desk") || role.includes("pr-desk") || role.includes("pr_desk") || role.includes("prdesk")
      || role === "rev" || role === "review" || role.includes("reviewer") || role.includes("pr review")
      || wsKind === "desk" || wsLabel.includes("pr desk") || wsLabel.includes("pr review") || wsLabel.includes("review desk")) return "pr_desk";
    const noRole = role.length === 0 || ["other", "unknown", "unattributed", "no role", "none", "-"].includes(role);
    const hasWork = Boolean(session[5] || session[6] || session[7]);
    if (noRole || !hasWork) return "unattributed";
    return "other";
  };
  const scopes = new Map<string, EffortAcc & { workstream: string | null; epic: string | null; ticket: string | null; activity: string | null; role: string }>();
  const series = new Map<number, EffortAcc>();
  const total = { activeSeconds: timed ? 0 : null as number | null, tokens: 0, requests: 0, cost: 0, unpricedTokens: 0 };
  const buckets = new Map<string, { key: string; roleKey: string; roleLabel: string; at: string; activeSeconds: number | null; tokens: number; requests: number; cost: number; unpriced: number; goalKeys: Set<string>; workstreams: Set<string>; epics: Set<string> }>();
  let bucketPruned = false;
  const MAX_BUCKETS = LIVE_DASHBOARD_MAX_EVENTS * 2;
  for (let index = 0; index < data.facts.length; index += 1) {
    const fact = data.facts[index]!;
    const session = data.sessions[fact[1]];
    if (!session) continue;
    const atMs = fact[0] * 3600_000;
    if (atMs < windowFrom || atMs >= windowTo) continue;
    const tokens = fact[3] + fact[4] + fact[5] + fact[6];
    const requests = fact[7], cost = fact[8], unpriced = fact[9];
    const roleRaw = session[8] || "OTHER";
    const role = roleOfRaw(roleRaw);
    const activeSeconds = timed ? data.active![index] ?? 0 : null;
    let roleAcc = roles.get(role.key);
    if (!roleAcc) { roleAcc = { key: role.key, label: role.label, active: timed ? 0 : null, tokens: 0, requests: 0, cost: 0, unpriced: 0 }; roles.set(role.key, roleAcc); }
    roleAcc.tokens += tokens; roleAcc.requests += requests; roleAcc.cost += cost; roleAcc.unpriced += unpriced;
    if (roleAcc.active !== null && activeSeconds !== null) roleAcc.active += activeSeconds;
    total.tokens += tokens; total.requests += requests; total.cost += cost; total.unpricedTokens += unpriced;
    if (total.activeSeconds !== null && activeSeconds !== null) total.activeSeconds += activeSeconds;
    addAcc(attribution.get(attributionKey(roleRaw, session))!, tokens, activeSeconds, requests, cost, unpriced);
    const scopeKey = [session[5] ?? "", session[6] ?? "", session[7] ?? "", session[4] ?? "", role.label].join("\u241f");
    let scopeAcc = scopes.get(scopeKey);
    if (!scopeAcc) {
      scopeAcc = { ...newAcc(), workstream: session[5] ?? null, epic: session[6] ?? null, ticket: session[7] ?? null, activity: session[4] ?? null, role: role.label };
      scopes.set(scopeKey, scopeAcc);
    }
    addAcc(scopeAcc, tokens, activeSeconds, requests, cost, unpriced);
    let seriesAcc = series.get(fact[0]);
    if (!seriesAcc) { seriesAcc = newAcc(); series.set(fact[0], seriesAcc); }
    addAcc(seriesAcc, tokens, activeSeconds, requests, cost, unpriced);
    const at = isoInstant(atMs);
    const bucketKey = `${at}|${role.key}`;
    let bucket = buckets.get(bucketKey);
    if (!bucket) {
      bucket = { key: bucketKey, roleKey: role.key, roleLabel: role.label, at, activeSeconds: timed ? 0 : null, tokens: 0, requests: 0, cost: 0, unpriced: 0, goalKeys: new Set(), workstreams: new Set(), epics: new Set() };
      buckets.set(bucketKey, bucket);
      if (buckets.size > MAX_BUCKETS) {
        const oldest = buckets.keys().next().value;
        if (oldest !== undefined) { buckets.delete(oldest); bucketPruned = true; }
      }
    }
    bucket.tokens += tokens; bucket.requests += requests; bucket.cost += cost; bucket.unpriced += unpriced;
    if (bucket.activeSeconds !== null && activeSeconds !== null) bucket.activeSeconds += activeSeconds;
    if (session[6]) bucket.goalKeys.add(session[6]);
    if (session[7]) bucket.goalKeys.add(session[7]);
    if (session[5]) bucket.workstreams.add(session[5]);
    if (session[6]) bucket.epics.add(session[6]);
  }
  const roleList = [...roles.values()].map((role): LiveDashboardEffortRole => ({
    role: role.label, activeSeconds: role.active, tokens: role.tokens, requests: role.requests, cost: role.cost, unpricedTokens: role.unpriced,
  })).sort((left, right) => {
    const leftActive = left.activeSeconds, rightActive = right.activeSeconds;
    if (leftActive !== rightActive) {
      if (leftActive === null) return 1;
      if (rightActive === null) return -1;
      return rightActive - leftActive;
    }
    return right.tokens - left.tokens || right.requests - left.requests || left.role.localeCompare(right.role);
  });
  const roleTruncated = roleList.length > LIVE_DASHBOARD_MAX_ROLES;
  if (roleTruncated) addGap({ source: "usage", kind: "truncated", subject: "roles", detail: "Role effort exceeded the bounded role list.", from: null, to: null });
  if (bucketPruned) addGap({ source: "usage", kind: "truncated", subject: "events", detail: "Role activity exceeded the bounded hourly event bucket limit.", from: null, to: null });
  const scopeList = [...scopes.values()].sort((left, right) => right.tokens - left.tokens || left.role.localeCompare(right.role) || (left.epic ?? "").localeCompare(right.epic ?? "") || (left.ticket ?? "").localeCompare(right.ticket ?? ""));
  const MAX_EFFORT_SCOPES = 2000;
  const scopesTruncated = scopeList.length > MAX_EFFORT_SCOPES;
  if (scopesTruncated) addGap({ source: "usage", kind: "truncated", subject: "scopes", detail: "Effort scopes exceeded the bounded list; totals still reconcile.", from: null, to: null });
  const effort: LiveDashboardRead["effort"] = {
    available: true, timed, roles: roleList.slice(0, LIVE_DASHBOARD_MAX_ROLES), totals: total,
    attribution: (["keeper", "pr_desk", "unattributed", "other"] as const).map((key) => {
      const entry = attribution.get(key)!;
      return { key, tokens: entry.tokens, activeSeconds: entry.activeSeconds, requests: entry.requests, cost: entry.cost, unpricedTokens: entry.unpriced };
    }),
    scopes: scopeList.slice(0, MAX_EFFORT_SCOPES).map((entry) => ({
      workstream: entry.workstream, epic: entry.epic, ticket: entry.ticket, activity: entry.activity, role: entry.role,
      tokens: entry.tokens, activeSeconds: entry.activeSeconds, requests: entry.requests, cost: entry.cost, unpricedTokens: entry.unpriced,
    })),
    scopesTruncated,
    series: [...series.entries()].sort(([a], [b]) => a - b).map(([hour, entry]) => ({
      at: isoInstant(hour * 3600_000), tokens: entry.tokens, activeSeconds: entry.activeSeconds,
      requests: entry.requests, cost: entry.cost, unpricedTokens: entry.unpriced,
    })),
  };
  return {
    state,
    effort,
    roleEvents: [...buckets.values()].map((bucket) => {
      const workstreams = [...bucket.workstreams], epics = [...bucket.epics];
      return {
        key: bucket.key, roleKey: bucket.roleKey, roleLabel: bucket.roleLabel, at: bucket.at,
        activeSeconds: bucket.activeSeconds, tokens: bucket.tokens, requests: bucket.requests, cost: bucket.cost, unpriced: bucket.unpriced,
        goalKeys: [...bucket.goalKeys], workstream: workstreams.length === 1 ? workstreams[0]! : null,
        epic: epics.length === 1 ? epics[0]! : null, projectKey: bucket.goalKeys.size ? projectKey : null,
      };
    }),
    roleTruncated,
  };
}

function computeIssueState(input: {
  issueSuccess: number; issuePartial: boolean; issueInvalidConflict: boolean; issueStale: boolean;
  issueFailureKinds: Set<string>; observed: string[]; truncated: boolean; catalogInvalid: boolean;
  catalogNoSources: boolean; hadRelevantSources: boolean; goalsTruncated: boolean;
}): SourceDraft {
  const failed = input.issueFailureKinds.size > 0;
  const invalidFailure = input.issueFailureKinds.has("invalid") || input.issueFailureKinds.has("conflict") || input.issueInvalidConflict || input.catalogInvalid;
  const availableSuccess = input.issueSuccess > 0;
  const asOfList = [...input.observed].filter((value) => instantTime(value) !== null).sort();
  const newest = asOfList.at(-1) ?? null, oldest = asOfList[0] ?? null;
  const coverage: LiveDashboardSourceCoverage = {
    basis: newest ? "snapshot" : "none", from: oldest, to: newest, complete: false,
    truncated: input.truncated || input.goalsTruncated, gaps: [],
  };
  if (!input.hadRelevantSources && !failed && !input.catalogInvalid && input.catalogNoSources) {
    return { status: "absent", stale: false, partial: false, asOf: null, coverage, detail: "No issue, plan or decision sources are configured on this host." };
  }
  if (!input.hadRelevantSources && !failed && !input.catalogInvalid) {
    return { status: "absent", stale: false, partial: false, asOf: null, coverage, detail: "No issue, plan or decision sources are configured on this host." };
  }
  if (input.catalogInvalid) {
    return { status: "invalid", stale: false, partial: true, asOf: newest, coverage, detail: "The configured source catalog is invalid or unreadable." };
  }
  if (!availableSuccess) {
    if (invalidFailure) return { status: "invalid", stale: false, partial: true, asOf: newest, coverage, detail: "Configured issue sources are invalid or conflict." };
    if (failed) return { status: "unavailable", stale: false, partial: false, asOf: newest, coverage, detail: "Configured issue sources are unavailable." };
    return { status: "absent", stale: false, partial: false, asOf: newest, coverage, detail: "No issue, plan or decision sources are configured on this host." };
  }
  if (input.issueInvalidConflict) return { status: "invalid", stale: false, partial: true, asOf: newest, coverage, detail: "Jira identity sources conflict at the same revision." };
  if (input.issueStale) return { status: "stale", stale: true, partial: input.issuePartial, asOf: newest, coverage, detail: "Jira observations are stale." };
  if (input.issuePartial || failed) return { status: "partial", stale: false, partial: true, asOf: newest, coverage, detail: "Some configured issue sources are partial or unreadable." };
  return { status: "ready", stale: false, partial: false, asOf: newest, coverage, detail: null };
}

function computeChatState(reading: LiveChatReading, checkedAt: string): SourceDraft {
  const truncated = reading.truncated;
  const partial = reading.status === "partial" || truncated;
  const asOf = reading.status === "ready" || reading.status === "partial" ? checkedAt : null;
  const coverage: LiveDashboardSourceCoverage = { basis: asOf ? "snapshot" : "none", from: asOf, to: asOf, complete: false, truncated, gaps: [] };
  const status: SourceDraft["status"] = reading.status === "ready" ? (truncated ? "partial" : "ready") : reading.status;
  return { status, stale: false, partial, asOf, coverage, detail: reading.detail };
}

function computeKeeperState(reading: KeeperReadingResult): SourceDraft {
  const asOf = reading.state?.stateTime ?? null;
  const coverage: LiveDashboardSourceCoverage = { basis: asOf ? "snapshot" : "none", from: asOf, to: asOf, complete: false, truncated: reading.state?.truncated ?? false, gaps: [] };
  if (reading.reading.status === "ready" || reading.reading.status === "partial") {
    return { status: reading.reading.status, stale: false, partial: reading.reading.status === "partial", asOf, coverage, detail: reading.reading.detail };
  }
  return {
    status: reading.reading.status === "absent" ? "absent" : reading.reading.status === "invalid" ? "invalid" : "unavailable",
    stale: false, partial: reading.reading.status === "invalid", asOf: null, coverage,
    detail: reading.reading.detail,
  };
}

function combineGitState(
  live: SourceDraft, configured: Array<{ source: ReadSourceSummary; read: SourceRead }>, failureKinds: Set<string>,
  partial: boolean, observed: string[], truncated: boolean,
): SourceDraft {
  const hasConfigured = configured.length > 0 || failureKinds.size > 0;
  const configuredAvailable = configured.length > 0;
  const liveAvailable = live.status === "ready" || live.status === "partial" || live.status === "stale";
  if (!liveAvailable && !configuredAvailable) {
    if (live.status === "invalid" || failureKinds.has("invalid") || failureKinds.has("conflict")) {
      return { status: "invalid", stale: false, partial: true, asOf: null, coverage: { basis: "none", from: null, to: null, complete: false, truncated: false, gaps: [] }, detail: "The delivery source is invalid or conflicts." };
    }
    if (live.status === "unavailable" || failureKinds.has("unavailable")) {
      return { status: "unavailable", stale: false, partial: false, asOf: null, coverage: { basis: "none", from: null, to: null, complete: false, truncated: false, gaps: [] }, detail: "The delivery source is unavailable." };
    }
    if (hasConfigured || live.status === "absent") {
      return { status: "absent", stale: false, partial: false, asOf: null, coverage: { basis: "none", from: null, to: null, complete: false, truncated: false, gaps: [] }, detail: live.detail ?? "No delivery history is present on this host." };
    }
    return { status: "absent", stale: false, partial: false, asOf: null, coverage: { basis: "none", from: null, to: null, complete: false, truncated: false, gaps: [] }, detail: "No delivery history is present on this host." };
  }
  const configuredObserved = observed.filter((value) => instantTime(value) !== null).sort();
  const obs = [...(live.asOf ? [live.asOf] : []), ...configuredObserved];
  const newest = obs.sort().at(-1) ?? null;
  const gapsObserved = [...(live.coverage.gaps ?? [])];
  const coverage: LiveDashboardSourceCoverage = {
    basis: live.coverage.basis !== "none" && liveAvailable ? live.coverage.basis : configuredAvailable ? "snapshot" : "none",
    from: liveAvailable ? live.coverage.from : configuredObserved[0] ?? null,
    to: liveAvailable ? live.coverage.to : configuredObserved.at(-1) ?? null,
    complete: liveAvailable && !hasConfigured ? live.coverage.complete : false,
    truncated: truncated || live.coverage.truncated,
    gaps: gapsObserved.slice(0, 64),
  };
  const stale = liveAvailable && live.stale;
  const isPartial = partial || failureKinds.size > 0 || truncated || (liveAvailable && live.partial) || (liveAvailable && configuredAvailable && configured.some(({ read }) => read.status === "partial"));
  if (stale) return { status: "stale", stale: true, partial: isPartial, asOf: newest, coverage, detail: "Delivery history is stale." };
  if ((live.status === "invalid" || failureKinds.has("invalid") || failureKinds.has("conflict")) && !configuredAvailable) {
    return { status: "invalid", stale: false, partial: true, asOf: newest, coverage, detail: "The delivery source is invalid or conflicts." };
  }
  if (isPartial || (hasConfigured && !configuredAvailable) || (configuredAvailable && !liveAvailable)) {
    return { status: "partial", stale: false, partial: true, asOf: newest, coverage, detail: "Some delivery sources are partial or unavailable." };
  }
  return { status: "ready", stale: false, partial: false, asOf: newest, coverage, detail: null };
}

function deskStateConfidence(draft: SourceDraft): LiveDashboardEvent["confidence"] {
  return draft.status === "ready" ? "confirmed" : draft.status === "partial" ? "partial" : draft.status === "stale" ? "stale" : "unknown";
}

function finalizeDecision(raw: RawDecision, links: { issueKeys: string[]; goalIds: string[]; goalId: string | null; chatIds: string[]; chatId: string | null }, confidence: LiveDashboardEvent["confidence"]): LiveDashboardDecision {
  return {
    id: raw.id, source: raw.source, kind: raw.kind, title: raw.title, detail: raw.detail, state: raw.state, owner: raw.owner,
    sourceTime: raw.sourceTime, sourceRevision: raw.sourceRevision, deadlineAt: raw.deadlineAt, confidence,
    goalId: links.goalId,
    goalIds: links.goalIds, chatId: raw.explicitChatIds[0] ?? links.chatId, chatIds: links.chatIds,
    issueKeys: links.issueKeys, prRef: raw.prRef,
  };
}

function collectDecisions(
  recorded: LiveDashboardDecision[],
  deskRows: RawDeskRow[],
  keeperPrs: LiveDashboardKeeperPr[],
  linksForFn: (input: { issueKeys?: readonly string[]; prRef?: string | null; explicitChatIds?: readonly string[]; goalKeys?: readonly string[] }) => { issueKeys: string[]; goalIds: string[]; goalId: string | null; chatIds: string[]; chatId: string | null },
  deskStatus: SourceDraft,
  keeperConfidence: LiveDashboardDecision["confidence"],
  _project: ProjectIdentity,
): LiveDashboardDecision[] {
  const all: LiveDashboardDecision[] = [...recorded];
  const deskConfidence = deskStateConfidence(deskStatus);
  for (const raw of deskRows) {
    if (raw.changed) continue;
    const links = raw.prVerified ? linksForFn({ issueKeys: raw.key ? [raw.key] : [], prRef: raw.ref }) : linksForFn({});
    const mk = (kind: LiveDashboardDecision["kind"], title: string, detail: string, at: string | null, identityAt: string | null) => {
      all.push({
        // Snapshot fallback time never enters the id: a desk decision without its own
        // since time keeps one stable identity across reads.
        id: liveDashboardDecisionId({ source: "desk", kind, subject: raw.ref, at: identityAt, revision: raw.head }),
        source: "desk", kind, title, detail, state: "open", owner: null, sourceTime: at, sourceRevision: raw.head,
        deadlineAt: null, confidence: deskConfidence, goalId: links.goalId, goalIds: links.goalIds,
        chatId: links.chatId, chatIds: links.chatIds, issueKeys: links.issueKeys, prRef: raw.ref,
      });
    };
    if (raw.takeover) mk("desk_takeover", `Takeover needed: ${raw.ref}`, `PR ${raw.ref} awaits takeover${raw.stage ? ` · ${raw.stage}` : ""}`, raw.since ?? deskStatus.asOf, raw.since);
    if (raw.reviewExhausted) mk("desk_review_exhausted", `Review budget exhausted: ${raw.ref}`, raw.limit ? `Review budget ${raw.limit.spent ?? "?"}/${raw.limit.allowed ?? "?"}` : "Review budget exhausted", raw.limit?.at ?? raw.since ?? deskStatus.asOf, raw.limit?.at ?? raw.since);
    if (raw.correctionExhausted) mk("desk_correction_exhausted", `Correction budget exhausted: ${raw.ref}`, raw.attempts !== null ? `${raw.attempts} correction attempt(s)` : "Correction budget exhausted", raw.since ?? deskStatus.asOf, raw.since);
  }
  for (const pr of keeperPrs) {
    if (!pr.ownerAsk) continue;
    const ask = pr.ownerAsk;
    all.push({
      id: liveDashboardDecisionId({ source: "keeper", kind: "keeper_owner_ask", subject: pr.ref, at: ask.at, revision: null, discriminator: `${ask.reason}:${ask.covered}` }),
      source: "keeper", kind: "keeper_owner_ask", title: `Owner asked: ${pr.ref}`,
      detail: `Keeper reason: ${ask.reason}${ask.covered > 0 ? ` · ${ask.covered} covered` : ""}`,
      state: "open", owner: null, sourceTime: ask.at, sourceRevision: null, deadlineAt: null, confidence: keeperConfidence,
      goalId: pr.goalId, goalIds: pr.goalIds, chatId: pr.chatId ?? pr.chatIds[0] ?? null,
      chatIds: [...new Set([pr.chatId, ...pr.chatIds].filter((id): id is string => !!id))].sort().slice(0, 64),
      issueKeys: pr.issueKeys, prRef: pr.ref,
    });
  }
  // Deduplicate by id with a deterministic payload and stable order.
  const byId = new Map<string, LiveDashboardDecision>();
  for (const decision of all) {
    const existing = byId.get(decision.id);
    if (!existing || JSON.stringify(decision) < JSON.stringify(existing)) byId.set(decision.id, decision);
  }
  return [...byId.values()].sort((left, right) => {
    const stateRank = (state: LiveDashboardDecision["state"]) => state === "open" ? 0 : state === "unknown" ? 1 : 2;
    return stateRank(left.state) - stateRank(right.state) || (instantMs(right.sourceTime) ?? 0) - (instantMs(left.sourceTime) ?? 0) || left.id.localeCompare(right.id);
  });
}

function goalScopeForGoalIds(goalIds: readonly string[], goalsById: Map<string, LiveDashboardGoal>, project: ProjectIdentity, fallbackKey?: string): DashboardScope {
  const goals = goalIds.map((id) => goalsById.get(id)).filter((goal): goal is LiveDashboardGoal => goal !== undefined);
  const workstreams = new Set(goals.map((goal) => goal.scope.workstream).filter((value): value is string => value !== null));
  const epics = new Set(goals.map((goal) => goal.scope.epic).filter((value): value is string => value !== null));
  return {
    projectKey: goals.some((goal) => goal.scope.projectKey === project.key) || (fallbackKey !== undefined && belongsToProject(fallbackKey, project.key)) ? project.key : null,
    workstream: workstreams.size === 1 ? [...workstreams][0]! : null,
    epic: epics.size === 1 ? [...epics][0]! : null,
  };
}

function finalizeEvent(input: {
  source: LiveDashboardEvent["source"];
  kind: LiveDashboardEvent["kind"];
  type: string;
  at: string;
  revision: string | null;
  subject: LiveDashboardEvent["subject"];
  title: string;
  detail: string | null;
  confidence: LiveDashboardEvent["confidence"];
  goalIds: string[];
  chatIds: string[];
  scope: DashboardScope;
  discriminator?: string | null;
}): LiveDashboardEvent {
  const at = instantTime(input.at);
  if (at === null) throw new Error("Live dashboard event requires an exact timestamp.");
  const goalIds = [...new Set(input.goalIds)].sort().slice(0, 64);
  const chatIds = [...new Set(input.chatIds)].sort().slice(0, 64);
  const subjectId = input.subject.id.length <= 200 ? input.subject.id : `id_${liveDashboardGapId({ source: "issues", kind: "truncated", subject: input.subject.id, detail: "subject", from: null, to: null }).slice(4, 36)}`;
  const subject = { ...input.subject, id: subjectId };
  return {
    id: liveDashboardEventId({
      source: input.source, kind: input.kind, type: input.type, subject, at, revision: input.revision ?? null, discriminator: input.discriminator ?? null,
    }),
    kind: input.kind, type: input.type, at, source: input.source, revision: input.revision, subject,
    goalId: goalIds[0] ?? null, goalIds, chatId: chatIds[0] ?? null, chatIds,
    scope: input.scope, title: cleanText(input.title, 160) ?? input.type, detail: cleanText(input.detail, 240),
    confidence: input.confidence,
  };
}

// ---------------------------------------------------------------------------
// Keeper file reading.

type KeeperReadingResult = {
  reading: { status: "ready" | "partial" | "absent" | "invalid" | "unavailable"; detail: string | null };
  state: {
    startedAt: string | null;
    lost: boolean;
    stateTime: string | null;
    truncated: boolean;
    prs: LiveDashboardKeeperPr[];
  } | null;
  gaps: GapInput[];
  detailGaps: GapInput[];
};

const keeperRawStateSchema = z.object({
  lost: z.boolean().optional(),
  started_at: z.string(),
  prs: z.record(z.string(), z.unknown()).optional(),
});

async function readKeeperEvidence(deps: LiveDashboardDeps, nowMs: number): Promise<KeeperReadingResult> {
  void deps; void nowMs;
  const gaps: GapInput[] = [];
  const detailGaps: GapInput[] = [];
  const absent = (detail: string): KeeperReadingResult => ({ reading: { status: "absent", detail }, state: null, gaps, detailGaps });
  const invalid = (detail: string): KeeperReadingResult => ({ reading: { status: "invalid", detail }, state: null, gaps, detailGaps });
  const unavailable = (detail: string): KeeperReadingResult => ({ reading: { status: "unavailable", detail }, state: null, gaps, detailGaps });

  let configPath: string | null = null;
  const configRoot = process.env.KONTOR_CONFIG_DIR?.trim();
  if (configRoot) {
    if (!configRoot.startsWith("/")) return invalid("Keeper configuration folder is invalid.");
    configPath = `${configRoot.replace(/\/+$/, "")}/orchestration/pr-keeper.yml`;
  } else {
    try {
      const registry = await (deps.readWorkstreamRegistry ?? readWorkstreamRegistry)();
      if (registry.path) configPath = `${registry.path.slice(0, registry.path.lastIndexOf("/") + 1)}pr-keeper.yml`;
    } catch {
      return absent("Keeper configuration cannot be located on this host.");
    }
  }
  if (!configPath) return absent("Keeper configuration is not present on this host.");

  let configText: string;
  try { configText = await readReportFile(configPath, KEEPER_CONFIG_MAX_BYTES); }
  catch (error) {
    const code = error && typeof error === "object" && "code" in error ? String(error.code) : "";
    if (code === "ENOENT") return absent("Keeper configuration is not present on this host.");
    return unavailable("Keeper configuration is unreadable.");
  }
  let folder: string;
  try {
    const document = parseDocument(configText, { uniqueKeys: true, prettyErrors: false });
    if (document.errors.length || document.warnings.length) return invalid("Keeper configuration is invalid YAML.");
    const value = document.toJS({ maxAliasCount: 0 });
    if (typeof value !== "object" || value === null || Array.isArray(value)) return invalid("Keeper configuration is not a mapping.");
    const rawFolder = (value as Record<string, unknown>).folder;
    if (typeof rawFolder !== "string" || !rawFolder.trim() || rawFolder.includes("\u0000") || !rawFolder.trim().startsWith("/")) {
      return invalid("Keeper configuration has no absolute folder.");
    }
    folder = rawFolder.trim();
  } catch { return invalid("Keeper configuration is invalid."); }

  const statePath = `${folder.replace(/\/+$/, "")}/keeper.json`;
  let stateText: string;
  try { stateText = await readReportFile(statePath, KEEPER_STATE_MAX_BYTES); }
  catch (error) {
    const code = error && typeof error === "object" && "code" in error ? String(error.code) : "";
    if (code === "ENOENT") return absent("Keeper state file is absent.");
    return unavailable("Keeper state file is unreadable.");
  }
  let rawState: unknown;
  try { rawState = JSON.parse(stateText); }
  catch { return invalid("Keeper state is malformed JSON."); }
  const parsedState = keeperRawStateSchema.safeParse(rawState);
  if (!parsedState.success) return invalid("Keeper state has no valid structure.");
  const value = parsedState.data;
  const startedAt = instantTime(value.started_at);
  if (startedAt === null) return invalid("Keeper state has no exact start time.");
  const prs: LiveDashboardKeeperPr[] = [];
  let truncated = false;
  let malformedEntries = 0;
  let missingTimestamps = 0;
  const stateTimes: number[] = [Date.parse(startedAt)];
  const rawPrs = value.prs ?? {};
  const entries = Object.entries(rawPrs).sort(([left], [right]) => left.localeCompare(right));
  for (const [refRaw, rawPrRaw] of entries) {
    if (prs.length >= MAX_KEEPER_PRS) { truncated = true; break; }
    const ref = refRaw.trim();
    if (!PR_REF.test(ref) || ref.length > 200 || typeof rawPrRaw !== "object" || rawPrRaw === null || Array.isArray(rawPrRaw)) { malformedEntries += 1; continue; }
    const raw = rawPrRaw as Record<string, unknown>;
    const toStringOrNull = (v: unknown, max = 200) => typeof v === "string" ? safeId(cleanText(v, max), max) : null;
    const toInstantOrNull = (v: unknown) => { const x = instantTime(v); if (x !== null) stateTimes.push(Date.parse(x)); return x; };
    const toCount = (v: unknown) => typeof v === "number" && Number.isInteger(v) && v >= 0 ? v : 0;
    toInstantOrNull(raw.reminded_at);
    toInstantOrNull(raw.rest_since);
    const activeRaw = Array.isArray(raw.active) ? raw.active : [];
    let handedMs: number | null = null;
    for (const entry of activeRaw) {
      if (typeof entry !== "object" || entry === null || Array.isArray(entry)) continue;
      const at = instantTime((entry as Record<string, unknown>).handed_at);
      if (at !== null) handedMs = Math.max(handedMs ?? -Infinity, Date.parse(at));
    }
    const handedAt = handedMs === null ? null : isoInstant(handedMs);
    if (handedAt !== null) stateTimes.push(Date.parse(handedAt));
    if (activeRaw.length > 0 && handedAt === null) {
      detailGaps.push(keeperGap(ref, "missing_metadata", "Keeper active comment(s) have no exact handed-over timestamp; no handover event was created."));
    }
    const rawAsk = raw.owner_ask;
    let ownerAsk: LiveDashboardKeeperPr["ownerAsk"] = null;
    if (rawAsk && typeof rawAsk === "object" && !Array.isArray(rawAsk)) {
      const ask = rawAsk as Record<string, unknown>;
      const reasonRaw = typeof ask.reason === "string" ? ask.reason : "unknown";
      const reason = (["missing_answers", "no_ticket_key", "no_lead_chat", "chat_refuses", "start_failed", "start_unknown", "send_unknown", "lookup_unknown", "pull_incomplete", "endless_talk"] as const).includes(reasonRaw as never) ? reasonRaw as (typeof keeperAskReasonList)[number] : "unknown";
      const at = toInstantOrNull(ask.at);
      if (at === null) {
        missingTimestamps += 1;
        detailGaps.push(keeperGap(ref, "missing_metadata", "Keeper owner question has no exact timestamp."));
      } else {
        ownerAsk = {
          reason, at, covered: Array.isArray(ask.covered) ? ask.covered.length : 0,
          followActive: ask.follow_active === true, messageId: toStringOrNull(ask.message),
        };
      }
    }
    const rawPending = raw.pending;
    let pending: LiveDashboardKeeperPr["pending"] = null;
    if (rawPending && typeof rawPending === "object" && !Array.isArray(rawPending)) {
      const p = rawPending as Record<string, unknown>;
      const kind = p.kind === "handover" || p.kind === "reminder" || p.kind === "owner" ? p.kind : "unknown";
      pending = {
        id: toStringOrNull(p.id), chatId: toStringOrNull(p.chat), kind,
        at: toInstantOrNull(p.at), unknownSince: toInstantOrNull(p.unknown_since),
        attempted: typeof p.attempted === "boolean" ? p.attempted : true,
        refused: p.attempt_refused === true,
      };
      if (pending.at === null && pending.unknownSince === null) {
        missingTimestamps += 1;
        detailGaps.push(keeperGap(ref, "missing_metadata", "Pending keeper message has no exact timestamp; no event was created."));
      }
    }
    const rawCreation = raw.creation;
    let creation: LiveDashboardKeeperPr["creation"] = null;
    if (rawCreation && typeof rawCreation === "object" && !Array.isArray(rawCreation)) {
      const c = rawCreation as Record<string, unknown>;
      const unresolvedSince = toInstantOrNull(c.unresolved_since);
      creation = { confirmedChatId: toStringOrNull(c.confirmed), unresolved: c.unresolved === true, unresolvedSince };
      if (creation.unresolved && creation.unresolvedSince === null) {
        detailGaps.push(keeperGap(ref, "missing_metadata", "Keeper start is unresolved without an exact timestamp; no start event was created."));
      }
    }
    const selectedRaw = raw.selected;
    const selected = selectedRaw && typeof selectedRaw === "object" && !Array.isArray(selectedRaw)
      ? (() => {
        const s = selectedRaw as Record<string, unknown>;
        const chat = toStringOrNull(s.chat);
        return chat ? { chatId: chat, role: cleanText(s.role, 32) } : null;
      })()
      : null;
    const retiredRaw = Array.isArray(raw.retired) ? raw.retired : [];
    const retiredChatIds = [...new Set(retiredRaw.filter((v): v is string => typeof v === "string" && v.length > 0 && v.length <= 200))].sort().slice(0, 64);
    const lookupUnknownSince = toInstantOrNull(raw.lookup_unknown_since);
    const startUnconfirmed = raw.start_unconfirmed === true;
    if (startUnconfirmed) detailGaps.push(keeperGap(ref, "missing_metadata", "Keeper start outcome is unconfirmed and has no timestamp."));
    const trouble = typeof raw.trouble === "string" && raw.trouble.length > 0;
    if (trouble) detailGaps.push(keeperGap(ref, "partial", "Keeper reports trouble for this pull request; details are withheld."));
    prs.push({
      id: boundedId("row", ["keeper", ref]), ref, scope: { projectKey: null, workstream: null, epic: null },
      chatId: toStringOrNull(raw.chat), chatIds: [], goalId: null, goalIds: [], issueKeys: [],
      admitted: raw.admitted === true, active: activeRaw.length, handedAt, undelivered: Array.isArray(raw.undelivered) ? raw.undelivered.length : 0,
      deskHanded: toCount(raw.desk_handed), trouble, started: raw.started === true, startFailures: toCount(raw.start_failures),
      startUnconfirmed, refusals: toCount(raw.refusals), lookupUnknownSince, retiredChatIds, creation, ownerAsk, pending, selected,
    });
  }
  if (malformedEntries > 0) gaps.push({ source: "keeper", kind: "missing_metadata", subject: null, detail: `${malformedEntries} keeper PR entry(ies) had invalid references or shapes and were omitted.`, from: null, to: null });
  const lost = value.lost === true;
  if (lost) gaps.push({ source: "keeper", kind: "partial", subject: "keeper", detail: "Keeper state reports lost history; earlier evidence is unavailable.", from: null, to: startedAt ? startedAt : null });
  const status: KeeperReadingResult["reading"]["status"] = lost || malformedEntries > 0 || truncated ? "partial" : "ready";
  const detail = lost ? "Keeper state reports lost history; earlier evidence is unavailable." : truncated ? "Keeper state exceeded the bounded PR limit." : malformedEntries > 0 ? "Some keeper entries were omitted as invalid." : null;
  if (missingTimestamps > 0) {
    // Listed per subject above; a bounded aggregate gap keeps totals visible when many are missing.
    if (detailGaps.length > 128) detailGaps.splice(128);
  }
  const stateTime = isoInstant(Math.max(...stateTimes));
  return {
    reading: { status, detail },
    state: { startedAt, lost, stateTime, truncated, prs },
    gaps,
    detailGaps,
  };
}

const keeperAskReasonList = ["missing_answers", "no_ticket_key", "no_lead_chat", "chat_refuses", "start_failed", "start_unknown", "send_unknown", "lookup_unknown", "pull_incomplete", "endless_talk", "unknown"] as const;
type keeperAskReasonList = typeof keeperAskReasonList[number];

function keeperGap(subject: string, kind: GapInput["kind"], detail: string): GapInput {
  return { source: "keeper", kind, subject, detail, from: null, to: null };
}

// ---------------------------------------------------------------------------
// Plugin registration.

/** Register the bounded read-only dashboard RPC. It only observes and writes nothing. */
export function contributeLiveDashboard(server: Pick<PluginServerContext, "handle">, deps: LiveDashboardDeps = {}): () => void {
  const stop = new AbortController();
  const handler = async (rawInput: unknown, context: unknown) => {
    throwIfAborted(stop.signal);
    const input = liveDashboardQuerySchema.parse(rawInput);
    const expected = await abortable((deps.selfHostId ?? defaultSelfHostId)(context), stop.signal);
    throwIfAborted(stop.signal);
    if (input.hostId !== expected) throw new Error("Choose the current Paseo host.");
    return readLiveDashboardData(input, { ...deps, signal: stop.signal });
  };
  server.handle(readLiveDashboardRpc, handler as never);
  return () => { stop.abort(); };
}

async function defaultSelfHostId(context: unknown): Promise<string> {
  const paseo = (context as { paseo?: { hosts?: { list?: () => Promise<{ self?: { serverId?: string } }> } } } | undefined)?.paseo;
  const listed = await paseo?.hosts?.list?.();
  const id = listed?.self?.serverId;
  if (typeof id !== "string" || !id) throw new Error("The current Paseo host could not be identified.");
  return id;
}


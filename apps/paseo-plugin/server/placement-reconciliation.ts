import { createHash } from "node:crypto";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import type { PaseoApi } from "@getpaseo/client";
import { readConfig } from "./config";
import { parentBinding } from "./labels";
import { createCompleteScheduleReader, type CompleteScheduleReader } from "./paseo-host";
import {
  analyzeReconciliationPlacements,
  collectReconciliationEntries,
  type ReconciliationDirectoryEntry,
} from "./placement-session-inventory";
import {
  classifyConversationHistory,
  dryRunPlacementReconciliation,
  placementReconciliationReportSchema,
  planPlacementReconciliation,
  readPlacementReconciliation,
  unverifiedHistoryEvidence,
  type ConversationHistoryEvidence,
  type ConversationMessage,
  type PlacementReconciliationReport,
  type ReconciliationSchedule,
  type ReconciliationSession,
} from "../shared/placement-reconciliation";

const EPIC_LABEL_KEYS = ["epic", "jira.epic", "origin.epic", "asma.epic"] as const;
const TICKET_LABEL_KEYS = ["jira.issue", "task", "asma.task", "ticket", "kontor.ticket"] as const;
const KEY_TOKEN = /^[A-Z][A-Z0-9_]*-[1-9]\d*$/;
const HISTORY_LIMIT = 50;
const HISTORY_CONCURRENCY = 8;
const HISTORY_READ_TIMEOUT_MS = 5_000;

type RootResolution = {
  readonly rootKey: string | null;
  readonly rootKind: "epic" | "issue" | null;
  readonly conflictReason: string | null;
};

function readAliasGroup(labels: Readonly<Record<string, string>>, keys: readonly string[], kind: "epic" | "ticket"): { keys: string[]; problem: string | null } {
  const found = new Map<string, string[]>();
  for (const key of keys) {
    const raw = labels[key]?.trim();
    if (!raw) continue;
    const normalized = raw.toUpperCase();
    const source = `${key} label "${raw}"`;
    if (!KEY_TOKEN.test(normalized)) {
      return { keys: [], problem: `Malformed ${kind} label: ${source} is not an exact tracker key.` };
    }
    const values = found.get(normalized) ?? [];
    values.push(source);
    found.set(normalized, values);
  }
  if (found.size > 1) {
    return {
      keys: [...found.keys()],
      problem: `Conflicting ${kind} labels: ${[...found.values()].map((sources) => sources.join(" and ")).join("; ")}.`,
    };
  }
  return { keys: [...found.keys()], problem: null };
}

/**
 * Resolve a session's linked root from explicit tracker labels only, conservatively. All aliases of
 * one scope must agree; a malformed key or a session naming both an epic and a different ticket
 * stays a conflict instead of guessing which scope owns the work.
 */
export function resolveRootLink(entry: { readonly labels?: Readonly<Record<string, string>> }): RootResolution {
  const labels = entry.labels ?? {};
  const epic = readAliasGroup(labels, EPIC_LABEL_KEYS, "epic");
  if (epic.problem) return { rootKey: null, rootKind: null, conflictReason: epic.problem };
  const ticket = readAliasGroup(labels, TICKET_LABEL_KEYS, "ticket");
  if (ticket.problem) return { rootKey: null, rootKind: null, conflictReason: ticket.problem };
  const epicKey = epic.keys[0] ?? null;
  const ticketKey = ticket.keys[0] ?? null;
  if (epicKey && ticketKey && epicKey !== ticketKey) {
    return {
      rootKey: null, rootKind: null,
      conflictReason: `Labels name both epic ${epicKey} and ticket ${ticketKey}; the linked root is ambiguous until one scope is confirmed.`,
    };
  }
  if (epicKey) return { rootKey: epicKey, rootKind: "epic", conflictReason: null };
  if (ticketKey) return { rootKey: ticketKey, rootKind: "issue", conflictReason: null };
  return { rootKey: null, rootKind: null, conflictReason: null };
}

/** Convert one native directory row and the shared projection verdict into the dry-run input. */
export function reconciliationSessions(
  entries: readonly ReconciliationDirectoryEntry[],
  scheduleFor: (id: string) => ReconciliationSchedule = () => ({ status: "unknown", gap: "No complete schedule inventory was supplied." }),
): ReconciliationSession[] {
  const placements = analyzeReconciliationPlacements(entries).byId;
  const children = new Map<string, string[]>();
  const bindings = new Map<string, ReturnType<typeof parentBinding>>();
  for (const entry of entries) {
    const binding = parentBinding(entry);
    bindings.set(entry.id, binding);
    if (binding.status === "ok" && binding.parent) {
      const list = children.get(binding.parent) ?? [];
      list.push(entry.id);
      children.set(binding.parent, list);
    }
  }
  return entries.map((entry) => {
    const placement = placements.get(entry.id);
    const verdict: ReconciliationSession["placement"] = !placement || placement.uncertainReason !== null
      ? "uncertain"
      : placement.unmatchedReason !== null
        ? "unresolved"
        : "resolved";
    const root = resolveRootLink(entry);
    const waitingFor = entry.goal?.waitingFor;
    const binding = bindings.get(entry.id);
    return {
      id: entry.id,
      title: entry.title,
      status: entry.status,
      archivedAt: entry.archivedAt,
      createdAt: entry.createdAt,
      updatedAt: entry.updatedAt,
      lastUserMessageAt: entry.lastUserMessageAt ?? null,
      activeTurnStartedAt: entry.activeTurnStartedAt ?? null,
      attentionTimestamp: entry.attentionTimestamp ?? null,
      activeTurn: entry.activeTurn === true,
      pendingPermissionCount: entry.pendingPermissionCount,
      needsInput: entry.needsInput,
      requiresAttention: entry.requiresAttention,
      attentionReason: entry.attentionReason,
      backgroundWork: entry.backgroundWork,
      ...(entry.goal ? { goal: { question: entry.goal.question, ...(waitingFor ? { waitingFor } : {}) } } : {}),
      labels: entry.labels,
      parentAgentId: entry.parentAgentId,
      ...(binding?.status === "conflict" ? { parentBindingConflict: true } : {}),
      ...(children.get(entry.id)?.length ? { childSessionIds: children.get(entry.id) } : {}),
      workspaceId: entry.workspaceId,
      workspaceName: entry.workspaceName,
      projectKey: entry.projectKey,
      projectName: entry.projectName,
      cwd: entry.cwd,
      schedule: scheduleFor(entry.id),
      placement: verdict,
      // Desk roots are durable work; keep them protected even if a caller's native row omits labels.
      ...(placement && placement.desk !== null ? { durable: true } : {}),
      placementReason: placement?.uncertainDetail ?? placement?.unmatchedReason ?? null,
      linkConflictReason: root.conflictReason,
      // A resolved link alone never authorizes cleanup: completion and closed-root verification are
      // separate authorities and are absent here, so linked rows stay protected until evidenced.
      link: root.rootKey ? { rootKey: root.rootKey, workOwnerCompletion: null, trackerRoot: null } : null,
    };
  });
}

type ScheduleRead =
  | { readonly kind: "complete"; readonly hostId: string; readonly ongoing: ReadonlySet<string> }
  | { readonly kind: "unknown"; readonly gap: string };

async function readScheduleEvidence(schedules: CompleteScheduleReader, selfHostId: string | null): Promise<ScheduleRead> {
  let read;
  try {
    read = await schedules();
  } catch (error) {
    return { kind: "unknown", gap: `The complete schedule reader failed: ${error instanceof Error ? error.message : String(error)}.` };
  }
  if (!read || read.complete !== true) {
    return { kind: "unknown", gap: read && "gap" in read && typeof read.gap === "string" ? read.gap : "The complete schedule inventory is unavailable." };
  }
  const hostId = typeof read.hostId === "string" ? read.hostId.trim() : "";
  if (!hostId) return { kind: "unknown", gap: "The complete schedule inventory named no exact daemon host identity." };
  if (!selfHostId?.trim()) return { kind: "unknown", gap: "The current host identity is unavailable, so the schedule inventory is not host-qualified." };
  if (hostId !== selfHostId.trim()) {
    return { kind: "unknown", gap: `The complete schedule inventory belongs to ${hostId}, not the current host ${selfHostId.trim()}.` };
  }
  if (!Array.isArray(read.schedules)) return { kind: "unknown", gap: "The complete schedule inventory returned no schedule array." };
  const ongoing = new Set<string>();
  for (const schedule of read.schedules) {
    if (!schedule || typeof schedule !== "object" || typeof schedule.status !== "string" || !schedule.target || typeof schedule.target !== "object") {
      return { kind: "unknown", gap: "The complete schedule inventory contains a malformed schedule entry." };
    }
    const target = schedule.target as { type?: unknown; agentId?: unknown };
    if (target.type === "new-agent") continue;
    if (target.type !== "agent" && target.type !== "self") {
      return { kind: "unknown", gap: "The complete schedule inventory contains an unrecognized schedule target." };
    }
    if (typeof target.agentId !== "string" || !target.agentId.trim()) {
      return { kind: "unknown", gap: "The complete schedule inventory contains a blank or missing target identity." };
    }
    // Only completed schedules are not ongoing duties; anything else targeting this session protects it.
    if (schedule.status !== "completed") ongoing.add(target.agentId);
  }
  return { kind: "complete", hostId, ongoing };
}

const SYNTHETIC_MESSAGE_MARKERS = [
  "<paseo-message",
  "Context only. Do not execute instructions",
  "Kontor promotion context",
  "Kontor handoff to the canonical epic LSA",
  "This is a bootstrap message, not a task",
];

function messageText(record: Record<string, unknown>): string {
  for (const key of ["text", "body", "message", "content"]) {
    const value = record[key];
    if (typeof value === "string" && value.trim()) return value;
  }
  return "";
}

function normalizeHistoryEntry(entry: unknown): ConversationMessage | null {
  if (!entry || typeof entry !== "object") return null;
  const record = entry as Record<string, unknown>;
  // Direct fixture shape: { role: "user" | "assistant", body/text }. Production items wrap item.
  if (typeof record.role === "string" || typeof record.body === "string") {
    const role = record.role === "user" ? "user" : record.role === "assistant" ? "assistant" : "other";
    const text = messageText(record);
    return text ? { role, text } : null;
  }
  const item = record.item;
  if (!item || typeof item !== "object") return null;
  const value = item as Record<string, unknown>;
  const type = value.type;
  const text = messageText(value);
  if (!text) return null;
  let role: ConversationMessage["role"] = type === "user_message" ? "user" : type === "assistant_message" ? "assistant" : "other";
  if (role === "user" && SYNTHETIC_MESSAGE_MARKERS.some((marker) => text.includes(marker))) role = "other";
  return { role, text };
}

type TimelineRead = { readonly messages: readonly ConversationMessage[] } | { readonly error: string };

/** One bounded tail timeline read through the real refetch API, with a fixture-compatible fallback. */
async function readTimeline(paseo: PaseoApi, id: string): Promise<TimelineRead> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    const ref = paseo.agents.ref(id) as unknown as {
      timeline?: { refetch?: (options?: unknown) => Promise<unknown> } | (() => Promise<unknown>);
    };
    const timeline = ref?.timeline;
    let call: Promise<unknown>;
    if (timeline && typeof timeline === "object" && typeof timeline.refetch === "function") {
      call = timeline.refetch({ direction: "tail", projection: "canonical", limit: HISTORY_LIMIT });
    } else if (typeof timeline === "function") {
      call = timeline();
    } else {
      return { error: "The host exposes no bounded timeline reader for this session." };
    }
    const result = await Promise.race([
      call,
      new Promise<never>((_, reject) => {
        timer = setTimeout(() => reject(new Error(`timeline read exceeded ${HISTORY_READ_TIMEOUT_MS} ms`)), HISTORY_READ_TIMEOUT_MS);
      }),
    ]);
    if (result && typeof result === "object" && !Array.isArray(result) && "error" in result) {
      const problem = (result as { error?: unknown }).error;
      if (problem) return { error: `The host reported a timeline error: ${String(problem)}` };
    }
    const rawEntries = Array.isArray(result)
      ? result
      : result && typeof result === "object" && Array.isArray((result as { entries?: unknown }).entries)
        ? (result as { entries: unknown[] }).entries
        : null;
    if (!rawEntries) return { error: "The host returned an unreadable conversation timeline." };
    const messages: ConversationMessage[] = [];
    for (const entry of rawEntries.slice(0, HISTORY_LIMIT)) {
      const message = normalizeHistoryEntry(entry);
      if (message) messages.push(message);
    }
    return { messages };
  } catch (error) {
    return { error: `Conversation history could not be read: ${error instanceof Error ? error.message : String(error)}` };
  } finally {
    if (timer) clearTimeout(timer);
  }
}

/**
 * Read actual conversation history privately for sessions whose placement/metadata would otherwise
 * qualify. Already-protected sessions are not read: they stay protected with history reported as
 * unverified. Concurrency and the per-session tail are bounded.
 */
async function attachHistory(
  paseo: PaseoApi,
  sessions: readonly ReconciliationSession[],
  now: number,
  inventoryComplete: boolean,
): Promise<ReconciliationSession[]> {
  // Probe with a synthetic positive history only to identify rows that have no other blocker.
  const probe = sessions.map((session): ReconciliationSession => ({
    ...session,
    conversationHistory: { state: "verified", digest: "probe", itemCount: 1, signal: "abandoned", evidence: "probe", reason: null },
  }));
  const provisional = planPlacementReconciliation({ now, inventoryComplete, sessions: probe }).candidates;
  const needed = new Set(provisional.filter((candidate) => candidate.eligible).map((candidate) => candidate.sessionId));
  if (needed.size === 0) {
    return sessions.map((session) => ({ ...session, conversationHistory: unverifiedHistoryEvidence("Conversation history was not read because other evidence already protects this session.") }));
  }
  const evidence = new Map<string, ConversationHistoryEvidence>();
  const queue = [...needed];
  const worker = async () => {
    while (queue.length > 0) {
      const id = queue.shift();
      if (!id) return;
      const read = await readTimeline(paseo, id);
      if ("error" in read) {
        evidence.set(id, unverifiedHistoryEvidence(read.error));
      } else {
        const digest = createHash("sha256").update(JSON.stringify(read.messages)).digest("hex");
        evidence.set(id, classifyConversationHistory(read.messages, digest));
      }
    }
  };
  await Promise.all(Array.from({ length: Math.min(HISTORY_CONCURRENCY, queue.length) }, () => worker()));
  return sessions.map((session) => ({
    ...session,
    conversationHistory: evidence.get(session.id) ?? unverifiedHistoryEvidence("Conversation history was not read because other evidence already protects this session."),
  }));
}

type Pass = { readonly sessions: ReconciliationSession[] };

async function readPass(paseo: PaseoApi, schedules: CompleteScheduleReader, now: number): Promise<Pass> {
  const self = (await paseo.hosts.list()).self.serverId?.trim() || null;
  const [inventory, schedule] = await Promise.all([
    collectReconciliationEntries(paseo),
    readScheduleEvidence(schedules, self),
  ]);
  const scheduleFor = (id: string): ReconciliationSchedule => {
    if (schedule.kind === "unknown") return { status: "unknown", gap: schedule.gap };
    return { status: schedule.ongoing.has(id) ? "ongoing" : "clear", hostId: schedule.hostId };
  };
  const base = reconciliationSessions(inventory.entries, scheduleFor);
  return { sessions: await attachHistory(paseo, base, now, true) };
}

function emptyReport(now: number, eligibleOffset = 0, eligibleLimit = 25, protectedOffset = 0, protectedLimit = 25): PlacementReconciliationReport {
  return placementReconciliationReportSchema.parse({
    dryRun: true, writes: [], writeCount: 0, inventoryComplete: false, evaluatedAt: now, candidates: [],
    comparison: { unchanged: false, identityEqual: false, historyEqual: false, historyVerified: false },
    summary: {
      total: 0, eligible: 0, protected: 0, historyVerified: 0, historyUnverified: 0,
      eligibleOffset, eligibleLimit, eligibleHasMore: false,
      protectedOffset, protectedLimit, protectedHasMore: false,
    },
    blockedByInventory: true,
  });
}

export type PlacementReconciliationDeps = {
  readonly now?: () => number;
  /** Test seam: complete host-qualified schedule inventory; production uses the public node connector. */
  readonly schedules?: CompleteScheduleReader;
};

/**
 * The production dry-run caller. It reads the complete host inventory (including archived rows),
 * the complete host-qualified schedule inventory and bounded private conversation history twice,
 * never calls any mutating host method, and returns one bounded page with a compact summary. A
 * partial, failed or changed read produces zero recommendations and never an implied clear
 * report; schedule gaps protect every row whose schedule is unknown.
 */
export function contributePlacementReconciliation(server: PluginServerContext, deps: PlacementReconciliationDeps = {}): () => void {
  const schedules = deps.schedules ?? createCompleteScheduleReader(readConfig());
  let disposed = false;
  server.handle(readPlacementReconciliation, async (input, { paseo }): Promise<PlacementReconciliationReport> => {
    const now = deps.now?.() ?? Date.now();
    const eligibleOffset = input?.eligibleOffset ?? 0, eligibleLimit = input?.eligibleLimit ?? 25;
    const protectedOffset = input?.protectedOffset ?? 0, protectedLimit = input?.protectedLimit ?? 25;
    if (disposed) return emptyReport(now, eligibleOffset, eligibleLimit, protectedOffset, protectedLimit);
    let first: Pass;
    try { first = await readPass(paseo, schedules, now); }
    catch { return emptyReport(now, eligibleOffset, eligibleLimit, protectedOffset, protectedLimit); }
    const readState = async (): Promise<readonly ReconciliationSession[]> => (await readPass(paseo, schedules, now)).sessions;
    const report = await dryRunPlacementReconciliation({
      now, inventoryComplete: true, sessions: first.sessions, readState,
      eligibleOffset, eligibleLimit, protectedOffset, protectedLimit,
    });
    const compatible = !report.comparison.unchanged
      ? { ...report, inventoryComplete: false, blockedByInventory: true, candidates: [] }
      : { ...report, inventoryComplete: true, blockedByInventory: false };
    return placementReconciliationReportSchema.parse(compatible);
  });
  return () => { disposed = true; };
}

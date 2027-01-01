import type { PluginServerContext } from "@getpaseo/plugin/server";
import type { PaseoApi } from "@getpaseo/client";
import { collectDirectory, type DirectoryEntry } from "../client/session-directory";
import { analyzeKontorPlacements } from "../client/kontor-session-tree";
import { readConfig } from "./config";
import { parentBinding } from "./labels";
import { createCompleteScheduleReader, type CompleteScheduleReader } from "./paseo-host";
import {
  dryRunPlacementReconciliation,
  placementReconciliationReportSchema,
  readPlacementReconciliation,
  type PlacementReconciliationReport,
  type ReconciliationReport,
  type ReconciliationSchedule,
  type ReconciliationSession,
} from "../shared/placement-reconciliation";

const EPIC_LABEL_KEYS = ["epic", "jira.epic", "origin.epic", "asma.epic"] as const;
const TICKET_LABEL_KEYS = ["jira.issue", "task", "asma.task", "ticket", "kontor.ticket"] as const;
const KEY_TOKEN = /^[A-Z][A-Z0-9_]*-[1-9]\d*$/;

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
export function resolveRootLink(entry: Pick<DirectoryEntry, "labels">): RootResolution {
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
  entries: readonly DirectoryEntry[],
  scheduleFor: (id: string) => ReconciliationSchedule = () => ({ status: "unknown", gap: "No complete schedule inventory was supplied." }),
): ReconciliationSession[] {
  const placements = analyzeKontorPlacements({ entries, labelsComplete: true }).byId;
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

type Pass = { readonly sessions: ReconciliationSession[] };

async function readPass(paseo: PaseoApi, schedules: CompleteScheduleReader): Promise<Pass> {
  const self = (await paseo.hosts.list()).self.serverId?.trim() || null;
  const [inventory, schedule] = await Promise.all([
    collectDirectory(paseo, true),
    readScheduleEvidence(schedules, self),
  ]);
  const scheduleFor = (id: string): ReconciliationSchedule => {
    if (schedule.kind === "unknown") return { status: "unknown", gap: schedule.gap };
    return { status: schedule.ongoing.has(id) ? "ongoing" : "clear", hostId: schedule.hostId };
  };
  return { sessions: reconciliationSessions(inventory.entries, scheduleFor) };
}

function emptyReport(now: number): PlacementReconciliationReport {
  return placementReconciliationReportSchema.parse({
    dryRun: true, writes: [], writeCount: 0, inventoryComplete: false, evaluatedAt: now, candidates: [],
    comparison: { unchanged: false, identityEqual: false, historyEqual: false, beforeIdentity: "[]", afterIdentity: "[]", beforeHistory: "[]", afterHistory: "[]" },
    blockedByInventory: true,
  });
}

export type PlacementReconciliationDeps = {
  readonly now?: () => number;
  /** Test seam: complete host-qualified schedule inventory; production uses the public node connector. */
  readonly schedules?: CompleteScheduleReader;
};

/**
 * The production dry-run caller. It reads the complete host inventory (including archived rows) and
 * the complete host-qualified schedule inventory twice, never calls any mutating host method, and
 * reports the shared read-only plan. A partial, failed or changed read produces zero recommendations
 * and never an implied clear report; schedule gaps protect every row whose schedule is unknown.
 */
export function contributePlacementReconciliation(server: PluginServerContext, deps: PlacementReconciliationDeps = {}): () => void {
  const schedules = deps.schedules ?? createCompleteScheduleReader(readConfig());
  let disposed = false;
  server.handle(readPlacementReconciliation, async (_input, { paseo }): Promise<PlacementReconciliationReport> => {
    if (disposed) return emptyReport(deps.now?.() ?? Date.now());
    const now = deps.now?.() ?? Date.now();
    let first: Pass;
    try { first = await readPass(paseo, schedules); }
    catch { return emptyReport(now); }
    const readState = async (): Promise<readonly ReconciliationSession[]> => (await readPass(paseo, schedules)).sessions;
    const report = await dryRunPlacementReconciliation({ now, inventoryComplete: true, sessions: first.sessions, readState });
    const consistent = report.comparison.unchanged;
    const compatible: ReconciliationReport = !consistent
      ? { ...report, inventoryComplete: false, blockedByInventory: true, candidates: [], comparison: { ...report.comparison, unchanged: false } }
      : { ...report, inventoryComplete: true, blockedByInventory: false };
    return placementReconciliationReportSchema.parse(compatible);
  });
  return () => { disposed = true; };
}

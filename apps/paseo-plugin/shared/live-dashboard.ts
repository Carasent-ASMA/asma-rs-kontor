import { defineRpc } from "@getpaseo/plugin";
import { z } from "zod";
import { ISSUE_KEY } from "./tracker-key";

/**
 * Bounded, read-only evidence model for Mission Control and Portfolio.
 *
 * The model only reports facts the host can prove from existing native readers.
 * Missing observations stay absent, stale, partial or unknown; they never become
 * zero totals, invented events or delivery claims.
 */
export const LIVE_DASHBOARD_SCHEMA = "kontor/live-dashboard@1";
export const LIVE_DASHBOARD_DEFAULT_HOURS = 24;
export const LIVE_DASHBOARD_MAX_HOURS = 8760;
export const LIVE_DASHBOARD_MAX_EVENTS = 2000;
export const LIVE_DASHBOARD_MAX_GOALS = 5000;
export const LIVE_DASHBOARD_MAX_CHATS = 1000;
export const LIVE_DASHBOARD_MAX_DECISIONS = 500;
export const LIVE_DASHBOARD_MAX_GAPS = 256;
export const LIVE_DASHBOARD_MAX_ROLES = 64;
export const LIVE_DASHBOARD_STALE_MS = 48 * 3600_000;

export const LIVE_DASHBOARD_SOURCE_IDS = ["issues", "chats", "usage", "git", "review", "desk", "keeper"] as const;
export type LiveDashboardSourceId = (typeof LIVE_DASHBOARD_SOURCE_IDS)[number];

const instant = z.iso.datetime({ offset: true }).max(48);
const bounded = (max: number) => z.string().min(1).max(max);
const count = z.number().int().nonnegative();
const prRef = /^(?:[A-Za-z0-9][A-Za-z0-9_.-]*\/)?[A-Za-z0-9][A-Za-z0-9_.-]*#[1-9]\d*$/;
export const liveDashboardPrRefSchema = z.string().min(3).max(200).regex(prRef);
export const liveDashboardIssueKeySchema = z.string().max(64).regex(ISSUE_KEY);
const chatId = bounded(200);
const goalId = bounded(160);
const decisionId = bounded(200);
const eventId = bounded(240);
export const liveDashboardSourceIdSchema = z.enum(LIVE_DASHBOARD_SOURCE_IDS);
const goalSource = z.enum([...LIVE_DASHBOARD_SOURCE_IDS, "join"]);
const gapSource = z.enum([...LIVE_DASHBOARD_SOURCE_IDS, "join"]);
const confidenceSchema = z.enum(["confirmed", "partial", "stale", "unknown"]);

export const liveDashboardQuerySchema = z.object({
  hostId: bounded(512),
  hours: z.number().int().min(1).max(LIVE_DASHBOARD_MAX_HOURS).default(LIVE_DASHBOARD_DEFAULT_HOURS),
  /** Exclusive end instant. Omitted means now; adjacent periods may share this boundary. */
  to: instant.optional(),
  /** Exact inclusive start for calendar/DST-aligned periods; requires `to` and overrides `hours`. */
  from: instant.optional(),
}).strict().refine((value) => value.from === undefined || value.to !== undefined, {
  message: "An explicit window start requires an end instant.", path: ["to"],
});
export type LiveDashboardQuery = z.infer<typeof liveDashboardQuerySchema>;

export const dashboardScopeSchema = z.object({
  projectKey: z.string().max(32).nullable(),
  workstream: z.string().max(64).nullable(),
  epic: z.string().max(64).nullable(),
}).strict();
export type DashboardScope = z.infer<typeof dashboardScopeSchema>;

export const liveDashboardCoverageGapSchema = z.object({
  from: instant.nullable(),
  to: instant.nullable(),
  reason: bounded(160),
}).strict();
export type LiveDashboardCoverageGap = z.infer<typeof liveDashboardCoverageGapSchema>;

export const liveDashboardSourceCoverageSchema = z.object({
  basis: z.enum(["snapshot", "history", "none"]),
  from: instant.nullable(),
  to: instant.nullable(),
  complete: z.boolean(),
  truncated: z.boolean(),
  gaps: z.array(liveDashboardCoverageGapSchema).max(64),
}).strict();
export type LiveDashboardSourceCoverage = z.infer<typeof liveDashboardSourceCoverageSchema>;

export const liveDashboardSourceStateSchema = z.object({
  id: liveDashboardSourceIdSchema,
  status: z.enum(["ready", "partial", "stale", "absent", "unavailable", "invalid"]),
  confidence: confidenceSchema,
  stale: z.boolean(),
  partial: z.boolean(),
  asOf: instant.nullable(),
  checkedAt: instant,
  coverage: liveDashboardSourceCoverageSchema,
  detail: bounded(240).nullable(),
}).strict();
export type LiveDashboardSourceState = z.infer<typeof liveDashboardSourceStateSchema>;

export const liveDashboardGapSchema = z.object({
  id: bounded(240),
  source: gapSource,
  kind: z.enum(["absent", "unavailable", "invalid", "stale", "partial", "conflict", "missing_metadata", "unsupported", "truncated"]),
  subject: z.string().max(200).nullable(),
  detail: bounded(240),
  from: instant.nullable(),
  to: instant.nullable(),
}).strict();
export type LiveDashboardGap = z.infer<typeof liveDashboardGapSchema>;

export const liveDashboardGoalSchema = z.object({
  id: goalId,
  kind: z.enum(["issue", "plan"]),
  key: liveDashboardIssueKeySchema.nullable(),
  title: bounded(240),
  status: z.string().max(120).nullable(),
  state: z.enum(["new", "indeterminate", "done", "active", "removed", "unknown"]),
  scope: dashboardScopeSchema,
  source: goalSource,
  sourceTime: instant.nullable(),
  revision: z.string().max(128).nullable(),
  parentGoalId: goalId.nullable(),
  chatIds: z.array(chatId).max(128),
  prRefs: z.array(liveDashboardPrRefSchema).max(128),
}).strict();
export type LiveDashboardGoal = z.infer<typeof liveDashboardGoalSchema>;

export const liveDashboardChatSchema = z.object({
  id: chatId,
  title: z.string().max(240).nullable(),
  role: z.string().max(32).nullable(),
  status: z.string().max(32).nullable(),
  desk: z.string().max(64).nullable(),
  scope: dashboardScopeSchema,
  archivedAt: instant.nullable(),
  parentChatId: chatId.nullable(),
  issueKeys: z.array(liveDashboardIssueKeySchema).max(64),
  goalIds: z.array(goalId).max(64),
  prRefs: z.array(liveDashboardPrRefSchema).max(32),
  createdAt: instant.nullable(),
  updatedAt: instant.nullable(),
  lastUserMessageAt: instant.nullable(),
}).strict();
export type LiveDashboardChat = z.infer<typeof liveDashboardChatSchema>;

export const liveDashboardDecisionSchema = z.object({
  id: decisionId,
  source: liveDashboardSourceIdSchema,
  kind: z.enum(["recorded", "desk_takeover", "desk_review_exhausted", "desk_correction_exhausted", "keeper_owner_ask"]),
  title: bounded(160),
  detail: z.string().max(240).nullable(),
  state: z.enum(["open", "closed", "unknown"]),
  owner: z.string().max(120).nullable(),
  sourceTime: instant.nullable(),
  sourceRevision: z.string().max(128).nullable(),
  deadlineAt: instant.nullable(),
  confidence: confidenceSchema,
  goalId: goalId.nullable(),
  goalIds: z.array(goalId).max(64),
  chatId: chatId.nullable(),
  chatIds: z.array(chatId).max(64),
  issueKeys: z.array(liveDashboardIssueKeySchema).max(64),
  prRef: liveDashboardPrRefSchema.nullable(),
}).strict();
export type LiveDashboardDecision = z.infer<typeof liveDashboardDecisionSchema>;

export const liveDashboardEventSchema = z.object({
  id: eventId,
  kind: z.enum(["work", "chat", "role", "review", "delivery", "desk", "keeper"]),
  type: z.string().min(1).max(64),
  at: instant,
  source: liveDashboardSourceIdSchema,
  revision: z.string().max(128).nullable(),
  subject: z.object({
    kind: z.enum(["goal", "chat", "issue", "pr", "desk", "keeper", "role", "record"]),
    id: bounded(200),
  }).strict(),
  goalId: goalId.nullable(),
  goalIds: z.array(goalId).max(64),
  chatId: chatId.nullable(),
  chatIds: z.array(chatId).max(64),
  scope: dashboardScopeSchema,
  title: bounded(160),
  detail: z.string().max(240).nullable(),
  confidence: confidenceSchema,
}).strict();
export type LiveDashboardEvent = z.infer<typeof liveDashboardEventSchema>;

const stageSchema = z.object({ state: z.enum(["proven", "unknown"]), at: instant.nullable() }).strict();
export const liveDashboardDeliveryItemSchema = z.object({
  id: bounded(200),
  ref: liveDashboardPrRefSchema,
  title: z.string().max(200).nullable(),
  state: z.string().max(40).nullable(),
  scope: dashboardScopeSchema,
  goalId: goalId.nullable(),
  goalIds: z.array(goalId).max(64),
  chatId: chatId.nullable(),
  chatIds: z.array(chatId).max(64),
  issueKeys: z.array(liveDashboardIssueKeySchema).max(64),
  openedAt: instant.nullable(),
  merged: z.object({ state: z.enum(["merged", "not_merged", "unknown"]), at: instant.nullable() }).strict(),
  qualified: stageSchema,
  released: stageSchema,
  deployed: stageSchema,
}).strict();
export type LiveDashboardDeliveryItem = z.infer<typeof liveDashboardDeliveryItemSchema>;

export const liveDashboardDeliveryRecordSchema = z.object({
  id: bounded(200),
  title: bounded(160),
  kind: z.enum(["pull request", "check", "release"]),
  state: bounded(120),
  scope: dashboardScopeSchema,
  recordedAt: instant.nullable(),
  goalId: goalId.nullable(),
  goalIds: z.array(goalId).max(64),
  chatId: chatId.nullable(),
  chatIds: z.array(chatId).max(64),
  issueKeys: z.array(liveDashboardIssueKeySchema).max(64),
  prRef: liveDashboardPrRefSchema.nullable(),
}).strict();
export type LiveDashboardDeliveryRecord = z.infer<typeof liveDashboardDeliveryRecordSchema>;

export const liveDashboardReviewRecordSchema = z.object({
  id: bounded(200),
  ref: liveDashboardPrRefSchema,
  title: z.string().max(200).nullable(),
  status: z.string().max(40).nullable(),
  draft: z.boolean().nullable(),
  scope: dashboardScopeSchema,
  findings: z.object({
    total: count, open: count, fixed: count, rejected: count, merged: count, noAnswer: count,
  }).strict(),
  fixes: count,
  goalId: goalId.nullable(),
  goalIds: z.array(goalId).max(64),
  chatId: chatId.nullable(),
  chatIds: z.array(chatId).max(64),
  issueKeys: z.array(liveDashboardIssueKeySchema).max(64),
}).strict();
export type LiveDashboardReviewRecord = z.infer<typeof liveDashboardReviewRecordSchema>;

export const liveDashboardDeskEventSchema = z.object({ at: instant, label: bounded(40) }).strict();
export const liveDashboardDeskRowSchema = z.object({
  id: bounded(200),
  ref: liveDashboardPrRefSchema,
  key: liveDashboardIssueKeySchema.nullable(),
  scope: dashboardScopeSchema,
  prVerified: z.boolean(),
  head: z.string().max(16).nullable(),
  github: z.string().max(16).nullable(),
  stage: z.string().max(96),
  ready: z.boolean(),
  takeover: z.boolean(),
  reviewExhausted: z.boolean(),
  correctionExhausted: z.boolean(),
  blockers: count,
  alerts: count.nullable(),
  ci: z.string().max(96),
  changed: z.boolean(),
  flagged: z.boolean(),
  attempts: count.nullable(),
  setup: z.string().max(96),
  mergeIssue: z.string().max(96),
  round: z.string().max(96),
  coverageMissing: z.array(z.string().max(24)).max(12),
  since: instant.nullable(),
  minutes: count.nullable(),
  limit: z.object({ spent: count.nullable(), allowed: count.nullable(), at: instant.nullable() }).strict().nullable(),
  reviewedAt: instant.nullable(),
  completedAt: instant.nullable(),
  events: z.array(liveDashboardDeskEventSchema).max(4),
  goalId: goalId.nullable(),
  goalIds: z.array(goalId).max(64),
  chatId: chatId.nullable(),
  chatIds: z.array(chatId).max(64),
}).strict();
export type LiveDashboardDeskRow = z.infer<typeof liveDashboardDeskRowSchema>;

export const liveDashboardDeskSchema = z.object({
  available: z.boolean(),
  asOf: instant.nullable(),
  stale: z.boolean(),
  alertsAvailable: z.boolean(),
  rows: z.array(liveDashboardDeskRowSchema).max(500),
}).strict();

export const keeperAskReasons = [
  "missing_answers", "no_ticket_key", "no_lead_chat", "chat_refuses", "start_failed",
  "start_unknown", "send_unknown", "lookup_unknown", "pull_incomplete", "endless_talk", "unknown",
] as const;
export const liveDashboardKeeperAskSchema = z.object({
  reason: z.enum(keeperAskReasons),
  at: instant,
  covered: count,
  followActive: z.boolean(),
  messageId: z.string().max(200).nullable(),
}).strict();
export const liveDashboardKeeperPendingSchema = z.object({
  id: z.string().max(200).nullable(),
  chatId: chatId.nullable(),
  kind: z.enum(["handover", "reminder", "owner", "unknown"]),
  at: instant.nullable(),
  unknownSince: instant.nullable(),
  attempted: z.boolean(),
  refused: z.boolean(),
}).strict();
export const liveDashboardKeeperCreationSchema = z.object({
  confirmedChatId: chatId.nullable(),
  unresolved: z.boolean(),
  unresolvedSince: instant.nullable(),
}).strict();
export const liveDashboardKeeperPrSchema = z.object({
  id: bounded(200),
  ref: liveDashboardPrRefSchema,
  scope: dashboardScopeSchema,
  chatId: chatId.nullable(),
  chatIds: z.array(chatId).max(64),
  goalId: goalId.nullable(),
  goalIds: z.array(goalId).max(64),
  issueKeys: z.array(liveDashboardIssueKeySchema).max(64),
  admitted: z.boolean(),
  active: count,
  handedAt: instant.nullable(),
  undelivered: count,
  deskHanded: count,
  trouble: z.boolean(),
  started: z.boolean(),
  startFailures: count,
  startUnconfirmed: z.boolean(),
  refusals: count,
  lookupUnknownSince: instant.nullable(),
  retiredChatIds: z.array(chatId).max(64),
  creation: liveDashboardKeeperCreationSchema.nullable(),
  ownerAsk: liveDashboardKeeperAskSchema.nullable(),
  pending: liveDashboardKeeperPendingSchema.nullable(),
  selected: z.object({ chatId, role: z.string().max(32).nullable() }).strict().nullable(),
}).strict();
export type LiveDashboardKeeperPr = z.infer<typeof liveDashboardKeeperPrSchema>;

export const liveDashboardKeeperSchema = z.object({
  available: z.boolean(),
  startedAt: instant.nullable(),
  lost: z.boolean(),
  stateTime: instant.nullable(),
  truncated: z.boolean(),
  prs: z.array(liveDashboardKeeperPrSchema).max(500),
}).strict();

export const liveDashboardEffortRoleSchema = z.object({
  role: z.string().max(120),
  activeSeconds: count.nullable(),
  tokens: count,
  requests: count,
  cost: z.number().nonnegative(),
  unpricedTokens: count,
}).strict();
export type LiveDashboardEffortRole = z.infer<typeof liveDashboardEffortRoleSchema>;

export const liveDashboardEffortAttributionSchema = z.object({
  key: z.enum(["keeper", "pr_desk", "unattributed", "other"]),
  tokens: count,
  activeSeconds: count.nullable(),
  requests: count,
  cost: z.number().nonnegative(),
  unpricedTokens: count,
}).strict();
export type LiveDashboardEffortAttribution = z.infer<typeof liveDashboardEffortAttributionSchema>;
export const liveDashboardEffortScopeSchema = z.object({
  workstream: z.string().max(64).nullable(),
  epic: z.string().max(64).nullable(),
  ticket: z.string().max(64).nullable(),
  activity: z.string().max(64).nullable(),
  role: z.string().max(120),
  tokens: count,
  activeSeconds: count.nullable(),
  requests: count,
  cost: z.number().nonnegative(),
  unpricedTokens: count,
}).strict();
export type LiveDashboardEffortScope = z.infer<typeof liveDashboardEffortScopeSchema>;
export const liveDashboardEffortSeriesSchema = z.object({
  at: instant,
  tokens: count,
  activeSeconds: count.nullable(),
  requests: count,
  cost: z.number().nonnegative(),
  unpricedTokens: count,
}).strict();
export type LiveDashboardEffortSeries = z.infer<typeof liveDashboardEffortSeriesSchema>;
export const liveDashboardEffortSchema = z.object({
  available: z.boolean(),
  timed: z.boolean(),
  roles: z.array(liveDashboardEffortRoleSchema).max(LIVE_DASHBOARD_MAX_ROLES),
  totals: z.object({
    activeSeconds: count.nullable(), tokens: count, requests: count, cost: z.number().nonnegative(), unpricedTokens: count,
  }).strict().nullable(),
  /** Same-denominator attribution buckets; present when the usage ledger was read. */
  attribution: z.array(liveDashboardEffortAttributionSchema).max(8).optional(),
  /** Bounded role/work scopes for drill-downs; totals always reconcile with the ledger. */
  scopes: z.array(liveDashboardEffortScopeSchema).max(2000).optional(),
  scopesTruncated: z.boolean().optional(),
  series: z.array(liveDashboardEffortSeriesSchema).max(9000).optional(),
}).strict();

export const liveDashboardReadSchema = z.object({
  schema: z.literal(LIVE_DASHBOARD_SCHEMA),
  hostId: bounded(512),
  readAt: instant,
  window: z.object({
    from: instant,
    to: instant,
    hours: z.number().int().min(1).max(LIVE_DASHBOARD_MAX_HOURS),
  }).strict(),
  scope: z.object({
    project: z.object({
      key: z.string().regex(/^[A-Z][A-Z0-9_]{0,31}$/),
      organization: z.string().min(1).max(64),
      site: z.url({ protocol: /^https$/ }),
    }).strict().nullable(),
  }).strict(),
  sources: z.array(liveDashboardSourceStateSchema).length(LIVE_DASHBOARD_SOURCE_IDS.length),
  goals: z.array(liveDashboardGoalSchema).max(LIVE_DASHBOARD_MAX_GOALS),
  chats: z.array(liveDashboardChatSchema).max(LIVE_DASHBOARD_MAX_CHATS),
  decisions: z.array(liveDashboardDecisionSchema).max(LIVE_DASHBOARD_MAX_DECISIONS),
  events: z.array(liveDashboardEventSchema).max(LIVE_DASHBOARD_MAX_EVENTS),
  goalsTruncated: z.boolean(),
  chatsTruncated: z.boolean(),
  decisionsTruncated: z.boolean(),
  eventsTruncated: z.boolean(),
  gapsTruncated: z.boolean(),
  gaps: z.array(liveDashboardGapSchema).max(LIVE_DASHBOARD_MAX_GAPS),
  delivery: z.object({
    items: z.array(liveDashboardDeliveryItemSchema).max(1000),
    truncated: z.boolean(),
    records: z.array(liveDashboardDeliveryRecordSchema).max(500),
  }).strict(),
  review: z.object({
    asOf: instant.nullable(),
    items: z.array(liveDashboardReviewRecordSchema).max(500),
    truncated: z.boolean(),
  }).strict(),
  desk: liveDashboardDeskSchema,
  keeper: liveDashboardKeeperSchema,
  effort: liveDashboardEffortSchema,
}).strict();
export type LiveDashboardRead = z.infer<typeof liveDashboardReadSchema>;

/** Source confidence is a deterministic restatement of the source state, never a statistical guess. */
export function liveDashboardConfidence(status: LiveDashboardSourceState["status"]): LiveDashboardSourceState["confidence"] {
  return status === "ready" ? "confirmed" : status === "partial" ? "partial" : status === "stale" ? "stale" : "unknown";
}

export function liveDashboardSourceState(
  input: Omit<LiveDashboardSourceState, "confidence">,
): LiveDashboardSourceState {
  return { ...input, confidence: liveDashboardConfidence(input.status) };
}

/**
 * Window bounds follow the capacity-history convention [from, to): `from` is
 * inclusive and `to` is exclusive, capped to one year (8760 hours). Adjacent
 * reporting periods share the boundary, and an instant exactly at `to` belongs
 * only to the next period.
 */
export function liveDashboardWindow(query: Pick<LiveDashboardQuery, "hours" | "to" | "from">, now: number) {
  const to = query.to === undefined ? now : Date.parse(query.to);
  if (!Number.isFinite(now) || !Number.isFinite(to)) throw new Error("Invalid dashboard window.");
  if (to > now + 300_000) throw new Error("Dashboard window cannot end in the future.");
  const iso = (ms: number) => new Date(ms).toISOString().replace(/\.000Z$/u, "Z");
  if (query.from !== undefined) {
    const from = Date.parse(query.from);
    if (!Number.isFinite(from) || to <= from) throw new Error("Invalid dashboard window.");
    const span = to - from;
    if (span > LIVE_DASHBOARD_MAX_HOURS * 3600_000) throw new Error("Dashboard window exceeds the maximum span.");
    const hours = Math.max(1, Math.ceil(span / 3600_000));
    return { from: iso(from), to: iso(to), hours };
  }
  const hours = query.hours;
  return { from: iso(to - hours * 3600_000), to: iso(to), hours };
}

function hash32(text: string, seed: number): string {
  let hash = seed >>> 0;
  for (let index = 0; index < text.length; index += 1) {
    hash ^= text.charCodeAt(index);
    hash = Math.imul(hash, 0x01000193);
  }
  return (hash >>> 0).toString(16).padStart(8, "0");
}

/** Stable, bounded identity for a projection key. Never includes read time. */
export function stableLiveDashboardId(prefix: "evt" | "dec" | "gap" | "goal" | "row" | "rec", parts: readonly (string | number | null | undefined)[]): string {
  const text = parts.map((part) => part === null || part === undefined ? "" : String(part)).join("\u241f");
  return `${prefix}_${hash32(text, 0x811c9dc5)}${hash32(text, 0x9e3779b9)}`;
}

export function liveDashboardEventId(input: {
  source: LiveDashboardEvent["source"];
  kind: LiveDashboardEvent["kind"];
  type: string;
  subject: LiveDashboardEvent["subject"];
  at: string;
  revision?: string | null;
  discriminator?: string | number | null;
}): string {
  return stableLiveDashboardId("evt", [
    input.source, input.kind, input.type, input.subject.kind, input.subject.id,
    input.at, input.revision ?? "", input.discriminator ?? "",
  ]);
}

export function liveDashboardDecisionId(input: {
  source: LiveDashboardDecision["source"];
  kind: LiveDashboardDecision["kind"];
  subject: string;
  at?: string | null;
  revision?: string | null;
  discriminator?: string | number | null;
}): string {
  return stableLiveDashboardId("dec", [
    input.source, input.kind, input.subject, input.at ?? "", input.revision ?? "", input.discriminator ?? "",
  ]);
}

/** Stable id for a recorded decision; shared by the reader and the Portfolio model. */
export function recordedDecisionId(sourceId: string, recordId: string): string {
  const idBase = recordId.length <= 180 ? `${sourceId}:${recordId}` : `${sourceId}:${recordId.slice(0, 120)}`;
  return liveDashboardDecisionId({ source: "issues", kind: "recorded", subject: idBase });
}

export function liveDashboardGapId(input: Pick<LiveDashboardGap, "source" | "kind" | "subject" | "detail" | "from" | "to">): string {
  return stableLiveDashboardId("gap", [input.source, input.kind, input.subject ?? "", input.from ?? "", input.to ?? "", input.detail]);
}

export function liveDashboardEventInWindow(event: Pick<LiveDashboardEvent, "at">, window: { from: string; to: string }): boolean {
  const at = Date.parse(event.at);
  return at >= Date.parse(window.from) && at < Date.parse(window.to);
}

/** Deterministic de-duplication and order: newest first, then stable id. Conflicting payloads for one id stay visible. */
export function dedupeLiveDashboardEvents(events: readonly LiveDashboardEvent[]): { events: LiveDashboardEvent[]; conflicts: string[] } {
  const chosen = new Map<string, { event: LiveDashboardEvent; json: string }>();
  const conflicts = new Set<string>();
  for (const event of events) {
    const json = JSON.stringify(event);
    const existing = chosen.get(event.id);
    if (!existing) { chosen.set(event.id, { event, json }); continue; }
    if (existing.json === json) continue;
    conflicts.add(event.id);
    if (json < existing.json) chosen.set(event.id, { event, json });
  }
  const ordered = [...chosen.values()].map(({ event }) => event).sort((left, right) => {
    const delta = Date.parse(right.at) - Date.parse(left.at);
    return delta !== 0 ? delta : left.id < right.id ? -1 : left.id > right.id ? 1 : 0;
  });
  return { events: ordered, conflicts: [...conflicts].sort() };
}

export function boundLiveDashboardEvents(
  events: readonly LiveDashboardEvent[],
  window: { from: string; to: string },
  limit = LIVE_DASHBOARD_MAX_EVENTS,
): { events: LiveDashboardEvent[]; truncated: boolean; conflicts: string[] } {
  const deduped = dedupeLiveDashboardEvents(events.filter((event) => liveDashboardEventInWindow(event, window)));
  return { events: deduped.events.slice(0, limit), truncated: deduped.events.length > limit, conflicts: deduped.conflicts };
}

/** Read-only typed contract; the server handler owns every host path and reader. */
export const readLiveDashboard = defineRpc({
  name: "live-dashboard.read",
  input: liveDashboardQuerySchema,
  output: liveDashboardReadSchema,
});

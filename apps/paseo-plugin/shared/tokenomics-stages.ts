import { z } from "zod";
import { addDays, osloMidnight } from "./tokenomics-model";

/** Precise timestamp with timezone and a real calendar date; date-only, ambiguous and impossible values are rejected. */
const timestamp = z.iso.datetime({ offset: true }).max(40);
export function parseTimestamp(value: string | null | undefined): number | null {
  if (typeof value !== "string" || !timestamp.safeParse(value).success) return null;
  const ms = Date.parse(value);
  return Number.isFinite(ms) ? ms : null;
}
const label = z.string().min(1).max(160);

export const stageSpanSchema = z.object({ start: timestamp, end: timestamp, label: label.optional() })
  .superRefine((span, context) => {
    if (Date.parse(span.end) <= Date.parse(span.start)) context.addIssue({ code: "custom", message: "A stage span must end after it starts" });
  });

export const stagePrSchema = z.object({
  ref: z.string().min(1).max(120),
  title: z.string().min(1).max(200),
  openedAt: timestamp,
  mergedAt: timestamp.nullable().default(null),
  /** Only a verified release has evidence; a missing record stays null, never a guessed time. */
  release: z.object({ tag: z.string().min(1).max(80), verifiedAt: timestamp, evidence: z.string().min(1).max(200) }).nullable().default(null),
}).superRefine((pr, context) => {
  const opened = Date.parse(pr.openedAt), merged = pr.mergedAt === null ? null : Date.parse(pr.mergedAt), verified = pr.release === null ? null : Date.parse(pr.release.verifiedAt);
  if (merged !== null && merged < opened) context.addIssue({ code: "custom", message: "A PR cannot merge before it opens" });
  if (pr.release !== null && merged === null) context.addIssue({ code: "custom", message: "A verified release requires a merged PR" });
  if (verified !== null && merged !== null && verified < merged) context.addIssue({ code: "custom", message: "A PR cannot release before it merges" });
});

export const stageTicketSchema = z.object({
  key: z.string().min(1).max(64),
  summary: z.string().min(1).max(240),
  ws: z.string().max(64),
  epic: z.string().max(64).nullable().default(null),
  stages: z.object({
    lsa: z.array(stageSpanSchema).max(64).default([]),
    implementation: z.array(stageSpanSchema).max(64).default([]),
    qa: z.array(stageSpanSchema).max(64).default([]),
  }),
  prs: z.array(stagePrSchema).max(64).default([]),
});

export const stageEpicLsaSchema = z.object({ ws: z.string().max(64), epic: z.string().min(1).max(64), spans: z.array(stageSpanSchema).min(1).max(64) });

/** Recorded active seconds for one role and attribution point; totals reconcile with Agent hours. */
export const stageRoleTimeSchema = z.object({
  at: timestamp,
  ws: z.string().max(64).nullable().default(null),
  epic: z.string().max(64).nullable().default(null),
  ticket: z.string().max(64).nullable().default(null),
  role: z.string().min(1).max(40),
  seconds: z.number().int().positive(),
});

export const stageTimingSchema = z.object({
  schema: z.literal("tokenomics/stages@1"),
  generated: timestamp,
  workstreams: z.record(z.string().max(64), z.string().max(120)).default({}),
  tickets: z.array(stageTicketSchema).max(1000),
  epicLsa: z.array(stageEpicLsaSchema).max(1000).default([]),
  roleTime: z.array(stageRoleTimeSchema).max(10_000).default([]),
}).superRefine((data, context) => {
  const ticketKeys = new Set<string>(), prRefs = new Set<string>();
  for (const ticket of data.tickets) {
    if (ticketKeys.has(ticket.key)) context.addIssue({ code: "custom", message: `Duplicate ticket ${ticket.key}` });
    ticketKeys.add(ticket.key);
    for (const pr of ticket.prs) {
      if (prRefs.has(pr.ref)) context.addIssue({ code: "custom", message: `Duplicate PR ${pr.ref}` });
      prRefs.add(pr.ref);
    }
  }
});

export type StageSpanData = z.infer<typeof stageSpanSchema>;
export type StagePrData = z.infer<typeof stagePrSchema>;
export type StageTicketData = z.infer<typeof stageTicketSchema>;
export type StageEpicLsaData = z.infer<typeof stageEpicLsaSchema>;
export type StageRoleTimeData = z.infer<typeof stageRoleTimeSchema>;
export type StageTiming = z.infer<typeof stageTimingSchema>;

export const STAGE_KEYS = ["lsa", "implementation", "qa"] as const;
export type StageKey = (typeof STAGE_KEYS)[number];
export const STAGE_LABELS: Record<StageKey, string> = { lsa: "LSA", implementation: "Implementation", qa: "QA" };

/** Stable delivery role order for role-time bars, legends and details. Colors come from the usage Role palette. */
export const ROLE_TIME_KEYS = ["LSA", "SWE", "QA", "REV", "TPM", "AUD", "ADAM", "DIRECT"] as const;
export const ROLE_TIME_LABELS: Record<string, string> = {
  LSA: "LSA",
  SWE: "Implementation",
  QA: "QA",
  REV: "PR review",
  TPM: "TPM",
  AUD: "Audit",
  ADAM: "Adam",
  DIRECT: "Direct chat",
  OTHER: "No role",
};
export const ROLE_TIME_DETAIL_LIMIT = 512;
const ROLE_ID_PREFIX = "~r:";
export const ROLE_TIME_OVERFLOW_KEY = `${ROLE_ID_PREFIX}overflow`;
const ROLE_LABEL_LIMIT = 120;
const ROLE_UNSAFE_KEYS = new Set(Object.getOwnPropertyNames(Object.prototype));
const roleOwn = (record: Readonly<Record<string, unknown>> | null | undefined, key: string): unknown =>
  record && Object.hasOwn(record, key) ? record[key] : undefined;
export const ownRecordValue = <T>(record: Readonly<Record<string, T>> | null | undefined, key: string): T | undefined =>
  record && Object.hasOwn(record, key) ? record[key] : undefined;
export const roleSecondsOf = (roles: Readonly<Record<string, number>> | null | undefined, role: string): number | undefined =>
  ownRecordValue(roles, role);
/** Bounded, deterministic hash for internal role identities; the full role value lives in the role label map. */
function roleHash(value: string): string {
  let h1 = 1779033703, h2 = 3144134277, h3 = 1013904242, h4 = 2773480762;
  for (let index = 0; index < value.length; index++) {
    const code = value.charCodeAt(index);
    h1 = h2 ^ Math.imul(h1 ^ code, 597399067);
    h2 = h3 ^ Math.imul(h2 ^ code, 2869860233);
    h3 = h4 ^ Math.imul(h3 ^ code, 951274213);
    h4 = h1 ^ Math.imul(h4 ^ code, 2716044179);
  }
  h1 = Math.imul(h3 ^ (h1 >>> 18), 597399067);
  h2 = Math.imul(h4 ^ (h2 >>> 22), 2869860233);
  h3 = Math.imul(h1 ^ (h3 >>> 17), 951274213);
  h4 = Math.imul(h2 ^ (h4 >>> 19), 2716044179);
  h1 ^= h2 ^ h3 ^ h4; h2 ^= h1; h3 ^= h1; h4 ^= h1;
  return [h1, h2, h3, h4].map((word) => (word >>> 0).toString(16).padStart(8, "0")).join("");
}
/** Safe, bounded identities keep known and ordinary short roles unchanged; arbitrary values are hashed without truncation. */
export function roleIdentityOf(raw: string | null | undefined): string {
  const value = raw || "OTHER";
  if (value.length <= 120 && !value.startsWith(ROLE_ID_PREFIX) && !ROLE_UNSAFE_KEYS.has(value)) return value;
  return `${ROLE_ID_PREFIX}${roleHash(value)}`;
}
/** Human-readable role label; only the display label is shortened, with a stable suffix that keeps long names distinct. */
export function roleIdentityLabel(raw: string | null | undefined, identity = roleIdentityOf(raw)): string {
  const value = raw || "OTHER";
  const known = ownRecordValue(ROLE_TIME_LABELS, identity);
  if (known) return known;
  if (value.length <= ROLE_LABEL_LIMIT) return value;
  const digest = identity.startsWith(ROLE_ID_PREFIX) ? identity.slice(ROLE_ID_PREFIX.length) : roleHash(value);
  const suffix = `… ${digest.slice(0, 16)}`;
  return `${value.slice(0, ROLE_LABEL_LIMIT - suffix.length)}${suffix}`;
}
export function roleOfRaw(raw: string | null | undefined): { key: string; label: string } {
  const key = roleIdentityOf(raw);
  return { key, label: roleIdentityLabel(raw, key) };
}
export const roleTimeLabel = (role: string, labels?: unknown): string => {
  if (typeof labels === "object" && labels !== null) {
    const label = roleOwn(labels as Readonly<Record<string, unknown>>, role);
    if (typeof label === "string" && label) return label;
  }
  const known = ownRecordValue(ROLE_TIME_LABELS, role);
  return known ?? role;
};
export function roleTimeOrder(roles: Iterable<string>): string[] {
  const present = new Set(roles);
  const known = ROLE_TIME_KEYS.filter((role) => present.has(role));
  const extra = [...present].filter((role) => !(ROLE_TIME_KEYS as readonly string[]).includes(role)).sort();
  const overflow = extra.indexOf(ROLE_TIME_OVERFLOW_KEY);
  if (overflow >= 0 && overflow !== extra.length - 1) {
    extra.splice(overflow, 1);
    extra.push(ROLE_TIME_OVERFLOW_KEY);
  }
  return [...known, ...extra];
}
export type RoleDetailPlan = {
  roleOrder: string[];
  detailedOrder: string[];
  detailed: ReadonlySet<string>;
  overflowKey: string | null;
  overflowCount: number;
  roleLabels: Record<string, string>;
};
/** Keeps detail bounded by the existing roleOrder cap and folds only explicitly labelled overflow roles into one exact bucket. */
export function planRoleDetails(entries: Iterable<readonly [string, string]>, limit = ROLE_TIME_DETAIL_LIMIT): RoleDetailPlan {
  const labels = new Map<string, string>();
  for (const [key, label] of entries) if (key !== ROLE_TIME_OVERFLOW_KEY && !labels.has(key)) labels.set(key, label);
  const order = roleTimeOrder(labels.keys());
  const overflow = order.length > limit;
  const detailCount = overflow ? Math.max(0, limit - 1) : order.length;
  const detailedOrder = order.slice(0, detailCount);
  const overflowCount = overflow ? order.length - detailCount : 0;
  const overflowKey = overflow ? ROLE_TIME_OVERFLOW_KEY : null;
  const roleOrder = overflowKey ? [...detailedOrder, overflowKey] : [...detailedOrder];
  const roleLabels: Record<string, string> = {};
  for (const key of detailedOrder) Object.defineProperty(roleLabels, key, { value: labels.get(key) ?? roleTimeLabel(key), enumerable: true, writable: true, configurable: true });
  if (overflowKey) Object.defineProperty(roleLabels, overflowKey, { value: `Other roles (${overflowCount})`, enumerable: true, writable: true, configurable: true });
  return { roleOrder, detailedOrder, detailed: new Set(detailedOrder), overflowKey, overflowCount, roleLabels };
}
export function roleSecondsRecord(map: ReadonlyMap<string, number>, plan: RoleDetailPlan): Record<string, number> {
  const entries: [string, number][] = [];
  let overflow = 0;
  for (const role of plan.detailedOrder) {
    const seconds = map.get(role);
    if (seconds !== undefined) entries.push([role, seconds]);
  }
  for (const [role, seconds] of map) {
    if (plan.detailed.has(role)) continue;
    if (plan.overflowKey) overflow += seconds;
    else entries.push([role, seconds]);
  }
  if (plan.overflowKey && overflow > 0) entries.push([plan.overflowKey, overflow]);
  return Object.fromEntries(entries);
}

const count = z.number().finite().nonnegative();
const roleName = z.string().min(1).max(120);
const roleLabel = z.string().min(1).max(ROLE_LABEL_LIMIT);
const positiveSeconds = z.number().finite().positive();
const roleSecondsMap = z.record(roleName, positiveSeconds);
const roleCountsShape = {
  totalSeconds: count,
  /** Only roles with a recorded entry are present; undefined means no recorded time, not zero. */
  roleSeconds: roleSecondsMap,
  epicOnlySeconds: count,
  epicOnlyRoles: roleSecondsMap,
  unattributedSeconds: count,
  unattributedRoles: roleSecondsMap,
} as const;
const closeSeconds = (a: number, b: number) => Math.abs(a - b) <= Math.max(1e-6, Math.abs(b) * 1e-9);
const sumSeconds = (roles: Record<string, number>) => Object.values(roles).reduce((total, seconds) => total + seconds, 0);
function validateRoleBreakdown(value: { totalSeconds: number; roleSeconds: Record<string, number>; epicOnlySeconds: number; epicOnlyRoles: Record<string, number>; unattributedSeconds: number; unattributedRoles: Record<string, number> }, context: z.RefinementCtx): void {
  if (!closeSeconds(sumSeconds(value.roleSeconds), value.totalSeconds)) context.addIssue({ code: "custom", message: "Role seconds do not add up to total seconds" });
  if (!closeSeconds(sumSeconds(value.epicOnlyRoles), value.epicOnlySeconds)) context.addIssue({ code: "custom", message: "Epic-only role seconds do not add up" });
  if (!closeSeconds(sumSeconds(value.unattributedRoles), value.unattributedSeconds)) context.addIssue({ code: "custom", message: "Unattributed role seconds do not add up" });
}

export const roleTimeBreakdownSchema = z.object(roleCountsShape).superRefine(validateRoleBreakdown);
export type RoleTimeBreakdown = z.infer<typeof roleTimeBreakdownSchema>;

export const liveRoleTimingSchema = z.object({
  supported: z.boolean(),
  unsupportedBy: z.string().min(1).max(32).nullable(),
  rowsSupported: z.boolean(),
  hasRoleTime: z.boolean(),
  roleOrder: z.array(roleName).max(ROLE_TIME_DETAIL_LIMIT),
  roleLabels: z.record(roleName, roleLabel).optional(),
  roleOverflow: count.optional(),
  scaleMaxSeconds: count,
  scope: roleTimeBreakdownSchema,
  rows: z.array(z.object({ key: z.string().max(8192), ...roleCountsShape }).superRefine(validateRoleBreakdown)).max(100_000),
}).superRefine((value, context) => {
  const order = new Set<string>();
  for (const role of value.roleOrder) {
    if (order.has(role)) context.addIssue({ code: "custom", message: `Duplicate role-time role ${role}` });
    order.add(role);
  }
  for (const role of Object.keys(value.roleLabels ?? {})) if (!order.has(role)) context.addIssue({ code: "custom", message: `Role label ${role} is missing from the role order` });
  const rolesOf = (breakdown: RoleTimeBreakdown) => [...Object.keys(breakdown.roleSeconds), ...Object.keys(breakdown.epicOnlyRoles), ...Object.keys(breakdown.unattributedRoles)];
  for (const role of [...rolesOf(value.scope), ...value.rows.flatMap(rolesOf)]) if (!order.has(role)) context.addIssue({ code: "custom", message: `Role ${role} is missing from the role order` });
  const tolerance = (seconds: number) => Math.max(1e-6, Math.abs(seconds) * 1e-9);
  if (!value.supported && (value.rowsSupported || value.scope.totalSeconds > 0 || value.rows.length > 0 || value.scaleMaxSeconds > 0)) context.addIssue({ code: "custom", message: "Unsupported role timing cannot carry scope totals or rows" });
  if (!value.rowsSupported && value.rows.length) context.addIssue({ code: "custom", message: "Rows are not supported in this grouping, so no role rows may be sent" });
  if (value.scaleMaxSeconds + tolerance(value.scope.totalSeconds) < value.scope.totalSeconds) context.addIssue({ code: "custom", message: "The shared role-time scale is smaller than its scope" });
  const keys = new Set<string>();
  for (const row of value.rows) {
    if (keys.has(row.key)) context.addIssue({ code: "custom", message: `Duplicate role-time row ${row.key}` });
    keys.add(row.key);
    if (row.totalSeconds > value.scope.totalSeconds + tolerance(value.scope.totalSeconds)) context.addIssue({ code: "custom", message: "A role-time row exceeds its scope" });
    if (row.totalSeconds > value.scaleMaxSeconds + tolerance(value.scaleMaxSeconds)) context.addIssue({ code: "custom", message: "A role-time row exceeds the shared scale" });
  }
});
export type LiveRoleTiming = z.infer<typeof liveRoleTimingSchema>;

export const LIVE_TIMELINE_LIMIT = 50;
export const LIVE_TIMELINE_DAYS = 120;
export const LIVE_TIMELINE_PRS = 12;
const dayKey = z.string().regex(/^\d{4}-\d{2}-\d{2}$/);
export const liveTimelinePrSchema = z.object({
  ref: z.string().min(1).max(120),
  title: z.string().max(200),
  state: z.string().max(40),
  openedAt: timestamp.nullable(),
  mergedAt: timestamp.nullable(),
}).superRefine((pr, context) => {
  if (pr.openedAt !== null && pr.mergedAt !== null && Date.parse(pr.mergedAt) < Date.parse(pr.openedAt)) context.addIssue({ code: "custom", message: "A PR cannot merge before it opens" });
  if (pr.mergedAt !== null && pr.state !== "merged") context.addIssue({ code: "custom", message: "Only a merged PR may carry a merge timestamp" });
});
export type LiveTimelinePr = z.infer<typeof liveTimelinePrSchema>;

/** Elapsed clock seconds from verified opened to merged timestamps on a merged PR; null when missing, invalid or out of order. */
export function livePrOpenToMergeSeconds(pr: Pick<LiveTimelinePr, "state" | "openedAt" | "mergedAt">): number | null {
  if (pr.state !== "merged") return null;
  const opened = parseTimestamp(pr.openedAt), merged = parseTimestamp(pr.mergedAt);
  if (opened === null || merged === null || merged < opened) return null;
  return (merged - opened) / 1000;
}

const liveTimelineDaySchema = z.object({ day: dayKey, totalSeconds: positiveSeconds, roleSeconds: roleSecondsMap })
  .superRefine((day, context) => { if (!closeSeconds(sumSeconds(day.roleSeconds), day.totalSeconds)) context.addIssue({ code: "custom", message: "Daily role seconds do not add up" }); });

/** Compact live ticket evidence. No spans, waits or release facts are inferred from hourly ledger buckets. */
export const liveTicketTimelineSchema = z.object({
  key: z.string().min(1).max(8192),
  summary: z.string().max(240),
  ws: z.string().max(64),
  wsLabel: z.string().max(120),
  epic: z.string().max(64).nullable(),
  totalSeconds: count,
  roleSeconds: roleSecondsMap,
  days: z.array(liveTimelineDaySchema).max(LIVE_TIMELINE_DAYS),
  daysTruncated: z.boolean(),
  delivery: z.object({
    status: z.enum(["available", "unavailable"]),
    asOf: timestamp.nullable(),
    incomplete: z.boolean(),
    issueFound: z.boolean(),
    prs: z.array(liveTimelinePrSchema).max(LIVE_TIMELINE_PRS),
    prsTruncated: z.boolean(),
  }),
}).superRefine((timeline, context) => {
  if (!closeSeconds(sumSeconds(timeline.roleSeconds), timeline.totalSeconds)) context.addIssue({ code: "custom", message: "Timeline role seconds do not add up" });
  const days = new Set<string>();
  for (const day of timeline.days) {
    if (days.has(day.day)) context.addIssue({ code: "custom", message: `Duplicate timeline day ${day.day}` });
    if (days.size && [...days].at(-1)! >= day.day) context.addIssue({ code: "custom", message: "Timeline days must be in chronological order" });
    days.add(day.day);
  }
  if (timeline.daysTruncated && timeline.days.length !== LIVE_TIMELINE_DAYS) context.addIssue({ code: "custom", message: `A truncated day list keeps the latest ${LIVE_TIMELINE_DAYS} active days` });
  const { delivery } = timeline;
  if (delivery.status === "unavailable" && (delivery.asOf !== null || delivery.incomplete || delivery.issueFound || delivery.prs.length > 0 || delivery.prsTruncated)) context.addIssue({ code: "custom", message: "Unavailable delivery metadata cannot carry PR or issue evidence" });
  if (delivery.prsTruncated && delivery.prs.length !== LIVE_TIMELINE_PRS) context.addIssue({ code: "custom", message: `A truncated PR list keeps ${LIVE_TIMELINE_PRS} PRs` });
});
export type LiveTicketTimeline = z.infer<typeof liveTicketTimelineSchema>;

export const liveTimelinesSchema = z.object({
  rows: z.array(liveTicketTimelineSchema).max(LIVE_TIMELINE_LIMIT),
  omitted: count,
}).superRefine((value, context) => {
  const keys = new Set<string>();
  for (const row of value.rows) {
    if (keys.has(row.key)) context.addIssue({ code: "custom", message: `Duplicate live timeline ${row.key}` });
    keys.add(row.key);
  }
});
export type LiveTimelines = z.infer<typeof liveTimelinesSchema>;

export type RoleTimeSummary = {
  supported: boolean;
  unsupportedBy: string | null;
  rowsSupported: boolean;
  period: { from: string; to: string };
  roleOrder: string[];
  roleLabels?: Record<string, string>;
  roleOverflow?: number;
  hasRoleTime: boolean;
  scaleMaxSeconds: number;
  scope: RoleTimeBreakdown;
  rows: Record<string, RoleTimeBreakdown>;
};
export type StageRoleScope = {
  path: readonly { by: string; value: string }[];
  period: { from: string; to: string };
  group: string;
};

/** Joins a validated live role-time aggregate to the existing role-time summary shape. */
export function liveRoleSummary(roleTime: LiveRoleTiming, period: RoleTimeSummary["period"]): RoleTimeSummary {
  return {
    supported: roleTime.supported,
    unsupportedBy: roleTime.unsupportedBy,
    rowsSupported: roleTime.rowsSupported,
    period,
    roleOrder: roleTime.roleOrder,
    roleLabels: roleTime.roleLabels ?? {},
    roleOverflow: roleTime.roleOverflow ?? 0,
    hasRoleTime: roleTime.hasRoleTime,
    scaleMaxSeconds: roleTime.scaleMaxSeconds,
    scope: roleTime.scope,
    rows: Object.fromEntries(roleTime.rows.map(({ key, ...breakdown }) => [key, breakdown])),
  };
}

const emptyRoleTime = (): RoleTimeBreakdown => ({ totalSeconds: 0, roleSeconds: {}, epicOnlySeconds: 0, epicOnlyRoles: {}, unattributedSeconds: 0, unattributedRoles: {} });
type RoleTimeAccumulator = { totalSeconds: number; roleSeconds: Map<string, number>; epicOnlySeconds: number; epicOnlyRoles: Map<string, number>; unattributedSeconds: number; unattributedRoles: Map<string, number> };
const emptyRoleTimeAccumulator = (): RoleTimeAccumulator => ({ totalSeconds: 0, roleSeconds: new Map(), epicOnlySeconds: 0, epicOnlyRoles: new Map(), unattributedSeconds: 0, unattributedRoles: new Map() });
const addRoleSeconds = (map: Map<string, number>, role: string, seconds: number): void => { map.set(role, (map.get(role) ?? 0) + seconds); };
function addRoleTime(target: RoleTimeAccumulator, role: string, record: StageRoleTimeData): void {
  target.totalSeconds += record.seconds;
  addRoleSeconds(target.roleSeconds, role, record.seconds);
  if ((record.ticket ?? "") === "" && (record.epic ?? "") !== "") {
    target.epicOnlySeconds += record.seconds;
    addRoleSeconds(target.epicOnlyRoles, role, record.seconds);
  }
  if ((record.ws ?? "") === "") {
    target.unattributedSeconds += record.seconds;
    addRoleSeconds(target.unattributedRoles, role, record.seconds);
  }
}
const breakdownOfAccumulator = (acc: RoleTimeAccumulator, plan: RoleDetailPlan): RoleTimeBreakdown => ({
  totalSeconds: acc.totalSeconds,
  roleSeconds: roleSecondsRecord(acc.roleSeconds, plan),
  epicOnlySeconds: acc.epicOnlySeconds,
  epicOnlyRoles: roleSecondsRecord(acc.epicOnlyRoles, plan),
  unattributedSeconds: acc.unattributedSeconds,
  unattributedRoles: roleSecondsRecord(acc.unattributedRoles, plan),
});
export const ROLE_TIME_SCOPES = ["ws", "epic", "ticket"] as const;
const ROLE_SCOPES = new Set<string>(ROLE_TIME_SCOPES);
/** Role time follows Workstream, Epic and Ticket scope. A selected ticket keeps its scope above sessions. */
export function deriveRoleTiming(data: StageTiming, scope: StageRoleScope): RoleTimeSummary {
  const period = { from: scope.period.from, to: scope.period.to };
  const hasRoleTime = data.roleTime.length > 0;
  const unsupported = scope.path.find((step) => !ROLE_SCOPES.has(step.by));
  if (unsupported) {
    return { period, roleOrder: [], roleLabels: {}, roleOverflow: 0, hasRoleTime, supported: false, unsupportedBy: unsupported.by, rowsSupported: false, scaleMaxSeconds: 0, scope: emptyRoleTime(), rows: {} };
  }
  const startMs = Number.isFinite(osloMidnight(period.from)) ? osloMidnight(period.from) : -Infinity;
  const endMs = Number.isFinite(osloMidnight(period.to)) ? osloMidnight(addDays(period.to, 1)) : Infinity;
  const inPeriod = (record: StageRoleTimeData) => {
    const at = Date.parse(record.at);
    return at >= startMs && at < endMs;
  };
  const matchesPath = (record: StageRoleTimeData) => scope.path.every((step) => {
    if (step.by === "ws") return (record.ws ?? "") === step.value;
    if (step.by === "epic") return (record.epic ?? "") === step.value;
    return (record.ticket ?? "") === step.value;
  });
  const matched = data.roleTime.filter((record) => inPeriod(record) && matchesPath(record));
  const roleCache = new Map<string, { key: string; label: string }>();
  const roleFor = (raw: string) => {
    let role = roleCache.get(raw);
    if (!role) { role = roleOfRaw(raw); roleCache.set(raw, role); }
    return role;
  };
  const entriesFor = (records: readonly StageRoleTimeData[]) => {
    const entries = new Map<string, string>();
    for (const record of records) { const role = roleFor(record.role); if (!entries.has(role.key)) entries.set(role.key, role.label); }
    return entries;
  };
  const matchedEntries = entriesFor(matched);
  const allEntries = entriesFor(data.roleTime);
  // Regular scenarios keep missing roles within the cap; an oversized ledger plans only matched period/path roles.
  const plan = planRoleDetails(allEntries.size <= ROLE_TIME_DETAIL_LIMIT ? allEntries : matchedEntries);
  const resolved = matched.map((record) => ({ record, key: roleFor(record.role).key }));
  const rowsSupported = ROLE_SCOPES.has(scope.group);
  const summary = emptyRoleTimeAccumulator(), rows = new Map<string, RoleTimeAccumulator>();
  for (const { record, key: role } of resolved) {
    addRoleTime(summary, role, record);
    if (!rowsSupported) continue;
    const key = scope.group === "ws" ? record.ws ?? "" : scope.group === "epic" ? record.epic ?? "" : record.ticket ?? "";
    let row = rows.get(key);
    if (!row) rows.set(key, row = emptyRoleTimeAccumulator());
    addRoleTime(row, role, record);
  }
  const scopeSeconds = breakdownOfAccumulator(summary, plan);
  const rowBreakdowns = Object.fromEntries([...rows].map(([key, row]) => [key, breakdownOfAccumulator(row, plan)]));
  const scaleMaxSeconds = Math.max(scopeSeconds.totalSeconds, ...Object.values(rowBreakdowns).map((row) => row.totalSeconds), 0);
  return { period, roleOrder: plan.roleOrder, roleLabels: plan.roleLabels, roleOverflow: plan.overflowCount, hasRoleTime, supported: true, unsupportedBy: null, rowsSupported, scaleMaxSeconds, scope: scopeSeconds, rows: rowBreakdowns };
}

/** Exact role duration in hours, minutes or seconds; missing stays a dash, positive sub-seconds never become zero. */
export function formatRoleSeconds(seconds: number | null | undefined): string {
  if (seconds === null || seconds === undefined || !Number.isFinite(seconds)) return "—";
  if (seconds <= 0) return "0 m";
  if (seconds < 1) return "<1 s";
  if (seconds < 60) {
    const rounded = Math.round(seconds);
    return rounded >= 60 ? formatStageMinutes(rounded / 60) : `${rounded} s`;
  }
  return formatStageMinutes(seconds / 60);
}

/** Share of a row's role time; absent time stays a dash. */
export function formatRoleShare(seconds: number | null | undefined, totalSeconds: number): string {
  if (seconds === null || seconds === undefined || !Number.isFinite(seconds) || totalSeconds <= 0) return "—";
  const percent = (100 * seconds) / totalSeconds;
  if (percent <= 0) return "0%";
  return percent < 1 ? "<1%" : `${Math.round(percent)}%`;
}
/** Elapsed clock duration; a positive sub-minute value never rounds to zero, missing stays a dash. */
export function formatElapsedSeconds(seconds: number | null | undefined): string {
  if (seconds === null || seconds === undefined || !Number.isFinite(seconds) || seconds < 0) return "—";
  if (seconds === 0) return "0 s";
  if (seconds < 60) return `${Math.max(1, Math.round(seconds))} s`;
  return formatStageMinutes(seconds / 60);
}
export const PR_METRIC_DEFINITIONS = [
  { key: "opened-to-merge", label: "PR opened → merge" },
  { key: "merge-to-release", label: "Merge → release" },
] as const;
export type PrMetricKey = (typeof PR_METRIC_DEFINITIONS)[number]["key"];

export type StageScope = {
  path: readonly { by: string; value: string }[];
  period: { from: string; to: string };
};

export type StageSpanView = { id: string; stage: StageKey; label: string; startMs: number; endMs: number; minutes: number };
export type StagePrView = {
  ref: string;
  refShort: string;
  title: string;
  openedMs: number;
  mergedMs: number | null;
  release: { tag: string; verifiedAtMs: number; evidence: string } | null;
  openToMergeMinutes: number | null;
  mergeToReleaseMinutes: number | null;
};
export type StageReleaseView = { tag: string; verifiedAtMs: number; evidence: string; prRefs: string[] };
export type StageWaitView = { startMs: number; endMs: number; minutes: number; activeMinutes: number; label: string };
export type StageOverlapView = {
  aId: string;
  bId: string;
  aLabel: string;
  bLabel: string;
  aStage: StageKey;
  bStage: StageKey;
  startMs: number;
  endMs: number;
  minutes: number;
};

export type StageTicketView = {
  key: string;
  summary: string;
  ws: string;
  wsLabel: string;
  epic: string | null;
  stageMinutes: Record<StageKey, number | null>;
  stageSpans: StageSpanView[];
  prs: StagePrView[];
  overlaps: StageOverlapView[];
  waits: StageWaitView[];
  releases: StageReleaseView[];
  missingReleases: StagePrView[];
  unmergedPrs: StagePrView[];
  chips: string[];
  timelineMinMs: number;
  timelineMaxMs: number;
};

export type StageCoverage = {
  tickets: number;
  lsa: number;
  implementation: number;
  qa: number;
  prs: number;
  mergedPrs: number;
  verifiedReleasePrs: number;
  mergedWithoutRelease: number;
  unmergedPrs: number;
};

export type StageSummary = {
  unsupportedScope: boolean;
  unsupportedBy: string | null;
  period: { from: string; to: string };
  asOfMs: number;
  tickets: StageTicketView[];
  ticketCount: number;
  prCount: number;
  ticketStages: { stage: StageKey; label: string; medianMinutes: number | null; count: number; total: number }[];
  prMetrics: { key: PrMetricKey; label: string; medianMinutes: number | null; count: number; total: number }[];
  ticketScaleMaxMinutes: number | null;
  prScaleMaxMinutes: number | null;
  epicOnlyLsa: { epic: string; ws: string; minutes: number; spans: number }[];
  coverage: StageCoverage;
};

const MINUTE = 60_000;
const minutesBetween = (startMs: number, endMs: number) => (endMs - startMs) / MINUTE;
const emptyCoverage = (): StageCoverage => ({ tickets: 0, lsa: 0, implementation: 0, qa: 0, prs: 0, mergedPrs: 0, verifiedReleasePrs: 0, mergedWithoutRelease: 0, unmergedPrs: 0 });

/** Union of elapsed minutes; overlapping intervals inside one stage never count twice. */
export function unionMinutes(spans: readonly { start: string | number; end: string | number }[]): number {
  const intervals = spans
    .map((span) => ({ start: typeof span.start === "number" ? span.start : Date.parse(span.start), end: typeof span.end === "number" ? span.end : Date.parse(span.end) }))
    .filter((span) => Number.isFinite(span.start) && Number.isFinite(span.end) && span.end > span.start)
    .sort((a, b) => a.start - b.start || a.end - b.end);
  let total = 0, currentStart: number | null = null, currentEnd: number | null = null;
  for (const interval of intervals) {
    if (currentStart === null || currentEnd === null) { currentStart = interval.start; currentEnd = interval.end; continue; }
    if (interval.start > currentEnd) { total += currentEnd - currentStart; currentStart = interval.start; currentEnd = interval.end; }
    else if (interval.end > currentEnd) currentEnd = interval.end;
  }
  if (currentStart !== null && currentEnd !== null) total += currentEnd - currentStart;
  return total / MINUTE;
}

export function medianMinutes(values: readonly number[]): number | null {
  if (!values.length) return null;
  const sorted = [...values].sort((a, b) => a - b), middle = Math.floor(sorted.length / 2);
  return sorted.length % 2 ? sorted[middle]! : (sorted[middle - 1]! + sorted[middle]!) / 2;
}

const maxOrNull = (values: readonly (number | null)[]): number | null => {
  const present = values.filter((value): value is number => value !== null);
  return present.length ? Math.max(...present) : null;
};

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"] as const;
const two = (value: number) => String(value).padStart(2, "0");

export function formatStageMinutes(minutes: number | null | undefined): string {
  if (minutes === null || minutes === undefined || !Number.isFinite(minutes)) return "—";
  const rounded = Math.round(minutes);
  if (rounded <= 0) return "0 m";
  const hours = Math.floor(rounded / 60), rest = rounded % 60;
  if (!hours) return `${rest} m`;
  return rest ? `${hours} h ${rest} m` : `${hours} h`;
}

/** Exact UTC event time for the timeline and its accessible text. */
export function formatStageTime(ms: number): string {
  const date = new Date(ms);
  return `${date.getUTCDate()} ${MONTHS[date.getUTCMonth()]} ${date.getUTCFullYear()}, ${two(date.getUTCHours())}:${two(date.getUTCMinutes())} UTC`;
}

/** Short axis label; the chart states UTC and the exact event list carries full times. */
export function formatStageShortTime(ms: number): string {
  const date = new Date(ms);
  return `${date.getUTCDate()} ${MONTHS[date.getUTCMonth()]}, ${two(date.getUTCHours())}:${two(date.getUTCMinutes())}`;
}

/** Exact range, compact when both ends fall on the same UTC day. */
export function formatStageRange(startMs: number, endMs: number): string {
  const start = new Date(startMs), end = new Date(endMs);
  const sameDay = start.getUTCFullYear() === end.getUTCFullYear() && start.getUTCMonth() === end.getUTCMonth() && start.getUTCDate() === end.getUTCDate();
  if (sameDay) return `${start.getUTCDate()} ${MONTHS[start.getUTCMonth()]} ${start.getUTCFullYear()}, ${two(start.getUTCHours())}:${two(start.getUTCMinutes())}–${two(end.getUTCHours())}:${two(end.getUTCMinutes())} UTC`;
  return `${formatStageTime(startMs)} → ${formatStageTime(endMs)}`;
}

function addChip(chips: string[], text: string): void {
  if (!chips.includes(text)) chips.push(text);
}

function buildTicketView(ticket: StageTicketData, workstreams: Record<string, string>, asOfMs: number): StageTicketView {
  const stageSpans: StageSpanView[] = [];
  for (const stage of STAGE_KEYS) {
    ticket.stages[stage].forEach((span, index) => {
      const startMs = Date.parse(span.start), endMs = Date.parse(span.end);
      stageSpans.push({ id: `${ticket.key}:${stage}:${index}`, stage, label: span.label ?? STAGE_LABELS[stage], startMs, endMs, minutes: minutesBetween(startMs, endMs) });
    });
  }
  stageSpans.sort((a, b) => a.startMs - b.startMs || a.endMs - b.endMs || a.id.localeCompare(b.id));
  const stageMinutes = Object.fromEntries(STAGE_KEYS.map((stage) => [stage, ticket.stages[stage].length ? unionMinutes(ticket.stages[stage]) : null])) as Record<StageKey, number | null>;

  const overlaps: StageOverlapView[] = [];
  for (let i = 0; i < stageSpans.length; i += 1) for (let j = i + 1; j < stageSpans.length; j += 1) {
    const a = stageSpans[i]!, b = stageSpans[j]!;
    const startMs = Math.max(a.startMs, b.startMs), endMs = Math.min(a.endMs, b.endMs);
    if (endMs > startMs) overlaps.push({ aId: a.id, bId: b.id, aLabel: a.label, bLabel: b.label, aStage: a.stage, bStage: b.stage, startMs, endMs, minutes: minutesBetween(startMs, endMs) });
  }
  overlaps.sort((a, b) => a.startMs - b.startMs || a.aId.localeCompare(b.aId) || a.bId.localeCompare(b.bId));

  const waits: StageWaitView[] = [];
  const qaSpans = stageSpans.filter((span) => span.stage === "qa").sort((a, b) => a.startMs - b.startMs || a.endMs - b.endMs);
  let qaEnd: number | null = null;
  for (const qa of qaSpans) {
    if (qaEnd !== null && qa.startMs > qaEnd) {
      // A gap between QA rounds can contain other active work; it is a wait span, not idle time.
      const gapStart = qaEnd;
      const activeInside = unionMinutes(stageSpans
        .map((span) => ({ start: Math.max(span.startMs, gapStart), end: Math.min(span.endMs, qa.startMs) }))
        .filter((span) => span.end > span.start));
      waits.push({ startMs: gapStart, endMs: qa.startMs, minutes: minutesBetween(gapStart, qa.startMs), activeMinutes: activeInside, label: "Wait between QA rounds" });
    }
    qaEnd = qaEnd === null ? qa.endMs : Math.max(qaEnd, qa.endMs);
  }

  const prs: StagePrView[] = ticket.prs.map((pr) => {
    const openedMs = Date.parse(pr.openedAt);
    const mergedMs = pr.mergedAt === null ? null : Date.parse(pr.mergedAt);
    const release = pr.release === null ? null : { tag: pr.release.tag, verifiedAtMs: Date.parse(pr.release.verifiedAt), evidence: pr.release.evidence };
    return {
      ref: pr.ref,
      refShort: pr.ref.includes("#") ? `#${pr.ref.split("#").at(-1)}` : pr.ref,
      title: pr.title,
      openedMs,
      mergedMs,
      release,
      openToMergeMinutes: mergedMs === null ? null : minutesBetween(openedMs, mergedMs),
      mergeToReleaseMinutes: mergedMs === null || release === null ? null : minutesBetween(mergedMs, release.verifiedAtMs),
    };
  }).sort((a, b) => a.openedMs - b.openedMs || a.ref.localeCompare(b.ref));

  const releaseMap = new Map<string, StageReleaseView>();
  for (const pr of prs) if (pr.release) {
    const key = `${pr.release.tag}|${pr.release.verifiedAtMs}`;
    const existing = releaseMap.get(key);
    if (existing) { if (!existing.prRefs.includes(pr.ref)) existing.prRefs.push(pr.ref); }
    else releaseMap.set(key, { tag: pr.release.tag, verifiedAtMs: pr.release.verifiedAtMs, evidence: pr.release.evidence, prRefs: [pr.ref] });
  }
  const releases = [...releaseMap.values()].sort((a, b) => a.verifiedAtMs - b.verifiedAtMs || a.tag.localeCompare(b.tag));
  const missingReleases = prs.filter((pr) => pr.mergedMs !== null && pr.release === null);
  const unmergedPrs = prs.filter((pr) => pr.mergedMs === null);

  const times: number[] = [];
  for (const span of stageSpans) times.push(span.startMs, span.endMs);
  for (const wait of waits) times.push(wait.startMs, wait.endMs);
  for (const pr of prs) {
    times.push(pr.openedMs);
    if (pr.mergedMs !== null) times.push(pr.mergedMs);
    if (pr.release) times.push(pr.release.verifiedAtMs);
    else if (pr.mergedMs === null) times.push(Math.max(asOfMs, pr.openedMs));
  }
  const timelineMinMs = times.length ? Math.min(...times) : asOfMs;
  const timelineMaxMs = times.length ? Math.max(...times) : asOfMs;

  const chips: string[] = [];
  for (const stage of STAGE_KEYS) if (stageMinutes[stage] === null) addChip(chips, `No ${STAGE_LABELS[stage]} evidence`);
  if (!prs.length) addChip(chips, "No PR evidence");
  else {
    if (missingReleases.length) addChip(chips, "No release evidence");
    if (unmergedPrs.length) addChip(chips, unmergedPrs.length === 1 ? "PR not merged" : `${unmergedPrs.length} PRs not merged`);
    if (prs.every((pr) => pr.release !== null)) addChip(chips, prs.length === 1 ? "Release verified" : "Releases verified");
    else {
      const released = prs.length - missingReleases.length - unmergedPrs.length;
      if (released > 0) addChip(chips, `${released} of ${prs.length} released`);
    }
  }

  return {
    key: ticket.key,
    summary: ticket.summary,
    ws: ticket.ws,
    wsLabel: workstreams[ticket.ws] ?? ticket.ws,
    epic: ticket.epic,
    stageMinutes,
    stageSpans,
    prs,
    overlaps,
    waits,
    releases,
    missingReleases,
    unmergedPrs,
    chips,
    timelineMinMs,
    timelineMaxMs,
  };
}

export function deriveStageTiming(data: StageTiming, scope: StageScope): StageSummary {
  const asOfMs = Date.parse(data.generated);
  const period = { from: scope.period.from, to: scope.period.to };
  const unsupported = scope.path.find((step) => !["ws", "epic", "ticket"].includes(step.by));
  const ticketStagesEmpty = STAGE_KEYS.map((stage) => ({ stage, label: STAGE_LABELS[stage], medianMinutes: null, count: 0, total: 0 }));
  const prMetricsEmpty = PR_METRIC_DEFINITIONS.map((definition) => ({ key: definition.key, label: definition.label, medianMinutes: null, count: 0, total: 0 }));
  if (unsupported) {
    return {
      unsupportedScope: true, unsupportedBy: unsupported.by, period, asOfMs, tickets: [], ticketCount: 0, prCount: 0,
      ticketStages: ticketStagesEmpty, prMetrics: prMetricsEmpty, ticketScaleMaxMinutes: null, prScaleMaxMinutes: null,
      epicOnlyLsa: [], coverage: emptyCoverage(),
    };
  }

  const startMs = Number.isFinite(osloMidnight(scope.period.from)) ? osloMidnight(scope.period.from) : -Infinity;
  const endMs = Number.isFinite(osloMidnight(scope.period.to)) ? osloMidnight(addDays(scope.period.to, 1)) : Infinity;
  const inPeriod = (start: number, end: number) => start < endMs && end > startMs;
  const wsFilter = scope.path.find((step) => step.by === "ws")?.value;
  const epicFilter = scope.path.find((step) => step.by === "epic")?.value;
  const ticketFilter = scope.path.find((step) => step.by === "ticket")?.value;
  const pathMatches = (ticket: StageTicketData) =>
    (wsFilter === undefined || ticket.ws === wsFilter)
    && (epicFilter === undefined || (ticket.epic ?? "") === epicFilter)
    && (ticketFilter === undefined || ticket.key === ticketFilter);
  const hasActivityInPeriod = (ticket: StageTicketData): boolean => {
    if (STAGE_KEYS.some((stage) => ticket.stages[stage].some((span) => inPeriod(Date.parse(span.start), Date.parse(span.end))))) return true;
    return ticket.prs.some((pr) => {
      const opened = Date.parse(pr.openedAt);
      const merged = pr.mergedAt === null ? null : Date.parse(pr.mergedAt);
      const verified = pr.release === null ? null : Date.parse(pr.release.verifiedAt);
      return inPeriod(opened, merged ?? Math.max(asOfMs, opened))
        || (merged !== null && verified !== null && inPeriod(merged, verified));
    });
  };

  const scopedTickets = data.tickets.filter(pathMatches);
  const tickets = scopedTickets.filter(hasActivityInPeriod).map((ticket) => buildTicketView(ticket, data.workstreams, asOfMs));
  const ticketStages = STAGE_KEYS.map((stage) => {
    const values = tickets.map((ticket) => ticket.stageMinutes[stage]).filter((value): value is number => value !== null);
    return { stage, label: STAGE_LABELS[stage], medianMinutes: medianMinutes(values), count: values.length, total: tickets.length };
  });
  const allPrs = tickets.flatMap((ticket) => ticket.prs);
  const prMetrics = PR_METRIC_DEFINITIONS.map((definition) => {
    const values = allPrs
      .map((pr) => definition.key === "opened-to-merge" ? pr.openToMergeMinutes : pr.mergeToReleaseMinutes)
      .filter((value): value is number => value !== null);
    return { key: definition.key, label: definition.label, medianMinutes: medianMinutes(values), count: values.length, total: allPrs.length };
  });

  const ticketScaleMaxMinutes = maxOrNull(ticketStages.map((row) => row.medianMinutes));
  const prScaleMaxMinutes = maxOrNull(prMetrics.map((row) => row.medianMinutes));

  const scopedTicket = ticketFilter === undefined ? undefined : scopedTickets[0];
  const epicSpans = new Map<string, { epic: string; ws: string; spans: { start: number; end: number }[] }>();
  for (const row of data.epicLsa) {
    if (wsFilter !== undefined && row.ws !== wsFilter) continue;
    if (epicFilter !== undefined && row.epic !== epicFilter) continue;
    if (epicFilter === undefined && ticketFilter !== undefined && row.epic !== scopedTicket?.epic) continue;
    const spans = row.spans
      .map((span) => ({ start: Date.parse(span.start), end: Date.parse(span.end) }))
      .filter((span) => inPeriod(span.start, span.end));
    if (!spans.length) continue;
    const key = `${row.ws}|${row.epic}`;
    const existing = epicSpans.get(key);
    if (existing) existing.spans.push(...spans);
    else epicSpans.set(key, { epic: row.epic, ws: row.ws, spans });
  }
  const epicOnlyLsa = [...epicSpans.values()].map((row) => ({ epic: row.epic, ws: row.ws, minutes: unionMinutes(row.spans), spans: row.spans.length })).sort((a, b) => a.epic.localeCompare(b.epic));

  const coverage: StageCoverage = {
    tickets: tickets.length,
    lsa: ticketStages[0]!.count,
    implementation: ticketStages[1]!.count,
    qa: ticketStages[2]!.count,
    prs: allPrs.length,
    mergedPrs: allPrs.filter((pr) => pr.mergedMs !== null).length,
    verifiedReleasePrs: allPrs.filter((pr) => pr.release !== null).length,
    mergedWithoutRelease: allPrs.filter((pr) => pr.mergedMs !== null && pr.release === null).length,
    unmergedPrs: allPrs.filter((pr) => pr.mergedMs === null).length,
  };

  return {
    unsupportedScope: false,
    unsupportedBy: null,
    period,
    asOfMs,
    tickets,
    ticketCount: tickets.length,
    prCount: allPrs.length,
    ticketStages,
    prMetrics,
    ticketScaleMaxMinutes,
    prScaleMaxMinutes,
    epicOnlyLsa,
    coverage,
  };
}

import { defineRpc } from "@getpaseo/plugin";
import { z } from "zod";
import { tokenomicsQuerySchema, type TokenomicsLive, type TokenomicsQuery } from "./tokenomics";
import { addDays, dayOf, osloMidnight, periodDays, tokenomicsCsv } from "./tokenomics-model";
import {
  LIVE_TIMELINE_DAYS,
  LIVE_TIMELINE_LIMIT,
  LIVE_TIMELINE_PRS,
  ROLE_TIME_SCOPES,
  liveRoleTimingSchema,
  liveTimelinesSchema,
  parseTimestamp,
  planRoleDetails,
  roleOfRaw,
  roleSecondsRecord,
  stageTimingSchema,
  type LiveRoleTiming,
  type LiveTicketTimeline,
  type LiveTimelines,
  type LiveTimelinePr,
  type RoleDetailPlan,
  type RoleTimeBreakdown,
} from "./tokenomics-stages";

/** Every recorded request counted once (pipeline/usage_ledger.py). Values are positional; see its docstring. */
const text = z.string().max(8192), count = z.number().finite().nonnegative(), index = count.int();
const sessionSchema = z.tuple([text, text, text, text, text, text.nullable(), text.nullable(), text.nullable(), text]);
const usageFactSchema = z.tuple([index, index, index, count, count, count, count, count, count, count]);
export const usageLedgerSchema = z.object({
  schema: z.literal("tokenomics/usage@1"), generated: z.iso.datetime({ offset: true }), newest: z.iso.datetime({ offset: true }), since: z.iso.datetime({ offset: true }),
  gaps: z.array(z.tuple([z.iso.datetime({ offset: true }), z.iso.datetime({ offset: true })])).max(10_000), jiraBase: text,
  workstreams: z.array(z.tuple([text, text, text])).max(4096), issues: z.record(text, z.tuple([text, text])),
  roles: z.array(z.tuple([text, text])).max(64), models: z.array(z.tuple([text, text])).max(4096),
  sessions: z.array(sessionSchema).max(500_000), facts: z.array(usageFactSchema).max(2_000_000),
  /** Seconds the agent worked, one per fact; a ledger written before hours were recorded has none. */
  active: z.array(count).optional(),
}).superRefine((d, context) => {
  if (d.facts.some((f) => f[1] >= d.sessions.length || f[2] >= d.models.length)) context.addIssue({ code: "custom", message: "A usage row names an unknown session or model" });
  if (d.active && d.active.length !== d.facts.length) context.addIssue({ code: "custom", message: "Working time and usage rows differ in number" });
});
export type UsageLedger = z.infer<typeof usageLedgerSchema>;
type Session = UsageLedger["sessions"][number];
type Fact = UsageLedger["facts"][number];

export const USAGE_GROUPS = { ws: "Workstreams", epic: "Epics", ticket: "Tickets", role: "Roles", model: "Models", tool: "Tools", session: "Sessions" } as const;
export type UsageGroup = keyof typeof USAGE_GROUPS;
export const USAGE_SPLITS = { role: "Role", vendor: "Provider", tool: "Tool" } as const;
/** Each colour belongs to one name, so filtering never repaints a role. Names beyond the eight slots share "Other". */
export const SPLIT_ORDER = {
  role: ["SWE", "ADAM", "QA", "REV", "LSA", "TPM", "AUD", "DIRECT"],
  vendor: ["OpenAI", "Anthropic", "DeepSeek", "Z.ai", "OpenRouter"], tool: ["Codex", "Claude Code", "OpenCode", "Copilot CLI"],
} as const satisfies Record<keyof typeof USAGE_SPLITS, readonly string[]>;
const ROLE_NAMES: Record<string, string> = { SWE: "Builder (SWE)", ADAM: "Adam (lead chats)", QA: "QA", REV: "PR reviewer", LSA: "Architect lead (LSA)", TPM: "Program manager (TPM)", AUD: "Auditor", SA: "Architect (SA)", ECW: "Watchdog", COMMITTEE: "Committee", ADVISOR: "Advisor", DIRECT: "Direct chat, no seat", OTHER: "Chat without a role" };
const ROLE_SPLIT_NAMES: Record<string, string> = { LSA: "LSA", TPM: "TPM", SWE: "SWE", ADAM: "Adam", AUD: "Auditor", SA: "Architect", ECW: "Watchdog", DIRECT: "Direct chat", REV: "PR review", OTHER: "No role" };
const ownName = (names: Readonly<Record<string, string>>, key: string): string | undefined => Object.hasOwn(names, key) ? names[key] : undefined;
export const splitName = (split: keyof typeof USAGE_SPLITS, key: string) => split === "role" ? (ownName(ROLE_SPLIT_NAMES, key) ?? ownName(ROLE_NAMES, key) ?? key) : key;
const NONE: Partial<Record<UsageGroup, string>> = { ws: "No workstream", epic: "No epic", ticket: "No ticket" };
/** The next question when a row is opened: which epics, which tickets, which sessions. */
export function nextGroup(by: UsageGroup, value: string, path: readonly { by: UsageGroup }[]): UsageGroup {
  const chain: Record<UsageGroup, UsageGroup[]> = { ws: ["epic", "session"], epic: ["ticket", "session"], ticket: ["session"], role: ["epic", "session"], model: ["role", "epic", "session"], tool: ["model", "role", "session"], session: ["model"] };
  return value === "" ? "session" : chain[by].find((g) => g !== by && !path.some((p) => p.by === g)) ?? "session";
}

const totalsSchema = z.object({ tokens: count, cost: count, hours: count.default(0), requests: count, sessions: count, fresh: count, read: count, write: count, output: count, unpriced: count });
export type UsageTotals = z.infer<typeof totalsSchema>;
/** The total each measure ranks and draws. */
export const USAGE_MEASURES = { tok: "tokens", cost: "cost", act: "hours" } as const satisfies Record<TokenomicsQuery["usage"]["measure"], keyof UsageTotals>;
const partsSchema = z.array(z.tuple([text, count]));
export const usageViewSchema = z.object({
  status: z.enum(["ready", "unavailable"]), message: text, revision: text.nullable(), generated: text, newest: text, jiraBase: text,
  period: z.object({ from: text, to: text, label: text, prior: text.nullable() }), totals: totalsSchema, prior: totalsSchema.nullable(), timed: z.boolean().default(false),
  step: z.enum(["hour", "day", "week"]), series: z.array(z.object({ at: text, label: text, tokens: count, cost: count, hours: count.default(0), requests: count, parts: partsSchema, incomplete: z.boolean() })).max(4096),
  rows: z.array(z.object({ key: text, label: text, title: text, note: text, totals: totalsSchema, prior: count.nullable(), parts: partsSchema })).max(100_000), rowCount: count, rest: count,
  path: z.array(z.object({ by: text, value: text, label: text, title: text })),
  coverage: z.object({ epic: count, workstream: count, unpricedModels: z.array(text), gaps: z.array(z.tuple([text, text])), priorGaps: z.array(z.tuple([text, text])), since: text, partialBefore: z.boolean(), tools: z.array(z.object({ name: text, tokens: count, last: text })) }),
  options: z.object({ period: z.array(z.object({ value: text, label: text })) }),
  /** Compact live aggregates from the ledger's recorded active seconds; absent when the ledger is untimed. */
  roleTime: liveRoleTimingSchema.optional(),
  /** Compact live task timelines for visible task rows or a selected task; no raw delivery or stage records. */
  timelines: liveTimelinesSchema.optional(),
  /** Synthetic rich demo data, supplied only by the tokenomics-stages scenario; live reads leave it absent. */
  stages: stageTimingSchema.optional(),
});
export type UsageView = z.infer<typeof usageViewSchema>;
export const readUsage = defineRpc({ name: "tokenomics.usage", input: tokenomicsQuerySchema, output: usageViewSchema });

const blank = (): UsageTotals & { ids: Set<number> } => ({ tokens: 0, cost: 0, hours: 0, requests: 0, sessions: 0, fresh: 0, read: 0, write: 0, output: 0, unpriced: 0, ids: new Set() });
type Sum = ReturnType<typeof blank>;
const tokensOf = (f: Fact) => f[3] + f[4] + f[5] + f[6];
function add(a: Sum, f: Fact, hours: number): void {
  a.hours += hours;
  a.tokens += tokensOf(f); a.fresh += f[3]; a.read += f[4]; a.write += f[5]; a.output += f[6]; a.requests += f[7]; a.cost += f[8]; a.unpriced += f[9]; a.ids.add(f[1]);
}
const done = ({ ids, ...a }: Sum): UsageTotals => ({ ...a, sessions: ids.size });
const day = (iso: string) => new Date(`${iso}T12:00:00Z`).toLocaleDateString("en-GB", { day: "numeric", month: "short", timeZone: "UTC" });
const periods = (last: string, months: string[] = []) => [{ value: "1", label: last }, ...[7, 14, 30, 90].map((n) => ({ value: String(n), label: `${n} days` })),
  ...months.map((m) => ({ value: `m:${m}`, label: new Date(`${m}-15T12:00:00Z`).toLocaleDateString("en-GB", { month: "long", year: "numeric", timeZone: "UTC" }) })), { value: "all", label: "All time" }];
export const emptyUsage = (message: string): UsageView => ({ status: "unavailable", message, revision: null, generated: "", newest: "", jiraBase: "", period: { from: "", to: "", label: "", prior: null }, totals: done(blank()), prior: null, timed: false, step: "day", series: [], rows: [], rowCount: 0, rest: 0, path: [], coverage: { epic: 0, workstream: 0, unpricedModels: [], gaps: [], priorGaps: [], since: "", partialBefore: false, tools: [] }, options: { period: periods("Today") } });

/** A ledger without working time cannot rank by it. */
const measureOf = (d: UsageLedger, q: TokenomicsQuery) => q.usage.measure === "act" && !d.active ? "tok" : q.usage.measure;
const ROLE_SCOPE_SET = new Set<string>(ROLE_TIME_SCOPES);
type RoleAccumulator = { totalSeconds: number; roleSeconds: Map<string, number>; epicOnlySeconds: number; epicOnlyRoles: Map<string, number>; unattributedSeconds: number; unattributedRoles: Map<string, number> };
const emptyRoleAccumulator = (): RoleAccumulator => ({ totalSeconds: 0, roleSeconds: new Map(), epicOnlySeconds: 0, epicOnlyRoles: new Map(), unattributedSeconds: 0, unattributedRoles: new Map() });
const emptyRoleBreakdown = (): RoleTimeBreakdown => ({ totalSeconds: 0, roleSeconds: {}, epicOnlySeconds: 0, epicOnlyRoles: {}, unattributedSeconds: 0, unattributedRoles: {} });
const addSeconds = (map: Map<string, number>, key: string, seconds: number): void => { map.set(key, (map.get(key) ?? 0) + seconds); };
function addRoleFact(target: RoleAccumulator, role: string, seconds: number, s: Session): void {
  if (!(seconds > 0)) return;
  target.totalSeconds += seconds;
  addSeconds(target.roleSeconds, role, seconds);
  const epic = s[6] ?? "", ticket = s[7] ?? "";
  if (!ticket && epic) { target.epicOnlySeconds += seconds; addSeconds(target.epicOnlyRoles, role, seconds); }
  if (!(s[5] ?? "")) { target.unattributedSeconds += seconds; addSeconds(target.unattributedRoles, role, seconds); }
}
function breakdownOf(acc: RoleAccumulator, plan: RoleDetailPlan): RoleTimeBreakdown {
  return {
    totalSeconds: acc.totalSeconds,
    roleSeconds: roleSecondsRecord(acc.roleSeconds, plan),
    epicOnlySeconds: acc.epicOnlySeconds,
    epicOnlyRoles: roleSecondsRecord(acc.epicOnlyRoles, plan),
    unattributedSeconds: acc.unattributedSeconds,
    unattributedRoles: roleSecondsRecord(acc.unattributedRoles, plan),
  };
}
const validTimestamp = (value: string | null | undefined): string | null => typeof value === "string" && parseTimestamp(value) !== null ? value : null;
const LIVE_PR_REF_LIMIT = 120;
type RawLiveTimelinePr = Omit<LiveTimelinePr, "ref"> & { rawRef: string };
/** Code-unit order keeps label assignment deterministic even where localeCompare treats distinct strings alike. */
const exactOrder = (a: string, b: string): number => (a < b ? -1 : a > b ? 1 : 0);
/** Human-readable head…tail display within the schema bound; the trailing PR number stays at the end. */
function livePrRefLabel(raw: string, marker = ""): string {
  if (raw.length <= LIVE_PR_REF_LIMIT) return raw;
  const hashAt = raw.lastIndexOf("#");
  const number = hashAt >= 0 ? raw.slice(hashAt) : "", stem = number ? raw.slice(0, hashAt) : raw;
  const available = LIVE_PR_REF_LIMIT - 1 - marker.length;
  const tailBudget = Math.min(available - 1, Math.max(60, number.length + 1));
  const numberPart = number.length <= tailBudget ? number : number.slice(-tailBudget);
  const tailStemBudget = tailBudget - numberPart.length;
  const tailStem = tailStemBudget > 0 ? stem.slice(-tailStemBudget) : "";
  return `${stem.slice(0, available - tailBudget)}…${marker}${tailStem}${numberPart}`;
}
/** Reserve short labels, keep noncolliding long labels, then bound and distinguish every colliding long label. */
function livePrRefLabels(rawRefs: readonly string[]): string[] {
  const assigned = new Map<string, string>(), used = new Set<string>(), longs: string[] = [];
  for (const raw of rawRefs) {
    if (raw.length <= LIVE_PR_REF_LIMIT) { assigned.set(raw, raw); used.add(raw); }
    else longs.push(raw);
  }
  const ordered = [...new Set(longs)].sort(exactOrder), baseLabels = new Map<string, string>(), baseGroups = new Map<string, string[]>();
  for (const raw of ordered) {
    const base = livePrRefLabel(raw);
    baseLabels.set(raw, base);
    const group = baseGroups.get(base);
    if (group) group.push(raw); else baseGroups.set(base, [raw]);
  }
  for (const raw of ordered) {
    const base = baseLabels.get(raw)!;
    if (baseGroups.get(base)!.length === 1 && !used.has(base)) { assigned.set(raw, base); used.add(base); }
  }
  const maxVariants = rawRefs.length + 1, width = String(maxVariants).length;
  for (const raw of ordered) {
    if (assigned.has(raw)) continue;
    let label = "";
    for (let attempt = 1; attempt <= maxVariants && !label; attempt += 1) {
      const candidate = livePrRefLabel(raw, `~${String(attempt).padStart(width, "0")}`);
      if (!used.has(candidate)) label = candidate;
    }
    if (!label) throw new Error("Unable to distinguish PR reference");
    assigned.set(raw, label); used.add(label);
  }
  return rawRefs.map((raw) => assigned.get(raw)!);
}
/** Checks run once a day; after a day and a half one was missed, as in the collector's own list of gaps. */
const CHECK_LATE_MS = 36 * 3600_000;
function usageViewInternal(d: UsageLedger, q: TokenomicsQuery, revision: string, limit: number, now: number, delivery: TokenomicsLive["delivery"] | null | undefined, projectRoleTimeline: boolean): UsageView {
  const { by, split, path } = q.usage, measure = measureOf(d, q), generated = Date.parse(d.generated), today = dayOf(generated);
  const first = d.facts.length ? dayOf(d.facts[0]![0] * 3600000) : today;
  const chosen = periodDays({ period: q.usage.period }, today), from = chosen?.[0] ?? first, to = chosen && chosen[1] < today ? chosen[1] : today;
  if (from > to) return { ...emptyUsage("The period starts after it ends."), revision };
  const hourOf = (iso: string) => osloMidnight(iso) / 3600000, lo = hourOf(from), hi = hourOf(addDays(to, 1));
  const length = Math.round((hi - lo) / 24), before = addDays(from, -length), since = dayOf(Date.parse(d.since));
  // Before the first daily check only what the tools still held is known, so a comparison there would invent growth.
  const priorLo = chosen?.[0] && before >= since ? hourOf(before) : null;
  /** The last day ends at the last check, so the earlier period stops at the same hour. */
  const ahead = to === today ? hi - Math.floor(generated / 3600000) - 1 : 0;

  const workstreams = new Map(d.workstreams.map(([key, name]) => [key, name]));
  const valueOf = (group: UsageGroup, s: Session, f: Fact): string => group === "ws" ? s[5] ?? "" : group === "epic" ? s[6] ?? "" : group === "ticket" ? s[7] ?? ""
    : group === "role" ? s[8] : group === "model" ? d.models[f[2]]![0] : group === "tool" ? s[3] : s[0];
  const partOf = (s: Session, f: Fact) => { const key = split === "role" ? s[8] : split === "tool" ? s[3] : d.models[f[2]]![1]; return (SPLIT_ORDER[split] as readonly string[]).includes(key) ? key : "Other"; };
  const size = (f: Fact, hours: number) => measure === "cost" ? f[8] : measure === "act" ? hours : tokensOf(f), sizeOf = (a: UsageTotals) => a[USAGE_MEASURES[measure]];
  const inPath = (s: Session, f: Fact) => path.every((p) => valueOf(p.by, s, f) === p.value);
  const naming = (group: UsageGroup, value: string, s?: Session): { label: string; title: string } =>
    value === "" ? { label: NONE[group] ?? "Unknown", title: "" }
      : group === "ws" ? { label: workstreams.get(value) ?? value, title: "" }
        : group === "epic" || group === "ticket" ? { label: value, title: d.issues[value]?.[0] ?? "" }
          : group === "role" ? { label: ownName(ROLE_NAMES, value) ?? value, title: "" }
            : group === "session" ? { label: s?.[1] || value, title: s && s[2] !== s[1] ? s[2] : "" } : { label: value.split("/").at(-1)!, title: value.includes("/") ? value : "" };

  const step = length <= 1 ? "hour" : length <= 45 ? "day" : "week";
  const starts: { at: string; label: string; from: number; to: number }[] = [];
  if (step === "hour") for (let h = lo; h < hi; h++) starts.push({ at: new Date(h * 3600000).toISOString(), label: new Date(h * 3600000).toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit", timeZone: "Europe/Oslo" }), from: h, to: h + 1 });
  else for (let at = from; at <= to; at = addDays(at, step === "day" ? 1 : 7)) { const end = addDays(at, step === "day" ? 1 : 7); starts.push({ at, label: step === "day" ? day(at) : `Week of ${day(at)}`, from: hourOf(at), to: hourOf(end) }); }
  /** A day has 23 or 25 hours when the clock changes, so the estimate is checked against the real boundaries. */
  const bucketOf = (hour: number) => { let i = Math.min(starts.length - 1, Math.floor((hour - lo) / (step === "hour" ? 1 : step === "day" ? 24 : 168))); while (starts[i]!.from > hour) i--; while (i < starts.length - 1 && starts[i]!.to <= hour) i++; return i; };
  const gaps = [...d.gaps.map(([a, b]) => [Date.parse(a), Date.parse(b)] as const), ...(now - generated > CHECK_LATE_MS ? [[generated, now] as const] : [])].map(([a, b]) => [a / 3600000, b / 3600000] as const);
  const missed = gaps.filter(([a, b]) => b > lo && a < hi), days = (list: typeof gaps) => list.map(([a, b]): [string, string] => [day(dayOf(a * 3600000)), day(dayOf(b * 3600000))]);
  const series = starts.map((s) => ({ ...s, tokens: 0, cost: 0, hours: 0, requests: 0, parts: new Map<string, number>() }));

  const total = blank(), prior = blank(), rows = new Map<string, { sum: Sum; prior: number; parts: Map<string, number>; session: Session; last: number; role?: RoleAccumulator }>();
  const tools = new Map<string, { tokens: number; last: number }>(), unpriced = new Map<string, number>();
  const roleSupportedByPath = !path.some((step) => !ROLE_SCOPE_SET.has(step.by)), unsupportedRoleStep = path.find((step) => !ROLE_SCOPE_SET.has(step.by));
  const roleRowsSupported = projectRoleTimeline && roleSupportedByPath && ROLE_SCOPE_SET.has(by);
  const roleScope = emptyRoleAccumulator(), roleCache = new Map<string, { key: string; label: string }>(), roleLabelsByIdentity = new Map<string, string>();
  let hasActiveTime = false, epic = 0, workstream = 0;
  for (const [i, f] of d.facts.entries()) {
    const s = d.sessions[f[1]]!, activeSeconds = d.active?.[i] ?? 0, hours = activeSeconds / 3600;
    if (activeSeconds > 0) hasActiveTime = true;
    if (f[0] >= hi || f[0] < (priorLo ?? lo) || (f[0] < lo && f[0] >= lo - ahead) || !inPath(s, f)) continue;
    const key = valueOf(by, s, f);
    let r = rows.get(key); if (!r) rows.set(key, r = { sum: blank(), prior: 0, parts: new Map(), session: s, last: 0, ...(roleRowsSupported ? { role: emptyRoleAccumulator() } : {}) });
    if (f[0] < lo) { add(prior, f, hours); r.prior += size(f, hours); continue; }
    const part = partOf(s, f), value = size(f, hours), tokens = tokensOf(f);
    add(total, f, hours); add(r.sum, f, hours); r.last = Math.max(r.last, f[0]); r.parts.set(part, (r.parts.get(part) ?? 0) + value);
    if (projectRoleTimeline && roleSupportedByPath && activeSeconds > 0) {
      const rawRole = s[8] || "OTHER";
      let role = roleCache.get(rawRole);
      if (!role) { role = roleOfRaw(rawRole); roleCache.set(rawRole, role); }
      if (!roleLabelsByIdentity.has(role.key)) roleLabelsByIdentity.set(role.key, role.label);
      addRoleFact(roleScope, role.key, activeSeconds, s); if (r.role) addRoleFact(r.role, role.key, activeSeconds, s);
    }
    const b = series[bucketOf(f[0])]!;
    b.tokens += tokens; b.cost += f[8]; b.hours += hours; b.requests += f[7]; b.parts.set(part, (b.parts.get(part) ?? 0) + value);
    if (s[6]) epic += tokens; if (s[5]) workstream += tokens;
    if (f[9]) unpriced.set(d.models[f[2]]![0], (unpriced.get(d.models[f[2]]![0]) ?? 0) + f[9]);
    const t = tools.get(s[3]) ?? { tokens: 0, last: 0 }; t.tokens += tokens; t.last = Math.max(t.last, f[0]); tools.set(s[3], t);
  }
  const partsOf = (m: Map<string, number>): [string, number][] => [...SPLIT_ORDER[split], "Other"].flatMap((k) => m.get(k) ? [[k, m.get(k)!] as [string, number]] : []);
  const ranked = [...rows.entries()].filter(([, r]) => r.sum.ids.size).sort((a, b) => sizeOf(done(b[1].sum)) - sizeOf(done(a[1].sum)) || a[0].localeCompare(b[0]));
  const noteOf = (key: string, r: (typeof ranked)[number][1]) => by === "session" ? [splitName("role", r.session[8]), r.session[3], `last ${day(dayOf(r.last * 3600000))}`].join(" · ")
    : [key && (by === "epic" || by === "ticket") ? d.issues[key]?.[1] ?? "" : "", `${r.sum.ids.size.toLocaleString("en-US")} ${r.sum.ids.size === 1 ? "session" : "sessions"}`].filter(Boolean).join(" · ");
  const months: string[] = []; for (let m = today.slice(0, 7); m >= first.slice(0, 7); m = addDays(`${m}-01`, -1).slice(0, 7)) months.push(m);
  const visibleRows = ranked.slice(0, limit);
  const rolePlan = projectRoleTimeline && d.active !== undefined ? planRoleDetails(roleLabelsByIdentity) : null;
  let roleTime: LiveRoleTiming | undefined;
  if (rolePlan) {
    const roleRows = roleRowsSupported ? visibleRows.map(([key, r]) => ({ key, ...breakdownOf(r.role ?? emptyRoleAccumulator(), rolePlan) })) : [];
    const scope = roleSupportedByPath ? breakdownOf(roleScope, rolePlan) : emptyRoleBreakdown();
    roleTime = {
      supported: roleSupportedByPath, unsupportedBy: unsupportedRoleStep?.by ?? null, rowsSupported: roleRowsSupported,
      hasRoleTime: hasActiveTime, roleOrder: rolePlan.roleOrder, roleLabels: rolePlan.roleLabels, roleOverflow: rolePlan.overflowCount,
      scaleMaxSeconds: roleRows.reduce((max, row) => Math.max(max, row.totalSeconds), scope.totalSeconds),
      scope, rows: roleRows,
    };
  }
  const selectedTicketKey = path.find((step) => step.by === "ticket" && step.value)?.value ?? null;
  let timelines: LiveTimelines | undefined;
  if (roleTime && rolePlan && roleSupportedByPath && (by === "ticket" || selectedTicketKey !== null)) {
    const includedKeys: string[] = [], includedSet = new Set<string>();
    if (selectedTicketKey !== null) { includedKeys.push(selectedTicketKey); includedSet.add(selectedTicketKey); }
    let omitted = 0;
    if (by === "ticket" && roleRowsSupported) for (const [key] of visibleRows) {
      if (!key || includedSet.has(key)) continue;
      if (includedKeys.length < LIVE_TIMELINE_LIMIT) { includedKeys.push(key); includedSet.add(key); } else omitted += 1;
    }
    if (includedKeys.length) {
      const deliverySource = delivery ?? null, available = deliverySource !== null;
      const deliveryAsOf = available ? validTimestamp(deliverySource.asOf) : null;
      const deliveryIncomplete = Boolean(deliverySource && (!deliverySource.jira || deliverySource.errors.length > 0 || deliveryAsOf === null));
      const bots = new Set(deliverySource?.bots ?? []), prsByKey = new Map<string, { items: RawLiveTimelinePr[]; shipped: Set<string>; total: number }>();
      if (deliverySource) for (const p of deliverySource.prs) {
        if (bots.has(p.a)) continue;
        const matchingKeys = [...new Set(p.keys)].filter((key) => includedSet.has(key));
        if (!matchingKeys.length) continue;
        const rawRef = p.ref.trim(); if (!rawRef) continue;
        const openedAt = validTimestamp(p.hc);
        let mergedAt = p.st === "merged" ? validTimestamp(p.hm) : null;
        if (openedAt && mergedAt && Date.parse(mergedAt) < Date.parse(openedAt)) mergedAt = null;
        const item: RawLiveTimelinePr = { rawRef, title: p.t.slice(0, 200), state: p.st.slice(0, 40), openedAt, mergedAt };
        for (const key of matchingKeys) {
          let acc = prsByKey.get(key);
          if (!acc) { acc = { items: [], shipped: new Set<string>(), total: 0 }; prsByKey.set(key, acc); }
          if (acc.shipped.has(rawRef)) continue;
          acc.shipped.add(rawRef); acc.total += 1; if (acc.items.length < LIVE_TIMELINE_PRS) acc.items.push(item);
        }
      }
      const pathWs = path.find((step) => step.by === "ws")?.value ?? "", pathEpic = path.find((step) => step.by === "epic")?.value ?? null;
      const meta = new Map<string, { ws: string; epic: string | null }>();
      if (by === "ticket" && roleRowsSupported) for (const [key, row] of visibleRows) if (includedSet.has(key)) meta.set(key, { ws: row.session[5] ?? "", epic: row.session[6] ?? null });
      if (selectedTicketKey !== null && !meta.has(selectedTicketKey) && (pathWs || pathEpic)) meta.set(selectedTicketKey, { ws: pathWs, epic: pathEpic });
      const dayMaps = new Map<string, Map<string, { totalSeconds: number; roleSeconds: Map<string, number> }>>();
      for (const [i, f] of d.facts.entries()) {
        const s = d.sessions[f[1]]!;
        if (f[0] < lo || f[0] >= hi || !inPath(s, f)) continue;
        const ticketKey = s[7] ?? ""; if (!includedSet.has(ticketKey)) continue;
        if (!meta.has(ticketKey)) meta.set(ticketKey, { ws: s[5] ?? "", epic: s[6] ?? null });
        const activeSeconds = d.active?.[i] ?? 0; if (!(activeSeconds > 0)) continue;
        const day = dayOf(f[0] * 3600000);
        const rawRole = s[8] || "OTHER";
        let role = roleCache.get(rawRole);
        if (!role) { role = roleOfRaw(rawRole); roleCache.set(rawRole, role); }
        let byDay = dayMaps.get(ticketKey); if (!byDay) dayMaps.set(ticketKey, byDay = new Map());
        let acc = byDay.get(day); if (!acc) byDay.set(day, acc = { totalSeconds: 0, roleSeconds: new Map() });
        acc.totalSeconds += activeSeconds; addSeconds(acc.roleSeconds, role.key, activeSeconds);
      }
      const missingMeta = new Set([...includedSet].filter((key) => !meta.has(key)));
      if (missingMeta.size) {
        for (const s of d.sessions) {
          const key = s[7] ?? "";
          if (key && missingMeta.has(key)) {
            meta.set(key, { ws: s[5] ?? "", epic: s[6] ?? null });
            missingMeta.delete(key);
            if (!missingMeta.size) break;
          }
        }
      }
      const workstreams = new Map(d.workstreams.map(([key, name]) => [key, name]));
      const rowBreakdowns = new Map(roleTime.rows.map(({ key, ...breakdown }) => [key, breakdown] as const));
      const rowsOut: LiveTicketTimeline[] = includedKeys.map((key) => {
        const breakdown = selectedTicketKey !== null ? roleTime!.scope : rowBreakdowns.get(key) ?? emptyRoleBreakdown();
        const info = meta.get(key) ?? { ws: pathWs, epic: pathEpic }, ws = info.ws ?? "", epic = info.epic ?? null;
        const allDays = [...(dayMaps.get(key) ?? new Map())].sort(([a], [b]) => a.localeCompare(b));
        const keptDays = allDays.length > LIVE_TIMELINE_DAYS ? allDays.slice(-LIVE_TIMELINE_DAYS) : allDays;
        const rawPrs = prsByKey.get(key)?.items ?? [], labels = livePrRefLabels(rawPrs.map((entry) => entry.rawRef));
        const prs = rawPrs.map((entry, index) => ({ ref: labels[index]!, title: entry.title, state: entry.state, openedAt: entry.openedAt, mergedAt: entry.mergedAt }))
          .sort((a, b) => (a.openedAt === null ? Infinity : Date.parse(a.openedAt)) - (b.openedAt === null ? Infinity : Date.parse(b.openedAt)) || a.ref.localeCompare(b.ref));
        return {
          key, summary: (d.issues[key]?.[0] ?? deliverySource?.issues[key]?.sum ?? "").slice(0, 240),
          ws: ws.slice(0, 64), wsLabel: (workstreams.get(ws) ?? ws).slice(0, 120), epic: epic ? epic.slice(0, 64) : null,
          totalSeconds: breakdown.totalSeconds, roleSeconds: { ...breakdown.roleSeconds },
          days: keptDays.map(([day, acc]) => ({ day, totalSeconds: acc.totalSeconds, roleSeconds: roleSecondsRecord(acc.roleSeconds, rolePlan) })),
          daysTruncated: allDays.length > LIVE_TIMELINE_DAYS,
          delivery: {
            status: available ? "available" : "unavailable", asOf: deliveryAsOf, incomplete: deliveryIncomplete,
            issueFound: Boolean(deliverySource && Object.hasOwn(deliverySource.issues, key)),
            prs, prsTruncated: (prsByKey.get(key)?.total ?? 0) > prs.length,
          },
        };
      });
      timelines = { rows: rowsOut, omitted };
    }
  }
  return {
    status: "ready", message: "", revision, generated: d.generated, newest: d.newest, jiraBase: d.jiraBase.startsWith("https://") ? d.jiraBase : "",
    period: { from, to, label: from === to ? day(from) : `${day(from)} – ${day(to)}`, prior: priorLo === null ? null : length > 1 ? `the ${length} days before` : ahead > 0 ? "the day before, up to the same hour" : "the day before" },
    totals: done(total), prior: priorLo === null ? null : done(prior), timed: !!d.active, step,
    series: series.map((b) => ({ at: b.at, label: b.label, tokens: b.tokens, cost: b.cost, hours: b.hours, requests: b.requests, parts: partsOf(b.parts), incomplete: missed.some(([a, z]) => z > b.from && a < b.to) })),
    rows: ranked.slice(0, limit).map(([key, r]) => ({ key, ...naming(by, key, r.session), note: noteOf(key, r),
      totals: done(r.sum), prior: priorLo === null ? null : r.prior, parts: partsOf(r.parts) })),
    rowCount: ranked.length, rest: ranked.slice(limit).reduce((a, [, r]) => a + sizeOf(done(r.sum)), 0),
    path: path.map((p) => ({ ...p, ...naming(p.by, p.value, p.by === "session" ? d.sessions.find((s) => s[0] === p.value) : undefined) })),
    coverage: { epic, workstream, unpricedModels: [...unpriced].sort((a, b) => b[1] - a[1]).map(([m]) => m), gaps: days(missed), priorGaps: priorLo === null ? [] : days(gaps.filter(([a, b]) => b > priorLo && a < lo && !(b > lo && a < hi))), since: day(since), partialBefore: from < since,
      tools: [...tools].sort((a, b) => b[1].tokens - a[1].tokens).map(([name, t]) => ({ name, tokens: t.tokens, last: day(dayOf(t.last * 3600000)) })) },
    options: { period: periods(today === dayOf(now) ? "Today" : `Last day (${day(today)})`, months) },
    ...(roleTime ? { roleTime } : {}),
    ...(timelines ? { timelines } : {}),
  };
}

export function usageView(d: UsageLedger, q: TokenomicsQuery, revision: string, limit = q.usage.rows, now = Date.now(), delivery?: TokenomicsLive["delivery"] | null): UsageView {
  return usageViewInternal(d, q, revision, limit, now, delivery, true);
}

/** Every row of the current grouping, not just the ones on screen. */
export function usageCsv(d: UsageLedger, q: TokenomicsQuery, revision: string): string {
  const v = usageViewInternal(d, q, revision, Infinity, Date.now(), undefined, false), group = USAGE_GROUPS[q.usage.by];
  return tokenomicsCsv({ tiles: [], notes: [], tables: [{ id: "usage", title: `Usage by ${group.toLowerCase()}`, note: "", chart: false,
    columns: ["Key", "Name", "Tokens", "Uncached input", "Cache read", "Cache write", "Output", "Requests", "Sessions", "API-equivalent cost ($)", "Tokens without a price", ...(v.timed ? ["Agent hours"] : []), ...(v.prior ? [`${{ tok: "Tokens", cost: "Cost", act: "Agent hours" }[measureOf(d, q)]} in the previous period`] : [])],
    rows: v.rows.map((r) => ({ key: r.key, cells: [r.key, r.key === r.label ? r.title : r.label, r.totals.tokens, r.totals.fresh, r.totals.read, r.totals.write, r.totals.output, r.totals.requests, r.totals.sessions, r.totals.cost, r.totals.unpriced, ...(v.timed ? [r.totals.hours] : []), ...(v.prior ? [r.prior] : [])], detail: [] })) }] },
    [["Usage export", group], ["Period", `${v.period.from} to ${v.period.to}`], ["Opened", v.path.map((p) => p.label).join(" > ") || "all work"], ["Generated", v.generated], ["Source revision", revision],
      ["Cost interpretation", "List prices, not the invoice. Tokens without a price add nothing to cost."], ["Daily checks since", `${v.coverage.since}; earlier usage is incomplete`], ...v.coverage.gaps.map(([a, b]) => ["Checks missed", `${a} to ${b}; totals may be too low`]), ...(v.prior ? v.coverage.priorGaps : []).map(([a, b]) => ["Checks missed in the previous period", `${a} to ${b}; the comparison is approximate`])]);
}

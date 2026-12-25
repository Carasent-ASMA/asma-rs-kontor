import { defineRpc } from "@getpaseo/plugin";
import { z } from "zod";
import { tokenomicsQuerySchema, type TokenomicsQuery } from "./tokenomics";
import { addDays, dayOf, osloMidnight, periodDays, tokenomicsCsv } from "./tokenomics-model";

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
export const splitName = (split: keyof typeof USAGE_SPLITS, key: string) => split === "role" ? ({ LSA: "LSA", TPM: "TPM", SWE: "SWE", ADAM: "Adam", AUD: "Auditor", SA: "Architect", ECW: "Watchdog", DIRECT: "Direct chat", REV: "PR review", OTHER: "No role" }[key] ?? ROLE_NAMES[key] ?? key) : key;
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
/** Checks run once a day; after a day and a half one was missed, as in the collector's own list of gaps. */
const CHECK_LATE_MS = 36 * 3600_000;
export function usageView(d: UsageLedger, q: TokenomicsQuery, revision: string, limit = q.usage.rows, now = Date.now()): UsageView {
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
          : group === "role" ? { label: ROLE_NAMES[value] ?? value, title: "" }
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

  const total = blank(), prior = blank(), rows = new Map<string, { sum: Sum; prior: number; parts: Map<string, number>; session: Session; last: number }>();
  const tools = new Map<string, { tokens: number; last: number }>(), unpriced = new Map<string, number>();
  let epic = 0, workstream = 0;
  for (const [i, f] of d.facts.entries()) {
    const s = d.sessions[f[1]]!, hours = (d.active?.[i] ?? 0) / 3600;
    if (f[0] >= hi || f[0] < (priorLo ?? lo) || (f[0] < lo && f[0] >= lo - ahead) || !inPath(s, f)) continue;
    const key = valueOf(by, s, f);
    let r = rows.get(key); if (!r) rows.set(key, r = { sum: blank(), prior: 0, parts: new Map(), session: s, last: 0 });
    if (f[0] < lo) { add(prior, f, hours); r.prior += size(f, hours); continue; }
    const part = partOf(s, f), value = size(f, hours), tokens = tokensOf(f);
    add(total, f, hours); add(r.sum, f, hours); r.last = Math.max(r.last, f[0]); r.parts.set(part, (r.parts.get(part) ?? 0) + value);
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
  };
}

/** Every row of the current grouping, not just the ones on screen. */
export function usageCsv(d: UsageLedger, q: TokenomicsQuery, revision: string): string {
  const v = usageView(d, q, revision, Infinity), group = USAGE_GROUPS[q.usage.by];
  return tokenomicsCsv({ tiles: [], notes: [], tables: [{ id: "usage", title: `Usage by ${group.toLowerCase()}`, note: "", chart: false,
    columns: ["Key", "Name", "Tokens", "Uncached input", "Cache read", "Cache write", "Output", "Requests", "Sessions", "API-equivalent cost ($)", "Tokens without a price", ...(v.timed ? ["Agent hours"] : []), ...(v.prior ? [`${{ tok: "Tokens", cost: "Cost", act: "Agent hours" }[measureOf(d, q)]} in the previous period`] : [])],
    rows: v.rows.map((r) => ({ key: r.key, cells: [r.key, r.key === r.label ? r.title : r.label, r.totals.tokens, r.totals.fresh, r.totals.read, r.totals.write, r.totals.output, r.totals.requests, r.totals.sessions, r.totals.cost, r.totals.unpriced, ...(v.timed ? [r.totals.hours] : []), ...(v.prior ? [r.prior] : [])], detail: [] })) }] },
    [["Usage export", group], ["Period", `${v.period.from} to ${v.period.to}`], ["Opened", v.path.map((p) => p.label).join(" > ") || "all work"], ["Generated", v.generated], ["Source revision", revision],
      ["Cost interpretation", "List prices, not the invoice. Tokens without a price add nothing to cost."], ["Daily checks since", `${v.coverage.since}; earlier usage is incomplete`], ...v.coverage.gaps.map(([a, b]) => ["Checks missed", `${a} to ${b}; totals may be too low`]), ...(v.prior ? v.coverage.priorGaps : []).map(([a, b]) => ["Checks missed in the previous period", `${a} to ${b}; the comparison is approximate`])]);
}

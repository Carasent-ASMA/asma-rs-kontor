import { useState, type ReactNode } from "react";
import { Icon } from "@getpaseo/plugin/client/ui";
import { Pressable, ScrollView, Text, View, useWindowDimensions } from "react-native";
import { outlineFrame, textPrimary } from "./session-status-ink";
import { CONTROL_HEIGHT, type Colors } from "./page-controls";
import { TokenomicsChoice } from "./tokenomics-choice";
import { chartColors } from "./tokenomics-charts";
import { reportMoney, reportNumber } from "./tokenomics-format";
import { LiveTicketTimelineDisclosure, RoleTimeLine, RoleTimeScope, TicketTimelineDisclosure, roleTimeDuration } from "./tokenomics-stages";
import type { TokenomicsQuery } from "../shared/tokenomics";
import { deriveRoleTiming, deriveStageTiming, formatRoleSeconds, formatRoleShare, liveRoleSummary, roleSecondsOf, roleTimeLabel, roleTimeOrder, type RoleTimeBreakdown } from "../shared/tokenomics-stages";
import { nextGroup, splitName, SPLIT_ORDER, USAGE_GROUPS, USAGE_MEASURES, USAGE_SPLITS, type UsageGroup, type UsageTotals, type UsageView } from "../shared/usage-ledger";

type Usage = TokenomicsQuery["usage"];
const formatHours = (hours: number): string => formatRoleSeconds(hours * 3600);
/** Compact axis duration; positive sub-minute values keep their precision instead of rounding to zero hours. */
const formatHoursTick = (hours: number): string => {
  const seconds = hours * 3600, compact = (value: number, unit: string) => `${+value.toPrecision(3)} ${unit}`;
  if (!Number.isFinite(seconds) || seconds <= 0) return "0 h";
  return seconds < 60 ? compact(seconds, "s") : compact(hours, "h");
};
const MEASURES = [{ id: "tok", label: "Tokens", show: reportNumber }, { id: "cost", label: "Cost", show: reportMoney }, { id: "act", label: "Hours", show: formatHours }] as const;
/** Requests without any measured time are unknown, not zero hours. */
const amount = (m: (typeof MEASURES)[number], t: Pick<UsageTotals, "tokens" | "cost" | "hours" | "requests">) => m.id === "act" && t.requests && !t.hours ? "—" : m.show(t[USAGE_MEASURES[m.id]]);
const percent = (part: number, whole: number) => !whole ? "0%" : part / whole > 0 && part / whole < 0.01 ? "<1%" : `${Math.round((100 * part) / whole)}%`;
/** Direction only: more usage is neither good nor bad, so change never takes a status colour. */
export function usageChange(now: number, before: number | null | undefined): string {
  if (before == null) return "";
  if (!before) return now ? "new" : "";
  const change = Math.round((100 * (now - before)) / before);
  return !change ? "±0%" : change > 999 ? "▲ >10×" : `${change > 0 ? "▲" : "▼"} ${Math.abs(change)}%`;
}
/** The reader needs the consequence, not the accounting: one sentence covers every reason a total can be too low. */
export function usageWarning(v: UsageView): string {
  const { priorGaps, partialBefore, since } = v.coverage, gaps = [...priorGaps, ...v.coverage.gaps], missing = v.coverage.gaps.length > 0 || partialBefore;
  const reasons = [...(partialBefore ? [`records before ${since} are incomplete`] : []), ...(gaps.length ? [`checks were missed ${gaps.map(([a, b]) => `${a} – ${b}`).join(", ")}`] : []),
    ...(v.totals.unpriced ? [`${reportNumber(v.totals.unpriced)} tokens have no price`] : [])];
  if (!reasons.length) return "";
  const text = `${reasons.length > 2 ? `${reasons.slice(0, -1).join(", ")} and ${reasons.at(-1)}` : reasons.join(" and ")}; ${[...(missing || v.totals.unpriced ? [`${missing ? "totals are" : "cost is"} a lower bound`] : []), ...(v.prior && gaps.length ? ["changes are approximate"] : [])].join(" and ")}.`;
  return text[0]!.toUpperCase() + text.slice(1);
}

/** Where the reader is. It stays pinned above the page, because every number below it is limited to the last step. */
export function UsagePath({ view, usage, colors, onUsage, onLink }: { view: UsageView; usage: Usage; colors: Colors; onUsage: (usage: Partial<Usage>) => void; onLink: (url: string) => void }) {
  const { path, by } = usage, last = path.at(-1);
  if (!last) return null;
  const jira = (last.by === "epic" || last.by === "ticket") && last.value && view.jiraBase ? view.jiraBase + encodeURIComponent(last.value) : null;
  const steps = [{ label: "All work", by: path[0]!.by, keep: 0 }, ...path.map((p, i) => ({ label: view.path[i]?.label ?? p.value, by: path[i + 1]?.by ?? by, keep: i + 1 }))];
  return <View testID="usage-path" style={{ flexDirection: "row", alignItems: "center", gap: 8 }}><View style={{ flex: 1, minWidth: 0, flexDirection: "row", flexWrap: "wrap", alignItems: "center", columnGap: 4 }}>
    {steps.map((p, i) => { const here = i === steps.length - 1; return <View key={i} style={{ flexDirection: "row", alignItems: "center", gap: 4, maxWidth: "100%" }}>
      {i ? <Icon name="ChevronRight" size={14} color={colors.foregroundMuted} /> : null}
      <Pressable accessibilityRole="button" accessibilityLabel={here ? `Showing ${p.label}` : `Back to ${p.label}`} disabled={here} onPress={() => onUsage({ path: path.slice(0, p.keep), by: p.by, rows: 10 })} style={{ minHeight: CONTROL_HEIGHT, justifyContent: "center", flexShrink: 1 }}>
        <Text numberOfLines={1} style={{ color: here ? colors.foreground : textPrimary(colors), fontSize: 14, lineHeight: 20, fontWeight: here ? "600" : "400" }}>{p.label}</Text></Pressable></View>; })}
  </View>{jira ? <Pressable accessibilityRole="link" accessibilityLabel={`Open ${last.value} in Jira`} onPress={() => onLink(jira)} style={{ minHeight: CONTROL_HEIGHT, minWidth: CONTROL_HEIGHT, flexDirection: "row", alignItems: "center", justifyContent: "flex-end", gap: 4 }}><Text style={{ color: textPrimary(colors), fontSize: 14, lineHeight: 20 }}>Jira</Text><Icon name="ExternalLink" size={14} color={textPrimary(colors)} /></Pressable> : null}</View>;
}

/** `usage` is the selection `view` answers. */
export function UsageOverview({ view, usage, colors, compact, busy, onUsage }: { view: UsageView; usage: Usage; colors: Colors; compact: boolean; busy: boolean; onUsage: (usage: Partial<Usage>) => void }) {
  const { by, split, path } = usage, measures = MEASURES.filter((m) => m.id !== "act" || view.timed), measure = measures.find((m) => m.id === usage.measure) ?? MEASURES[0], { fontScale } = useWindowDimensions(), cp = chartColors(colors);
  const [picked, setPicked] = useState<string | null>(null), [covered, setCovered] = useState(false);
  const { show } = measure, size = (t: Pick<UsageTotals, "tokens" | "cost" | "hours">) => t[USAGE_MEASURES[measure.id]];
  const colorOf = (key: string) => { const i = (SPLIT_ORDER[split] as readonly string[]).indexOf(key); return i < 0 ? cp.other : cp.series[i]!; };
  const totals = view.totals, whole = size(totals), top = Math.max(1e-9, ...view.rows.map((r) => size(r.totals)));
  const txt = (children: ReactNode, o: { muted?: boolean; size?: number; bold?: boolean; lines?: number; right?: boolean; center?: boolean; grow?: boolean } = {}) => <Text numberOfLines={o.lines} style={{ color: o.muted ? colors.foregroundMuted : colors.foreground, fontSize: o.size ?? 14, lineHeight: Math.round((o.size ?? 14) * 1.4), fontWeight: o.bold ? "600" : "400", textAlign: o.right ? "right" : o.center ? "center" : "left", fontVariant: ["tabular-nums"], ...(o.grow ? { flex: 1, minWidth: 0 } : { flexShrink: 1 }) }}>{children}</Text>;
  const card = (testID: string, children: ReactNode, style: object = {}) => <View testID={testID} style={{ borderWidth: 1, borderColor: colors.border, borderRadius: 12, backgroundColor: colors.surface1, padding: compact ? 12 : 16, gap: 12, ...style }}>{children}</View>;
  const chip = (label: string, selected: boolean, onPress: () => void, joined?: "left" | "middle" | "right") => <Pressable key={label} accessibilityRole="button" accessibilityLabel={label} accessibilityState={{ selected }} aria-pressed={selected} onPress={onPress} hitSlop={2}
    style={{ minHeight: CONTROL_HEIGHT, justifyContent: "center", ...outlineFrame(colors, selected, 12, 4), borderRadius: 8, backgroundColor: selected ? colors.surface2 : colors.surface1, ...(joined && joined !== "right" ? { borderTopRightRadius: 0, borderBottomRightRadius: 0 } : {}), ...(joined && joined !== "left" ? { borderTopLeftRadius: 0, borderBottomLeftRadius: 0, marginLeft: -1 } : {}) }}>
    <Text style={{ color: selected ? textPrimary(colors) : colors.foreground, fontSize: 14, lineHeight: 20, fontWeight: selected ? "600" : "400" }}>{label}</Text></Pressable>;

  const where = view.path.at(-1);
  const roleSummary = view.stages
    ? deriveRoleTiming(view.stages, { path, period: { from: view.period.from, to: view.period.to }, group: by })
    : view.roleTime ? liveRoleSummary(view.roleTime, { from: view.period.from, to: view.period.to }) : null;
  const roleActive = Boolean(roleSummary?.supported && roleSummary.hasRoleTime);
  const stageSummary = roleActive && view.stages ? deriveStageTiming(view.stages, { path, period: { from: view.period.from, to: view.period.to } }) : null;
  const scopeName = where ? `${where.label}${where.title ? ` · ${where.title}` : ""}` : "All work";
  const selectedTicketKey = path.find((step) => step.by === "ticket")?.value || null;
  const selectedLiveTimeline = roleActive && !view.stages && selectedTicketKey ? view.timelines?.rows.find((timeline) => timeline.key === selectedTicketKey) ?? null : null;
  const roleRowActive = roleActive && roleSummary?.rowsSupported === true;
  const unsupportedStep = roleSummary?.unsupportedBy ? view.path.find((step) => step.by === roleSummary.unsupportedBy) : undefined;
  const unsupportedName = unsupportedStep?.label || roleSummary?.unsupportedBy || "this drilldown";

  const change = (key: keyof UsageTotals) => usageChange(totals[key], view.prior?.[key]);
  const input = (t: UsageTotals) => t.read / Math.max(1, t.fresh + t.read + t.write);
  const points = view.prior && view.prior.tokens ? 100 * (input(totals) - input(view.prior)) : null;
  const stats: { label: string; value: string; change: string }[] = [
    { label: "Tokens", value: reportNumber(totals.tokens), change: change("tokens") },
    { label: "API-equivalent cost", value: `${reportMoney(totals.cost)}${totals.unpriced ? "+" : ""}`, change: change("cost") },
    ...(view.timed ? [{ label: "Agent hours", value: roleActive && roleSummary ? roleTimeDuration(roleSummary.scope.totalSeconds) : amount(MEASURES[2], totals), change: totals.hours ? change("hours") : "" }] : []),
    { label: "Requests", value: reportNumber(totals.requests), change: change("requests") },
    { label: "Cache hit", value: `${(100 * input(totals)).toFixed(1)}%`, change: points === null ? "" : Math.abs(points) < 0.05 ? "±0 pp" : `${points > 0 ? "▲" : "▼"} ${Math.abs(points).toFixed(1)} pp` },
  ];
  /** Three totals share the phone's second line; larger text keeps two, so no number breaks. */
  const thirds = view.timed && fontScale < 1.3;
  const roleStatSplit = roleActive && compact && view.timed && fontScale < 1.3;
  const statWidth = (label: string, i: number) => compact ? (i < 2 ? "50%" : roleStatSplit ? (label === "Agent hours" ? "45%" : label === "Requests" ? "24%" : "31%") : !thirds ? "50%" : `${100 / 3}%`) : undefined;
  const pulse = <View testID="usage-totals" style={{ flexDirection: "row", flexWrap: "wrap", ...(compact ? { rowGap: 6 } : { rowGap: 12, columnGap: 16, justifyContent: "space-between" }) }}>{stats.map((s, i) => <View key={s.label} testID={`usage-total-${s.label}`} style={{ ...(compact ? { width: statWidth(s.label, i), paddingRight: 8 } : {}), justifyContent: "space-between" }}>
    {txt([s.label, s.change.replace(" ", "\u00a0")].filter(Boolean).join(compact && thirds && !roleStatSplit && i > 1 ? "\n" : "  "), { muted: true, size: 12 })}{txt(s.value, { size: compact ? 22 : 28, bold: true })}</View>)}</View>;

  // Trend: one stacked column per hour, day or week. A tap names the column; the steppers reach every column with a thumb.
  const peak = Math.max(...view.series.map(size), 0), power = 10 ** Math.floor(Math.log10(peak || 1)), axis = ([1, 1.5, 2, 3, 4, 6, 8, 10].find((m) => m * power >= peak) ?? 10) * power;
  const at = view.series.findIndex((s) => s.at === picked), column = view.series[at], plot = compact ? 96 : 180, axisWidth = (measure.id === "tok" ? 34 : 42) * Math.max(1, fontScale), tick = (n: number) => measure.id === "cost" ? `$${n >= 1000 ? `${+(n / 1000).toFixed(1)}K` : +n.toFixed(2)}` : measure.id === "act" ? formatHoursTick(n) : reportNumber(n).replace(/\.0+(?=\D|$)/, "").replace(/(\.\d*?)0+(?=\D|$)/, "$1");
  const step = (delta: number, icon: string, label: string) => <Pressable accessibilityRole="button" accessibilityLabel={label} disabled={!view.series[at + delta]} onPress={() => setPicked(view.series[at + delta]!.at)} style={{ minWidth: CONTROL_HEIGHT, minHeight: CONTROL_HEIGHT, alignItems: "center", justifyContent: "center", opacity: view.series[at + delta] ? 1 : 0.35 }}><Icon name={icon} size={18} color={colors.foreground} /></Pressable>;
  const shownParts = (SPLIT_ORDER[split] as readonly string[]).concat("Other").flatMap((key) => { const sum = (column ? [column] : view.series).reduce((a, s) => a + (s.parts.find((p) => p[0] === key)?.[1] ?? 0), 0); return view.series.some((s) => s.parts.some((p) => p[0] === key)) ? [{ key, sum }] : []; });
  const incomplete = view.series.some((s) => s.incomplete);
  const roleLegend = roleActive && measure.id === "act" && split === "role";
  const legendItems = shownParts.map(({ key, sum }) => ({ key, value: show(sum) }));
  const trend = <View testID="usage-trend" style={{ gap: 8 }}>
    <View style={{ minHeight: CONTROL_HEIGHT, flexDirection: "row", alignItems: "center" }}>
      {column ? <>{step(-1, "ChevronLeft", "Previous column")}<Pressable accessibilityRole="button" accessibilityLabel="Show the whole period" onPress={() => setPicked(null)} style={{ flex: 1, minHeight: CONTROL_HEIGHT, justifyContent: "center", alignItems: "center" }}>{txt(<><Text style={{ fontWeight: "600" }}>{column.label}</Text>{` · ${measures.map((m) => amount(m, column).replace(" ", "\u00a0")).join(" · ")}`}</>, { lines: 2, center: true })}</Pressable>{step(1, "ChevronRight", "Next column")}</>
        : <>{txt(`${measure.id === "act" ? "Agent hours" : measure.label} per ${view.step}`, { bold: true, grow: true })}{txt("Select a bar for details", { muted: true, size: 12 })}</>}
    </View>
    <View style={{ flexDirection: "row", gap: 6 }}>
      <View style={{ flex: 1, height: plot }}>
        {[0, 0.5].map((y) => <View key={y} style={{ position: "absolute", left: 0, right: 0, top: plot * y, height: 1, backgroundColor: colors.border }} />)}
        <View style={{ flex: 1, flexDirection: "row", borderBottomWidth: 1, borderColor: colors.foregroundMuted }}>{view.series.map((s) => { const height = (size(s) / axis) * (plot - 1); return <Pressable key={s.at} accessibilityRole="button" accessibilityLabel={`${s.label}: ${reportNumber(s.tokens)} tokens, ${reportMoney(s.cost)}${view.timed ? `, ${amount(MEASURES[2], s)} of agent work` : ""}${s.incomplete ? ", a check was missed" : ""}`} accessibilityState={{ selected: picked === s.at }} onPress={() => setPicked(picked === s.at ? null : s.at)}
          style={{ flex: 1, justifyContent: "flex-end", alignItems: "center", paddingHorizontal: 1, opacity: column && picked !== s.at ? 0.4 : 1 }}>
          <View style={{ width: "100%", maxWidth: 24, height, borderTopLeftRadius: 3, borderTopRightRadius: 3, overflow: "hidden", flexDirection: "column-reverse", gap: height > 24 ? 1 : 0 }}>{s.parts.map(([key, value]) => <View key={key} style={{ flex: value, backgroundColor: colorOf(key) }} />)}</View></Pressable>; })}</View>
        {incomplete ? <View style={{ flexDirection: "row", height: 3, marginBottom: -4, marginTop: 1 }}>{view.series.map((s) => <View key={s.at} style={{ flex: 1, backgroundColor: s.incomplete ? colors.statusWarning : "transparent" }} />)}</View> : null}
      </View>
      <View style={{ width: axisWidth, height: plot }}>{[1, 0.5].map((y) => <Text key={y} style={{ position: "absolute", top: plot * (1 - y) - (y === 1 ? 0 : 8), right: 0, color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{tick(axis * y)}</Text>)}</View>
    </View>
    {view.series.length > 1 ? <View style={{ flexDirection: "row", justifyContent: "space-between", paddingRight: axisWidth + 6 }}>{[0, Math.floor((view.series.length - 1) / 2), view.series.length - 1].filter((v, i, a) => a.indexOf(v) === i).map((i) => <View key={i}>{txt(view.series[i]!.label, { muted: true, size: 12 })}</View>)}</View> : null}
    <View testID="usage-legend" style={{ flexDirection: "row", flexWrap: "wrap", columnGap: 12, rowGap: 4 }}>
      {legendItems.map(({ key, value }) => <View key={key} style={{ flexDirection: "row", alignItems: "center", gap: 5, width: compact && fontScale < 1.3 ? "47%" : undefined }}><View style={{ width: 10, height: 10, borderRadius: 3, backgroundColor: colorOf(key) }} />{txt(splitName(split, key), { size: 12, muted: true, grow: compact, lines: 1 })}{txt(value, { size: 12 })}</View>)}
      {roleLegend && !legendItems.length ? txt("No recorded role time in this period.", { size: 12, muted: true }) : null}
      {incomplete ? <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}><View style={{ width: 10, height: 3, backgroundColor: colors.statusWarning }} />{txt("Check missed", { size: 12, muted: true })}</View> : null}
    </View>
  </View>;

  const groups = (Object.keys(USAGE_GROUPS) as UsageGroup[]).filter((g) => !path.some((p) => p.by === g));
  const open = (r: UsageView["rows"][number]) => onUsage({ path: [...path, { by, value: r.key }], by: nextGroup(by, r.key, path), rows: 10 });
  const bar = (r: UsageView["rows"][number]) => <View style={{ height: 10, flexDirection: "row" }}><View style={{ width: `${(100 * size(r.totals)) / top}%`, minWidth: 4, flexDirection: "row", gap: size(r.totals) > 0.08 * top ? 1 : 0, borderTopRightRadius: 4, borderBottomRightRadius: 4, overflow: "hidden" }}>{r.parts.map(([key, value]) => <View key={key} style={{ flex: value, backgroundColor: colorOf(key) }} />)}</View></View>;
  const chips = groups.map((g) => chip(USAGE_GROUPS[g], g === by, () => onUsage({ by: g, rows: 10 })));
  const emptyBreakdown: RoleTimeBreakdown = { totalSeconds: 0, roleSeconds: {}, epicOnlySeconds: 0, epicOnlyRoles: {}, unattributedSeconds: 0, unattributedRoles: {} };
  const roleNotice = roleSummary && !roleSummary.supported && (view.stages || roleSummary.hasRoleTime)
    ? <Text testID="role-time-unsupported" style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{`Role time follows Workstream, Epic and Task scope; not available in the ${unsupportedName} drilldown.`}</Text>
    : null;
  const roleScope = roleActive && roleSummary ? <RoleTimeScope summary={roleSummary} stageSummary={stageSummary} liveTimeline={selectedLiveTimeline} scopeName={scopeName} ticketKey={selectedTicketKey} colors={colors} compact={compact} /> : null;
  const rows = <>{roleNotice}{roleScope}{compact ? <ScrollView horizontal showsHorizontalScrollIndicator={false} contentContainerStyle={{ gap: 6 }} testID="usage-groups">{chips}</ScrollView> : <View testID="usage-groups" style={{ flexDirection: "row", flexWrap: "wrap", gap: 6 }}>{chips}</View>}
    <View testID="usage-rows">{view.rows.map((r) => { const cell = (m: (typeof MEASURES)[number]) => `${amount(m, r.totals)}${m.id === "cost" && r.totals.unpriced ? "+" : ""}`, value = cell(measure), change = by === "session" || value === "—" ? "" : usageChange(size(r.totals), r.prior), end = (by === "model" || by === "session") && path.some((p) => p.by === "session");
      if (roleRowActive && roleSummary) {
        const breakdown = roleSummary.rows[r.key] ?? emptyBreakdown;
        const duration = roleTimeDuration(breakdown.totalSeconds);
        const roleShare = breakdown.totalSeconds > 0 ? formatRoleShare(breakdown.totalSeconds, roleSummary.scope.totalSeconds) : "—";
        const roleShareText = `${roleShare} of time`;
        const roleLineText = roleTimeOrder([...roleSummary.roleOrder, ...Object.keys(breakdown.roleSeconds)]).filter((role) => (roleSecondsOf(breakdown.roleSeconds, role) ?? 0) > 0).map((role) => `${roleTimeLabel(role, roleSummary.roleLabels)} ${formatRoleSeconds(roleSecondsOf(breakdown.roleSeconds, role))}`).join(", ");
        const rowName = `${r.label}${r.title ? ` ${r.title}` : ""}`;
        const metaLeft = [r.note, breakdown.epicOnlySeconds > 0 ? `Epic-only ${formatRoleSeconds(breakdown.epicOnlySeconds)}` : "", breakdown.unattributedSeconds > 0 ? `Unattributed ${formatRoleSeconds(breakdown.unattributedSeconds)}` : ""].filter(Boolean).join(" · ");
        const metaChange = change ? (measure.id === "act" ? change : `${measure.label} ${change}`) : "";
        const metaRight = [...measures.filter((m) => m.id !== "act").map(cell), roleShareText, metaChange].filter(Boolean).join(" · ");
        const ticket = by === "ticket" && r.key && stageSummary ? stageSummary.tickets.find((candidate) => candidate.key === r.key) : undefined;
        const liveTimeline = by === "ticket" && r.key && !view.stages ? view.timelines?.rows.find((candidate) => candidate.key === r.key) : undefined;
        return <View key={r.key || "none"} testID={`role-row-${r.key || "none"}`} style={{ borderTopWidth: 1, borderColor: colors.border, paddingVertical: 8, gap: 4 }}>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
            <Pressable testID="usage-row" accessibilityRole="button" accessibilityLabel={`${rowName}: ${duration} role time, ${roleShareText}. ${roleLineText || "No recorded role time in this period"}`} accessibilityHint={`Shows its ${USAGE_GROUPS[nextGroup(by, r.key, path)].toLowerCase()}`} onPress={() => open(r)}
              style={({ pressed, focused }: { pressed: boolean; focused?: boolean }) => ({ flex: 1, minWidth: 0, minHeight: CONTROL_HEIGHT + (compact ? 4 : 0), flexDirection: "row", alignItems: "center", gap: 4, paddingVertical: 4, borderRadius: 6, borderWidth: 1, borderColor: focused ? colors.accent : "transparent", backgroundColor: pressed ? colors.surface2 : "transparent" })}>
              <Text selectable style={{ color: colors.foreground, fontSize: 14, lineHeight: 20, flex: 1, minWidth: 0 }}><Text style={{ fontWeight: "600" }}>{r.label}</Text>{r.title ? <Text style={{ color: colors.foregroundMuted }}>{`  ${r.title}`}</Text> : null}</Text>
              <View style={{ height: 20, justifyContent: "center" }}><Icon name="ChevronRight" size={14} color={colors.foregroundMuted} /></View>
            </Pressable>
            <Text selectable testID={`role-row-duration-${r.key || "none"}`} style={{ color: breakdown.totalSeconds > 0 ? colors.foreground : colors.foregroundMuted, fontSize: 14, lineHeight: 20, fontWeight: "600", textAlign: "right", minWidth: 70, fontVariant: ["tabular-nums"] }}>{duration}</Text>
          </View>
          <RoleTimeLine testID={`role-line-${r.key || "none"}`} label={rowName} breakdown={breakdown} roleOrder={roleSummary.roleOrder} roleLabels={roleSummary.roleLabels} scaleMaxSeconds={roleSummary.scaleMaxSeconds} colors={colors} compact={compact} />
          <View style={{ flexDirection: "row", flexWrap: "wrap", justifyContent: "space-between", columnGap: 8 }}>
            {txt(metaLeft, { muted: true, size: 12, lines: 2 })}
            {txt(metaRight, { muted: true, size: 12, right: true })}
          </View>
          {ticket && stageSummary ? <TicketTimelineDisclosure ticket={ticket} colors={colors} compact={compact} asOfMs={stageSummary.asOfMs} testID={`ticket-timeline-toggle-${ticket.key}`} /> : null}
          {liveTimeline ? <LiveTicketTimelineDisclosure timeline={liveTimeline} colors={colors} compact={compact} testID={`ticket-timeline-toggle-${liveTimeline.key}`} roleLabels={roleSummary.roleLabels} /> : null}
          {by === "ticket" && r.key && !view.stages && !liveTimeline && view.timelines && view.timelines.omitted > 0 ? <Text testID={`ticket-timeline-omitted-${r.key}`} style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{`Ticket timeline is not included for ${r.key}; narrow the list to inspect it.`}</Text> : null}
        </View>;
      }
      return <Pressable key={r.key || "none"} testID="usage-row" accessibilityRole="button" disabled={end} accessibilityLabel={`${r.label}${r.title ? ` ${r.title}` : ""}: ${value}, ${percent(size(r.totals), whole)}. ${r.parts.map(([k, v]) => `${splitName(split, k)} ${show(v)}`).join(", ")}`} accessibilityHint={end ? undefined : `Shows its ${USAGE_GROUPS[nextGroup(by, r.key, path)].toLowerCase()}`} onPress={() => open(r)}
        style={({ pressed }) => ({ paddingVertical: 10, borderTopWidth: 1, borderColor: colors.border, gap: 6, backgroundColor: pressed ? colors.surface2 : "transparent" })}>
        <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 8 }}>{txt(<><Text style={{ fontWeight: "600" }}>{r.label}</Text>{r.title ? <Text style={{ color: colors.foregroundMuted }}>{`  ${r.title}`}</Text> : null}</>, { grow: true, lines: 2 })}{txt(value, { bold: true, right: true })}{end ? null : <View style={{ height: 20, justifyContent: "center" }}><Icon name="ChevronRight" size={14} color={colors.foregroundMuted} /></View>}</View>
        {bar(r)}
        <View style={{ flexDirection: "row", flexWrap: "wrap", justifyContent: "space-between", columnGap: 8 }}>{txt(r.note, { muted: true, size: 12, lines: 1 })}{txt([...measures.filter((m) => m !== measure).map(cell), percent(size(r.totals), whole), change].filter(Boolean).join(" · "), { muted: true, size: 12, right: true })}</View>
      </Pressable>; })}</View>
    {!view.rows.length ? txt("No recorded usage in this period.", { muted: true }) : null}
    {view.rowCount > view.rows.length ? <Pressable accessibilityRole="button" onPress={() => onUsage({ rows: usage.rows < 50 ? 50 : Math.min(usage.rows * 4, 100_000) })} style={{ minHeight: CONTROL_HEIGHT, justifyContent: "center", alignItems: "center", borderTopWidth: 1, borderColor: colors.border }}>{txt(<Text style={{ color: textPrimary(colors) }}>{`Show more · ${(view.rowCount - view.rows.length).toLocaleString("en-US")} left, ${show(view.rest)}`}</Text>)}</Pressable> : null}</>;

  const c = view.coverage, meter = (label: string, value: number) => <View key={label} style={{ gap: 4 }}><View style={{ flexDirection: "row", gap: 8 }}>{txt(label, { grow: true })}{txt(percent(value, totals.tokens), { bold: true })}</View><View style={{ height: 6, borderRadius: 3, backgroundColor: colors.surface2, overflow: "hidden" }}><View style={{ width: `${(100 * value) / Math.max(1, totals.tokens)}%`, height: 6, backgroundColor: colors.accent }} /></View></View>;
  const fact = (label: string, value: string) => <View key={label} style={{ flexDirection: "row", gap: 12 }}>{txt(label, { muted: true, size: 13 })}{txt(value, { size: 13, right: true, grow: true })}</View>;
  const coverage = <><Text accessibilityRole="header" style={{ color: colors.foreground, fontSize: 16, lineHeight: 22, fontWeight: "600" }}>Coverage</Text>
    {meter("Tokens linked to a workstream", c.workstream)}{meter("Tokens linked to an epic", c.epic)}
    {c.tools.map((t) => fact(t.name, `${reportNumber(t.tokens)} · last used ${t.last}`))}
    {fact("Without a price", totals.unpriced ? `${reportNumber(totals.unpriced)} · ${c.unpricedModels.slice(0, 3).join(", ")}${c.unpricedModels.length > 3 ? ` +${c.unpricedModels.length - 3}` : ""}` : "none")}
    {fact("Daily checks since", c.since)}
    {fact("Missed checks", c.gaps.map(([a, b]) => `${a} – ${b}`).join(", ") || "none")}
    <Pressable accessibilityRole="button" accessibilityState={{ expanded: covered }} aria-expanded={covered} onPress={() => setCovered(!covered)} style={{ minHeight: CONTROL_HEIGHT, justifyContent: "center" }}>{txt(<Text style={{ color: textPrimary(colors) }}>{covered ? "Hide how this is counted" : "How this is counted"}</Text>)}</Pressable>
    {covered ? txt(`Each request is counted once, from the daily copy of the tools' own records, so usage stays after a tool deletes its files. Work is linked through the session's ticket, epic and parent seat. Cost uses public list prices, not the invoice; a + means some tokens have no price.${view.timed ? " Agent hours add up the working time of every session, so ten sessions working for one hour count as ten hours. Sub-agents inside one Codex or Claude Code session count once. OpenCode and Copilot CLI record how long an answer took; for Codex and Claude Code the time since the session's previous request counts, at most five minutes." : ""}`, { muted: true, size: 13 }) : null}</>;

  const warning = usageWarning(view);
  return <View testID="usage-overview" style={{ gap: compact ? 10 : 16, opacity: busy ? 0.6 : 1 }}>
    {where?.title ? txt(where.title, { size: 16, bold: true }) : null}
    <View style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
      <View style={{ flexDirection: "row" }}>{measures.map((m, i) => chip(m.label, m === measure, () => onUsage({ measure: m.id }), !i ? "left" : i < measures.length - 1 ? "middle" : "right"))}</View>
      <TokenomicsChoice joined compact={compact} label="Colour by" options={Object.entries(USAGE_SPLITS).map(([value, label]) => ({ value, label }))} value={[split]} onChange={(v) => onUsage({ split: v[0] as Usage["split"] })} colors={colors} />
    </View>
    {card("usage-pulse", <>{pulse}{warning ? <View accessibilityRole="alert" style={{ flexDirection: "row", gap: 6 }}><Icon name="TriangleAlert" size={14} color={colors.foreground} />{txt(warning, { size: 12, grow: true })}</View> : null}{trend}</>)}
    <View style={{ flexDirection: compact ? "column" : "row", alignItems: compact ? "stretch" : "flex-start", gap: compact ? 10 : 16 }}>
      {card("usage-where", rows, compact ? {} : { flex: 2, minWidth: 0 })}{card("usage-coverage", coverage, compact ? {} : { flex: 1, minWidth: 0 })}
    </View>
    {txt(`${view.period.label} · ${totals.sessions.toLocaleString("en-US")} sessions${view.period.prior ? ` · ▲▼ compare with ${view.period.prior}` : ""} · read ${new Date(view.generated).toLocaleString("en-GB", { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" })}`, { muted: true, size: 12 })}
  </View>;
}

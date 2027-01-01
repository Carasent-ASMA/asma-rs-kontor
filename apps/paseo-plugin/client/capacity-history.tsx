import { useEffect, useMemo, useState } from "react";
import { Pressable, Text, View } from "react-native";
import { useRpc } from "@getpaseo/plugin/client";
import { Icon, TextInput } from "@getpaseo/plugin/client/react-native";
import { readTimeline, type AccountRouting, type CapacityReports } from "../shared/ai-capacity";
import {
  customHistoryRange, defaultHistorySeries, lastCalendarDates, limitEpisodes,
  matchesWindowFilter, observationCoveredMs, observationSpans, parseLocalDate, parseWholeCount,
  presetCalendarDates, recurringUse,
  type CapacityHistory, type HistoryLastUnit, type HistoryPreset, type HistoryPoint,
  type HistoryRange, type HistorySeries, type HistoryWindowFilter,
} from "../shared/capacity-history";
import { observeTimeline, type Reading } from "./capacity-view";
import { Action, CONTROL_HEIGHT, Copy, Disclosure, pressFeedback, type Colors } from "./page-controls";
import { chartSvgLayers } from "./tokenomics-charts";
import { historyChartScene, nearestHistoryPoint, pointerPoint, type ChartScene } from "./capacity-history-chart";
import { elapsedHistory, historyWindow } from "./account-limits";
import { LimitComparison } from "./limit-comparison";
import type { TraceScope } from "./capacity-trace";
import { LimitSummary } from "./limit-summary";
import { percent } from "./provider-view";
import { textPrimary } from "./session-status-ink";

type Props = {
  portfolio?: boolean;
  switches?: (period:TraceScope,name:(key:string)=>string)=>import("react").ReactNode;
  hostId: string;
  colors: Colors;
  reports: Reading<CapacityReports>;
  routing: Reading<AccountRouting>;
  /** Bumped by Refresh AI capacity so the timeline re-reads without losing filters. */
  revision: number;
  /** The exact account labels shown in the Accounts tab. */
  accountLabels?: Readonly<Record<string, string>>;
};

const pad = (value: number) => String(value).padStart(2, "0");
const todayKey = () => {
  const date = new Date();
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
};
const offsetOf = (value: string) => {
  const day = parseLocalDate(value);
  if (!day) return new Date().getTimezoneOffset();
  return new Date(day.year, day.month - 1, day.day).getTimezoneOffset();
};
const nextDateKey = (value: string) => {
  const day = parseLocalDate(value);
  if (!day) return value;
  const date = new Date(day.year, day.month - 1, day.day + 1);
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
};
const calendarRange = (from: string, to: string): HistoryRange => ({
  from, to, fromOffsetMinutes: offsetOf(from),
  // The exclusive end is local midnight after `to`; use that day's own offset.
  endOffsetMinutes: offsetOf(nextDateKey(to)),
});
const dayAt = (ms: number) => {
  const date = new Date(ms);
  return [date.getFullYear(), pad(date.getMonth()+1), pad(date.getDate())].join("-");
};
const rollingDay = (end: number) => calendarRange(dayAt(end - 86400000), dayAt(end - 1));
export function precedingRange(range: HistoryRange) {
  const start = parseLocalDate(range.from)!;
  const key = (offset: number) => {
    const date = new Date(start.year, start.month - 1, start.day - offset);
    return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
  };
  return calendarRange(key(rangeDays(range)), key(1));
}
const lastRange = (value: number, unit: HistoryLastUnit): HistoryRange | null => {
  const dates = lastCalendarDates(value, unit, todayKey());
  return dates ? calendarRange(dates.from, dates.to) : null;
};
const presetRange = (preset: HistoryPreset): HistoryRange | null => {
  const dates = presetCalendarDates(preset, todayKey());
  return dates ? calendarRange(dates.from, dates.to) : null;
};
const rangeLabel = (range: HistoryRange) => `${range.from} → ${range.to}`;
const rangeDays = (range: HistoryRange) => {
  const span = customHistoryRange(range);
  return span ? Math.round((span.to.getTime() - span.from.getTime()) / 86400000) : 0;
};

function observedSpans(series: readonly HistorySeries[], sampleIntervalMs: number, from: string, to: string) {
  return observationSpans(series, sampleIntervalMs, new Date(from), new Date(to))
    .map(span => ({ from: Date.parse(span.from), to: Date.parse(span.to) }))
    .sort((left, right) => left.from - right.from);
}
function observedGaps(spans: readonly { from: number; to: number }[], from: string, to: string) {
  const start = Date.parse(from), end = Date.parse(to);
  const gaps: { from: number; to: number }[] = [];
  let cursor = start;
  for (const span of spans) {
    if (span.from > cursor) gaps.push({ from: cursor, to: span.from });
    cursor = Math.max(cursor, span.to);
  }
  if (cursor < end) gaps.push({ from: cursor, to: end });
  return gaps;
}
function ExactValues({ item, name, colors, sampleIntervalMs, from, to }: {
  item: HistorySeries; name: string; colors: Colors; sampleIntervalMs: number; from: string; to: string;
}) {
  const [page, setPage] = useState(0);
  const points = [...item.points].filter(point => !point.endpoint)
    .sort((left, right) => Date.parse(left.at) - Date.parse(right.at)).reverse();
  const pages = Math.max(1, Math.ceil(points.length / 40));
  const current = Math.min(page, pages - 1);
  const shown = points.slice(current * 40, current * 40 + 40);
  const spans = observedSpans([item], sampleIntervalMs, from, to);
  return <View style={{ paddingTop: 6, gap: 2 }}>
    <Text style={{ color: colors.foreground, fontSize: 13, fontWeight: "600" }}>{name} · {item.window}</Text>
    <Copy small muted colors={colors}>{points.length} observations · {(observationCoveredMs(spans.map(span => ({ from: new Date(span.from).toISOString(), to: new Date(span.to).toISOString() }))) / 3600000).toFixed(1)} h observed span</Copy>
    {shown.length ? shown.map((point, index) => <Text selectable key={index} style={{ color: colors.foreground, fontSize: 12, lineHeight: 16 }}>
      {new Date(point.at).toLocaleString()} · {point.used === null ? point.quality : `${percent(point.used)} used`}
      {point.reset ? ` · reset ${new Date(point.reset).toLocaleString()}` : ""}
    </Text>) : <Copy small colors={colors}>No observation.</Copy>}
    {pages > 1 ? <View style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", gap: 6 }}>
      <Action colors={colors} small label="Newer" disabled={current === 0} onPress={() => setPage(current - 1)} />
      <Copy small colors={colors}>{current * 40 + 1}–{Math.min(points.length, current * 40 + 40)} of {points.length}</Copy>
      <Action colors={colors} small label="Older" disabled={current >= pages - 1} onPress={() => setPage(current + 1)} />
    </View> : null}
  </View>;
}

function Swatch({ colors, color, line }: { colors: Colors; color: string; line?: boolean }) {
  return <View style={{ width: line ? 12 : 10, height: line ? 2 : 10, borderRadius: line ? 0 : 2, backgroundColor: color }} />;
}

function Chart({ data, series, colors, label }: { data: CapacityHistory; series: HistorySeries[]; colors: Colors; label: (item: HistorySeries) => string }) {
  const [width, setWidth] = useState(0);
  const [selected, setSelected] = useState<ChartScene["hits"][number] | null>(null);
  const scene = useMemo(() => width >= 100 ? historyChartScene({
    series, coverage: data.coverage, from: data.from, to: data.to,
    sampleIntervalMs: data.sampleIntervalMs, width, colors, label,
  }) : null, [series, data, width, colors, label]);
  const layers = useMemo(() => {
    if (!scene) return { error: null as string | null, svgs: [] as string[] };
    try { return { error: null, svgs: chartSvgLayers(scene) }; }
    catch (error) { return { error: error instanceof Error ? error.message : "Chart unavailable", svgs: [] }; }
  }, [scene]);
  useEffect(() => { setSelected(null); }, [data.from, data.to, series.map(item => item.key).join("|")]);
  const inspect = (x: number, y: number) => scene && setSelected(nearestHistoryPoint(scene, x, y));
  if (!series.length) return <Copy colors={colors}>Select at least one series to draw history.</Copy>;
  return <View style={{ flexShrink: 0 }} onLayout={event => setWidth(Math.floor(event.nativeEvent.layout.width))}>
    {layers.error ? <Text accessibilityRole="alert" style={{ color: colors.foreground, fontSize: 13 }}>{layers.error} The exact values remain available below.</Text>
      : scene ? <>
        <View accessibilityRole="image" accessibilityLabel={
          `Used percent over local time. ${series.map(item => {
            const observed = item.points.filter(point => !point.endpoint && point.quality === "observed" && point.used !== null);
            const latest = observed.at(-1);
            return `${item.provider} ${item.accountTag} ${item.window}: ${latest ? percent(latest.used!) + " latest" : "no observed value"}`;
          }).join("; ")}. Dashed lines are resets; shaded bands have no observation.`
        } style={{ width: scene.width, height: scene.height, overflow: "hidden" }}>
          {layers.svgs.map((svg, index) => <View key={index} pointerEvents="none" accessible={false} style={{ position: "absolute", left: 0, top: 0 }}>
            <Icon icon={{ svg }} size={Math.max(scene.width, scene.height)} color={colors.foreground} />
          </View>)}
          <Pressable accessibilityRole="button" accessibilityLabel="Inspect capacity history. Tap a point for its exact value; use Exact values for the table."
            onPress={event => { const point = pointerPoint(event.nativeEvent); if (point) inspect(point.x, point.y); }}
            onPointerMove={event => { const point = pointerPoint(event.nativeEvent); if (point) inspect(point.x, point.y); }}
            style={{ position: "absolute", left: 0, top: 0, width: scene.width, height: scene.height }} />
          {selected ? <View pointerEvents="none" style={{ position: "absolute", left: Math.max(0, Math.min(scene.width - 190, selected.x + 10)), top: Math.max(0, Math.min(scene.height - 64, selected.y + 10)), maxWidth: 250, padding: 8, borderWidth: 1, borderColor: colors.border, borderRadius: 8, backgroundColor: colors.surface1, gap: 2 }}>
            <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{selected.label}</Text>
            {selected.values.map((value, index) => <Text key={index} style={{ color: colors.foreground, fontSize: 12, lineHeight: 16 }}>{value}</Text>)}
          </View> : null}
        </View>
        <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 10, marginTop: 6 }}>
          {scene.legend.map((item, index) => <View key={`${item.label}-${index}`} style={{ flexDirection: "row", alignItems: "center", gap: 5, maxWidth: "100%", flexShrink: 1 }}>
            <Swatch colors={colors} color={item.color} line={item.line} />
            <Text style={{ fontSize: 12, lineHeight: 16, color: colors.foregroundMuted, flexShrink: 1 }}>{item.label}</Text>
          </View>)}
        </View>
        {selected ? <View style={{ marginTop: 6, padding: 8, borderWidth: 1, borderColor: colors.border, borderRadius: 8, gap: 3 }}>
          <Text style={{ color: colors.foreground, fontWeight: "600", fontSize: 13 }}>{selected.label}</Text>
          {selected.values.map((value, index) => <Text selectable key={index} style={{ color: colors.foreground, fontSize: 13 }}>{value}</Text>)}
          <Action colors={colors} label="Close value" onPress={() => setSelected(null)} />
        </View> : null}
      </> : null}
  </View>;
}

export function CapacityHistory({ hostId, colors, reports, routing, revision, accountLabels, portfolio, switches }: Props) {
  const read = useRpc(readTimeline);
  const [range, selectRange] = useState<HistoryRange>(() => lastRange(portfolio ? 30 : 7, "days")!);
  const [dayEnd, setDayEnd] = useState<number | null>(null);
  const setRange = (next: HistoryRange) => { setDayEnd(null); selectRange(next); };
  const [readRevision, setReadRevision] = useState(revision);
  useEffect(() => {
    if (readRevision === revision) return;
    setReadRevision(revision);
    if (dayEnd !== null) {
      const end = Date.now();
      setDayEnd(end);
      selectRange(rollingDay(end));
    }
  }, [revision, readRevision, dayEnd]);
  const [compare, setCompare] = useState(false);
  const [lastValue, setLastValue] = useState(portfolio ? "30" : "7");
  const [lastUnit, setLastUnit] = useState<HistoryLastUnit>("days");
  const [customOpen, setCustomOpen] = useState(false);
  const [customFrom, setCustomFrom] = useState(range.from);
  const [customTo, setCustomTo] = useState(range.to);
  const [rangeError, setRangeError] = useState<string | null>(null);
  const request = JSON.stringify([hostId, revision, range]);
  const [reading, setReading] = useState<{ request: string; data: Reading<CapacityHistory> } | null>(null);
  const data = reading?.request === request ? reading.data : "loading";
  const [providerFilter, setProviderFilter] = useState<string[]>([]);
  const [accountFilter, setAccountFilter] = useState<string[]>([]);
  const [chosen, setChosen] = useState<string[]>([]);
  const [touched, setTouched] = useState(false);
  const [windowFilter, setWindowFilter] = useState<HistoryWindowFilter>("weekly");

  useEffect(() => {
    setReading(null);
    return observeTimeline({ hostId, agentId: null, range }, read, data => setReading({ request, data }), 10000);
  }, [hostId, read, revision, range.from, range.to, range.fromOffsetMinutes, range.endOffsetMinutes]);

  const value = useMemo(() => typeof data === "string" ? null :
    dayEnd ? historyWindow(data, dayEnd - 86400000, dayEnd) : elapsedHistory(data, Date.now()), [data, dayEnd]);
  const liveRows = [
    ...(typeof reports === "string" ? [] : reports.rows),
    ...(typeof routing === "string" ? [] : routing.rows),
  ].filter(row => row.key);
  const liveName = new Map(liveRows.map(row => [row.key!, row.label]));
  const baseAccounts = [...new Map((value?.series ?? []).map(item => [item.accountKey, {
    key: item.accountKey, provider: item.provider, accountTag: item.accountTag,
  }])).values()].sort((left, right) => left.provider.localeCompare(right.provider) || left.accountTag.localeCompare(right.accountTag));
  const shortTag = (tag: string) => tag.length > 6 ? tag.slice(0, 6) : tag;
  const liveLabel = (key: string) => accountLabels?.[key] ?? liveName.get(key);
  const accountName = (item: HistorySeries) => {
    const live = liveLabel(item.accountKey);
    return live ? `${live} · ${shortTag(item.accountTag)}` : `${item.provider} · ${shortTag(item.accountTag)}`;
  };
  const accountKeyName = (key: string) => {
    const live = liveLabel(key);
    if (live) return live;
    const item = value?.series.find(series => series.accountKey === key);
    return item ? `${item.provider} · ${shortTag(item.accountTag)}` : "Unmatched account";
  };
  const providers = [...new Set(value?.series.map(item => item.provider) ?? [])].sort();
  const accounts = baseAccounts.map(account => ({ ...account, name: liveLabel(account.key) ?? `${account.provider} · ${shortTag(account.accountTag)}` }));
  useEffect(() => {
    if (!value) return;
    if (windowFilter === "weekly" && !value.series.some(item => item.window === "Weekly")) {
      setWindowFilter(value.series.some(item => item.window === "5 hours") ? "five" : "all");
      setTouched(false);
      setChosen([]);
    }
  }, [value, windowFilter]);
  const candidates = (value?.series ?? []).filter(item =>
    matchesWindowFilter(item, windowFilter) &&
    (!providerFilter.length || providerFilter.includes(item.provider)) &&
    (!accountFilter.length || accountFilter.includes(item.accountKey)));
  const chosenValid = chosen.filter(key => candidates.some(item => item.key === key));
  const active = touched ? candidates.filter(item => chosenValid.includes(item.key)) : defaultHistorySeries(candidates);
  const toggleSeries = (key: string) => {
    const base = touched ? chosenValid : defaultHistorySeries(candidates).map(item => item.key);
    const next = base.includes(key) ? base.filter(item => item !== key) : base.length < 8 ? [...base, key] : base;
    setTouched(true); setChosen(next);
  };
  const toggleProvider = (name: string) => setProviderFilter(current => current.includes(name) ? current.filter(item => item !== name) : [...current, name]);
  const toggleAccount = (key: string) => setAccountFilter(current => current.includes(key) ? current.filter(item => item !== key) : [...current, key]);

  const applyLast = () => {
    const count = parseWholeCount(lastValue);
    if (count === null) { setRangeError("Enter a whole number from 1 to 400."); return; }
    const next = lastRange(count, lastUnit);
    if (!next || rangeDays(next) > 400) { setRangeError("That range is longer than the 400-day retention."); return; }
    setRangeError(null); setRange(next);
  };
  const applyPreset = (preset: HistoryPreset) => {
    const next = presetRange(preset);
    if (!next) return;
    setRangeError(null); setCustomOpen(false); setRange(next);
  };
  const applyCustom = () => {
    const next = { from: customFrom.trim(), to: customTo.trim(), fromOffsetMinutes: offsetOf(customFrom.trim()), endOffsetMinutes: offsetOf(nextDateKey(customTo.trim())) };
    const span = customHistoryRange(next);
    if (!span) { setRangeError("Use real dates in YYYY-MM-DD order, within 400 days."); return; }
    setRangeError(null); setCustomOpen(false); setRange(next);
  };
  const openCustom = () => {
    setCustomFrom(range.from); setCustomTo(range.to); setCustomOpen(true); setRangeError(null);
  };

  const from = value ? new Date(value.from) : new Date();
  const to = value ? new Date(value.to) : new Date();
  const spans = value ? observedSpans(active, value.sampleIntervalMs, value.from, value.to) : [];
  const coverage = observationCoveredMs(spans.map(span => ({ from: new Date(span.from).toISOString(), to: new Date(span.to).toISOString() })));
  const spanMs = Math.max(1, to.getTime() - from.getTime());
  const gaps = value ? observedGaps(spans, value.from, value.to) : [];
  const observed = active.flatMap(item => item.points).filter(point => !point.endpoint && point.quality === "observed" && point.used !== null);
  const unknown = active.flatMap(item => item.points).filter(point => !point.endpoint && point.quality !== "observed");
  const episodes = active.flatMap(limitEpisodes).sort((left, right) => Date.parse(left.start) - Date.parse(right.start));
  const episodeLabel = (episode: (typeof episodes)[number]) => {
    const item = active.find(series => series.key === episode.seriesKey);
    return item ? accountName(item) : `${episode.provider} · ${shortTag(episode.accountTag)}`;
  };
  const recurring = active.map(item => ({ item, result: recurringUse(item, Date.now(), { from, to }, value?.sampleIntervalMs) }));
  const summary = value ? [
    `${active.length} of ${candidates.length} series`,
    `${accounts.length} account${accounts.length === 1 ? "" : "s"}`,
    `Coverage ${(coverage / 86400000).toFixed(1)} of ${(spanMs / 86400000).toFixed(1)} days`,
    spans.length ? gaps.length ? `${gaps.length} unknown gap${gaps.length === 1 ? "" : "s"}` : "No gap between observations" : "No observed series spans",
    value.partial ? "Partial" : null,
    value.truncated ? "Truncated" : null,
    value.reduced ? "Reduced older resolution" : null,
  ].filter(Boolean).join(" · ") : "";

  const heading = { color: colors.foreground, fontWeight: "600", fontSize: 14 } as const;
  const field = { color: colors.foreground, minHeight: CONTROL_HEIGHT, borderWidth: 1, borderColor: colors.border, borderRadius: 6, paddingHorizontal: 8, fontSize: 13 } as const;
  const wrap = { flexDirection: "row", flexWrap: "wrap", alignItems: "center", gap: 6 } as const;

  const controls = <>
    <View style={wrap}>
      <Text style={heading}>History</Text>
      <Copy small muted colors={colors}>{rangeLabel(range)} · {rangeDays(range)} days</Copy>
    </View>
    <Copy small muted colors={colors}>Used quotas over local time. Lines break at resets and unobserved gaps; percentages from stale, cached or future readings are never shown.</Copy>
    <View style={wrap}>
      <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>Last</Text>
      <TextInput accessibilityLabel="Number of days, weeks or months" value={lastValue} onChangeText={setLastValue} keyboardType="number-pad" maxLength={3}
        style={[field, { width: 54 }]} />
      {(["days", "weeks", "months"] as const).map(unit => <Action key={unit} small colors={colors} label={unit[0]!.toUpperCase() + unit.slice(1)} selected={lastUnit === unit} onPress={() => setLastUnit(unit)} />)}
      <Action colors={colors} label="Apply" onPress={applyLast} small />
    </View>
    <View style={wrap}>
      {([1, 30, 90, 365] as const).map(days => <Action key={days} colors={colors} small label={days === 1 ? "Today" : days + " days"}
        onPress={() => {
          const next = lastRange(days, "days");
          if (next) { setLastUnit("days"); setLastValue(String(days)); setRangeError(null); setCustomOpen(false); setRange(next); }
        }} />)}
      <Action colors={colors} small label="7 days" onPress={() => applyPreset("7d")} />
      <Action colors={colors} small label="4 weeks" onPress={() => applyPreset("28d")} />
      <Action colors={colors} small label="3 months" onPress={() => applyPreset("3m")} />
      <Action colors={colors} small label="12 months" onPress={() => applyPreset("12m")} />
      <Action colors={colors} small label="Custom" selected={customOpen} expanded={customOpen} onPress={() => customOpen ? setCustomOpen(false) : openCustom()} />
    </View>
    <View style={wrap}>
      <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>Windows</Text>
      {([["weekly", "Weekly"], ["five", "5 hours"], ["model", "Models"], ["all", "All windows"]] as const).map(([key, label]) =>
        <Action key={key} colors={colors} small label={label} selected={windowFilter === key}
          onPress={() => { setWindowFilter(key); setTouched(false); setChosen([]); }} />)}
    </View>
  </>;
  return <View testID="capacity-history" style={{ minWidth: 0, gap: 8, paddingTop: 4, flexShrink: 0 }}>
    {portfolio ? <>
      <View style={{ ...wrap, gap: 2, borderRadius: 10, backgroundColor: colors.surface1 }}>
        {[1,7,30,90,365,0].map(days => {
          const label = days === 1 ? "24h" : days === 365 ? "1Y" : days ? days + "D" : "Custom";
          const selected = days === 0 ? customOpen : !customOpen && (days === 1 ? !!dayEnd :
            !dayEnd && rangeDays(range) === days && range.to === todayKey());
          return <Pressable key={days} accessibilityRole="button" accessibilityLabel={label}
            accessibilityState={{ selected }} aria-pressed={selected}
            style={({ pressed }) => ({ flexGrow: 1, minHeight: CONTROL_HEIGHT, paddingVertical: 14, minWidth: days ? 41 : 58,
              justifyContent: "center", alignItems: "center", borderRadius: 9,
              backgroundColor: selected || pressed ? colors.surface2 : colors.surface1 })}
            onPress={() => {
              if (!days) { if (customOpen) setCustomOpen(false); else openCustom(); return; }
              setRangeError(null); setCustomOpen(false);
              if (days === 1) {
                const end = Date.now();
                setDayEnd(end); selectRange(rollingDay(end));
              } else { setLastUnit("days"); setLastValue(String(days)); setRange(lastRange(days, "days")!); }
            }}>
            <Text style={{ fontSize: 13, fontWeight: "600", color: selected ? textPrimary(colors) : colors.foregroundMuted }}>{label}</Text>
          </Pressable>;
        })}
      </View>
      <View style={{ ...wrap, justifyContent: "space-between" }}>
        <Copy small colors={colors} muted>{dayEnd ? "24h to " + new Date(dayEnd).toLocaleTimeString() : rangeLabel(range)} · local</Copy>
        <Action small colors={colors} accessibilityLabel="Compare previous period" label="vs prior" selected={compare} expanded={compare} onPress={() => setCompare(!compare)} />
      </View>
    </> : controls}
    {customOpen ? <View style={{ gap: 6, padding: 8, borderWidth: 1, borderColor: colors.border, borderRadius: 8 }}>
      <Copy small colors={colors}>Inclusive local calendar days.</Copy>
      <View style={wrap}>
        <TextInput accessibilityLabel="From date, YYYY-MM-DD" placeholder="YYYY-MM-DD" value={customFrom} onChangeText={setCustomFrom} style={[field, { minWidth: 118 }]} />
        <Text style={{ color: colors.foregroundMuted, fontSize: 13 }}>to</Text>
        <TextInput accessibilityLabel="To date, YYYY-MM-DD" placeholder="YYYY-MM-DD" value={customTo} onChangeText={setCustomTo} style={[field, { minWidth: 118 }]} />
        <Action colors={colors} label="Apply dates" small onPress={applyCustom} />
      </View>
    </View> : null}
    {rangeError ? <Text accessibilityRole="alert" style={{ color: colors.statusWarning, fontSize: 13 }}>{rangeError}</Text> : null}

    {value === null ? <Copy colors={colors}>{typeof data === "string" ? {
      loading: "Reading history…", unsupported: "History is unsupported on this host.", timeout: "History read timed out.",
      unavailable: "History is unavailable. The private store may be unreadable.",
    }[data] : "No elapsed time in this period."}</Copy> : <>
      <LimitSummary data={value} facts={value.facts} switches={switches} accounts={accountFilter} providers={providerFilter} accountName={accountKeyName} colors={colors} />
      {!portfolio ? <Action small colors={colors} accessibilityLabel="Compare previous period" label="vs prior" selected={compare} expanded={compare} onPress={() => setCompare(!compare)} /> : null}
      {compare ? <LimitComparison key={JSON.stringify([hostId, range, revision, dayEnd])} hostId={hostId} dayEnd={dayEnd ? dayEnd - 86400000 : null} range={dayEnd ? rollingDay(dayEnd - 86400000) : precedingRange(range)}
        providers={providerFilter} accounts={accountFilter} colors={colors} /> : null}
      {portfolio ? <Disclosure colors={colors} label="More periods and quota windows">{controls}</Disclosure> : null}
      <Copy colors={colors}>{summary}</Copy>
      <View style={{ flexDirection: "column", gap: 8, minWidth: 0, maxWidth: "100%" }}>
        <View style={{ minWidth: 0, maxWidth: "100%" }}>
        <Disclosure colors={colors} label={`Providers and accounts · ${providers.length} and ${accounts.length}`}>
          <View style={wrap}>
            <Action colors={colors} small label="All providers" selected={!providerFilter.length} onPress={() => setProviderFilter([])} />
            {providers.map(name => <Action key={name} colors={colors} small label={name} selected={providerFilter.includes(name)} onPress={() => toggleProvider(name)} />)}
          </View>
          <View style={wrap}>
            <Action colors={colors} small label="All accounts" selected={!accountFilter.length} onPress={() => setAccountFilter([])} />
            {accounts.map(account => <Action key={account.key} colors={colors} small label={account.name} selected={accountFilter.includes(account.key)} onPress={() => toggleAccount(account.key)} />)}
          </View>
        </Disclosure>
        </View>
        <View style={{ minWidth: 0, maxWidth: "100%" }}>
        <Disclosure colors={colors} label={`Series · ${active.length} of ${candidates.length} shown`}>
          <Copy small muted colors={colors}>Up to eight series share one time and used-percent scale. Choose windows to compare.</Copy>
          {candidates.map(item => {
            const isActive = active.some(activeItem => activeItem.key === item.key);
            return <Pressable key={item.key} accessibilityRole="checkbox" accessibilityState={{ checked: isActive }}
              accessibilityLabel={`${isActive ? "Hide" : "Show"} ${accountName(item)} ${item.window}`}
              disabled={!isActive && active.length >= 8} onPress={() => toggleSeries(item.key)}
              style={({ pressed }) => ({ ...pressFeedback(colors, pressed), minHeight: 44, flexDirection: "row", alignItems: "center", gap: 8, opacity: !isActive && active.length >= 8 ? 0.45 : 1 })}>
              <Text style={{ width: 16, color: isActive ? textPrimary(colors) : colors.foregroundMuted }}>{isActive ? "✓" : "○"}</Text>
              <Text style={{ color: colors.foreground, fontSize: 13, flexShrink: 1 }}>{accountName(item)} · {item.window}</Text>
            </Pressable>;
          })}
        </Disclosure>
        </View>
      </View>
      <Chart data={value} series={active} colors={colors} label={accountName} />
      <View style={wrap}>
        <Copy small muted colors={colors}>{`${observed.length} observed reading${observed.length === 1 ? "" : "s"}`}</Copy>
        {unknown.length ? <Copy small muted colors={colors}>{`${unknown.length} stale/cached/future without a percentage`}</Copy> : null}
        {value.reduced ? <Copy small muted colors={colors}>Older observations are kept at hourly/daily peak resolution.</Copy> : null}
      </View>
      <Disclosure colors={colors} label={`Limit episodes · ${episodes.length}`}>
        {episodes.length ? episodes.map((episode, index) => <View key={`${episode.seriesKey}-${index}`} style={{ paddingVertical: 5, borderTopWidth: index ? 1 : 0, borderColor: colors.border }}>
          <Text selectable style={{ color: colors.foreground, fontSize: 13, fontWeight: "600" }}>{episodeLabel(episode)} · {episode.window}</Text>
          <Copy small colors={colors}>{new Date(episode.start).toLocaleString()} → {episode.end ? new Date(episode.end).toLocaleString() : "unknown"} · {episode.state === "reset" ? "to reset" : episode.state === "recovered" ? "recovered while observed" : "end unknown"}</Copy>
        </View>) : <Copy colors={colors}>No observed at-limit episode in this range.</Copy>}
        <Copy small muted colors={colors}>Repeated samples inside one reset cycle count once.</Copy>
      </Disclosure>
      <Disclosure colors={colors} label="Recurring use">
        {recurring.map(({ item, result }) => <View key={item.key} style={{ paddingVertical: 4 }}>
          <Text style={{ color: colors.foreground, fontSize: 13, fontWeight: "600" }}>{accountName(item)} · {item.window}</Text>
          <Copy small colors={colors}>{
            result.classification === "insufficient" ? "Not enough fully elapsed, well-covered independent cycles."
              : result.classification === "mixed" ? `Mixed: ${result.under50} of ${result.eligible} covered cycles peaked at 50% or less; ${result.saturated} reached 90% or more.`
                : result.classification === "saturation" ? `Saturation: ${result.saturated} of ${result.eligible} covered cycles reached 90% or more.`
                  : result.classification === "under25" ? `Recurring spare capacity: ${result.under25} of ${result.eligible} covered cycles peaked at 25% or less.`
                    : result.classification === "under50" ? `Recurring moderate use: ${result.under50} of ${result.eligible} covered cycles peaked at 50% or less.`
                      : `No recurring low-use or saturation pattern across ${result.eligible} covered cycles.`
          }</Copy>
        </View>)}
        <Copy small muted colors={colors}>Only fully elapsed cycles with observations near start and reset, enough coverage and no large gap count. Current or partial cycles never support a downgrade.</Copy>
      </Disclosure>
      <Disclosure colors={colors} label="Coverage, gaps and exact values">
        <Text selectable style={{ color: colors.foreground, fontSize: 13 }}>{`${spans.length ? `Observed-reading union ${(coverage / 3600000).toFixed(1)} h of ${(spanMs / 3600000).toFixed(1)} h.` : "No observed-reading span to assess."} ${spans.length ? (gaps.length ? `${gaps.length} gap(s): ` + gaps.slice(0, 4).map(gap => `${new Date(gap.from).toLocaleString()}–${new Date(gap.to).toLocaleString()}`).join(", ") + (gaps.length > 4 ? "…" : "") : "No gap between observed readings.") : ""}`}</Text>
        <Copy small muted colors={colors}>Coverage is the union of actual observed readings, never summed across accounts or claimed from sampler heartbeats. A sparse series may still have few readings inside the union. An observation exactly at the exclusive period end proves continuity to that boundary only and is never counted as usage or an event.</Copy>
        <Copy small muted colors={colors}>Switch history uses recorded chat events together with this host's bounded private route evidence. Automatic takeovers require a matching Kontor move receipt for host, chat, provider pair and time; recorded receipts survive restart.</Copy>
        {active.map(item => <ExactValues key={item.key} item={item} name={accountName(item)} colors={colors}
          sampleIntervalMs={value.sampleIntervalMs} from={value.from} to={value.to} />)}
      </Disclosure>
    </>}
  </View>;
}

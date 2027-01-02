import { useEffect, useMemo, useState } from "react";
import { Pressable, Text, View } from "react-native";
import type { ResolvedPortfolioPeriod } from "../shared/portfolio-period";
import { formatDayShort, formatInstantShort, timeZoneLabel } from "../shared/portfolio-period";
import {
  buildEffortView,
  effortGrowthRows,
  formatEffortActive,
  formatEffortDelta,
  formatEffortShare,
  type EffortDimensionKey,
  type EffortEvidence,
  type EffortMetric,
  type EffortRow,
  type EffortView,
} from "./effort-model";
import { Action, CONTROL_HEIGHT, Copy, Disclosure, type Colors } from "./page-controls";
import { readableInk, surfaceIsDark } from "./session-status-ink";

const SMALL = { fontSize: 12, lineHeight: 16 } as const;
const BODY = { fontSize: 13, lineHeight: 20 } as const;
const SECTION = { fontSize: 14, lineHeight: 20, fontWeight: "600" } as const;
const ROW_TITLE = { fontSize: 14, lineHeight: 20, fontWeight: "600" } as const;
const CARD = { borderWidth: 1, borderRadius: 12, padding: 14 } as const;

export type EffortDimension = EffortDimensionKey;
export type EffortViewState = {
  dimension: EffortDimension;
  metric: EffortMetric;
  expanded: string | null;
};

export const DEFAULT_EFFORT_VIEW: EffortViewState = { dimension: "role", metric: "tokens", expanded: null };

const DIMENSIONS: readonly { key: EffortDimension; label: string }[] = [
  { key: "role", label: "Role" },
  { key: "desk", label: "Desk" },
  { key: "activity", label: "Activity" },
  { key: "goal", label: "Goal" },
  { key: "account", label: "Account" },
];

export type EffortViewProps = {
  colors: Colors;
  period: ResolvedPortfolioPeriod;
  evidence?: EffortEvidence | null;
  previousEvidence?: EffortEvidence | null;
  loading?: boolean;
  error?: string | null;
  compare?: boolean;
  compact?: boolean;
  initialView?: Partial<EffortViewState>;
  onViewChange?: (view: EffortViewState) => void;
  onOpenGoal?: (goalId: string, key: string | null) => void;
  onExternalLink?: (url: string) => void;
};

function tokenText(value: number | null): string {
  return value === null || !Number.isFinite(value) ? "Unknown" : `${Math.round(value).toLocaleString("en-US")} tokens`;
}

function countText(value: number | null): string {
  return value === null || !Number.isFinite(value) ? "Unknown" : Math.round(value).toLocaleString("en-US");
}

function formatWhen(value: string | null, zone: string): string {
  if (!value) return "time unknown";
  const ms = Date.parse(value);
  return Number.isFinite(ms) ? formatInstantShort(ms, zone) : "time unknown";
}

function metricValue(row: EffortRow, metric: EffortMetric): string {
  return metric === "tokens" ? tokenText(row.tokens) : formatEffortActive(row.activeSeconds);
}

function secondaryValue(row: EffortRow, metric: EffortMetric): string {
  return metric === "tokens" ? formatEffortActive(row.activeSeconds) : tokenText(row.tokens);
}

function rowShare(row: EffortRow, metric: EffortMetric): string {
  return formatEffortShare(metric === "tokens" ? row.tokenSharePct : row.activeSharePct);
}

function rowDelta(row: EffortRow, metric: EffortMetric): string | null {
  if (metric === "tokens") {
    if (row.previousTokens === null) return "Previous period unavailable";
    if (row.tokenDelta === null) return row.previousTokens === 0 && row.tokens > 0 ? "New vs empty previous period" : null;
    if (row.tokenDelta === 0) return "0% vs previous period";
    if (row.tokenDeltaPct === null) return "New vs empty previous period";
    return `${row.tokenDeltaPct >= 0 ? "+" : ""}${row.tokenDeltaPct}% vs previous period`;
  }
  if (row.previousActiveSeconds === null || row.activeSeconds === null) return "Agent time comparison unavailable";
  if (row.activeDeltaSeconds === null) return row.previousActiveSeconds === 0 && row.activeSeconds > 0 ? "New vs empty previous period" : null;
  if (row.activeDeltaSeconds === 0) return "0% vs previous period";
  if (row.activeDeltaPct === null) return "New vs empty previous period";
  return `${row.activeDeltaPct >= 0 ? "+" : ""}${row.activeDeltaPct}% vs previous period`;
}

function statusLabel(view: EffortView): string {
  if (view.source.stale) return "Stale";
  if (view.source.partial) return "Partial";
  if (view.source.gaps.length > 0) return "Partial";
  return "Ready";
}

function sourceLine(view: EffortView, zone: string): string {
  const parts: string[] = [];
  parts.push(view.source.stale ? "Usage stale" : view.source.partial ? "Usage partial" : view.status === "ready" ? "Usage ready" : view.status === "loading" ? "Reading usage…" : "Usage unavailable");
  if (view.source.asOf) parts.push(`as of ${formatWhen(view.source.asOf, zone)}`);
  if (view.readAt) parts.push(`read ${formatWhen(view.readAt, zone)}`);
  if (view.source.gaps.length) parts.push(`${view.source.gaps.length} coverage gap${view.source.gaps.length === 1 ? "" : "s"}`);
  return parts.join(" · ");
}

function ShareStrip({ rows, metric, colors }: { rows: readonly EffortRow[]; metric: EffortMetric; colors: Colors }) {
  const palette = ["#5ce4ad", "#7db7ff", "#c0b2ff", "#f0c36a", "#e6aa67", "#6ec79b", "#d8847b", "#a1a5a4"];
  const shown = rows.filter((row) => (metric === "tokens" ? row.tokens : row.activeSeconds ?? 0) > 0).slice(0, 8);
  const total = shown.reduce((sum, row) => sum + (metric === "tokens" ? row.tokens : row.activeSeconds ?? 0), 0);
  const label = shown.length
    ? `${metric === "tokens" ? "Token" : "Agent-hour"} distribution: ${shown.map((row) => `${row.label} ${rowShare(row, metric)}`).join(", ")}`
    : "No distribution available for this metric.";
  return <View accessibilityRole="image" accessibilityLabel={label} style={{ height: 12, flexDirection: "row", gap: 2, borderRadius: 4, overflow: "hidden", backgroundColor: colors.surface2 }}>
    {total <= 0 ? null : shown.map((row, index) => {
      const value = metric === "tokens" ? row.tokens : row.activeSeconds ?? 0;
      return <View key={row.key} style={{ flex: value, backgroundColor: palette[index % palette.length]!, minWidth: 2 }} />;
    })}
  </View>;
}

function SeriesChart({ view, period, metric, colors }: { view: EffortView; period: ResolvedPortfolioPeriod; metric: EffortMetric; colors: Colors }) {
  const zone = period.timeZone;
  const buckets = useMemo(() => {
    if (!view.series.available) return null;
    const parse = (value: string) => {
      const ms = Date.parse(value);
      return Number.isFinite(ms) ? ms : null;
    };
    const points = view.series.points.flatMap((point) => { const ms = parse(point.at); return ms === null ? [] : [{ ...point, ms }]; });
    return period.buckets.map((bucket) => {
      let tokens = 0, activeSeconds = 0, timedPoints = 0, requests = 0, count = 0;
      for (const point of points) {
        if (point.ms < bucket.from || point.ms >= bucket.to) continue;
        count++;
        tokens += point.tokens;
        requests += point.requests;
        if (point.activeSeconds !== null) { activeSeconds += point.activeSeconds; timedPoints++; }
      }
      return { label: bucket.fromDay ? formatDayShort(bucket.fromDay) : formatInstantShort(bucket.from, zone), tokens, activeSeconds: timedPoints > 0 ? activeSeconds : null, requests, count };
    });
  }, [view.series, period, zone]);
  const metricLabel = metric === "tokens" ? "Token consumption" : "Active agent time";
  if (!buckets) return <View testID="effort-chart" style={{ ...CARD, borderColor: colors.border, backgroundColor: colors.surface1, gap: 6 }}>
    <Text accessibilityRole="header" style={{ color: colors.foreground, ...SECTION }}>{metricLabel}</Text>
    <Copy small muted colors={colors}>Time series unavailable for this read; no values are inferred.</Copy>
  </View>;
  const values = buckets.map((bucket) => metric === "tokens" ? bucket.tokens : bucket.activeSeconds);
  const max = Math.max(1, ...values.map((value) => value ?? 0));
  const activeCount = values.filter((value) => value !== null && value > 0).length;
  const chartLabel = `${metricLabel} over ${period.label}${metric === "tokens" ? "" : " (agent time summed across sessions)"}: ${buckets.length} buckets, ${activeCount} with recorded usage, peak ${metric === "tokens" ? tokenText(Math.max(0, ...values.map((value) => value ?? 0))) : formatEffortActive(Math.max(0, ...values.map((value) => value ?? 0)))}. Series read from the usage ledger; no sub-hour precision is invented.`;
  const ink = readableInk(surfaceIsDark(colors) ? "#7db7ff" : "#245bba", colors, 4.5);
  return <View testID="effort-chart" style={{ ...CARD, borderColor: colors.border, backgroundColor: colors.surface1, gap: 8 }}>
    <Text accessibilityRole="header" style={{ color: colors.foreground, ...SECTION }}>{metricLabel}</Text>
    <View accessibilityRole="image" accessibilityLabel={chartLabel} style={{ gap: 6 }}>
      <View style={{ height: 96, flexDirection: "row", alignItems: "flex-end", gap: 3 }}>
        {buckets.map((bucket, index) => {
          const value = values[index] ?? null;
          const height = value === null || value <= 0 ? 0 : Math.max(2, Math.round(92 * value / max));
          return <View key={index} style={{ flex: 1, minWidth: 2, height: "100%", justifyContent: "flex-end", backgroundColor: colors.surface2, borderRadius: 3 }}>
            <View style={{ height, backgroundColor: ink, borderTopLeftRadius: 3, borderTopRightRadius: 3, opacity: value === null ? 0.35 : 1 }} />
          </View>;
        })}
      </View>
      <View style={{ flexDirection: "row", justifyContent: "space-between", gap: 6 }}>
        <Text style={{ color: colors.foregroundMuted, ...SMALL }}>{buckets[0]?.label ?? ""}</Text>
        <Text style={{ color: colors.foregroundMuted, ...SMALL }}>{buckets.at(-1)?.label ?? ""}</Text>
      </View>
    </View>
    <Copy small muted colors={colors}>{metric === "tokens" ? "Hourly ledger points summed into the selected period's buckets." : "Agent time sums recorded active seconds across parallel sessions; it is not elapsed wait time."} Hourly facts stay with their recorded session and role; a mid-hour takeover or route change is never reassigned to a later owner. Missing buckets stay empty, never zero-filled as claims.</Copy>
  </View>;
}

function DrilldownDetail({ row, colors, zone, onOpenGoal, onExternalLink, onClose }: {
  row: EffortRow;
  colors: Colors;
  zone: string;
  onOpenGoal?: (goalId: string, key: string | null) => void;
  onExternalLink?: (url: string) => void;
  onClose: () => void;
}) {
  const detail = row.drilldown;
  return <View testID={`effort-detail-${row.key}`} style={{ gap: 8, padding: 12, borderRadius: 10, borderWidth: 1, borderColor: colors.border, backgroundColor: colors.surface2 }}>
    <View style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
      <Text style={{ color: colors.foreground, ...ROW_TITLE, flexShrink: 1 }}>{row.label} · linked work and outcome evidence</Text>
      <Action small label="Close detail" accessibilityLabel="Close effort detail" colors={colors} onPress={onClose} />
    </View>
    <Copy small muted colors={colors}>{detail.summary}</Copy>
    {detail.note ? <Copy small colors={colors}>{detail.note}</Copy> : null}
    <View style={{ gap: 3 }}>
      <Text accessibilityRole="header" style={{ color: colors.foreground, ...SECTION }}>Linked work</Text>
      {detail.goals.length === 0 ? <Copy small muted colors={colors}>No linked goal evidence. Outcomes stay unknown.</Copy>
        : detail.goals.map((goal) => <View key={goal.id} style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", gap: 6 }}>
          <Text style={{ color: colors.foreground, ...BODY, fontWeight: "600", flexShrink: 1 }}>{goal.key ? `${goal.key} · ${goal.title}` : goal.title}</Text>
          <Copy small muted colors={colors}>{`${goal.state ?? "state unknown"} · ${goal.outcomes} proven outcome${goal.outcomes === 1 ? "" : "s"}`}</Copy>
          {onOpenGoal ? <Action small label="Open goal" accessibilityLabel={`Open goal ${goal.key ?? goal.title}`} colors={colors} onPress={() => onOpenGoal(goal.id, goal.key)} /> : null}
        </View>)}
    </View>
    <View style={{ gap: 3 }}>
      <Text accessibilityRole="header" style={{ color: colors.foreground, ...SECTION }}>Outcomes</Text>
      <Copy small colors={colors}>{`Merged ${countText(row.outcomeCount.merged)} · Qualified ${countText(row.outcomeCount.qualified)} · Released ${countText(row.outcomeCount.released)} · Deployed ${countText(row.outcomeCount.deployed)} · Attempts ${countText(row.outcomeCount.attempts)} · Recoveries ${countText(row.outcomeCount.recoveries)} · ${row.outcomeCount.detail}`}</Copy>
      {row.outcomeItems.length ? row.outcomeItems.map((item) => <Copy key={item.id} small muted colors={colors}>{`${item.ref} · ${item.title ?? "Untitled"}${item.mergedAt ? ` · merged ${formatWhen(item.mergedAt, zone)}` : ""}${item.deployedAt ? ` · deployed ${formatWhen(item.deployedAt, zone)}` : ""}`}</Copy>) : null}
      <Copy small muted colors={colors}>Merges, qualifications, releases and deployments are separate facts counted once by stable identity. Attempts and recoveries are not inferred from effort.</Copy>
    </View>
    {detail.decisions.length ? <View style={{ gap: 3 }}>
      <Text accessibilityRole="header" style={{ color: colors.foreground, ...SECTION }}>Decisions</Text>
      {detail.decisions.map((decision) => <Copy key={decision.id} small colors={colors}>{`${decision.title} · ${decision.state} · ${decision.source}${decision.at ? ` · ${formatWhen(decision.at, zone)}` : ""}`}</Copy>)}
    </View> : null}
    {detail.deskRows.length ? <View style={{ gap: 3 }}>
      <Text accessibilityRole="header" style={{ color: colors.foreground, ...SECTION }}>PR Desk</Text>
      {detail.deskRows.map((deskRow) => <Copy key={deskRow.ref} small colors={colors}>{`${deskRow.ref}${deskRow.key ? ` (${deskRow.key})` : ""} · ${deskRow.stage}${deskRow.takeover ? " · takeover needed" : ""}${deskRow.reviewExhausted ? " · review exhausted" : ""}${deskRow.correctionExhausted ? " · correction exhausted" : ""}${deskRow.changed ? " · changed" : ""}`}</Copy>)}
    </View> : null}
    {detail.keeper.length ? <View style={{ gap: 3 }}>
      <Text accessibilityRole="header" style={{ color: colors.foreground, ...SECTION }}>Keeper</Text>
      {detail.keeper.map((pr) => <Copy key={pr.ref} small colors={colors}>{`${pr.ref} · ${pr.ownerAsked ? "owner asked" : "no owner ask"}${pr.started ? " · started" : ""}${pr.trouble ? " · trouble" : ""}${pr.pending ? " · pending handover" : ""}${pr.refused ? " · refused" : ""}`}</Copy>)}
    </View> : null}
    {detail.review.length ? <View style={{ gap: 3 }}>
      <Text accessibilityRole="header" style={{ color: colors.foreground, ...SECTION }}>Review evidence</Text>
      {detail.review.map((review) => <Copy key={review.ref} small colors={colors}>{`${review.ref} · ${review.findings} finding${review.findings === 1 ? "" : "s"} · ${review.open} open · ${review.fixes} fix${review.fixes === 1 ? "" : "es"}`}</Copy>)}
    </View> : null}
  </View>;
}

/**
 * Portfolio Effort & effectiveness view. Every grouping uses the same usage
 * denominator; unknown attribution and data age are shown before comparisons,
 * and rows open their linked work and outcome evidence.
 */
export function EffortView(props: EffortViewProps) {
  const { colors, period, evidence, previousEvidence, loading, error, compact = false } = props;
  const compare = props.compare !== false;
  const zone = period.timeZone;
  const view = useMemo(() => buildEffortView({ evidence, previous: previousEvidence, period, loading, error }), [evidence, previousEvidence, period, loading, error]);
  const [state, setState] = useState<EffortViewState>({ ...DEFAULT_EFFORT_VIEW, ...(props.initialView ?? {}) });
  const update = (patch: Partial<EffortViewState>) => {
    setState((current) => {
      const next = { ...current, ...patch };
      props.onViewChange?.(next);
      return next;
    });
  };
  useEffect(() => {
    props.onViewChange?.(state);
  }, [state.dimension, state.metric, state.expanded]);
  const dimension = view.dimensions[state.dimension];
  const metric = state.metric;
  const selected = dimension.rows;
  const growth = effortGrowthRows(dimension, metric);
  const totalValue = metric === "tokens" ? tokenText(view.totals?.tokens ?? null) : formatEffortActive(view.totals?.activeSeconds ?? null);
  const comparison = metric === "tokens" ? view.tokenComparison : view.activeComparison;
  const comparisonLine = !compare ? "Previous-period comparison is off"
    : view.status === "ready" ? formatEffortDelta(comparison) : view.detail ?? "Comparison unavailable";
  const outcomeCounts = view.outcomes;
  const effectiveness = view.dimensions.role.rows.map((row) => {
    const linked = row.outcomeCount.merged;
    const tokens = row.tokens;
    const per = linked !== null && linked > 0 ? Math.round(tokens / linked) : null;
    return { row, linked, per };
  });
  const sourceDetail = view.source.detail ?? null;
  return <View testID="effort-view" style={{ width: "100%", maxWidth: 1240, alignSelf: "center", gap: compact ? 10 : 14 }}>
    <View style={{ gap: 4 }}>
      <Text accessibilityRole="header" style={{ color: colors.foreground, fontSize: compact ? 20 : 22, lineHeight: compact ? 26 : 28, fontWeight: "600" }}>Effort &amp; effectiveness</Text>
      <Text testID="effort-meta" accessibilityLabel={`${period.label} · ${timeZoneLabel(zone)} · ${sourceLine(view, zone)}`} style={{ color: colors.foregroundMuted, ...SMALL }}>
        {`${period.label} · ${timeZoneLabel(zone)} · ${sourceLine(view, zone)}`}
      </Text>
      {sourceDetail ? <Copy small colors={colors}>{sourceDetail}</Copy> : null}
      {view.source.gaps.length ? <Copy small colors={colors}>{`Coverage: ${view.source.gaps.join("; ")}`}</Copy> : null}
    </View>

    {view.status !== "ready" ? <View testID="effort-status" style={{ ...CARD, borderColor: colors.border, backgroundColor: colors.surface1, gap: 6 }}>
      <Text accessibilityRole="header" style={{ color: colors.foreground, ...SECTION }}>{view.status === "loading" ? "Reading effort evidence…" : "Effort unavailable"}</Text>
      <Copy small colors={colors}>{view.detail ?? "Usage totals are unavailable; no zero values are shown."}</Copy>
    </View> : null}

    {view.status === "ready" ? <>
      {/* Unknown attribution and data age are shown before comparisons. */}
      <View testID="effort-unknown" style={{ padding: 10, borderRadius: 10, borderWidth: 1, borderColor: view.attributionUnknownTokens > 0 ? colors.statusWarning : colors.border, backgroundColor: colors.surface1, gap: 3 }}>
        <Text style={{ color: view.attributionUnknownTokens > 0 ? readableInk(colors.statusWarning, colors, 4.5) : colors.foregroundMuted, ...SMALL, fontWeight: "600" }}>
          {`Attribution unknown: ${tokenText(view.attributionUnknownTokens)} (${formatEffortShare(view.attributionUnknownSharePct)})`}
        </Text>
        <Copy small muted colors={colors}>Unknown attribution stays in the same denominator. Data age and coverage are shown above before any period comparison.</Copy>
      </View>

      <View testID="effort-controls" style={{ gap: 8 }}>
        <View accessibilityLabel="Effort dimensions" accessibilityRole="tablist" style={{ flexDirection: "row", flexWrap: "wrap", gap: 5 }}>
          {DIMENSIONS.map((item) => {
            const isSelected = state.dimension === item.key;
            return <Action key={item.key} small={compact} label={item.label} accessibilityLabel={`${item.label} effort grouping${isSelected ? ", selected" : ""}`} selected={isSelected} colors={colors} onPress={() => update({ dimension: item.key, expanded: null })} />;
          })}
        </View>
        <View style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", gap: 6 }}>
          {([["tokens", "Tokens"], ["agentSeconds", "Agent hours"]] as const).map(([key, label]) => {
            const isSelected = metric === key;
            return <Action key={key} small={compact} label={label} accessibilityLabel={`Show ${label.toLowerCase()}${isSelected ? ", selected" : ""}`} selected={isSelected} colors={colors} onPress={() => update({ metric: key, expanded: null })} />;
          })}
          <Text testID="effort-comparison" style={{ color: colors.foregroundMuted, ...BODY, flexShrink: 1 }}>{comparisonLine}</Text>
        </View>
      </View>

      <View style={{ flexDirection: compact ? "column" : "row", flexWrap: "wrap", gap: 12 }}>
        <View testID="effort-totals" style={{ ...CARD, borderColor: colors.border, backgroundColor: colors.surface1, flex: 1, minWidth: 240, gap: 4 }}>
          <Text style={{ color: colors.foregroundMuted, ...SMALL }}>Selected period total · same denominator for every grouping</Text>
          <Text accessibilityLabel={`Total ${totalValue}`} style={{ color: colors.foreground, fontSize: 26, lineHeight: 32, fontWeight: "600", fontVariant: ["tabular-nums"] }}>{totalValue}</Text>
          <Copy small colors={colors}>{`${tokenText(view.totals?.tokens ?? null)} · ${formatEffortActive(view.totals?.activeSeconds ?? null)} · ${view.totals?.requests === 1 ? "1 request" : `${(view.totals?.requests ?? 0).toLocaleString("en-US")} requests`}`}</Copy>
          {compare ? <Copy small muted colors={colors}>Previous period: {view.previousTotals ? `${tokenText(view.previousTotals.tokens)} · ${formatEffortActive(view.previousTotals.activeSeconds)}` : "unavailable"} · {period.previousLabel}</Copy> : null}
          <Copy small muted colors={colors}>Agent hours sum recorded active time across parallel sessions; they are not elapsed wait time. Account tokens are not quota.</Copy>
        </View>
        <View style={{ flex: 1, minWidth: 240 }}><SeriesChart view={view} period={period} metric={metric} colors={colors} /></View>
      </View>

      <View testID="effort-ranked" style={{ ...CARD, borderColor: colors.border, backgroundColor: colors.surface1, gap: 10 }}>
        <View style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
          <Text accessibilityRole="header" style={{ color: colors.foreground, ...SECTION }}>{`Effort by ${dimension.label.toLowerCase()}`}</Text>
          <Text style={{ color: colors.foregroundMuted, ...SMALL }}>Share of total · {metric === "tokens" ? "tokens" : "agent hours"}</Text>
        </View>
        {dimension.note ? <Copy small colors={colors}>{dimension.note}</Copy> : null}
        <ShareStrip rows={selected} metric={metric} colors={colors} />
        {selected.length === 0 ? <Copy small muted colors={colors}>No usage rows were recorded for this grouping in the selected period.</Copy> : <View accessibilityLabel={`Effort by ${dimension.label.toLowerCase()} rows`} style={{ gap: 4 }}>
          {selected.map((row) => {
            const key = `${state.dimension}:${row.key}`;
            const expanded = state.expanded === key;
            const delta = compare ? rowDelta(row, metric) : null;
            const main = metricValue(row, metric);
            const secondary = secondaryValue(row, metric);
            const share = rowShare(row, metric);
            const label = `Inspect ${row.label}: ${main}, ${share} of total${row.unknownAttribution ? ", unknown attribution" : ""}${delta ? `, ${delta}` : ""}`;
            return <View key={row.key} style={{ borderTopWidth: 1, borderColor: colors.border, paddingTop: 4 }}>
              <Pressable accessibilityRole="button" accessibilityLabel={label} accessibilityState={{ expanded }} aria-expanded={expanded} onPress={() => update({ expanded: expanded ? null : key })}
                style={({ pressed }) => ({ minHeight: CONTROL_HEIGHT, flexDirection: "row", flexWrap: "wrap", alignItems: "center", gap: 8, paddingVertical: 7, paddingHorizontal: 8, borderRadius: 8, backgroundColor: pressed || expanded ? colors.surface2 : "transparent" })}>
                <View style={{ flex: 1, minWidth: 120, gap: 2 }}>
                  <Text style={{ color: colors.foreground, ...ROW_TITLE }}>{row.label}</Text>
                  <Text style={{ color: colors.foregroundMuted, ...SMALL }}>{`${main} · ${secondary}${row.unknownAttribution ? " · Unknown attribution" : ""}${row.detail ? ` · ${row.detail}` : ""}`}</Text>
                </View>
                <View style={{ alignItems: "flex-end", gap: 2 }}>
                  <Text style={{ color: colors.foreground, ...BODY, fontWeight: "600", fontVariant: ["tabular-nums"] }}>{share}</Text>
                  {delta ? <Text style={{ color: colors.foregroundMuted, ...SMALL }}>{delta}</Text> : null}
                </View>
                <Text style={{ color: colors.foregroundMuted, ...SMALL }}>{expanded ? "Close" : "Open"}</Text>
              </Pressable>
              {expanded ? <DrilldownDetail row={row} colors={colors} zone={zone} onOpenGoal={props.onOpenGoal} onExternalLink={props.onExternalLink} onClose={() => update({ expanded: null })} /> : null}
            </View>;
          })}
        </View>}
        {dimension.tokensReconcileDelta !== 0 ? <Copy small muted colors={colors}>{`Grouping remainder not allocated: ${dimension.tokensReconcileDelta} tokens. The total above remains the usage ledger total.`}</Copy> : null}
        <Copy small muted colors={colors}>Each usage fact is counted once in this grouping, including unattributed work. The total is always the usage ledger total for the period.</Copy>
      </View>

      {state.dimension === "account" ? <View testID="effort-account-note" style={{ ...CARD, borderColor: colors.border, backgroundColor: colors.surface1, gap: 5 }}>
        <Text accessibilityRole="header" style={{ color: colors.foreground, ...SECTION }}>Account attribution</Text>
        <Copy small colors={colors}>{view.accountNote}</Copy>
        <Copy small muted colors={colors}>{view.dimensions.account.note}</Copy>
        {view.accountExport.available ? <View style={{ gap: 3 }}>
          <Text style={{ color: colors.foreground, ...BODY, fontWeight: "600" }}>{`Account export · separate denominator${view.accountExport.asOf ? ` · as of ${formatWhen(view.accountExport.asOf, zone)}` : ""}${view.accountExport.denominatorTokens !== null ? ` · ${tokenText(view.accountExport.denominatorTokens)}` : ""}`}</Text>
          <Copy small muted colors={colors}>Not added to ledger totals. Requires an independently verified identity before allocating ledger usage to an account.</Copy>
          {view.accountExport.rows.map((row) => <Copy key={row.key} small colors={colors}>{`${row.label} · ${tokenText(row.tokens)}${row.activeSeconds !== null ? ` · ${formatEffortActive(row.activeSeconds)}` : ""}`}</Copy>)}
          {view.accountExport.note ? <Copy small muted colors={colors}>{view.accountExport.note}</Copy> : null}
        </View> : null}
      </View> : null}

      {view.timed ? null : <View testID="effort-untimed" style={{ ...CARD, borderColor: colors.border, backgroundColor: colors.surface1 }}>
        <Copy small colors={colors}>Agent hours are unavailable because this usage ledger has no recorded active seconds. Token totals remain valid; agent time is shown as unknown, never zero.</Copy>
      </View>}

      {compare && growth.length ? <View testID="effort-growth" style={{ ...CARD, borderColor: colors.border, backgroundColor: colors.surface1, gap: 6 }}>
        <Text accessibilityRole="header" style={{ color: colors.foreground, ...SECTION }}>Where effort grew</Text>
        {growth.slice(0, 3).map((row) => {
          const previous = metric === "tokens" ? row.previousTokens : row.previousActiveSeconds;
          const current = metric === "tokens" ? row.tokens : row.activeSeconds;
          return <Copy key={row.key} small colors={colors}>{`${row.label}: ${previous === null ? "unavailable" : metric === "tokens" ? tokenText(previous) : formatEffortActive(previous)} → ${current === null ? "unknown" : metric === "tokens" ? tokenText(current) : formatEffortActive(current)}`}</Copy>;
        })}
        <Copy small muted colors={colors}>Compare outcomes before attributing a change to the workflow. A change in token share alone does not prove a loop.</Copy>
      </View> : null}

      <View testID="effort-outcomes" style={{ ...CARD, borderColor: colors.border, backgroundColor: colors.surface1, gap: 8 }}>
        <View style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
          <Text accessibilityRole="header" style={{ color: colors.foreground, ...SECTION }}>Outcomes and effectiveness</Text>
          <Text style={{ color: colors.foregroundMuted, ...SMALL }}>{outcomeCounts.available ? statusLabel(view) : "Outcomes unknown"}</Text>
        </View>
        {outcomeCounts.available ? <>
          <Copy small colors={colors}>{`Merged ${countText(outcomeCounts.merged)} · Deployed ${countText(outcomeCounts.deployed)} · Attempts ${countText(outcomeCounts.attempts)} · Recoveries ${countText(outcomeCounts.recoveries)} · ${outcomeCounts.linked.length} linked outcome item${outcomeCounts.linked.length === 1 ? "" : "s"} · ${outcomeCounts.unlinked.length} unlinked`}</Copy>
          <Copy small muted colors={colors}>{`${outcomeCounts.detail} Outcomes require linked evidence; missing outcomes are shown as unknown, not zero.`}</Copy>
          {outcomeCounts.unlinked.length ? <Disclosure small label={`Unlinked outcome items · ${outcomeCounts.unlinked.length}`} colors={colors}>
            {outcomeCounts.unlinked.map((item) => <Copy key={item.id} small muted colors={colors}>{`${item.ref} · ${item.title ?? "Untitled"}${item.mergedAt ? ` · merged ${formatWhen(item.mergedAt, zone)}` : ""}${item.deployedAt ? ` · deployed ${formatWhen(item.deployedAt, zone)}` : ""}`}</Copy>)}
          </Disclosure> : null}
        </> : <Copy small colors={colors}>{outcomeCounts.detail}</Copy>}
        <View style={{ gap: 4 }}>
          <Text style={{ color: colors.foreground, ...BODY, fontWeight: "600" }}>Role effectiveness · effort per proven merged outcome</Text>
          {effectiveness.length === 0 ? <Copy small muted colors={colors}>No role rows available.</Copy> : effectiveness.map(({ row, linked, per }) => <View key={row.key} style={{ borderTopWidth: 1, borderColor: colors.border, paddingTop: 6, gap: 2 }}>
            <Text style={{ color: colors.foreground, ...BODY, fontWeight: "600" }}>{row.label}</Text>
            <Copy small colors={colors}>{per !== null ? `${tokenText(per)} per merged outcome · ${countText(linked)} merged linked outcome${linked === 1 ? "" : "s"}` : linked === null ? "Effort per outcome unavailable: outcomes stay unknown without linked evidence." : "Effort per outcome unavailable: no proven merged outcome linked to this role."}</Copy>
            <Copy small muted colors={colors}>{`${tokenText(row.tokens)} · ${formatEffortActive(row.activeSeconds)} · ${rowShare(row, "tokens")} of total tokens`}</Copy>
          </View>)}
          <Copy small muted colors={colors}>Outcomes differ by role. Agent hours include parallel work and exclude queue time. A change in token share alone cannot prove a loop.</Copy>
        </View>
      </View>
    </> : null}
  </View>;
}

export { formatEffortActive, formatEffortDelta, formatEffortShare };


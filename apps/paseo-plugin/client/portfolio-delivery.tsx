import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import * as ReactNative from "react-native";
import { Pressable, Text, View } from "react-native";
import {
  DEFAULT_PORTFOLIO_PERIOD,
  formatDayShort,
  formatInstantShort,
  localTimeZone,
  resolvePortfolioPeriod,
  timeZoneLabel,
  type PortfolioPeriodSelection,
  type ResolvedPortfolioPeriod,
} from "../shared/portfolio-period";
import {
  ALL_WORKSTREAM,
  UNASSIGNED_WORKSTREAM,
  selectPortfolioDelivery,
  type DeliveryGoal,
  type DeliveryGoalFilter,
  type DeliveryInvestment,
  type DeliveryMilestoneCategory,
  type DeliveryTrend,
  type PortfolioDeliveryEvidence,
  type PortfolioDeliveryViewState,
} from "./portfolio-delivery-model";
import { PortfolioPeriodControl } from "./portfolio-period";
import { Action, CONTROL_HEIGHT, Copy, Disclosure, type Colors } from "./page-controls";
import { readableInk, surfaceIsDark, textPrimary } from "./session-status-ink";
import type { DirectoryEntry, DirectoryState } from "./session-directory";
import { sourceReadPending, type SourceRead } from "../shared/read-sources";
import { safeHttpsUrl } from "./plan-links";

const SMALL = { fontSize: 12, lineHeight: 16 } as const;
const BODY = { fontSize: 13, lineHeight: 20 } as const;
const ROW_TITLE = { fontSize: 14, lineHeight: 20 } as const;
const SECTION_TITLE = { fontSize: 14, lineHeight: 20, fontWeight: "600" } as const;
const BIG_NUMBER = { fontSize: 30, lineHeight: 36, fontWeight: "600" } as const;
const CARD = { borderWidth: 1, borderRadius: 12, padding: 14 } as const;
const CATEGORY_ORDER: readonly DeliveryMilestoneCategory[] = ["deployed", "released", "qualified", "merged", "earlier"];
const GOAL_FILTERS: readonly { key: DeliveryGoalFilter; label: string }[] = [
  { key: "all", label: "All" },
  { key: "open", label: "Open" },
  { key: "decisions", label: "Decisions" },
  { key: "delivered", label: "Delivered" },
];

export type PortfolioDeliveryDirectory = Pick<DirectoryState, "labelsComplete" | "inventoryComplete">;

export type PortfolioDeliveryTools = {
  capacity?: () => void;
  effort?: () => void;
  tokenomics?: () => void;
  review?: () => void;
  accountHistory?: () => void;
};

export type PortfolioDeliveryProps = {
  colors: Colors;
  entries: readonly DirectoryEntry[];
  reads: Readonly<Record<string, SourceRead>>;
  directory: PortfolioDeliveryDirectory;
  workstreamLabels?: Readonly<Record<string, string>>;
  registry?: { readonly workstreams: Readonly<Record<string, { readonly name: string }>> } | undefined;
  /** Optional typed live-dashboard delivery evidence. Absent keeps live delivery facts unknown, never zero. */
  evidence?: PortfolioDeliveryEvidence | undefined;
  now?: number;
  timeZone?: string;
  compact?: boolean;
  /** Test/preview override; production derives width from its own layout. */
  wide?: boolean;
  initialView?: Partial<PortfolioDeliveryViewState>;
  onViewChange?: (view: PortfolioDeliveryViewState) => void;
  /** Controlled period/compare props for a host that hoists the shared period control beside its tabs. */
  period?: PortfolioPeriodSelection;
  onPeriodChange?: (selection: PortfolioPeriodSelection) => void;
  compare?: boolean;
  onCompareChange?: (compare: boolean) => void;
  showPeriodControl?: boolean;
  showTitle?: boolean;
  onOpenGoal?: (goal: DeliveryGoal) => void;
  /** Optional host callback for validated HTTPS evidence and decision source links. */
  onExternalLink?: (url: string) => void;
  onOpenTools?: PortfolioDeliveryTools;
};

function formatWhen(value: string | null, zone: string): string {
  if (!value) return "time unknown";
  const ms = Date.parse(value);
  return Number.isFinite(ms) ? formatInstantShort(ms, zone) : "time unknown";
}

function categoryLabel(category: DeliveryMilestoneCategory): string {
  switch (category) {
    case "deployed": return "Deployed";
    case "released": return "Released";
    case "qualified": return "Qualified";
    case "merged": return "Merged only";
    case "earlier": return "Earlier stage";
  }
}

function categoryColor(category: DeliveryMilestoneCategory, colors: Colors): string {
  const dark = surfaceIsDark(colors);
  switch (category) {
    case "deployed": return textPrimary(colors);
    case "released": return readableInk(dark ? "#7db7ff" : "#245bba", colors, 4.5);
    case "qualified": return readableInk(dark ? "#c0b2ff" : "#5b3cc4", colors, 4.5);
    case "merged": return readableInk(dark ? "#7dd3e8" : "#0b6e82", colors, 4.5);
    case "earlier": return colors.foregroundMuted;
  }
}

function stageFill(goal: DeliveryGoal, state: string, colors: Colors): string {
  if (state === "done") return textPrimary(colors);
  if (state === "current") return goal.dependencies.state === "blocked" ? colors.statusWarning : readableInk(surfaceIsDark(colors) ? "#7db7ff" : "#245bba", colors, 4.5);
  return "transparent";
}

function goalStatusLabel(goal: DeliveryGoal): string {
  if (goal.delivered) return "Delivered";
  if (goal.milestoneCategory === "deployed") return "Deployed evidence";
  if (goal.milestoneCategory === "released") return "Released";
  if (goal.milestoneCategory === "qualified") return "Qualified";
  if (goal.milestoneCategory === "merged") return "Merged only";
  return goal.status ?? "Earlier stage";
}

function goalSummaryLine(goal: DeliveryGoal): string {
  const parts: string[] = [goal.progress.detail, `Evidence ${goal.evidenceProven} of ${goal.evidenceTotal} proven`];
  if (goal.dependencies.state === "blocked") {
    const first = goal.dependencies.blocked[0];
    if (first) parts.push(`Blocked: ${first.taskTitle} waits on ${first.dependsOnTitle}${first.jira ? ` (${first.jira})` : ""}`);
    else parts.push("Dependency blocked");
  } else if (goal.dependencies.state === "unknown") {
    parts.push("Dependency risk unknown");
  }
  if (goal.openDecisions > 0) parts.push(`${goal.openDecisions} open decision${goal.openDecisions === 1 ? "" : "s"}`);
  return parts.join(" · ");
}

function goalStagesLabel(goal: DeliveryGoal): string {
  return `${goal.milestonesDone} of ${goal.milestonesTotal} milestones done · ${goal.stages.map((stage) => `${stage.label} ${stage.state}`).join(", ")}`;
}

function MilestoneBar({ goal, colors, wrapStages }: { goal: DeliveryGoal; colors: Colors; wrapStages: boolean }) {
  return <View
    accessibilityRole="progressbar"
    accessibilityLabel={`${goal.title}: ${goalStagesLabel(goal)}`}
    accessibilityValue={{ min: 0, max: goal.milestonesTotal, now: goal.milestonesDone, text: `${goal.milestonesDone} of ${goal.milestonesTotal} milestones` }}
    aria-valuemin={0}
    aria-valuemax={goal.milestonesTotal}
    aria-valuenow={goal.milestonesDone}
    aria-valuetext={`${goal.milestonesDone} of ${goal.milestonesTotal} milestones`}
    style={wrapStages
      ? { flexDirection: "row", flexWrap: "wrap", alignItems: "center", gap: 4, width: "100%" }
      : { flexDirection: "row", alignItems: "center", gap: 4, flex: 1 }}
  >
    {goal.stages.map((stage) => <View
      key={stage.key}
      testID={`portfolio-stage-bar-${stage.key}`}
      style={{
        ...(wrapStages ? { width: "47%", flexGrow: 0, flexShrink: 0 } : { flex: 1 }),
        height: 9,
        borderRadius: 3,
        backgroundColor: stageFill(goal, stage.state, colors),
        borderWidth: stage.state === "done" || stage.state === "current" ? 0 : 1,
        borderStyle: stage.state === "unknown" ? "dashed" : "solid",
        borderColor: stage.state === "pending" ? colors.border : colors.foregroundMuted,
      }}
    />)}
  </View>;
}

const STAGE_HEADING = {
  flexGrow: 1,
  flexBasis: 0,
  flexShrink: 1,
  minWidth: 0,
  textAlign: "center" as const,
} as const;

function StageColumns({ colors, wrapStages }: { colors: Colors; wrapStages: boolean }) {
  return <View testID="portfolio-stage-headings" style={{ flexDirection: "row", flexWrap: wrapStages ? "wrap" : "nowrap", gap: 4, paddingHorizontal: 11 }}>
    {["Plan", "Build", "Qualify", "Merge", "Deploy"].map((label) => <Text
      key={label}
      testID={`portfolio-stage-heading-${label.toLowerCase()}`}
      numberOfLines={1}
      style={{ ...(wrapStages
        ? { width: "47%", flexGrow: 0, flexShrink: 0, minWidth: 0, textAlign: "center" as const }
        : STAGE_HEADING), color: colors.foregroundMuted, ...SMALL } as never}
    >{label}</Text>)}
  </View>;
}

function SourceLinkAction({ url, label, title, colors, onOpen }: {
  url: string | null;
  label: "Open evidence" | "Open decision source";
  title: string;
  colors: Colors;
  onOpen?: (url: string) => void;
}) {
  if (!url) return null;
  const safe = safeHttpsUrl(url);
  if (!safe) return <Copy small muted colors={colors}>Source link unavailable: a valid HTTPS URL without credentials is required.</Copy>;
  return <View style={{ alignItems: "flex-start", gap: 2, maxWidth: 220 }}>
    <Action
      small
      label={label === "Open evidence" ? "Evidence" : "Source"}
      icon="ExternalLink"
      iconOnly
      accessibilityLabel={`${label}: ${title}`}
      colors={colors}
      disabled={!onOpen}
      onPress={() => onOpen?.(safe)}
    />
    {!onOpen ? <Copy small muted colors={colors}>Source link opening is unavailable on this host.</Copy> : null}
  </View>;
}

function Section({ title, children, colors }: { title: string; children: ReactNode; colors: Colors }) {
  return <View style={{ gap: 6 }}>
    <Text accessibilityRole="header" style={{ color: colors.foreground, ...SECTION_TITLE }}>{title}</Text>
    {children}
  </View>;
}

function TrendCard({ trend, period, compare, colors, zone }: {
  trend: DeliveryTrend;
  period: ResolvedPortfolioPeriod;
  compare: boolean;
  colors: Colors;
  zone: string;
}) {
  const countKnown = trend.current.count !== null;
  const currentBuckets = trend.currentBuckets;
  const previousBuckets = trend.previousBuckets;
  const max = countKnown && currentBuckets
    ? Math.max(1, ...currentBuckets, ...(compare && previousBuckets ? previousBuckets : []))
    : 1;
  const asOfLabel = trend.inProgress && trend.asOf !== null ? formatInstantShort(trend.asOf, zone) : null;
  const chartLabel = countKnown && currentBuckets
    ? `Verified deployments chart. Current period ${period.label}: ${trend.current.count}${trend.current.state === "partial" ? " observed lower bound" : ""}. Previous period ${period.previousLabel}: ${trend.previous.count ?? "unavailable"}.${asOfLabel ? ` Current period in progress; evidence as of ${asOfLabel}.` : ""} ${compare && previousBuckets ? "Current and previous bars are shown." : "Current period bars are shown."}`
    : `Verified deployments chart unavailable: ${trend.label}. ${trend.detail}`;
  const leftAxis = period.kind === "hours" ? formatInstantShort(period.from, zone) : formatDayShort(period.fromDay);
  const rightAxis = period.kind === "hours" ? formatInstantShort(period.to - 1, zone) : formatDayShort(period.toDay);
  const statusColor = trend.status === "complete" ? textPrimary(colors)
    : trend.status === "unavailable" ? colors.statusDanger
      : trend.status === "unknown" || trend.status === "unsupported" ? colors.foregroundMuted
        : colors.statusWarning;
  const badgeText = trend.status === "complete" ? "All work" : trend.label;
  return <View testID="portfolio-trend-card" style={{ ...CARD, borderColor: colors.border, backgroundColor: colors.surface1, gap: 10 }}>
    <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
      <Text accessibilityRole="header" style={{ color: colors.foreground, ...SECTION_TITLE }}>Verified deployments</Text>
      <View style={{ paddingHorizontal: 8, paddingVertical: 3, borderRadius: 999, backgroundColor: colors.surface2, flexShrink: 1 }}>
        <Text accessibilityLabel={`Trend scope: whole portfolio, ${badgeText}`} style={{ color: statusColor, ...SMALL, fontWeight: "600" }}>{badgeText}</Text>
      </View>
    </View>
    <View style={{ flexDirection: "row", alignItems: "baseline", flexWrap: "wrap", gap: 8 }}>
      <Text accessibilityLabel={`Verified deployments current period: ${countKnown ? trend.current.count : "unknown"}`} style={{ color: colors.foreground, ...BIG_NUMBER }}>{countKnown ? trend.current.count : "—"}</Text>
      {compare ? <Text style={{ color: colors.foregroundMuted, ...BODY, flexShrink: 1 }}>{trend.comparisonLabel}</Text>
        : <Text style={{ color: colors.foregroundMuted, ...BODY, flexShrink: 1 }}>{period.label}</Text>}
    </View>
    {asOfLabel ? <View testID="portfolio-trend-asof"><Copy small muted colors={colors}>{`Current period in progress · evidence as of ${asOfLabel}; later times are not covered.`}</Copy></View> : null}
    {trend.current.state === "partial" || trend.previous.state === "partial"
      ? <Text style={{ color: colors.statusWarning, ...SMALL }}>Observed lower bound · coverage does not establish a complete count.</Text>
      : null}
    {countKnown && currentBuckets ? <View testID="portfolio-trend-chart" accessibilityRole="image" accessibilityLabel={chartLabel} style={{ gap: 4 }}>
      <View style={{ height: 104, flexDirection: "row", alignItems: "flex-end", gap: 5 }}>
        {currentBuckets.map((value, index) => <View key={index} style={{ flex: 1, height: "100%", flexDirection: "row", alignItems: "flex-end", gap: 2 }}>
          {compare && previousBuckets ? <View style={{
            flex: 1,
            height: `${Math.max(2, ((previousBuckets[index] ?? 0) / max) * 100)}%`,
            borderRadius: 3,
            backgroundColor: colors.surface2,
            borderWidth: 1,
            borderColor: colors.border,
          }} /> : null}
          <View style={{
            flex: 1,
            height: `${Math.max(1, (value / max) * 100)}%`,
            borderRadius: 3,
            backgroundColor: value > 0 ? textPrimary(colors) : colors.border,
          }} />
        </View>)}
      </View>
      <View style={{ flexDirection: "row", flexWrap: "wrap", justifyContent: "space-between", alignItems: "center", gap: 8 }}>
        <Text style={{ color: colors.foregroundMuted, ...SMALL }}>{leftAxis}</Text>
        {compare && previousBuckets ? <View style={{ flexDirection: "row", gap: 10, flexWrap: "wrap" }}>
          <Text style={{ color: textPrimary(colors), ...SMALL }}>● Current</Text>
          <Text style={{ color: colors.foregroundMuted, ...SMALL }}>○ Previous</Text>
        </View> : null}
        <Text style={{ color: colors.foregroundMuted, ...SMALL }}>{rightAxis}</Text>
      </View>
    </View> : <View testID="portfolio-trend-empty" style={{ paddingVertical: 18, paddingHorizontal: 12, borderRadius: 8, backgroundColor: colors.surface2, gap: 4 }}>
      <Text style={{ color: statusColor, ...BODY, fontWeight: "600" }}>{trend.label}</Text>
      <Copy small muted colors={colors}>{trend.detail}</Copy>
    </View>}
    {countKnown && currentBuckets ? <Disclosure small label="Chart data" accessibilityLabel="Verified deployments chart data" colors={colors}>
      <View testID="portfolio-trend-data" style={{ gap: 2, paddingTop: 4 }}>
        {period.buckets.map((bucket, index) => <Copy key={index} small muted colors={colors}>
          {`${bucket.label}: ${currentBuckets[index] ?? 0}${compare && previousBuckets ? ` · previous ${previousBuckets[index] ?? 0}` : ""}`}
        </Copy>)}
      </View>
    </Disclosure> : null}
    {trend.status !== "complete" ? <Text style={{ color: trend.status === "unavailable" ? colors.statusDanger : colors.statusWarning, ...SMALL }}>{trend.detail}</Text> : null}
    {trend.provenWithoutTime > 0 ? <Copy small muted colors={colors}>{`${trend.provenWithoutTime} proven deployment${trend.provenWithoutTime === 1 ? "" : "s"} without an exact timestamp excluded from period counts.`}</Copy> : null}
    {trend.conflicts > 0 ? <Copy small muted colors={colors}>{`${trend.conflicts} conflicting duplicate${trend.conflicts === 1 ? "" : "s"} ignored conservatively.`}</Copy> : null}
  </View>;
}

function decisionsSummary(goals: readonly DeliveryGoal[], decisions: number): string {
  if (goals.every((goal) => goal.decisionsKnown)) return `${decisions} open decision${decisions === 1 ? "" : "s"}`;
  return decisions > 0 ? `${decisions} recorded open decision${decisions === 1 ? "" : "s"} · coverage unknown` : "open decisions unknown";
}

function MilestonesCard({ scope, colors }: { scope: ReturnType<typeof selectPortfolioDelivery>["scope"]; colors: Colors }) {
  const totals = scope.stateTotals;
  const categories = totals.categories;
  const summary = CATEGORY_ORDER.map((category) => `${categoryLabel(category)} ${categories[category]}`).join(" · ");
  return <View testID="portfolio-milestones-card" style={{ ...CARD, borderColor: colors.border, backgroundColor: colors.surface1, gap: 10 }}>
    <Text accessibilityRole="header" style={{ color: colors.foreground, ...SECTION_TITLE }}>Current milestones</Text>
    <View accessibilityRole="image" accessibilityLabel={`List milestone categories: ${summary}`} style={{ flexDirection: "row", height: 12, borderRadius: 6, overflow: "hidden", backgroundColor: colors.border, gap: 1 }}>
      {CATEGORY_ORDER.map((category) => categories[category] > 0 ? <View key={category} style={{ flex: categories[category], backgroundColor: categoryColor(category, colors) }} /> : null)}
    </View>
    <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
      {CATEGORY_ORDER.map((category) => <View key={category} style={{ flexDirection: "row", alignItems: "center", gap: 4 }}>
        <View style={{ width: 8, height: 8, borderRadius: 4, backgroundColor: categoryColor(category, colors) }} />
        <Text style={{ color: colors.foregroundMuted, ...SMALL }}>{`${categoryLabel(category)} ${categories[category]}`}</Text>
      </View>)}
    </View>
    <Text style={{ color: colors.foreground, fontSize: 18, lineHeight: 24, fontWeight: "600" }}>
      {`${totals.delivered} delivered · ${categories.released} released · ${categories.qualified} qualified · ${categories.merged} merged only`}
    </Text>
    <Copy small muted colors={colors}>{`${categories.earlier} earlier stage${categories.earlier === 1 ? "" : "s"} · ${decisionsSummary(scope.visibleGoals, totals.decisions)}`}</Copy>
  </View>;
}

function DecisionsCard({ goals, colors, zone, onSelect }: {
  goals: readonly DeliveryGoal[];
  colors: Colors;
  zone: string;
  onSelect: (goalId: string) => void;
}) {
  const rows = goals.filter((goal) => goal.openDecisions > 0);
  return <View testID="portfolio-decisions-card" style={{ ...CARD, borderColor: colors.border, backgroundColor: colors.surface1, gap: 8 }}>
    <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
      <Text accessibilityRole="header" style={{ color: colors.foreground, ...SECTION_TITLE }}>Needs a decision</Text>
      <Text style={{ color: colors.foregroundMuted, ...SMALL }}>{rows.length}</Text>
    </View>
    {rows.length === 0 ? <Copy small muted colors={colors}>{goals.every((goal) => goal.decisionsKnown) ? "No recorded open decisions for this list scope." : "Open decisions unknown · no decision source is connected for some goals in this scope."}</Copy> : rows.map((goal) => {
      const open = goal.decisions.find((decision) => decision.state === "open");
      const deadline = open?.deadlineAt ? formatWhen(open.deadlineAt, zone) : "No deadline";
      return <Pressable
        key={goal.id}
        accessibilityRole="button"
        accessibilityLabel={`${goal.title}, decision: ${open?.title ?? "Open decision"}, ${deadline}${open?.owner ? `, owner ${open.owner}` : ""}`}
        onPress={() => onSelect(goal.id)}
        style={({ pressed }: { pressed: boolean }) => ({
          minHeight: CONTROL_HEIGHT,
          paddingVertical: 6,
          paddingHorizontal: 6,
          borderRadius: 7,
          flexDirection: "row",
          alignItems: "center",
          gap: 8,
          backgroundColor: pressed ? colors.surface2 : "transparent",
        })}
      >
        <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
          <Text style={{ color: colors.foreground, ...BODY, fontWeight: "600" }}>{goal.title}</Text>
          {open?.owner ? <Text style={{ color: colors.foregroundMuted, ...SMALL }}>{`Owner ${open.owner}`}</Text> : null}
        </View>
        <Text style={{ color: colors.statusWarning, ...SMALL, fontWeight: "600" }}>{deadline}</Text>
      </Pressable>;
    })}
  </View>;
}

function GoalDetail({ goal, investment, period, zone, colors, onBack, onOpenGoal, onExternalLink }: {
  goal: DeliveryGoal;
  investment: DeliveryInvestment;
  period: ResolvedPortfolioPeriod;
  zone: string;
  colors: Colors;
  onBack: () => void;
  onOpenGoal?: (goal: DeliveryGoal) => void;
  onExternalLink?: (url: string) => void;
}) {
  const success = textPrimary(colors);
  return <View testID="portfolio-goal-detail" style={{ ...CARD, borderColor: colors.border, backgroundColor: colors.surface1, gap: 12 }}>
    <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 8, flexWrap: "wrap" }}>
      <Action small label="Back to goals" accessibilityLabel="Back to goals, close detail" colors={colors} onPress={onBack} />
      {onOpenGoal ? <Action small label="Open goal" accessibilityLabel={`Open ${goal.title} in Mission Control`} colors={colors} onPress={() => onOpenGoal(goal)} /> : null}
    </View>
    <View style={{ gap: 4 }}>
      <Text accessibilityRole="header" style={{ color: colors.foreground, fontSize: 18, lineHeight: 24, fontWeight: "600" }}>{goal.title}</Text>
      <Text style={{ color: categoryColor(goal.milestoneCategory, colors), ...SMALL, fontWeight: "600" }}>{goalStatusLabel(goal)}</Text>
      <Copy small muted colors={colors}>{`${goal.id} · ${goal.workstreamLabel}${goal.workstreamConflict ? ` (${goal.workstreamSignals.join(", ")})` : ""}${goal.status ? ` · ${goal.status}` : ""}`}</Copy>
    </View>
    <Section title="Evidence milestones" colors={colors}>
      <Copy small muted colors={colors}>Merged, qualified, released and deployed are separate facts. A goal is delivered only when its epic and captured tasks are complete and every linked item is proven deployed.</Copy>
      <View style={{ gap: 6 }}>
        {goal.evidenceSteps.map((step) => <View key={step.key} style={{ flexDirection: "row", gap: 8, alignItems: "flex-start", padding: 8, borderRadius: 8, backgroundColor: colors.surface2 }}>
          <Text style={{ color: step.state === "proven" ? success : colors.foregroundMuted, ...SMALL, fontWeight: "600", width: 70 }}>{step.label}</Text>
          <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
            <Text style={{ color: step.state === "proven" ? colors.foreground : colors.foregroundMuted, ...BODY, fontWeight: step.state === "proven" ? "600" : "400" }}>
              {step.state === "proven" ? `Verified · ${formatWhen(step.at, zone)}` : "Unknown"}
            </Text>
            <Copy small muted colors={colors}>{step.detail}</Copy>
          </View>
        </View>)}
      </View>
    </Section>
    <Section title="Progress and dependencies" colors={colors}>
      <Copy small colors={colors}>{`Captured tasks: ${goal.progress.detail}`}</Copy>
      <Copy small colors={colors}>{`Dependencies: ${goal.dependencies.detail}`}</Copy>
      {goal.dependencies.blocked.map((blocked) => <Copy key={`${blocked.taskId}-${blocked.dependsOnId}`} small colors={colors}>
        {`Blocked · ${blocked.taskTitle} (${blocked.taskId}) waits on ${blocked.dependsOnTitle} (${blocked.dependsOnId}${blocked.jira ? ` · ${blocked.jira}` : ""})`}
      </Copy>)}
      {goal.dependencies.state === "unknown" ? <Copy small muted colors={colors}>Dependency risk is unknown; no blocker is inferred.</Copy> : null}
    </Section>
    <Section title="Decisions" colors={colors}>
      {goal.decisions.length === 0 ? <Copy small muted colors={colors}>{goal.decisionsKnown ? "No recorded decisions for this goal." : "Decision records are unknown for this goal; no decision source is connected."}</Copy>
        : goal.decisions.map((decision) => <View key={decision.id} style={{ gap: 2 }}>
          <Text style={{ color: decision.state === "open" ? colors.statusWarning : colors.foreground, ...BODY, fontWeight: decision.state === "open" ? "600" : "400" }}>
            {`${decision.title} · ${decision.state}`}
          </Text>
          <Copy small muted colors={colors}>{`${decision.owner ? `Owner ${decision.owner} · ` : ""}${decision.deadlineAt ? `Deadline ${formatWhen(decision.deadlineAt, zone)}` : "No deadline"}`}</Copy>
          <SourceLinkAction url={decision.url} label="Open decision source" title={decision.title} colors={colors} onOpen={onExternalLink} />
        </View>)}
    </Section>
    <Section title="Investment" colors={colors}>
      <Copy small muted colors={colors}>{`Selected period: ${period.label} · ${timeZoneLabel(zone)}`}</Copy>
      {investment.status === "available" ? <>
        {investment.lines.map((line) => <Text key={line} style={{ color: colors.foreground, ...BODY }}>{line}</Text>)}
        {investment.roles.length > 0 ? <Copy small muted colors={colors}>{`By role: ${investment.roles.slice(0, 6).map((role) => `${role.role} · ${investment.timed && role.activeSeconds !== null ? `${Math.round(role.activeSeconds / 60)}m · ` : ""}${role.requests} req`).join("; ")}`}</Copy> : null}
        <Copy small muted colors={colors}>{investment.detail}</Copy>
      </> : <Copy small muted colors={colors}>{investment.detail}</Copy>}
    </Section>
    <Section title="Recorded delivery and sessions" colors={colors}>
      <Copy small colors={colors}>{goal.sessionCount === null ? "Sessions unknown · shared catalog rows carry no labels." : `${goal.sessionCount} session${goal.sessionCount === 1 ? "" : "s"} · ${goal.runningSessions ?? 0} running`}</Copy>
      <Copy small muted colors={colors}>{`${goal.planCount} configured plan${goal.planCount === 1 ? "" : "s"}`}</Copy>
      {goal.records.length > 0 ? <View style={{ gap: 3 }}>
        {goal.records.map((record) => <View key={record.id} style={{ gap: 2 }}>
          <Copy small muted colors={colors}>{`${record.kind} · ${record.state}${record.recordedAt ? ` · ${formatWhen(record.recordedAt, zone)}` : ""} · ${record.title}`}</Copy>
          <SourceLinkAction url={record.url} label="Open evidence" title={record.title} colors={colors} onOpen={onExternalLink} />
        </View>)}
      </View> : <Copy small muted colors={colors}>No recorded delivery records for this goal.</Copy>}
      <Copy small muted colors={colors}>Recorded facts stay as recorded: a merged pull request, passed check or release record does not prove qualification, release or deployment.</Copy>
    </Section>
  </View>;
}

/**
 * Production Portfolio Delivery view: evidence-backed milestones, a
 * portfolio-wide verified-deployment trend, workstream-filtered list and state
 * totals, explicit unknown/partial coverage, and the selected goal's detail.
 * Importable without the shell; navigation and live evidence are props.
 */
export function PortfolioDelivery(props: PortfolioDeliveryProps) {
  const {
    colors,
    entries,
    reads,
    directory,
    workstreamLabels,
    registry,
    evidence,
    compact = false,
    showPeriodControl = true,
    showTitle = false,
    onOpenGoal,
    onExternalLink,
    onOpenTools,
  } = props;
  const now = props.now ?? Date.now();
  const zone = props.timeZone ?? localTimeZone();
  let dimensions = { width: 0, height: 0, fontScale: 1, scale: 1 };
  try {
    const readDimensions = ReactNative.useWindowDimensions;
    if (typeof readDimensions === "function") dimensions = readDimensions();
  } catch {
    // A partial host mock may omit window dimensions; layout falls back to measured width and fontScale 1.
  }
  const [width, setWidth] = useState(0);
  const effectiveWidth = width > 0 ? width : dimensions?.width ?? 0;
  const wrapStages = (dimensions?.fontScale ?? 1) >= 1.3 && effectiveWidth > 0 && effectiveWidth < 500;
  const wide = props.wide ?? width >= 1000;
  const threePane = props.wide === true ? width === 0 || width >= 1240 : width >= 1240;
  const [internalPeriod, setInternalPeriod] = useState<PortfolioPeriodSelection>(() => props.initialView?.period ?? DEFAULT_PORTFOLIO_PERIOD);
  const selection = props.period ?? internalPeriod;
  const resolved = useMemo(() => {
    try {
      return resolvePortfolioPeriod(selection, now, { timeZone: zone });
    } catch {
      return resolvePortfolioPeriod(DEFAULT_PORTFOLIO_PERIOD, now, { timeZone: zone });
    }
  }, [selection, now, zone]);
  const [internalCompare, setInternalCompare] = useState(props.initialView?.compare ?? true);
  const compare = props.compare ?? internalCompare;
  const [goalFilter, setGoalFilter] = useState<DeliveryGoalFilter>(props.initialView?.goalFilter ?? "all");
  const [workstream, setWorkstream] = useState<string>(props.initialView?.workstream ?? ALL_WORKSTREAM);
  const [selectedGoalId, setSelectedGoalId] = useState<string | null>(props.initialView?.selectedGoalId ?? null);

  const safeGoalFilter: DeliveryGoalFilter = typeof goalFilter === "string" ? goalFilter : "all";
  const safeWorkstream: string = typeof workstream === "string" ? workstream : ALL_WORKSTREAM;
  const view = useMemo(() => selectPortfolioDelivery(
    { entries, reads, directory, workstreamLabels, registry, now, timeZone: zone, evidence },
    resolved,
    { period: selection, compare, goalFilter: safeGoalFilter, workstream: safeWorkstream, selectedGoalId },
  ), [entries, reads, directory, workstreamLabels, registry, now, zone, evidence, resolved, selection, compare, safeGoalFilter, safeWorkstream, selectedGoalId]);

  const selectedGoal = view.selectedGoal;
  const dataLoading = view.base.totalGoals === 0
    || Object.values(reads).some(sourceReadPending)
    || (Object.keys(reads).length === 0 && directory?.inventoryComplete !== true);
  useEffect(() => {
    if (selectedGoalId && !selectedGoal && !dataLoading) setSelectedGoalId(null);
  }, [selectedGoalId, selectedGoal, dataLoading]);
  const onViewChangeRef = useRef(props.onViewChange);
  onViewChangeRef.current = props.onViewChange;
  useEffect(() => {
    onViewChangeRef.current?.({ period: selection, compare, goalFilter, workstream, selectedGoalId });
  }, [selection, compare, goalFilter, workstream, selectedGoalId]);

  const changePeriod = (next: PortfolioPeriodSelection) => {
    setInternalPeriod(next);
    props.onPeriodChange?.(next);
  };
  const changeCompare = (next: boolean) => {
    setInternalCompare(next);
    props.onCompareChange?.(next);
  };
  const board = view.base;
  const scope = view.scope;
  const trend = view.trend;
  const investment = view.investment;
  const unassigned = board.goals.some((goal) => goal.workstreamKey === null);
  const streamOptions: { key: string; label: string }[] = [
    { key: ALL_WORKSTREAM, label: "All" },
    ...board.workstreams.map((workstreamOption) => ({ key: workstreamOption.key, label: workstreamOption.label })),
    ...(unassigned ? [{ key: UNASSIGNED_WORKSTREAM, label: "Unassigned" }] : []),
  ];
  if (safeWorkstream !== ALL_WORKSTREAM && !streamOptions.some((option) => option.key === safeWorkstream)) {
    streamOptions.push({ key: workstream, label: safeWorkstream === UNASSIGNED_WORKSTREAM ? "Unassigned" : safeWorkstream });
  }
  const countForStream = (key: string) => key === ALL_WORKSTREAM ? board.totalGoals
    : key === UNASSIGNED_WORKSTREAM ? board.goals.filter((goal) => goal.workstreamKey === null).length
      : board.goals.filter((goal) => goal.workstreamKey === key).length;
  const clearFilters = () => {
    setGoalFilter("all");
    setWorkstream(ALL_WORKSTREAM);
  };

  const header = showTitle ? <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 10 }}>
    <Text accessibilityRole="header" style={{ color: colors.foreground, fontSize: 24, lineHeight: 30, fontWeight: "600" }}>Portfolio</Text>
  </View> : null;

  const periodControl = showPeriodControl ? <View style={{ padding: compact ? 8 : 10, borderRadius: 10, backgroundColor: colors.surface1, borderWidth: 1, borderColor: colors.border }}>
    <PortfolioPeriodControl
      colors={colors}
      selection={selection}
      onChange={changePeriod}
      compare={compare}
      onCompareChange={changeCompare}
      now={now}
      timeZone={zone}
      compact={compact}
    />
  </View> : null;

  const trendCard = <TrendCard trend={trend} period={resolved} compare={compare} colors={colors} zone={zone} />;
  const milestonesCard = <MilestonesCard scope={scope} colors={colors} />;
  const decisionsCard = <DecisionsCard goals={scope.visibleGoals} colors={colors} zone={zone} onSelect={(goalId) => setSelectedGoalId(goalId)} />;

  const listCard = <View testID="portfolio-goals-card" style={{ ...CARD, borderColor: colors.border, backgroundColor: colors.surface1, gap: 10 }}>
    <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
      <Text accessibilityRole="header" style={{ color: colors.foreground, ...SECTION_TITLE }}>Goals today</Text>
      <View style={{ paddingHorizontal: 8, paddingVertical: 3, borderRadius: 999, backgroundColor: colors.surface2 }}>
        <Text accessibilityLabel={`${scope.visibleGoals.length} of ${board.totalGoals} goals shown`} style={{ color: textPrimary(colors), ...SMALL, fontWeight: "600" }}>{`${scope.visibleGoals.length} of ${board.totalGoals}`}</Text>
      </View>
    </View>
    <View style={{ gap: 5 }}>
      <Text style={{ color: colors.foregroundMuted, ...SMALL }}>Workstream · list only</Text>
      <View accessibilityLabel="Workstream list filter" style={{ flexDirection: "row", flexWrap: "wrap", gap: 5 }}>
        {streamOptions.map((option) => {
          const selected = safeWorkstream === option.key;
          return <Action
            key={option.key}
            small
            label={option.label}
            accessibilityLabel={`Workstream ${option.label}, ${countForStream(option.key)} of ${board.totalGoals} goals${selected ? ", selected" : ""}`}
            selected={selected}
            colors={colors}
            onPress={() => setWorkstream(option.key)}
          />;
        })}
      </View>
    </View>
    <View accessibilityLabel="Goal state filter" style={{ flexDirection: "row", flexWrap: "wrap", gap: 5 }}>
      {GOAL_FILTERS.map((filter) => <Action
        key={filter.key}
        small
        label={filter.label}
        accessibilityLabel={`${filter.label} goals${safeGoalFilter === filter.key ? ", selected" : ""}`}
        selected={safeGoalFilter === filter.key}
        colors={colors}
        onPress={() => setGoalFilter(filter.key)}
      />)}
    </View>
    <StageColumns colors={colors} wrapStages={wrapStages} />
    {scope.visibleGoals.length === 0 ? <View style={{ gap: 8, alignItems: "flex-start", paddingVertical: 8 }}>
      <Copy colors={colors} small>{board.totalGoals === 0 ? "No goals are configured in the selected plan, Jira or session sources." : "No goals match this list filter. The trend above still covers the whole portfolio."}</Copy>
      {board.totalGoals > 0 ? <Action small label="Clear list filter" accessibilityLabel="Clear list filter" colors={colors} onPress={clearFilters} /> : null}
    </View> : scope.visibleGoals.map((goal) => {
      const isSelected = selectedGoal?.id === goal.id;
      const status = goalStatusLabel(goal);
      return <View key={goal.id} style={{ gap: 6 }}>
        <Pressable
          testID={`portfolio-goal-${goal.id}`}
          accessibilityRole="button"
          accessibilityLabel={`${goal.title}. ${status}. ${goal.milestonesDone} of ${goal.milestonesTotal} milestones. ${goalSummaryLine(goal)}`}
          accessibilityState={{ selected: isSelected }}
          aria-pressed={isSelected}
          onPress={() => setSelectedGoalId(goal.id)}
          style={({ pressed }: { pressed: boolean }) => ({
            minHeight: CONTROL_HEIGHT,
            paddingVertical: 8,
            paddingHorizontal: 10,
            borderRadius: 9,
            gap: 6,
            borderWidth: 1,
            borderColor: isSelected ? textPrimary(colors) : "transparent",
            backgroundColor: pressed || isSelected ? colors.surface2 : colors.surface1,
          })}
        >
          <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
            <Text style={{ color: colors.foreground, ...ROW_TITLE, fontWeight: "600", flex: 1 }}>{goal.title}</Text>
            <Text style={{ color: categoryColor(goal.milestoneCategory, colors), ...SMALL, fontWeight: "600", flexShrink: 1 }}>{status}</Text>
          </View>
          <MilestoneBar goal={goal} colors={colors} wrapStages={wrapStages} />
          <Text style={{ color: colors.foregroundMuted, ...SMALL }}>{`${goal.id} · ${goal.workstreamLabel} · ${goal.milestonesDone} of ${goal.milestonesTotal} milestones`}</Text>
          <Text style={{ color: goal.dependencies.state === "blocked" ? colors.statusWarning : goal.openDecisions > 0 ? colors.statusWarning : colors.foregroundMuted, ...SMALL }}>{goalSummaryLine(goal)}</Text>
        </Pressable>
        {!wide && isSelected ? <GoalDetail
          goal={goal}
          investment={investment}
          period={resolved}
          zone={zone}
          colors={colors}
          onBack={() => setSelectedGoalId(null)}
          onOpenGoal={onOpenGoal}
          onExternalLink={onExternalLink}
        /> : null}
      </View>;
    })}
  </View>;

  const detailPane = selectedGoal ? <GoalDetail
    goal={selectedGoal}
    investment={investment}
    period={resolved}
    zone={zone}
    colors={colors}
    onBack={() => setSelectedGoalId(null)}
    onOpenGoal={onOpenGoal}
    onExternalLink={onExternalLink}
  /> : null;

  const tools = onOpenTools;
  const toolItems: { label: string; onPress: () => void }[] = [];
  if (tools?.capacity) toolItems.push({ label: "Capacity & cost", onPress: tools.capacity });
  if (tools?.effort) toolItems.push({ label: "Effort & effectiveness", onPress: tools.effort });
  if (tools?.tokenomics) toolItems.push({ label: "Tokenomics", onPress: tools.tokenomics });
  if (tools?.review) toolItems.push({ label: "PR Desk", onPress: tools.review });
  if (tools?.accountHistory) toolItems.push({ label: "Account history", onPress: tools.accountHistory });
  const toolsCard = toolItems.length > 0 ? <View testID="portfolio-tools" style={{ ...CARD, borderColor: colors.border, backgroundColor: colors.surface1, gap: 8 }}>
    <Text accessibilityRole="header" style={{ color: colors.foreground, ...SECTION_TITLE }}>Related tools</Text>
    <Text style={{ color: colors.foregroundMuted, ...SMALL }}>Existing tools remain reachable from Portfolio.</Text>
    <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 6 }}>
      {toolItems.map((item) => <Action key={item.label} small label={item.label} accessibilityLabel={item.label} colors={colors} onPress={item.onPress} />)}
    </View>
  </View> : null;

  const sourceDetail = evidence?.sources?.map((source) => `${source.id} ${source.status}${source.stale ? " stale" : ""}${source.partial ? " partial" : ""}`).join(" · ");
  const coverageNotes = <Disclosure small label={`Sources and coverage${evidence?.readAt ? ` · evidence read ${formatWhen(evidence.readAt, zone)}` : " · live evidence not connected"}`} accessibilityLabel="Portfolio sources and coverage" colors={colors}>
    <View testID="portfolio-sources" style={{ gap: 6, paddingTop: 4, paddingBottom: 6 }}>
      <Copy small muted colors={colors}>{`Trend scope: ${scope.trendScope} (${trend.status}).`}</Copy>
      <Copy small muted colors={colors}>{`List scope: ${scope.banner ?? `All ${board.totalGoals} goals in the selected sources.`}`}</Copy>
      <Copy small muted colors={colors}>{`Selected period: ${resolved.label} · ${timeZoneLabel(zone)} · previous ${resolved.previousLabel}.`}</Copy>
      <Copy small muted colors={colors}>{`Delivery history: ${sourceDetail ?? "no live source state connected"}.`}</Copy>
      <Copy small muted colors={colors}>Progress counts captured Jira child records; Won’t Do records are excluded and full backlog coverage is not established.</Copy>
      <Copy small muted colors={colors}>Merged, qualified, released and deployed are separate facts; recorded checks, release records and merged pull requests never promote a later step.</Copy>
      <Copy small muted colors={colors}>Investment is whole-portfolio effort for the selected period; per-goal attribution is unknown.</Copy>
    </View>
  </Disclosure>;

  const summary = <View style={{ gap: 4 }}>
    <Text accessibilityRole="header" style={{ color: colors.foreground, fontSize: 22, lineHeight: 28, fontWeight: "600" }}>Where work stands</Text>
    <Text testID="portfolio-trend-scope" style={{ color: colors.foregroundMuted, ...SMALL }}>{scope.trendScope}</Text>
    <Copy small muted colors={colors}>{`${scope.stateTotals.total} listed goal${scope.stateTotals.total === 1 ? "" : "s"} · ${scope.stateTotals.delivered} delivered · ${scope.stateTotals.open} open · ${decisionsSummary(scope.visibleGoals, scope.stateTotals.decisions)} · ${board.workstreams.length} workstream${board.workstreams.length === 1 ? "" : "s"}`}</Copy>
  </View>;

  const banner = scope.banner ? <View testID="portfolio-scope-banner" accessibilityLiveRegion="polite" style={{ padding: 10, borderRadius: 9, borderWidth: 1, borderColor: colors.statusWarning, backgroundColor: colors.surface1 }}>
    <Text style={{ color: colors.statusWarning, ...BODY, fontWeight: "600" }}>{scope.banner}</Text>
  </View> : null;

  return <View testID="portfolio-delivery" onLayout={(event) => setWidth(event.nativeEvent.layout.width)} style={{ width: "100%", maxWidth: 1240, alignSelf: "center", gap: compact ? 10 : 14 }}>
    {header}
    {periodControl}
    {summary}
    {banner}
    {wide ? <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 14 }}>
      <View style={{ width: "37%", minWidth: 280, gap: 14 }}>
        {trendCard}
        {milestonesCard}
        {decisionsCard}
      </View>
      <View style={{ flex: 1, minWidth: 0, gap: 14 }}>
        {threePane && detailPane ? <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 14 }}>
          <View style={{ flex: 1, minWidth: 0 }}>{listCard}</View>
          <View style={{ width: 380, maxWidth: "46%" }}>{detailPane}</View>
        </View> : <>{listCard}{detailPane}</>}
      </View>
    </View> : <>
      {listCard}
      {trendCard}
      {milestonesCard}
      {decisionsCard}
    </>}
    {toolsCard}
    {coverageNotes}
  </View>;
}

export { PortfolioPeriodControl } from "./portfolio-period";

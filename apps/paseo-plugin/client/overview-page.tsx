import { safeHttpsUrl } from "./plan-links";
import { eventTime } from "./mission-data";
import type { MissionEvidence, MissionView } from "./mission-control";
import { useState, type ReactNode } from "react";
import { Pressable, Text, View } from "react-native";
import { sourceReadPending, type SourceRead } from "../shared/read-sources";
import type { WorkCatalogRead } from "../shared/work-catalog";
import { MissionControl } from "./mission-control";
import { Effectiveness } from "./effectiveness";
import { WorkCatalogStatus } from "./catalog-status";
import type { DirectoryEntry, DirectoryState } from "./session-directory";
import { confirmedEpic, inboxEntries, recordedDecisions, nativeProjects, nativeSummary, portfolioFilter, portfolioRows, readTime, shortDates, type PortfolioFilter, type PortfolioRow } from "./page-data";
import { inventoryReadLabel } from "./native-freshness";
import { SourceDetails } from "./source-details";
import { Action, CONTROL_HEIGHT, Copy, Disclosure, type Colors } from "./page-controls";
import { readableInk, textPrimary } from "./session-status-ink";
import { kontordSentence } from "./kontord-copy";

type EpicTab = "Plan" | "Board" | "Graph" | "Sessions";
type Props = {
  missionEvidence?: MissionEvidence; onExternalLink?: (target: string) => void;
  portfolio?: boolean; capacity?: ReactNode;
  desk?: ReactNode; onOpen: (entry: DirectoryEntry) => void; onTab: (tab: "Inbox" | "Decisions" | "Delivery" | "Portfolio" | "Tokenomics") => void;
  qualityHost?: { id: string; online: boolean };
  colors: Colors; compact?: boolean; contextLabel?: string; scoped?: boolean; epicScoped?: boolean; entries: readonly DirectoryEntry[]; directory: DirectoryState;
  reads: Readonly<Record<string, SourceRead>>; query: string; setQuery: (query: string) => void;
  sourceError?: string | null; catalog?: WorkCatalogRead | null; kontord?: string;
  onSource: (id: string) => void; onEpicTab: (tab: EpicTab, epicKey: string | null, sourceId: string | null) => void;
  initialMissionView?: MissionView; onMissionView?: (next: MissionView) => void;
  initialProjectLimit?: number; onProjectLimit?: (limit: number) => void;
  onProjectSessions?: (projectId: string) => void;
};
const FILTERS: readonly PortfolioFilter[] = ["all", "active", "review", "decisions", "completed", "delivered"];
const day = (value: string) => value.split(" / ").map((part) => part.slice(0, 10)).join(" / ");
const count = (value: number, noun: string) => `${value} ${noun}${value === 1 ? "" : "s"}`;
/** Visible signal line: non-zero native counts only, or one "No sessions". */
function signalLine(sessions: ReturnType<typeof nativeSummary>, directory: DirectoryState, sessionsUnknown = false): string {
  if (directory.entries.length === 0 && (directory.status === "idle" || directory.status === "loading")) return "Sessions reading";
  if (directory.entries.length === 0 && directory.source === "unavailable") return "Sessions unavailable";
  if (sessionsUnknown) return "Sessions unknown · shared catalog rows carry no labels";
  if (directory.inventoryComplete === false && directory.entries.length === 0) return "Session total unknown · partial inventory";
  if (!sessions.total) return "No sessions";
  return [count(sessions.total, "session"), sessions.running ? `${sessions.running} running` : null, sessions.attention ? `${sessions.attention} attention` : null,
    sessions.needsInput ? `${sessions.needsInput} need input` : null, sessions.errors ? count(sessions.errors, "error") : null].filter(Boolean).join(" · ");
}
/** The disclosure's short catalog state; a bounded or incomplete read is never called live. */
export function catalogDisclosureCue(catalog: WorkCatalogRead | null | undefined, directory: DirectoryState): string | null {
  if (catalog?.mode === "snapshot") return "catalog snapshot";
  if (catalog?.mode === "unavailable") return "catalog unavailable";
  if (catalog?.mode !== "catalog") return null;
  if (catalog.native.mode === "snapshot" || catalog.native.view?.source === "snapshot") return "catalog snapshot";
  if (catalog.native.mode === "unavailable") return "catalog unavailable";
  const partial = (directory.source === "catalog" && directory.inventoryComplete !== true)
    || catalog.sourceAsOf === null
    || catalog.view?.entriesTruncated === true
    || catalog.native?.view?.truncated === true;
  return partial ? "catalog partial" : "catalog live";
}

/** A visible cue only when the native read is not a complete one; the exact read stays in Sources and coverage. */
function inventoryCue(directory: DirectoryState): string | null {
  if (directory.lastUpdatedAt === null) return directory.source === "unavailable" ? "inventory unavailable" : "inventory not read yet";
  if (directory.inventoryComplete === true) return null;
  return `${directory.inventoryComplete === false ? "partial inventory" : "inventory completeness Unknown"} · read ${readTime(directory.lastUpdatedAt)}`;
}

/** Session membership on this host is independent of the Jira portfolio and its filters. */
function ProjectSessions({ entries, directory, epicScoped, colors, compact, onProjectSessions, initialProjectLimit, onProjectLimit }: Props) {
  const [limit, setLimit] = useState(initialProjectLimit ?? 3);
  const labels = directory.labelsComplete === true;
  const { rows, unresolved, archived } = nativeProjects(entries);
  const source = directory.source === "catalog-snapshot" ? "snapshot" : directory.source === "catalog" ? "catalog" : null;
  const freshness = directory.status === "error" || directory.source === "unavailable" ? "unavailable"
    : directory.status === "idle" || directory.status === "loading" ? "reading"
    : directory.status === "stale" || directory.staleReason || directory.error || (!source && !directory.live) ? "stale" : null;
  const coverage = inventoryCue(directory);
  const unknown = coverage || freshness || unresolved || (epicScoped && !labels);
  const cue = [rows.length ? `${count(rows.length, "project")} observed` : unknown ? "Project count unknown" : "No project sessions in this read",
    source, freshness, coverage ?? `read ${readTime(directory.lastUpdatedAt!)}`,
    labels ? null : epicScoped ? "partial scope · labels unavailable" : "labels unavailable",
    unresolved ? `${unresolved} without project ID` : null, archived ? `${archived} archived excluded` : null];
  return <View testID="overview-projects" style={{ gap: 5 }}>
    <View style={{ flexDirection: "row", alignItems: "baseline", flexWrap: "wrap", gap: 6 }}>
      <Text accessibilityRole="header" style={{ color: colors.foreground, fontSize: 15, fontWeight: "600" }}>Sessions by project</Text>
      <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16, flexShrink: 1 }}>{cue.filter(Boolean).join(" · ")}</Text>
    </View>
    {rows.length ? <View style={{ borderRadius: 10, backgroundColor: colors.surface1, borderWidth: 1, borderColor: colors.border }}>
      {rows.slice(0, limit).map(({ projectId, name, sessions: s, initializing, missingWorkspace, finished }, index) => {
        const attention = s.attention - finished;
        const detail = [count(s.total, "session"), s.running && `${s.running} running`, initializing && `${initializing} initializing`,
          s.needsInput && `${s.needsInput} awaiting input`, attention && `${attention} attention`, s.errors && count(s.errors, "error"),
          s.idle && `${s.idle} idle`, s.closed && `${s.closed} closed`, finished && `${count(finished, "turn")} finished`,
          missingWorkspace && `${missingWorkspace} without workspace ID`].filter(Boolean).join(" · ");
        return <View key={projectId} style={{ flexDirection: compact ? "column" : "row", alignItems: compact ? "flex-start" : "center", gap: 8, paddingHorizontal: 12, paddingVertical: 7, borderTopWidth: index ? 1 : 0, borderColor: colors.border }}>
          <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
            <Text style={{ color: colors.foreground, fontSize: 13, fontWeight: "600" }}>{name}</Text>
            <Copy small muted colors={colors}>{detail}</Copy>
          </View>
          {onProjectSessions ? <Action small={!compact} label="Sessions" accessibilityLabel={`Open project sessions for ${name}`} colors={colors} onPress={() => onProjectSessions(projectId)} /> : null}
        </View>;
      })}
    </View> : null}
    {rows.length > limit ? <Action small={!compact} label={`Show more projects · ${rows.length - limit} remaining`} colors={colors} onPress={() => { setLimit(limit + 12); onProjectLimit?.(limit + 12); }} /> : null}
  </View>;
}

/** Mission Control opens first; Portfolio keeps the qualified epic overview and current reports. */
export function OverviewPage(props: Props) {
  const { colors } = props;
  const [width, setWidth] = useState(0);
  const [extraRows, setExtraRows] = useState(0);
  const reads = Object.values(props.reads);
  const rows = portfolioRows(props.entries, reads, !props.scoped);
  const filter = FILTERS.find(key => key === props.query) ?? "all";
  const shown = rows.filter((row) => portfolioFilter(row, filter));
  const epics = shown.flatMap(row => row.epicKey ? [row.epicKey] : []);
  const matching = (key: PortfolioFilter) => rows.filter((row) => portfolioFilter(row, key)).length;
  const undecided = rows.filter((row) => row.decisions === null).length;
  const readingDecisions = reads.some((read) => read.source.kind === "decisions" && sourceReadPending(read));
  const readingDelivery = reads.some((read) => read.source.kind === "delivery" && sourceReadPending(read));
  // The fourth entry is the tile's full meaning (its label); only a partial-capture qualifier stays visible.
  const labelsComplete = props.directory.labelsComplete === true;
  const sessionAttributionUnknown = !labelsComplete;
  const filteredCountUnknown = sessionAttributionUnknown && (filter === "active" || filter === "review");
  const scopeSessionsUnknown = sessionAttributionUnknown && props.epicScoped === true;
  const tiles: Array<[PortfolioFilter, string, number | string, string, string | null]> = [
    ["all", "Epics", sessionAttributionUnknown ? "Unknown" : rows.length, sessionAttributionUnknown ? "All work; session labels unavailable may omit epics" : "All work", null],
    ["active", "In progress", sessionAttributionUnknown ? "Unknown" : matching("active"), "Epics with running sessions", null],
    ["review", "Needs attention", sessionAttributionUnknown ? "Unknown" : matching("review"), "Native attention, input or error", null],
    ["decisions", "Needs your decision", undecided === rows.length ? readingDecisions ? "Reading…" : "Not captured" : rows.filter((row) => (row.decisions ?? 0) > 0).length, undecided === rows.length ? readingDecisions ? "Reading recorded decision sources" : "Decision records unavailable" : `Recorded open decisions${undecided ? ` · ${undecided} not captured` : ""}`, undecided && undecided < rows.length ? `${undecided} not captured` : null],
    ["completed", "Completed epics", rows.some((row) => row.lifecycle) ? matching("completed") : "Unknown", "Recorded epic lifecycle", null],
    ["delivered", "Delivered", "Unknown", "Delivery confirmation not captured", null],
  ];
  const total = nativeSummary(props.entries);
  const decisions = recordedDecisions(reads);
  const inbox = inboxEntries(props.entries).length;
  const waitRank = (entry: DirectoryEntry) => entry.pendingPermissionCount > 0 ? 0 : entry.goal?.question ? 1 : 2;
  const waiting = scopeSessionsUnknown ? [] : props.entries
    .filter(entry => (entry.needsInput || entry.pendingPermissionCount > 0 || entry.goal?.question) && !entry.archivedAt)
    .sort((a, b) => waitRank(a) - waitRank(b));
  const dependencies = scopeSessionsUnknown ? [] : props.entries.filter(entry => entry.goal?.waitingFor && !entry.archivedAt);
  const first = waiting[0];
  const inboxKnown = props.directory.inventoryComplete === true && !props.directory.staleReason;
  const portfolioOpen = !!props.portfolio;
  const open = reads.flatMap(read => read.status === "ready" && read.source.kind === "decisions"
    ? read.records?.decisions.filter(d => d.state === "open").map(d => ({
      ...d, readAt: read.readAt, deadline: eventTime(props.missionEvidence?.deadlines?.get(read.source.id)?.get(d.id)),
    })) ?? [] : []);
  const question = open.sort((a, b) => (a.deadline ?? Infinity) - (b.deadline ?? Infinity) || a.id.localeCompare(b.id))[0];
  const link = question?.url ? safeHttpsUrl(question.url) : null;
  const canOpenDecision = !!(question && link && props.onExternalLink);
  const keeper = props.missionEvidence?.keeper;
  const priority = first || question ? <View testID="mission-priority" style={{ gap: 10, borderWidth: 1, borderColor: readableInk("#c48325", colors),
    backgroundColor: colors.surface1, borderRadius: 16, padding: 14 }}>
    {first ? <View style={{ gap: 7 }}>
      <View style={{ flexDirection: "row", flexWrap: "wrap", justifyContent: "space-between", gap: 4 }}>
        <Text style={{ color: readableInk("#e2ad50", colors), fontSize: 13, fontWeight: "700" }}>
          {first.pendingPermissionCount ? "Permission requested" : first.goal?.question ? first.goal.label : "Input requested"}
        </Text>
        {waiting.length > 1 ? <Copy small muted colors={colors}>{waiting.length - 1} more waiting in Inbox</Copy> : null}
      </View>
      <Text style={{ color: colors.foreground, fontWeight: "700", fontSize: 18 }}>{first.title}</Text>
      <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 10, alignItems: "center" }}>
        <Pressable accessibilityRole="button"
          accessibilityLabel={"Open session waiting for input: " + first.title}
          onPress={() => props.onOpen(first)}
          style={{ minHeight: CONTROL_HEIGHT + 4, minWidth: CONTROL_HEIGHT + 4, maxWidth: "100%", flexShrink: 1, borderRadius: 10, backgroundColor: "#5ce4ad", justifyContent: "center", alignItems: "center", paddingHorizontal: props.compact ? 12 : 16, paddingVertical: 6 }}>
          <Text style={{ fontSize: 14, color: "#101615", fontWeight: "700", textAlign: "center" }}>Review input →</Text>
        </Pressable>
      </View>
    </View> : null}
    {first && question ? <View style={{ height: 1, backgroundColor: colors.border }} /> : null}
    {question ? <View style={{ gap: 7 }}>
      <View style={{ flexDirection: "row", flexWrap: "wrap", justifyContent: "space-between", gap: 4 }}>
        <Text style={{ color: readableInk("#e2ad50", colors), fontSize: 13, fontWeight: "700" }}>{question.owner || "Owner unknown"}</Text>
        <Copy small muted colors={colors}>{question.deadline == null ? "Deadline unknown" : "Due " + new Date(question.deadline).toLocaleString(undefined, { dateStyle: "short", timeStyle: "short" }) + " local"}</Copy>
      </View>
      <Text style={{ color: colors.foreground, fontWeight: "700", fontSize: 18 }}>{question.title}</Text>
      {question.detail ? <Copy colors={colors} small>{question.detail}</Copy> : null}
      <Text accessibilityLabel={`Source read ${question.readAt}`} style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>Source read {readTime(question.readAt)}</Text>
      <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 10, alignItems: "center" }}>
        <Pressable accessibilityRole="button"
          accessibilityLabel={canOpenDecision ? "Open decision source: " + question.title : "Review decisions"}
          onPress={() => {
            if (canOpenDecision && link) props.onExternalLink!(link);
            else props.onTab("Decisions");
          }}
          style={{ minHeight: CONTROL_HEIGHT + 4, minWidth: CONTROL_HEIGHT + 4, maxWidth: "100%", flexShrink: 1, borderRadius: 10, backgroundColor: "#5ce4ad", justifyContent: "center", alignItems: "center", paddingHorizontal: props.compact ? 12 : 16, paddingVertical: 6 }}>
          <Text style={{ fontSize: 14, color: "#101615", fontWeight: "700", textAlign: "center" }}>{canOpenDecision ? "Review decision" : "Review decisions"} →</Text>
        </Pressable>
        {open.length > 1 ? <Action small label={String(open.length - 1) + " more"} colors={colors} onPress={() => props.onTab("Decisions")} /> : null}
      </View>
    </View> : null}
  </View> : null;
  const waits = !portfolioOpen && dependencies.length ? <View testID="goal-waits" style={{ gap: 4 }}>
    <Text accessibilityRole="header" style={{ color: colors.foreground, fontSize: 15, fontWeight: "600" }}>Waiting on other chats</Text>
    {dependencies.map(entry => {
      const target = entry.goal!.waitingFor!;
      const lead = props.entries.find(item => item.id === target.owner);
      return <View key={entry.id} style={{ borderBottomWidth: 1, borderColor: colors.border, paddingVertical: 4 }}>
        <Pressable accessibilityRole="button" accessibilityLabel={`Open ${target.from}`} onPress={() => props.onOpen(entry)}
          style={{ minHeight: 44, justifyContent: "center" }}>
          <Text style={{ color: colors.foreground, fontSize: 14, fontWeight: "600" }}>{target.from} ›</Text>
        </Pressable>
        <Pressable accessibilityRole="button" disabled={!lead} accessibilityLabel={lead ? `Open ${target.key} for ${target.from}` : undefined}
          onPress={() => { if (lead) props.onOpen(lead); }} style={{ minHeight: 44, justifyContent: "center", paddingLeft: 12, borderLeftWidth: 2, borderColor: colors.border }}>
          <Copy colors={colors} small>{`Waiting on ${target.key}${target.name ? " · " + target.name : ""}${lead ? " ›" : ""}`}</Copy>
        </Pressable>
      </View>;
    })}
  </View> : null;
  const limit = 8 + extraRows;
  const loose = props.entries.filter((entry) => confirmedEpic(entry) === null).length;
  const jira = reads.filter((read) => read.source.kind === "jira");
  const observed = [...new Set(jira.flatMap((read) => read.status !== "ready" ? [] : read.jiraHistory ? [day(read.jiraHistory.generated)] : read.epicIdentity ? [day(read.epicIdentity.as_of)] : []))];
  const wide = width >= 760;
  const sessions = scopeSessionsUnknown
    ? "Sessions in this scope: unknown · session labels unavailable."
    : `${props.scoped ? "Sessions in this scope" : "Host sessions"}: ${count(total.total, "session")} · ${total.running} running · ${total.attention} native attention · ${total.needsInput} needs input · ${total.errors} errors.${!props.scoped && loose && labelsComplete ? ` ${loose} with an unknown epic stay in Sessions.` : ""}`;
  const scope = `${props.scoped ? "Project" : "Global"} overview, available without kontord.`;
  const meta = [signalLine(total, props.directory, scopeSessionsUnknown), !props.scoped ? labelsComplete ? loose ? `${loose} epic unknown` : null : "epic attribution unknown" : null, inventoryCue(props.directory)].filter(Boolean).join(" · ");
  const jiraLabel = observed.length ? `Jira captured ${observed.map(shortDates).join(" / ")}` : "Jira not connected";
  const catalogCue = catalogDisclosureCue(props.catalog, props.directory);
  return <View onLayout={(event) => setWidth(event.nativeEvent.layout.width)} style={{ width: "100%", maxWidth: 1360, alignSelf: "center", gap: 14 }}>
    {/* One title and scope first, then the urgent card before meta and counts; exact counts and read time stay in Sources and coverage. */}
    <View style={{ gap: props.compact ? 3 : 4 }}>
      <Text accessibilityRole="header" style={{ color: colors.foreground, fontSize: props.compact ? 25 : 30, fontWeight: "700" }}>{portfolioOpen ? "Portfolio" : "Mission Control"}</Text>
      <Copy colors={colors} small muted>{props.contextLabel ?? "All projects"}</Copy>
      {!portfolioOpen && (priority || waits) ? <View style={{ gap: 10 }}>{priority}{waits}</View> : null}
      <Text testID="overview-meta" accessibilityLabel={`${scope} ${sessions} ${inventoryReadLabel(props.directory)}.`} style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{meta}</Text>
    </View>
    {portfolioOpen ? <>
      <View style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", gap: 8 }}>
        <Action small label={`Inbox · ${inboxKnown ? inbox : inbox ? inbox + "+" : "Unknown"}`} accessibilityLabel="Open inbox" colors={colors} onPress={() => props.onTab("Inbox")} />
        <Action small label={`Decisions · ${decisions.open === null ? "Not captured" : decisions.open + (decisions.complete ? "" : "+")}`} accessibilityLabel="Open decisions" colors={colors} onPress={() => props.onTab("Decisions")} />
        <Action small label="Delivery evidence" colors={colors} onPress={() => props.onTab("Delivery")} />
        <Action small label="Tokenomics role usage" accessibilityLabel="Open Tokenomics role usage" colors={colors} onPress={() => props.onTab("Tokenomics")} />
      </View>
      {props.capacity}
      {!props.scoped ? props.desk : null}
      <ProjectSessions {...props} />
      <Copy small muted colors={colors}>{labelsComplete ? `${rows.length} epics · ${matching("active")} with running sessions · ${matching("review")} with session alerts` : "Epic attribution incomplete"} · {jiraLabel}</Copy>
      <View accessibilityLabel="Portfolio filters" style={{ flexDirection: "row", flexWrap: "wrap", gap: 10 }}>
        {tiles.map(([key, label, value, help, qualifier]) => <Pressable key={key} accessibilityRole="button" accessibilityState={{ selected: filter === key }} aria-pressed={filter === key} accessibilityLabel={`${label}: ${value}. ${help}`} onPress={() => props.setQuery(key === "all" && props.scoped ? "" : key)}
          style={{ minHeight: CONTROL_HEIGHT, maxWidth: "100%", flexShrink: 1, justifyContent: "center", paddingHorizontal: 10, borderRadius: 8, backgroundColor: filter === key ? colors.surface2 : colors.surface1 }}>
          <Text style={{ color: colors.foreground, fontSize: 13, fontWeight: filter === key ? "600" : "400" }}>{label} · {value}</Text>
          {qualifier ? <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{qualifier}</Text> : null}
        </Pressable>)}
      </View>
      {props.qualityHost && epics.length ? <Effectiveness host={props.qualityHost} epics={epics} wide={wide} colors={colors} /> : null}
      {sessionAttributionUnknown && (filter === "active" || filter === "review") ? <Copy colors={colors} muted small>Session attribution is unknown: shared catalog rows carry no labels, so this filter cannot say none match.</Copy> : null}
      {filter === "decisions" && undecided ? <Copy colors={colors} muted small>Decision records were not captured for {undecided} of these epics; they are shown as Unknown. This does not mean none are waiting.</Copy> : null}
      {filter === "delivered" ? <Copy colors={colors} muted small>Delivery confirmations were not captured, so every epic is shown as Unknown. Recorded pull requests and checks do not establish delivery.</Copy> : null}
      <View style={{ borderWidth: 1, borderColor: colors.border, borderRadius: 10, backgroundColor: colors.surface1, overflow: "hidden" }}>
        <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 10, paddingHorizontal: 14, paddingVertical: 11, borderBottomWidth: 1, borderColor: colors.border }}>
          <Text accessibilityRole="header" style={{ color: colors.foreground, fontSize: 13, fontWeight: "600" }}>{tiles.find(([key]) => key === filter)![1]}</Text>
          {filteredCountUnknown ? <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>Filtered count unavailable</Text> : shown.length !== rows.length ? <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{shown.length} of {rows.length} shown</Text> : null}
        </View>
        {shown.length ? shown.slice(0, limit).map((row, index) => <PortfolioItem key={row.id} row={row} last={index === shown.length - 1} wide={wide} readingDecisions={readingDecisions} readingDelivery={readingDelivery} {...props} />)
          : <View style={{ padding: 14, gap: 8, alignItems: "flex-start" }}><Copy colors={colors}>{sessionAttributionUnknown && (filter === "active" || filter === "review") ? "Session attribution unknown for this filter." : rows.length ? "No epics in this group." : "No epics, plans or Jira records in this scope."}</Copy>{rows.length && !(sessionAttributionUnknown && (filter === "active" || filter === "review")) ? <Action small={!props.compact} label="Show all epics" colors={colors} onPress={() => props.setQuery("")} /> : null}</View>}
      </View>
      {shown.length > limit ? <Action label="Show more epics" colors={colors} onPress={() => setExtraRows(n => n + 12)} /> : null}
    </> : <>
      <MissionControl narrow={width > 0 && width < 310} evidence={props.missionEvidence} initial={props.initialMissionView} onView={props.onMissionView} entries={props.entries} directory={props.directory} colors={colors} wide={wide} onOpen={props.onOpen} unknown={!!scopeSessionsUnknown} />
      <View style={{ gap: 4, paddingHorizontal: 12, paddingVertical: 10, borderRadius: 12, backgroundColor: colors.surface1 }}>
        <Copy colors={colors}>{keeper ? "Keeper · " + keeper.pending + " pending · " + keeper.refused + " refused" : "Keeper · Unknown"}</Copy>
        <Copy small muted colors={colors}>{keeper ? "As of " + keeper.asOf : "No Keeper reading for this scope"}</Copy>
      </View>
    </>}
    <Disclosure small label={`Sources and coverage · ${jiraLabel}${catalogCue ? ` · ${catalogCue}` : ""}`} accessibilityLabel={`Sources and coverage · ${jiraLabel}${observed.length ? ", not live" : ""}${catalogCue ? `, ${catalogCue}` : ""}`} colors={colors}>
      <View testID="overview-sources" style={{ gap: 8, paddingTop: 4, paddingBottom: 6 }}>
        <Copy colors={colors} muted small>{scope} Native sessions come from this host. The Native status at the top describes that host connection only; plans, Jira and records are captured sources with their own dates.</Copy>
        <WorkCatalogStatus state={props.catalog ?? null} colors={colors} />
        <Copy colors={colors} muted small>{sessions}</Copy>
        <Copy colors={colors} muted small>{inventoryReadLabel(props.directory)}</Copy>
        {jira.map((read) => <SourceDetails key={read.source.id} read={read} colors={colors} />)}
        {!jira.some((read) => read.jiraHistory) ? <Copy colors={colors} small>Historical Jira: not connected to a configured status source.</Copy> : null}
        {reads.filter((read) => read.source.kind !== "jira" && read.source.kind !== "teams").map((read) => <SourceDetails key={read.source.id} read={read} colors={colors} />)}
        <Copy colors={colors} muted small>Progress counts the captured Jira child records of each epic; Won’t Do records are excluded and full backlog coverage is not established. Decisions and delivery appear only where a configured source records them; delivery confirmation is never inferred.</Copy>
        <Copy colors={colors} muted small>Epic lifecycle, native activity, task status and delivery are separate observations.</Copy>
        <Copy colors={colors} muted small>Governed scheduler and gates: not shown here. {props.kontord ?? kontordSentence(null)}</Copy>
      </View>
    </Disclosure>
  </View>;
}
function PortfolioItem({ row, last, wide, readingDecisions, readingDelivery, colors, compact, onSource, onEpicTab, sourceError, directory }: Props & { row: PortfolioRow; last: boolean; wide: boolean; readingDecisions: boolean; readingDelivery: boolean }) {
  const single = row.plans.length === 1 ? row.plans[0]!.source.id : null;
  const go = (tab: EpicTab) => row.epicKey === null && tab === "Plan" && single ? onSource(single) : onEpicTab(tab, row.epicKey, tab === "Sessions" ? null : single);
  const sessions = row.sessions;
  const sessionsUnknown = directory.labelsComplete !== true;
  // Full statements stay in the row's label; the visible lines keep only what is captured and non-zero.
  const planReading = row.plans.length === 1 && sourceReadPending(row.plans[0]!);
  const planProblem = row.plans.length === 1 && row.plans[0]!.status !== "ready" ? row.plans[0]!.status === "partial" ? "Plan graph unavailable" : "Plan unavailable" : null;
  const next = planReading ? "Reading plan…" : planProblem ?? (row.plans.length === 1 ? "Captured plan available" : row.plans.length > 1 ? `${row.plans.length} configured plans · choose one in the context picker` : sourceError ? "Plan sources unavailable" : row.tasks ? "Plan not captured · captured tasks remain available" : "No plan linked");
  const nextLine = planReading ? "Reading…" : planProblem ?? (row.plans.length === 1 ? null : row.plans.length > 1 ? `${row.plans.length} configured plans` : sourceError ? "Plan sources unavailable" : row.tasks ? "Plan not captured" : "No plan linked");
  const signals = row.epicKey
    ? sessionsUnknown ? "Sessions unknown · shared catalog rows carry no labels" : `${count(sessions.total, "session")} · ${sessions.running} running · ${sessions.attention} native attention · ${sessions.needsInput} needs input · ${sessions.errors} errors`
    : "No epic linked · sessions are not attributed to this plan";
  const records = `Decisions: ${row.decisions === null ? readingDecisions ? "Reading…" : "Not captured" : `${row.decisions} open recorded`} · Delivery: ${row.delivery === null ? readingDelivery ? "Reading…" : "Not captured" : `${row.delivery} recorded, confirmation Unknown`}`;
  const recordLine = [row.decisions === null ? readingDecisions ? "Reading decisions…" : null : row.decisions ? count(row.decisions, "open decision") : "No open decisions",
    row.delivery === null ? readingDelivery ? "Reading delivery…" : null : `${row.delivery ? count(row.delivery, "delivery record") : "No delivery records"} · confirmation Unknown`].filter(Boolean).join(" · ");
  const stage = row.epicKey === null ? "No epic linked" : row.lifecycle ? `Epic · ${row.lifecycle.status}` : "Epic status unknown";
  const progress = row.tasks && row.tasks.total > 0 ? `${row.tasks.done} / ${row.tasks.total} captured tasks done` : null;
  const cta = row.plans.length ? "Open plan" : "Inspect tasks";
  const coverage = row.tasks ? `${count(row.tasks.total + row.tasks.excluded, "Jira record")}${row.tasks.excluded ? ` · ${row.tasks.excluded} Won’t Do excluded` : ""} · observed ${day(row.tasks.observedAt)} · full backlog coverage not established` : row.epicKey ? "Jira records not captured" : "No Jira epic";
  // The capture day is said once, beside the stage, unless the task capture differs.
  const coverageLine = row.tasks ? `${count(row.tasks.total + row.tasks.excluded, "Jira record")}${row.tasks.excluded ? ` · ${row.tasks.excluded} Won’t Do excluded` : ""}${row.tasks.observedAt !== row.lifecycle?.observedAt ? ` · captured ${shortDates(day(row.tasks.observedAt))}` : ""} · full backlog coverage not established` : row.epicKey ? "Jira records not captured" : null;
  const small = { color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 };
  const stageView = <View style={{ width: wide ? 175 : undefined, gap: 2 }}>
    <View style={{ alignSelf: "flex-start", paddingHorizontal: 8, paddingVertical: 2, borderRadius: 999, backgroundColor: row.lifecycle?.done ? colors.statusSuccess : colors.surface2 }}>
      <Text style={{ color: row.lifecycle?.done ? colors.surface0 : colors.foregroundMuted, fontSize: 12, lineHeight: 16, fontWeight: "600" }}>{stage}</Text>
    </View>
    {row.lifecycle ? <Text accessibilityLabel={`Jira, observed ${day(row.lifecycle.observedAt)}`} style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>Jira, captured {shortDates(day(row.lifecycle.observedAt))}</Text> : null}
  </View>;
  const progressView = <View style={{ width: wide ? 140 : undefined, flexGrow: wide ? 0 : 1, maxWidth: 220, gap: 4 }}>
    {progress ? <><View accessible accessibilityRole="progressbar" accessibilityLabel={`${row.title} · ${progress}`} accessibilityValue={{ min: 0, max: row.tasks!.total, now: row.tasks!.done }} style={{ height: 6, borderRadius: 999, backgroundColor: colors.surface2, overflow: "hidden" }}>
      <View style={{ width: `${Math.round(100 * row.tasks!.done / row.tasks!.total)}%`, height: "100%", backgroundColor: colors.accent }} />
    </View><Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{progress}</Text></> : <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>Progress unavailable</Text>}
  </View>;
  const ctaView = <Text style={{ width: wide ? 100 : undefined, textAlign: wide ? "right" : "left", color: textPrimary(colors), fontSize: 12, lineHeight: 16, fontWeight: "700" }}>{cta} →</Text>;
  return <View style={{ borderBottomWidth: last ? 0 : 1, borderColor: colors.border }}>
    <Pressable accessibilityRole="button" accessibilityLabel={`${row.title}. ${next}. ${stage}. ${progress ?? "Progress unavailable"}. ${cta}. ${signals}. ${records}. ${coverage}`} onPress={() => go(row.plans.length ? "Plan" : "Board")}
      style={{ flexDirection: wide ? "row" : "column", alignItems: wide ? "center" : "stretch", gap: wide ? 16 : 10, paddingHorizontal: 14, paddingTop: 14, paddingBottom: 10 }}>
      <View style={{ flex: wide ? 1 : undefined, minWidth: 0, gap: 3 }}>
        <Text style={{ color: colors.foreground, fontSize: 15, fontWeight: "700" }}>{row.title}</Text>
        {nextLine ? <Text style={small}>{nextLine}</Text> : null}
        {row.epicKey ? <Text style={small}>{signalLine(sessions, directory, sessionsUnknown)}</Text> : null}
        {recordLine ? <Text style={small}>{recordLine}</Text> : null}
      </View>
      {wide ? <>{stageView}{progressView}{ctaView}</> : <View style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", gap: 12 }}>{stageView}{progressView}{ctaView}</View>}
    </Pressable>
    <View style={{ flexDirection: wide ? "row" : "column", alignItems: wide ? "center" : "flex-start", justifyContent: "space-between", gap: 7, paddingHorizontal: 14, paddingBottom: 12 }}>
      {coverageLine ? <Text accessibilityLabel={coverage} style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16, maxWidth: wide ? "55%" : undefined }}>{coverageLine}</Text> : <View />}
      <View accessibilityLabel={`${row.title} views`} style={{ flexDirection: "row", flexWrap: "wrap", gap: 5 }}>
        {([["Plan", "Plan"], ["Board", "Tasks"], ["Graph", "Graph"], ["Sessions", "Sessions"]] as const).filter(([tab]) => tab !== "Sessions" || row.epicKey).map(([tab, label]) =>
          <Action key={tab} small={!compact} label={label} accessibilityLabel={`${label}: ${row.title}`} colors={colors} onPress={() => go(tab)} />)}
      </View>
    </View>
  </View>;
}

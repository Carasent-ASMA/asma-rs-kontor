import { useEffect, useState, type ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";
import { useRpc } from "@getpaseo/plugin/client";
import { TextInput } from "@getpaseo/plugin/client/react-native";
import { Pressable, Text, View } from "react-native";
import { deskFilters, readDesk, type DeskRow, type DeskSnapshot } from "../shared/pr-desk";
import { Action, CONTROL_HEIGHT, Copy, Disclosure, type Colors } from "./page-controls";
import { CountFilter, filterRow } from "./count-filter";
import { compactCount } from "./capacity-view";
import { readableInk } from "./session-status-ink";

const stages = [
  ["waiting for author", "With author", "#a79bdc"], ["re-review", "Re-review", "#8ac6ed"],
  ["reviewing", "Reviewing", "#6499dc"], ["fixing", "Fixing", "#e2ae63"],
  ["judge", "Judging", "#d8afee"], ["posted", "Posted", "#82cdc0"],
  ["starting", "Starting", "#e68d70"], ["incomplete", "Incomplete review", "#e2ae63"],
  ["done", "Review done", "#69cba3"], ["other", "Other", "#939693"],
] as const;
const labels = { ready: "Marked ready", orders: "Merge orders", setup: "Blocked starts", queue: "Queued",
  decisions: "PR decisions", blockers: "Blockers", quiet: "Quiet 24h+", changed: "New commit", aged: "Age 24h+",
  relevance: "Still needed?", alerts: "Desk alerts", exhausted: "Limits reached", failed: "Failed starts", held: "Held starts", coverage: "Missing coverage" };
type Filter = keyof typeof deskFilters | typeof stages[number][0] | "all";
export const initialDeskView = { filter: null as Filter | "updates" | null, search: "", page: 0, selected: "", stages: false };
type Props = { initial: typeof initialDeskView; onView: (view: typeof initialDeskView) => void; colors: Colors; compact: boolean; hostId: string; online: boolean; onLink: (url: string) => void };
function age(m: number | null) {
  if (m === null) return "Age unknown";
  if (m < 60) return m + "m";
  return m < 1440 ? Math.floor(m / 60) + "h " + m % 60 + "m" : Math.floor(m / 1440) + "d " + Math.floor(m / 60) % 24 + "h";
}
const stamp = (t: string | null) => t && Number.isFinite(Date.parse(t)) ? new Date(t).toISOString().slice(0, 16).replace("T", " ") + " UTC" : "unavailable";
function next(r: DeskRow): [string, string] {
  if (r.setup) return ["Desk operator", "Inspect workspace setup"];
  if (r.changed) return ["AI review coordinator", "Reconcile the new GitHub commit"];
  if (r.coverageMissing.length) return ["Desk owner", "Review missing coverage"];
  if (r.takeover) return ["Desk owner", "Review the requested takeover"];
  if (r.correctionExhausted) return ["Desk owner", "Choose how to proceed after the correction limit"];
  if (r.reviewExhausted) return ["Desk owner", "Decide whether to allow another review"];
  if (r.ready) return ["Desk owner", "Confirm merge checks and permissions"];
  if (r.mergeIssue) return ["Merge coordinator", r.mergeIssue];
  if (r.stage === "queued") return ["Desk operator", "Check coordinator availability"];
  if (r.flagged) return ["PR author", "Confirm whether the PR is still needed"];
  if (r.blockers) return [r.stage === "fixing" ? "AI engineer" : "PR author", "Resolve blocking findings"];
  if (r.stage === "waiting for author") return ["PR author", "Respond to the review"];
  if (r.stage === "fixing") return ["AI engineer", "Check the latest correction"];
  if (r.stage === "done") return ["Merge coordinator", "Check merge conditions and authority"];
  if (r.stage === "other") return ["Unknown", "Inspect the PR"];
  return ["AI review coordinator", r.round === "Active round" ? "Check reviewer activity" : "Check review scheduling"];
}

const quantity = (n: number | null) => n === null ? "unknown" : compactCount(n);
function DeskItem({ row: r, colors, onLink, compact, open, toggle }: Pick<Props, "colors" | "onLink" | "compact"> & {
  row: DeskRow; open: boolean; toggle: () => void;
}) {
  const [actor, action] = next(r);
  const [repo, number] = r.ref.split("#");
  const jira = r.key && r.trackerSite ? `${r.trackerSite}/browse/${r.key}` : null;
  const basis = r.stage === "failed" ? "Start failed" : r.stage === "queued" ? "Queued" : "Last event";
  const matched = !!r.head && !!r.github && !r.changed;
  const state = [r.stage === "done" ? "Review done" : r.stage === "incomplete" ? "Incomplete review" : r.stage,
    r.draft && "Draft", r.ready && "Marked ready",
    r.ordered && "Merge ordered", r.flagged && "Relevance flagged"].filter(Boolean).join(" · ");
  const reason = [r.setup, r.changed && "New GitHub commit",
    r.coverageMissing.length > 0 && "Missing coverage: " + r.coverageMissing.join(", "),
    r.takeover && "Takeover requested",
    r.reviewExhausted && ("Review limit" + (r.limit?.spent != null && r.limit.allowed != null
      ? " " + compactCount(r.limit.spent) + "/" + compactCount(r.limit.allowed) : "")),
    r.correctionExhausted && "Correction limit", r.blockers > 0 && quantity(r.blockers) + " open blocking",
    r.mergeIssue, matched && r.ci.startsWith("failing") && "Checks failing"].filter(Boolean).join(" · ");
  const timing = basis + " · " + age(r.minutes);
  return <View style={{ borderTopWidth: 1, borderColor: colors.border }}>
    <Pressable accessibilityRole="button" accessibilityState={{ expanded: open }} aria-expanded={open}
      accessibilityLabel={`${r.ref} ${r.key}, ${state}. ${reason}. ${timing}. Suggested next role ${actor}`}
      onPress={toggle} style={({ pressed }) => ({ minHeight: 44, padding: 8, gap: 4, borderRadius: 6,
        backgroundColor: open || pressed ? colors.surface2 : undefined })}>
      <View style={{ ...filterRow, alignItems: "center" }}>
        <Text style={{ flexShrink: 1, color: colors.foreground, fontWeight: "600", fontSize: 14 }}>{r.ref}</Text>
        <Text style={{ color: colors.foregroundMuted, fontSize: 13 }}>{r.key || "Issue unknown"}</Text>
        <Text style={{ marginLeft: "auto", color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{timing} {open ? "▾" : "▸"}</Text>
      </View>
      <View style={{ ...filterRow, justifyContent: "space-between" }}>
        <Text style={{ color: colors.foreground, fontSize: 13, flexShrink: 1 }}>{reason ? reason + " · " : ""}{state}</Text>
        <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>Next · {actor}</Text>
      </View>
    </Pressable>
    {open ? <View style={{ gap: 6, padding: 8 }}>
      <Copy colors={colors}>Suggested · {actor} · {action}</Copy>
      <View style={filterRow}>
        {r.prVerified && r.forgeOwner ? <Action small label="Open PR" colors={colors} onPress={() => onLink(`https://github.com/${r.forgeOwner}/${repo}/pull/${number}`)} />
          : <Copy small muted colors={colors}>PR link unverified</Copy>}
        {jira ? <Action small label="Open Jira" colors={colors} onPress={() => onLink(jira)} /> : null}
      </View>
      <View style={{ flexDirection: compact ? "column" : "row", gap: 10 }}>
        <View style={{ flex: compact ? undefined : 1, gap: 4 }}>
          <Copy colors={colors}>Recorded evidence</Copy>
          {r.limit ? <Copy colors={colors}>Review rounds · {r.limit.spent ?? "unknown"} used of {r.limit.allowed ?? "unknown"} allowed · limit reached {stamp(r.limit.at)}</Copy> : null}
          {r.coverageMissing.length ? <Copy colors={colors}>Advisor coverage · missing {r.coverageMissing.join(", ")}</Copy> : null}
          <Copy small colors={colors}>Desk {r.head || "unknown"} · GitHub {r.github || "unknown"}</Copy>
          {matched ? <>
            <Copy small colors={colors}>Checks · {r.ci || "unknown"} · {r.round}</Copy>
            <Copy small colors={colors}>Confirmed findings · {quantity(r.confirmed)}{r.confirmed !== null ? " · " + quantity(r.blockers) + " open blocking" : ""}</Copy>
            <Copy small colors={colors}>Last review on {r.head} · {stamp(r.reviewedAt)}</Copy>
            {r.completedAt && r.completedAt !== r.reviewedAt ? <Copy small colors={colors}>Round completed · {stamp(r.completedAt)}</Copy> : null}
            <Copy small colors={colors}>Open alerts · {quantity(r.alerts)}</Copy>
          </> : <Copy small colors={colors}>No matching commit evidence for checks, reviews or findings.</Copy>}
          {r.attempts !== null ? <Copy small colors={colors}>PR correction attempts · {quantity(r.attempts)}</Copy> : null}
          {r.ordered ? <Copy small colors={colors}>{r.attempted ? r.mergeIssue : "No verified merge attempt for this commit"}</Copy> : null}
        </View>
        <View style={{ flex: compact ? undefined : 1, gap: 4 }}>
          <Copy colors={colors}>{basis} · {stamp(r.since)}</Copy>
          <Copy small muted colors={colors}>Recent PR history · partial, newest first</Copy>
          {r.events.length ? r.events.map((event, i) => <Copy small key={i} colors={colors}>{stamp(event.at)} · {event.label}</Copy>)
            : <Copy small colors={colors}>No retained events available</Copy>}
        </View>
      </View>
    </View> : null}
  </View>;
}

function Trends({ colors, trend, compact }: { compact: boolean; colors: Colors; trend: NonNullable<DeskSnapshot["trend"]> }) {
  const today = trend.days[6]!;
  const show = (count: number | null) => count === null ? "—" : compactCount(count);
  return <View style={{ gap: 4 }}>
    <Copy small colors={colors}>Observed today · {show(today.reviewed)} reviewed · {show(today.corrected)} corrected · {today.merged === null ? "merges unavailable" : show(today.merged) + " merged"}</Copy>
    <Copy small muted colors={colors}>Partial counts · Delivery {stamp(trend.deliveryAt)}</Copy>
    <Disclosure label="Seven-day trends" colors={colors}>
      <View style={{ gap: 8 }}>
        <Copy small muted colors={colors}>Observed PRs per Oslo day · — means unavailable</Copy>
        {compact ? trend.days.map(d => <View key={d.date} style={{ paddingVertical: 4, borderTopWidth: 1, borderColor: colors.border }}>
          <Copy small colors={colors}>{d.date.slice(5)} · {show(d.reviewed)} reviewed · {show(d.corrected)} corrected</Copy>
          <Copy small muted colors={colors}>{show(d.merged)} merged · Median {d.medianDays === null ? "—" : Number(d.medianDays.toFixed(2))} days</Copy>
        </View>) : [["Day", "Reviewed", "Corrected", "Merged", "Median days"],
          ...trend.days.map(d => [d.date.slice(5), show(d.reviewed), show(d.corrected), show(d.merged), d.medianDays])].map((line, i) =>
          <View key={i} style={{ flexDirection: "row", gap: 4, alignItems: "center", backgroundColor: i === 7 ? colors.surface2 : undefined, paddingVertical: 4 }}>
            {line.map((v, j) => <Text key={j} style={{ flex: j === 0 ? 0.85 : 1, color: colors.foreground, fontSize: 12, lineHeight: 16, textAlign: j ? "right" : "left", fontWeight: i === 0 || i === 7 ? "600" : "400", fontVariant: ["tabular-nums"] }}>{v ?? "—"}</Text>)}
          </View>)}
        <Copy small muted colors={colors}>Review and correction counts are lower bounds from retained reviews, findings and merged fixes. Median days runs from PR creation to merge for desk PRs in Delivery.</Copy>
        <Copy small muted colors={colors}>Findings {stamp(trend.reviewAt)} · Delivery {stamp(trend.deliveryAt)}{trend.partial ? " · Partial coverage" : ""}</Copy>
      </View>
    </Disclosure>
  </View>;
}

// One previous observation per host for this app session. Visiting never acknowledges a desk record.
const visits = new Map<string, Map<string, string>>();
function signature(r: DeskRow) {
  return [r.head, r.github, r.stage, r.ready, r.ordered, r.attempted, r.setup, r.blockers, r.takeover,
    r.reviewExhausted, r.correctionExhausted, r.ci, r.flagged, r.draft, r.alerts, r.limit?.spent, r.limit?.allowed, r.reviewedAt,
    r.coverageMissing.join(",")].join("/");
}

export function DeskPanel(props: Props) {
  const { colors, hostId, online } = props;
  const read = useRpc(readDesk);
  const result = useQuery({ queryKey: ["pr-desk", hostId], queryFn: () => read({}), enabled: online, retry: false, refetchInterval: 60000 });
  const [previous] = useState(() => visits.get(hostId));
  const data = result.data;
  useEffect(() => {
    if (online && data && !result.isError && !data.stale && !result.isFetching)
      visits.set(hostId, new Map(data.rows.map(r => [r.ref, signature(r)])));
  }, [data, hostId, online, result.isError, result.isFetching]);
  const refresh = <Action small colors={colors} label={result.isFetching ? "Refreshing…" : "Refresh desk"}
    disabled={!online || result.isFetching} onPress={result.refetch} />;
  if (!data || result.isError || !online) return <View style={{ flexDirection: "row", alignItems: "center", flexWrap: "wrap", gap: 8 }}>
    <Copy colors={colors}>{!online ? "PR desk unavailable while offline" : result.isPending ? "Reading PR desk…" : "PR desk unavailable or unsupported · Decisions and blockers unknown"}</Copy>
    {refresh}
  </View>;
  return <DeskView {...props} data={data} previous={previous} refresh={refresh} />;
}

function DeskView({ colors, compact, data, onLink, previous, refresh, initial, onView }: Props & {
  data: DeskSnapshot; previous?: Map<string, string>; refresh: ReactNode;
}) {
  const [view, setView] = useState(initial);
  const { filter, search, selected } = view;
  const update = (patch: Partial<typeof view>) => {
    const next = { ...view, ...patch };
    setView(next); onView(next);
  };
  const choose = (key: typeof filter) => update({ filter: filter === key ? null : key, page: 0, selected: "", search: "" });
  const { rows, stale } = data;
  const active = rows.filter(r => r.stage !== "queued" && r.stage !== "failed");
  const queued = rows.filter(deskFilters.queue);
  const oldest = Math.max(-1, ...queued.map(r => r.minutes ?? -1));
  const changed = (r: DeskRow) => !!previous && previous.get(r.ref) !== signature(r);
  const matches = (f: NonNullable<typeof filter>, r: DeskRow) =>
    f === "all" || (f === "updates" ? changed(r) : Object.hasOwn(deskFilters, f) ? deskFilters[f as keyof typeof deskFilters](r) : r.stage === f);
  const count = (f: NonNullable<typeof filter>) => rows.filter(r => matches(f, r)).length;
  const rank = (r: DeskRow) => r.ready ? 0 : r.coverageMissing.length ? 1 : deskFilters.decisions(r) ? 2 : r.setup ? 3 : r.ordered ? 4 : r.blockers ? 5 : 6;
  const filtered = filter ? rows.filter(r => matches(filter, r) && (r.ref + " " + r.key).toLowerCase().includes(search.trim().toLowerCase()))
    .sort((a, b) => rank(a) - rank(b) || (b.minutes ?? -1) - (a.minutes ?? -1)) : [];
  const pipeline = stages.filter(([k]) => count(k));
  const title = filter === "all" ? "All PRs" : filter === "updates" ? "New or changed PRs" :
    stages.find(([stage]) => stage === filter)?.[1] ?? labels[filter as keyof typeof labels];
  const amber = "#e6aa67", blue = "#78a7e7", mint = "#6ec79b";
  const tile = (f: NonNullable<typeof filter>, label: string, tone = blue, unknown = false) =>
    <CountFilter key={f} label={label} colors={colors} total={rows.length} value={unknown ? null : count(f)}
      tone={tone} selected={filter === f} onPress={() => choose(f)} />;
  const pageSize = 6;
  const page = Math.max(0, Math.min(view.page, Math.ceil(filtered.length / pageSize) - 1));
  const start = page * pageSize;
  const heading = { color: colors.foreground, fontSize: 16, fontWeight: "600" } as const;
  const wrap = { ...filterRow, justifyContent: "space-between", alignItems: "center" } as const;
  const secondary = filter === "relevance" || filter === "alerts" || filter === "exhausted" || filter === "quiet" || filter === "coverage";
  const availability = data.availability;
  const coverage = stale || !availability ? null
    : availability.reviewer === "covered" ? "Reviewer coverage · complete"
    : availability.reviewer === "general" ? "Reviewer coverage · general reviews only"
      + (availability.missing.length ? " · missing " + availability.missing.join(", ") : "")
    : "Reviewer coverage · no reviewer available";
  const stageList = view.stages && pipeline.some(([k]) => k === filter && k !== "waiting for author");
  const list = filter ? <View style={{ gap: 6 }}>
    <View style={wrap}>
      <Text accessibilityRole="header" style={heading}>{title} · {filtered.length}</Text>
      <Action small label="Close list" colors={colors} onPress={() => choose(null)} />
    </View>
    <TextInput placeholder="Search PR or issue key" accessibilityLabel="Search PR or issue key" value={search}
      onChangeText={s => update({ search: s, page: 0, selected: "" })} placeholderTextColor={colors.foregroundMuted}
      style={{ color: colors.foreground, minHeight: CONTROL_HEIGHT, borderColor: colors.border, borderWidth: 1, borderRadius: 8, paddingHorizontal: 10 }} />
    {filter === "updates" ? <Copy small colors={colors}>Since the previous Overview visit on this host</Copy> : null}
    {filtered.length > pageSize ? <View style={wrap}>
      <Action small label="Previous" disabled={!page} colors={colors} onPress={() => update({ page: page - 1, selected: "" })} />
      <Copy small colors={colors}>{start + 1}–{Math.min(start + pageSize, filtered.length)} of {filtered.length}</Copy>
      <Action small label="Next" disabled={start + pageSize >= filtered.length} colors={colors} onPress={() => update({ page: page + 1, selected: "" })} />
    </View> : null}
    {filtered.slice(start, start + pageSize).map(r => <DeskItem key={r.ref} row={r} compact={compact} colors={colors}
      open={selected === r.ref} toggle={() => update({ selected: selected === r.ref ? "" : r.ref })} onLink={onLink} />)}
    {!filtered.length ? <Copy colors={colors}>{stale || (filter === "alerts" && !data.alertsAvailable) ? "No matching records in available data." : "No matching PRs."}</Copy> : null}
  </View> : null;
  return <View testID="pr-desk" style={{ gap: 8 }}>
    <View style={wrap}>
      <Text accessibilityRole="header" style={heading}>PR desk · {rows.length} PRs</Text>
      {refresh}
    </View>
    <Copy small muted colors={colors}>Updated {stamp(data.asOf)}</Copy>
    {coverage ? <Text accessibilityRole={availability?.reviewer === "none" ? "alert" : undefined}
      style={{ color: availability?.reviewer === "covered" ? colors.foregroundMuted : readableInk(amber, colors, 4.5),
        fontSize: 12, lineHeight: 16 }}>{coverage}</Text> : null}
    {stale ? <Text accessibilityRole="alert" style={{ color: readableInk(amber, colors, 4.5) }}>Stale or ahead of clock · Last recorded counts only. Readiness unknown.</Text> : null}
    <View style={filterRow}>
      {tile("decisions", labels.decisions, amber)}
      {tile("blockers", labels.blockers, "#e97974")}
      {tile("waiting for author", "With author", "#a79bdc")}
      {tile("coverage", labels.coverage, amber)}
      {tile("failed", labels.failed, amber)}
      {tile("orders", labels.orders)}
      {tile("ready", labels.ready, mint, stale)}
      {tile("changed", labels.changed)}
      {tile("aged", labels.aged)}
      {count("held") ? tile("held", labels.held, amber) : null}
      {queued.length ? tile("queue", labels.queue) : null}
      {previous && !stale && count("updates") ? tile("updates", "Since visit") : null}
      {tile("all", "All PRs")}
    </View>
    <Copy small colors={colors}>Owner decisions · Open blocking findings · Counts overlap.</Copy>
    <Copy small muted colors={colors}>Age since last event, queue entry or failure at read time.</Copy>
    {active.some(r => !r.head || !r.github || r.changed || r.confirmed === null)
      ? <Copy small colors={colors}>Partial evidence · Decisions and blockers require matching commits.</Copy> : null}
    {!secondary && !stageList ? list : null}
    <View style={wrap}>
      <Copy colors={colors}>{active.length} active · {count("reviewing") + count("re-review")} in review · {count("fixing")} fixing</Copy>
      <Action colors={colors} label={view.stages ? "Hide stages" : "View stages"} expanded={view.stages} small onPress={() => update({ stages: !view.stages })} />
    </View>
    {pipeline.length ? <View style={{ flexDirection: "row", height: 7, gap: 2, overflow: "hidden", borderRadius: 4 }}>
      {pipeline.map(([k, , c]) => <View key={k} style={{ flex: count(k), backgroundColor: c }} />)}
    </View> : null}
    {view.stages ? <View style={filterRow}>{pipeline.map(([k, label, c]) => tile(k, label, c))}</View> : null}
    {stageList ? list : null}
    {queued.length ? <Copy small colors={colors}>Oldest known queue age · {oldest >= 0 ? age(oldest) : "unknown"}</Copy> : null}
    {data.trend ? <Trends compact={compact} colors={colors} trend={data.trend} /> : null}
    <View style={filterRow}>
      {tile("relevance", labels.relevance)}
      {tile("quiet", labels.quiet)}
      {tile("exhausted", labels.exhausted)}
      {tile("alerts", labels.alerts, amber, !data.alertsAvailable)}
    </View>
    {secondary ? list : null}
    <Disclosure label="More checks and coverage" small colors={colors}>
      <View style={{ gap: 8 }}>
        <Copy small muted colors={colors}>All projects · Read {stamp(data.readAt)}. Decisions and blockers require matching desk and GitHub commits.</Copy>
        {!data.alertsAvailable ? <Copy colors={colors}>Desk alerts unavailable</Copy> : null}
        <Copy small muted colors={colors}>Counts overlap. Owner decisions are recorded takeovers and exhausted limits. Marked ready requires a matching desk mark. Checks and permissions can change. Reviewed and merged PRs still need delivery evidence.</Copy>
        <Copy small muted colors={colors}>Quiet means no recorded desk event for 24 hours during review or fixing. Work may still be running. Alerts match the current commit and round and can belong to the Kontor AI team.</Copy>
        <Copy small muted colors={colors}>Changes compare current PRs with your previous Overview visit on this host during this app session. Departures are excluded. The desk refreshes every minute.</Copy>
      </View>
    </Disclosure>
  </View>;
}

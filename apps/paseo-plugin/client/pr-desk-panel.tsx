import { useEffect, useState, type ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";
import { useRpc } from "@getpaseo/plugin/client";
import { TextInput } from "@getpaseo/plugin/client/react-native";
import { Pressable, Text, View } from "react-native";
import { deskFilters, readDesk, type DeskRow, type DeskSnapshot } from "../shared/pr-desk";
import { Action, Copy, Disclosure, type Colors } from "./page-controls";
import { jiraIssueUrl } from "./page-data";
import { readableInk } from "./session-status-ink";

const stages = [
  ["waiting for author", "With author", "#a79bdc"], ["re-review", "Re-review", "#8ac6ed"],
  ["reviewing", "Reviewing", "#6499dc"], ["fixing", "Fixing", "#e2ae63"],
  ["starting", "Starting", "#e68d70"], ["done", "Review done", "#69cba3"], ["other", "Other", "#939693"],
] as const;
const labels = { ready: "Ready for you", orders: "Merge orders", setup: "Blocked starts", queue: "Queued",
  decisions: "Owner decisions", blockers: "PRs with blockers", quiet: "Quiet 24h+", changed: "Changed commit",
  relevance: "Still needed?", alerts: "Desk alerts", exhausted: "Limits reached" };
type Filter = keyof typeof deskFilters | typeof stages[number][0] | "all";
type Props = { colors: Colors; compact: boolean; hostId: string; online: boolean; onLink: (url: string) => void };
function age(m: number | null) {
  if (m === null) return "Age unknown";
  if (m < 60) return m + "m";
  return m < 1440 ? Math.floor(m / 60) + "h " + m % 60 + "m" : Math.floor(m / 1440) + "d " + Math.floor(m / 60) % 24 + "h";
}
const stamp = (t: string | null) => t ? new Date(t).toISOString().slice(0, 16).replace("T", " ") + " UTC" : "unavailable";
function next(r: DeskRow): [string, string] {
  if (r.setup) return ["Desk operator", r.setup];
  if (r.changed) return ["AI review coordinator", "Reconcile the new GitHub commit"];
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
  return ["AI review coordinator", r.round === "Active round" ? "Check reviewer activity" : "Check review scheduling"];
}

function DeskItem({ row: r, colors, onLink }: Pick<Props, "colors" | "onLink"> & { row: DeskRow }) {
  const [open, setOpen] = useState(false);
  const [actor, action] = next(r);
  const [repo, number] = r.ref.split("#");
  const jira = jiraIssueUrl(r.key);
  const state = [r.stage === "done" ? "Review done" : r.stage, r.draft && "Draft", r.ordered && "Merge ordered",
    r.blockers > 0 && r.blockers + " blocking", r.flagged && "Relevance flagged", r.changed && "Commit changed"].filter(Boolean).join(" · ");
  return <View style={{ borderTopWidth: 1, borderColor: colors.border }}>
    <Pressable accessibilityRole="button" accessibilityState={{ expanded: open }} aria-expanded={open}
      accessibilityLabel={`${r.ref} ${r.key}, ${state}. ${action}. ${actor}. ${age(r.minutes)}`}
      onPress={() => setOpen(!open)} style={{ paddingVertical: 10, gap: 4 }}>
      <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
        <Text style={{ flexShrink: 1, color: colors.foreground, fontWeight: "600", fontSize: 14 }}>{r.ref}</Text>
        {r.key ? <Copy small muted colors={colors}>{r.key}</Copy> : null}
        <Text style={{ marginLeft: "auto", color: colors.foregroundMuted, fontSize: 13 }}>{age(r.minutes)} {open ? "▾" : "▸"}</Text>
      </View>
      <Copy small muted colors={colors}>{state}</Copy>
      <Copy colors={colors}>{action} · {actor}</Copy>
    </Pressable>
    {open ? <View style={{ gap: 5, paddingBottom: 10 }}>
      {r.head ? <Copy small colors={colors}>Workspace {r.head} · GitHub {r.github || "unknown"} · CI {r.ci}</Copy> : null}
      {r.reviewExhausted || r.correctionExhausted || r.takeover ? <Copy small colors={colors}>{[r.reviewExhausted && "Review limit reached", r.correctionExhausted && "Correction limit reached", r.takeover && "Takeover requested"].filter(Boolean).join(" · ")}</Copy> : null}
      {r.round ? <Copy small colors={colors}>{r.round} · {r.attempts} correction attempts · {r.alerts ?? "Unknown"} open desk alerts</Copy> : null}
      {r.ordered ? <Copy small colors={colors}>{r.attempted ? r.mergeIssue : "No merge attempt recorded for this commit"}</Copy> : null}
      <View style={{ flexDirection: "row", gap: 8, flexWrap: "wrap" }}>
        <Action label="Open PR" colors={colors} onPress={() => onLink(`https://github.com/Carasent-ASMA/${repo}/pull/${number}`)} />
        {jira ? <Action label="Open Jira" colors={colors} onPress={() => onLink(jira)} /> : null}
      </View>
    </View> : null}
  </View>;
}

function Trends({ colors, trend }: { colors: Colors; trend: NonNullable<DeskSnapshot["trend"]> }) {
  const today = trend.days[6]!;
  return <View style={{ gap: 4 }}>
    <Copy small colors={colors}>Observed today · {today.reviewed ?? "—"} reviewed · {today.corrected ?? "—"} corrected · {today.merged === null ? "merges unavailable" : today.merged + " merged"}</Copy>
    <Copy small muted colors={colors}>Partial counts · Delivery {stamp(trend.deliveryAt)}</Copy>
    <Disclosure label="Seven-day trends" colors={colors}>
      <View style={{ gap: 8 }}>
        <Copy small muted colors={colors}>Observed PRs per Oslo day · — means unavailable</Copy>
        {[["Day", "Reviewed", "Corrected", "Merged", "Median days"],
          ...trend.days.map(d => [d.date.slice(5), d.reviewed, d.corrected, d.merged, d.medianDays])].map((line, i) =>
          <View key={i} style={{ flexDirection: "row", gap: 4, alignItems: "center", backgroundColor: i === 7 ? colors.surface2 : undefined, paddingVertical: 4 }}>
            {line.map((v, j) => <Text key={j} style={{ flex: j === 0 ? 0.85 : 1, color: colors.foreground, fontSize: 12, textAlign: j ? "right" : "left", fontWeight: i === 0 || i === 7 ? "600" : "400", fontVariant: ["tabular-nums"] }}>{v ?? "—"}</Text>)}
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
    r.reviewExhausted, r.correctionExhausted, r.ci, r.flagged, r.draft, r.alerts].join("/");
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
    disabled={!online || result.isFetching} onPress={() => result.refetch()} />;
  if (!data || result.isError || !online) return <View style={{ flexDirection: "row", alignItems: "center", flexWrap: "wrap", gap: 8 }}>
    <Copy colors={colors}>{!online ? "PR desk unavailable while offline" : result.isPending ? "Reading PR desk…" : "PR desk unavailable · Decisions and blockers unknown"}</Copy>
    {refresh}
  </View>;
  return <DeskView {...props} data={data} previous={previous} refresh={refresh} />;
}

function DeskView({ colors, compact, data, onLink, previous, refresh }: Props & {
  data: DeskSnapshot; previous?: Map<string, string>; refresh: ReactNode;
}) {
  const [filter, select] = useState<Filter | "updates" | null>(null);
  const [details, setDetails] = useState(false);
  const [search, setSearch] = useState("");
  const [limit, setLimit] = useState(8);
  const choose = (f: typeof filter) => { select(f); setSearch(""); setLimit(8); };
  const { rows, stale } = data;
  const active = rows.filter(r => r.stage !== "queued" && r.stage !== "failed");
  const queued = rows.filter(deskFilters.queue);
  const oldest = Math.max(-1, ...queued.map(r => r.minutes ?? -1));
  const changed = (r: DeskRow) => !!previous && previous.get(r.ref) !== signature(r);
  const matches = (f: NonNullable<typeof filter>, r: DeskRow) =>
    f === "all" || (f === "updates" ? changed(r) : Object.hasOwn(deskFilters, f) ? deskFilters[f as keyof typeof deskFilters](r) : r.stage === f);
  const count = (f: NonNullable<typeof filter>) => rows.filter(r => matches(f, r)).length;
  const rank = (r: DeskRow) => r.ready ? 0 : deskFilters.decisions(r) ? 1 : r.setup ? 2 : r.ordered ? 3 : r.blockers ? 4 : 5;
  const filtered = filter ? rows.filter(r => matches(filter, r) && (r.ref + " " + r.key).toLowerCase().includes(search.trim().toLowerCase()))
    .sort((a, b) => rank(a) - rank(b) || (b.minutes ?? -1) - (a.minutes ?? -1)) : [];
  const pipeline = stages.filter(([k]) => count(k));
  const wrap = { flexDirection: "row", flexWrap: "wrap", gap: 6, alignItems: "center" } as const;
  const ink = (color: string) => readableInk(color, colors, 4.5);
  const control = (f: NonNullable<typeof filter>, label: string, color?: string) =>
    <Pressable key={f} accessibilityRole="button" accessibilityLabel={label} accessibilityState={{ selected: filter === f }}
      aria-pressed={filter === f} onPress={() => choose(filter === f ? null : f)} style={({ pressed }) => ({
        minHeight: 44, paddingHorizontal: 8, borderRadius: 7, justifyContent: "center", backgroundColor: pressed || filter === f ? colors.surface2 : colors.surface1,
      })}><Text style={{ color: color ? ink(color) : colors.foreground, fontSize: 13, fontWeight: "500" }}>{label}</Text></Pressable>;
  const title = filter === "all" ? "All PRs" : filter === "updates" ? "New or changed PRs" :
    stages.find(([stage]) => stage === filter)?.[1] ?? labels[filter as keyof typeof labels];
  const amber = "#e6aa67", mint = "#6ec79b";
  const ownerCount = count("decisions");
  const needsOwner = count("exhausted");
  const held = count("setup"), failures = rows.filter(r => r.stage === "failed").length;
  const item = (key: NonNullable<typeof filter>, message: string, context: string, tone: string) =>
    <Pressable accessibilityRole="button" key={key} accessibilityLabel={`${key === "updates" ? "Changed PRs" : labels[key as keyof typeof labels]} ${count(key)}`}
      accessibilityState={{ expanded: filter === key }} aria-expanded={filter === key} onPress={() => choose(filter === key ? null : key)}
      style={({ pressed }) => ({ minHeight: 52, paddingHorizontal: 12, paddingVertical: 9, borderRadius: 8, borderLeftWidth: 3,
        borderLeftColor: ink(tone), backgroundColor: pressed || filter === key ? colors.surface2 : colors.surface1,
        flexDirection: "row", alignItems: "center", gap: 8 })}>
      <View style={{ flex: 1, gap: 3 }}>
        <Text style={{ color: colors.foreground, fontSize: 15, fontWeight: "600" }}>{message}</Text>
        <Copy small colors={colors} muted>{context}</Copy>
      </View>
      <Text style={{ color: ink(tone), fontSize: 20 }}>{filter === key ? "⌄" : "›"}</Text>
    </Pressable>;
  const list = filter ? <View style={{ gap: 8, paddingTop: 6 }}>
    <View style={{ ...wrap, justifyContent: "space-between" }}>
      <Text accessibilityRole="header" style={{ fontSize: 16, fontWeight: "600", color: colors.foreground }}>{title} · {filtered.length}</Text>
      <Action small label="Close list" colors={colors} onPress={() => choose(null)} />
    </View>
    <TextInput placeholder="Filter by PR or Jira key" accessibilityLabel="Filter by PR or Jira key" value={search}
      onChangeText={s => { setSearch(s); setLimit(8); }} placeholderTextColor={colors.foregroundMuted}
      style={{ color: colors.foreground, minHeight: 44, borderColor: colors.border, borderWidth: 1, borderRadius: 8, paddingHorizontal: 10 }} />
    <Copy small muted colors={colors}>Suggested next step and role · Age since last desk event, queue entry or failed start</Copy>
    {filtered.slice(0, limit).map(r => <DeskItem key={r.ref} row={r} colors={colors} onLink={onLink} />)}
    {!filtered.length ? <Copy colors={colors}>{filter === "ready" && !search ? "No current PR is marked ready for your merge." : "No matching PRs."}</Copy> : null}
    {filtered.length > limit ? <Action label="Show more PRs" colors={colors} onPress={() => setLimit(limit + 12)} /> : null}
  </View> : null;
  const titleStyle = { color: colors.foreground, fontSize: 17, fontWeight: "600" } as const;
  const ownerList = filter === "decisions" || filter === "ready" || filter === "updates";
  const riskList = filter === "setup" || filter === "blockers" || filter === "quiet";
  return <View testID="pr-desk" style={{ gap: 9 }}>
    <View style={{ ...wrap, justifyContent: "space-between" }}>
      <Text accessibilityRole="header" style={titleStyle}>Needs your judgment</Text>
      {refresh}
    </View>
    {stale ? <Text accessibilityRole="alert" style={{ color: ink(amber) }}>Desk data is stale or the clock is ahead. Merge readiness is unknown.</Text> : null}
    {ownerCount > 0 ? item("decisions", ownerCount + (ownerCount === 1 ? " PR needs" : " PRs need") + " an owner decision",
      [needsOwner ? needsOwner + " at a review or correction limit" : "", rows.some(r => r.takeover) ? "Takeover requested" : ""].filter(Boolean).join(" · "), amber) : null}
    {!stale && count("ready") ? item("ready", count("ready") + " marked for your merge", "Verify the current checks and permissions", mint) : null}
    {!stale && !ownerCount && !count("ready") ? <Copy colors={colors} muted>No PR desk handoffs recorded.</Copy> : null}
    <Pressable accessibilityRole="button" accessibilityLabel={`Merge orders ${count("orders")}`} onPress={() => choose(filter === "orders" ? null : "orders")}
      style={{ justifyContent: "center", minHeight: 44 }}>
      <Copy colors={colors}>{count("orders")} merge orders · {stale ? "Readiness unknown" : count("ready") + " marked ready for you"} ›</Copy>
    </Pressable>
    {previous && !stale && count("updates") ? item("updates", count("updates") + " new or changed PRs", "Since your previous Overview visit in this app session", "#90baff") : null}
    {ownerList || filter === "orders" ? list : null}
    <Text accessibilityRole="header" style={titleStyle}>Work at risk</Text>
    {held > 0 ? item("setup", held + (held === 1 ? " blocked start" : " blocked starts"),
      (held - failures) + " held · " + failures + " failed · Inspect workspace setup", amber) : null}
    <View style={wrap}>
      {control("blockers", "PRs with blockers " + count("blockers"))}
      {control("quiet", "Quiet 24h+ " + count("quiet"))}
      {control("queue", "Queued " + queued.length + (oldest >= 0 ? " · oldest " + age(oldest) : ""))}
    </View>
    {riskList || filter === "queue" ? list : null}
    <View style={{ ...wrap, justifyContent: "space-between", borderTopWidth: 1, paddingTop: 8, borderColor: colors.border }}>
      <Text accessibilityRole="header" style={titleStyle}>PR desk · {active.length} active</Text>
      <Copy small muted colors={colors}>{stamp(data.asOf)}</Copy>
    </View>
    {pipeline.length ? <View style={{ flexDirection: "row", height: 7, gap: 2, overflow: "hidden", borderRadius: 4 }}>
      {pipeline.map(([k, , c]) => <View key={k} style={{ flex: count(k), backgroundColor: c }} />)}
    </View> : null}
    <View style={{ ...wrap, justifyContent: "space-between" }}>
      <Copy small muted colors={colors}>{count("waiting for author")} with author · {count("reviewing") + count("re-review")} in review · {count("fixing")} fixing</Copy>
      <Action colors={colors} label={details ? "Hide stages" : "View stages"} expanded={details} small onPress={() => setDetails(!details)} />
    </View>
    {details ? <View style={wrap}>{pipeline.map(([k, label, c]) => control(k, label + " " + count(k), c))}</View> : null}
    <View style={wrap}>
      <Action colors={colors} label="All PRs" small onPress={() => choose(filter === "all" ? null : "all")} />
      {control("changed", "Changed commit " + count("changed"))}
      {control("relevance", "Still needed? " + count("relevance"))}
    </View>
    {!ownerList && !riskList && filter !== "orders" && filter !== "queue" ? list : null}
    {data.trend ? <Trends colors={colors} trend={data.trend} /> : null}
    <Disclosure label="More checks and coverage" small colors={colors}>
      <View style={{ gap: 8 }}>
        <View style={wrap}>
          {(["exhausted", "alerts"] as const).map(k =>
            k === "alerts" && !data.alertsAvailable ? <Copy key={k} colors={colors}>Desk alerts unavailable</Copy> : control(k, labels[k] + " " + count(k)))}
        </View>
        <Copy small muted colors={colors}>Counts overlap. Owner decisions are recorded takeovers and exhausted limits. Ready requires a current desk mark. Reviewed and merged PRs still need delivery evidence.</Copy>
        <Copy small muted colors={colors}>Quiet means no recorded desk event for 24 hours during review or fixing. Work may still be running. Alerts match the current commit and round and can belong to the Kontor AI team.</Copy>
        <Copy small muted colors={colors}>Changes compare current PRs with your previous Overview visit on this host during this app session. Departures are excluded. The desk refreshes every minute.</Copy>
      </View>
    </Disclosure>
  </View>;
}

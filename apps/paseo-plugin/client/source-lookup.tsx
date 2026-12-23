import { useState } from "react";
import { Pressable, Text, View } from "react-native";
import { TextInput } from "@getpaseo/plugin/client/react-native";
import { CountFilter, filterRow } from "./count-filter";
import { compactCount } from "./capacity-view";
import { Action, CONTROL_HEIGHT, Copy, DisclosureChevron, NO_PRESS_DELAY, type Colors } from "./page-controls";
import { SourceEvidence } from "./source-details";
import { sourceHealth, statuses, type Catalog, type Health, type SourceHealth } from "./source-health";
import { shortDates } from "./page-data";

const groups = { plan: "Plans", jira: "Jira", delivery: "Delivery", decisions: "Decisions", teams: "Teams" };
type Kind = keyof typeof groups;
export const initialLookup = { query: "", kind: null as Kind | null, status: null as Health | null, page: 0, selected: "", index: -1 };
export type LookupProps = {
  initialLookup?: typeof initialLookup;
  onLookup?: (view: typeof initialLookup) => void;
  openPlan?: (id: string) => void;
  planIds?: readonly string[];
};
const effect: Record<Health, string> = {
  Missing: "Configured file missing", Failed: "Read failed", Partial: "Incomplete evidence", Stale: "Retained snapshot",
  Unread: "No read recorded", Summary: "Summary only", Read: "Read",
};
const size = 5;

function caption(item: SourceHealth) {
  const { title, source, status, key, observed } = item;
  const day = observed && shortDates(observed);
  return [groups[source.kind], key && !title.includes(key) && key, effect[status],
    item.stale && status !== "Stale" && "Stale",
    day && !title.includes(day) && !title.includes(observed.slice(0, 10)) && "Captured " + day].filter(Boolean).join(" · ");
}

export function SourceLookup(props: Catalog & LookupProps & { colors: Colors }) {
  const { colors, openPlan, planIds } = props;
  const [view, setView] = useState(props.initialLookup ?? initialLookup);
  const change = (patch: Partial<typeof view>) => {
    const next = { ...view, page: 0, selected: "", ...patch };
    setView(next); props.onLookup?.(next);
  };
  const all = sourceHealth(props);
  const problems = all.filter(r => r.problem).length;
  const query = view.query.trim().toLowerCase();
  const matches = all.filter(r => (!view.kind || r.source.kind === view.kind) && (!view.status || r.status === view.status)
    && (!query || [r.title, r.key].some(field => field?.toLowerCase().includes(query))));
  // Opening a summary reads the plan. Retain its position on Back even
  // when that changes its status or sort order while the user is away.
  const selected = all.find(item => item.source.id === view.selected);
  const outside = selected && view.status && selected.status !== view.status;
  if (selected && view.index >= 0) {
    const i = matches.indexOf(selected);
    if (i >= 0) matches.splice(i, 1);
    matches.splice(view.index, 0, selected);
  }
  const page = Math.max(0, Math.min(view.page, Math.ceil(matches.length / size) - 1));
  const start = page * size;
  return <View testID="source-lookup" style={{ gap: 6 }}>
    <Copy colors={colors}>{compactCount(all.length)} configured on host · {compactCount(problems)} with read issues</Copy>
    <Copy small muted colors={colors}>Read issues limit evidence. They don’t establish a work blocker.</Copy>
    <View style={filterRow}>
      {statuses.map(status => {
        const count = all.filter(item => item.status === status).length;
        return count || view.status === status ? <CountFilter key={status} label={status} value={count} total={all.length}
          colors={colors} selected={view.status === status} onPress={() => change({ status: view.status === status ? null : status })}
          tone={status === "Read" ? "#6ec79b" : status === "Unread" || status === "Summary" ? "#78a7e7" : "#e6aa67"} /> : null;
      })}
    </View>
    <TextInput placeholder="Search title or issue key" accessibilityLabel="Search title or issue key" value={view.query}
      onChangeText={query => change({ query })} placeholderTextColor={colors.foregroundMuted}
      style={{ color: colors.foreground, minHeight: CONTROL_HEIGHT, borderWidth: 1, borderColor: colors.border, paddingHorizontal: 10, borderRadius: 8 }} />
    <View style={filterRow}>
      {(Object.keys(groups) as Kind[]).map(kind => {
        const count = all.filter(r => r.source.kind === kind).length;
        return count || view.kind === kind ? <Action key={kind} colors={colors} small selected={kind === view.kind}
          label={groups[kind] + " (" + compactCount(count) + ")"} onPress={() => change({ kind: view.kind === kind ? null : kind })} /> : null;
      })}
      {view.kind || view.status || view.query ? <Action small colors={colors} label="Clear filters" onPress={() => change(initialLookup)} /> : null}
    </View>
    {matches.length > size ? <View style={{ ...filterRow, alignItems: "center", justifyContent: "space-between" }}>
      <Action colors={colors} small label="Previous" disabled={!page} onPress={() => change({ page: page - 1 })} />
      <Copy colors={colors} small>{start + 1}–{Math.min(start + size, matches.length)} of {matches.length}</Copy>
      <Action colors={colors} small label="Next" disabled={start + size >= matches.length} onPress={() => change({ page: page + 1 })} />
    </View> : null}
    {!matches.length ? <Copy colors={colors}>No matching sources</Copy> : null}
    {matches.slice(start, start + size).map((item, index) => {
      const { source, status, title } = item;
      const open = view.selected === source.id;
      const canOpen = openPlan && planIds?.includes(source.id) && source.kind === "plan" && !item.stale
        && item.read && item.read.status !== "unavailable" && props.sourcesAvailable;
      return <View key={source.id} style={{ borderTopWidth: 1, borderColor: colors.border, gap: 4 }}>
        <Pressable {...NO_PRESS_DELAY} accessibilityRole="button" accessibilityLabel={`Source details: ${title} · ${caption(item)}`}
          accessibilityState={{ expanded: open }} aria-expanded={open} onPress={() => change({ selected: open ? "" : source.id, page, index: start + index })}
          style={({ pressed }) => ({ minHeight: 48, flexDirection: "row", alignItems: "center", gap: 8,
            padding: 6, backgroundColor: open || pressed ? colors.surface2 : undefined })}>
          <View style={{ flex: 1, gap: 2 }}>
            <Text style={{ color: colors.foreground, fontSize: 14, fontWeight: "500" }}>{title}</Text>
            <Text style={{ color: item.problem ? colors.foreground : colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{caption(item)}</Text>
          </View>
          <DisclosureChevron open={open} colors={colors} />
        </Pressable>
        {open ? <View style={{ paddingHorizontal: 6, paddingBottom: 6, gap: 5 }}>
          {outside ? <Copy small colors={colors}>Read status changed · Kept in view until closed</Copy> : null}
          {canOpen ? <View style={filterRow}><Action colors={colors} label="Open plan" small onPress={() => openPlan(source.id)} /></View> : null}
          {status === "Summary" ? <Copy small colors={colors}>Only metadata has been read. Full content is unverified.</Copy> : null}
          <SourceEvidence item={item} colors={colors} />
        </View> : null}
      </View>;
    })}
  </View>;
}

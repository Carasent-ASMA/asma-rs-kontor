import { useState } from "react";
import { Pressable, Text, View } from "react-native";
import { bands, hourly, threads, timeline, type Band } from "./mission-data";
import { Action, CONTROL_HEIGHT, Copy, type Colors } from "./page-controls";
import { confirmedEpic } from "./page-data";
import { readableInk, surfaceIsDark } from "./session-status-ink";
import type { DirectoryEntry, DirectoryState } from "./session-directory";

export type MissionView = {
  filter: Band | null; open: string | null; limit: number; seen: number | null; eventLimit: number;
};
export const initialMission: MissionView = { filter: null, open: null, limit: 5, seen: null, eventLimit: 3 };
type Props = {
  initial?: MissionView;
  onView?: (next: MissionView) => void;
  entries: readonly DirectoryEntry[];
  directory: DirectoryState;
  colors: Colors;
  onOpen: (entry: DirectoryEntry) => void;
  unknown: boolean;
  wide: boolean;
};
const clock = (at: number) => new Date(at).toISOString().slice(11, 16);
const darkInk = ["#ffcc74", "#ff9991", "#c0a4ff", "#5ce4ad", "#abbab7"];
const lightInk = ["#805009", "#b22727", "#713bad", "#086b51", "#485a57"];
const role = (entry: DirectoryEntry) => [confirmedEpic(entry), entry.labels.task, entry.labels.role, entry.provider].filter(Boolean).join(" · ");

export function MissionControl({ entries, directory, colors, onOpen, unknown, wide, initial = initialMission, onView }: Props) {
  const [view, setView] = useState(initial);
  const { filter, open, limit, seen, eventLimit } = view;
  const update = (patch: Partial<MissionView>) => {
    const next = { ...view, ...patch };
    setView(next);
    onView?.(next);
  };
  const inks = colors.surface0 && surfaceIsDark(colors) ? darkInk : lightInk;
  const all = threads(unknown ? [] : entries);
  const selected = all.filter(t => !filter || t.band === filter);
  const end = directory.lastUpdatedAt;
  const complete = !unknown && directory.inventoryComplete === true && directory.live && directory.status === "ready" && !directory.staleReason;
  const count = (n: number) => complete ? String(n) : n ? n + "+" : "—";
  const shade = (key: Band) => readableInk(inks[bands.indexOf(key)]!, colors, 4.5);
  const groups = bands.map(key => ({ key, size: all.filter(t => t.band === key).length }));
  const events = end == null ? [] : timeline(selected.flatMap(t => t.members), end);
  const bins = hourly(events, end ?? 0);
  const peak = Math.max(1, ...bins);
  const changes = events.filter(e => seen === null || e.at > seen);
  const panel = { backgroundColor: colors.surface1, borderColor: colors.border, borderWidth: 1, borderRadius: 12, padding: 12, gap: 8 };
  const heading = { color: colors.foreground, fontSize: 15, fontWeight: "600" as const };
  if (unknown) return <Copy colors={colors}>Session labels unavailable for this scope.</Copy>;
  if (!all.length) return <Copy colors={colors}>{complete ? "No current chats." : "Waiting for a complete session inventory."}</Copy>;
  return <View style={{ gap: 12 }}>
    <View style={{ gap: 6 }}>
      <Copy small muted colors={colors}>{count(all.length)} chat groups · highest priority · past 24h{complete ? "" : " · incomplete or saved reading"}</Copy>
      <View style={{ flexDirection: "row", gap: 2, height: 8, borderRadius: 4, overflow: "hidden" }}>
        {groups.map(({ key, size }) => size ? <View key={key} style={{ flex: size, backgroundColor: shade(key) }} /> : null)}
      </View>
      <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 5 }}>
        {groups.map(({ key, size }) => <Pressable key={key} accessibilityRole="button" accessibilityState={{ selected: key === filter }}
          aria-pressed={key === filter} accessibilityLabel={key + " · " + count(size) + " groups"}
          onPress={() => { update({ filter: filter === key ? null : key, limit: 5, open: null, eventLimit: 3 }); }}
          style={{ flexGrow: 1, minHeight: CONTROL_HEIGHT + 4, justifyContent: "center", padding: 6, borderRadius: 8,
            backgroundColor: colors.surface1, borderWidth: 1, borderColor: filter === key ? shade(key) : colors.border }}>
          <Text style={{ color: shade(key), fontWeight: "700", fontSize: 18 }}>{count(size)}</Text>
          <Copy colors={colors} small>{key}</Copy>
        </Pressable>)}
      </View>
    </View>
    <View style={{ flexDirection: wide ? "row" : "column", alignItems: "stretch", gap: 12 }}>
      <View style={{ ...panel, ...(wide ? { flex: 3 } : {}) }}>
        <Text accessibilityRole="header" style={heading}>{filter ?? "Priority queue"} · {count(selected.length)}</Text>
        {selected.slice(0, limit).map(({ root, next, band, members }) => {
          const active = open === root.id;
          const signals = end == null ? [] : timeline(members, end);
          const row = hourly(signals, end ?? 0);
          const latest = signals[0];
          const summary = latest ? latest.label + " · " + clock(latest.at) + " UTC" : "No timed events in 24h";
          return <View key={root.id} style={{ borderTopWidth: 1, borderColor: colors.border, paddingTop: 6 }}>
            <Pressable accessibilityRole="button" accessibilityState={{ expanded: active }} aria-expanded={active}
              accessibilityLabel={root.title + " · " + band + " · " + members.length + " sessions · " + summary}
              onPress={() => update({ open: active ? null : root.id })} style={{ gap: 3, minHeight: CONTROL_HEIGHT + 4, paddingVertical: 4 }}>
              <View style={{ flexDirection: "row", gap: 8, alignItems: "center" }}>
                <Text style={{ color: shade(band), fontSize: 12, lineHeight: 16, fontWeight: "600" }}>{band}{members.length > 1 ? " · " + members.length : ""} {active ? "▴" : "▾"}</Text>
                <View style={{ flex: 1, gap: 2, flexDirection: "row", height: 14, alignItems: "center" }}>
                  {row.map((n, i) => <View key={i} style={{ flex: 1, borderRadius: 2, height: n ? Math.min(14, 6 + 2 * n) : 3,
                    backgroundColor: n ? shade(band) : colors.border }} />)}
                </View>
              </View>
              <Text numberOfLines={active ? undefined : 2} style={heading}>{root.title}</Text>
              <Copy colors={colors} small muted>{summary}</Copy>
              <Copy colors={colors} small muted>{next !== root ? "Child · " : ""}{role(next) || "Role unknown"}</Copy>
            </Pressable>
            {active ? <View style={{ gap: 6 }}>
              {[next, ...members.filter(m => m !== next)].map(m => <Pressable key={m.id} accessibilityRole="button"
                accessibilityLabel={"Open chat " + m.title} onPress={() => onOpen(m)}
                style={{ minHeight: CONTROL_HEIGHT + 4, padding: 9, borderRadius: 8, backgroundColor: colors.surface2 }}>
                <Copy colors={colors}>{m.title} ›</Copy>
                <Copy small colors={colors}>{role(m)} · {m.needsInput ? "Input requested" : m.status}</Copy>
              </Pressable>)}
            </View> : null}
          </View>;
        })}
        {!selected.length ? <Action label="Show all groups" colors={colors} onPress={() => update({ filter: null })} /> : null}
        {selected.length > limit ? <Action label={"More groups · " + (selected.length - limit)} colors={colors} onPress={() => update({ limit: limit + 10 })} /> : null}
      </View>
      <View style={{ ...panel, ...(wide ? { flex: 2 } : {}) }}>
        <Text accessibilityRole="header" style={heading}>Recorded events · 24h</Text>
        {end == null ? <Copy colors={colors}>Read time unavailable</Copy> : <>
          <Copy small muted colors={colors}>{filter || "All groups"} · latest session timestamps only</Copy>
          <View accessible accessibilityLabel={"Events by hour, oldest first: " + bins.join(", ")}
            style={{ flexDirection: "row", alignItems: "flex-end", height: 64, gap: 3 }}>
            {bins.map((n, i) => <View key={i} style={{ flex: 1, height: n ? Math.max(4, 64 * n / peak) : 2,
              backgroundColor: n ? shade("Running") : colors.border, borderRadius: 2 }} />)}
          </View>
          <View style={{ flexDirection: "row", justifyContent: "space-between" }}>
            <Copy small muted colors={colors}>−24h</Copy><Copy small muted colors={colors}>−12h</Copy>
            <Copy small muted colors={colors}>{clock(end)} UTC</Copy>
          </View>
          <Copy colors={colors} small>{changes.length} recorded{seen ? " since " + clock(seen) + " UTC" : ""}</Copy>
          {changes.slice(0, eventLimit).map(({ at, label, entry }) => <Pressable key={entry.id + label}
            accessibilityRole="button" onPress={() => onOpen(entry)}
            style={{ minHeight: CONTROL_HEIGHT + 4, borderTopWidth: 1, borderColor: colors.border, paddingVertical: 6 }}>
            <Copy colors={colors} small muted>{clock(at)} · {label}</Copy>
            <Text numberOfLines={2} style={{ color: colors.foreground, fontSize: 14 }}>{entry.title} ›</Text>
          </Pressable>)}
          {changes.length > eventLimit ? <Action label={"Show more events · " + (changes.length - eventLimit)} colors={colors} onPress={() => update({ eventLimit: eventLimit + 20 })} />
            : complete && !filter && changes.length ? <Action label="Mark seen" colors={colors} onPress={() => { update({ seen: end, eventLimit: 3 }); }} /> : null}
          {seen ? <Action colors={colors} label="Show full day" onPress={() => update({ seen: null })} /> : null}
        </>}
      </View>
    </View>
  </View>;
}

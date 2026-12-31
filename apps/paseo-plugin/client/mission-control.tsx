import { useState, type ReactNode } from "react";
import { Pressable, Text, View } from "react-native";
import { bandLabel, bands, evidenceTime, hourly, threads, timeline, type Band, type Thread } from "./mission-data";
import { Action, CONTROL_HEIGHT, Copy, type Colors } from "./page-controls";
import { sessionRole, TASK_JIRA_LABELS } from "./session-organization";
import { confirmedEpic } from "./page-data";
import { readableInk, surfaceIsDark } from "./session-status-ink";
import type { DirectoryEntry, DirectoryState } from "./session-directory";

const statuses = ["Needs you", "At risk", "Advanced", "Stale"] as const;
type Status = (typeof statuses)[number];
export type MissionEvidence = {
  /** Supply only scoped, verified milestone events, never session activity. */
  advanced?: ReadonlySet<string>;
  stale?: ReadonlySet<string>;
  keeper?: { pending: number; refused: number; asOf: string };
  deadlines?: ReadonlyMap<string, ReadonlyMap<string, string>>;
};
export type MissionView = {
  filter: Status | null; open: string | null; limit: number; seen: number | null; eventLimit: number;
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
  narrow: boolean;
  priority?: ReactNode;
  evidence?: MissionEvidence;
};
const clock = (at: number) => new Date(at).toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });
const darkInk = ["#ffcc74", "#ff9991", "#5ce4ad", "#c0a4ff", "#abbab7"];
const lightInk = ["#805009", "#b22727", "#086b51", "#713bad", "#485a57"];
function role(entry: DirectoryEntry) {
  const tasks = [...new Set(TASK_JIRA_LABELS.map(k => entry.labels[k]?.trim().toUpperCase()).filter(Boolean))];
  const code = sessionRole(entry).code ?? "Role unknown";
  const task = tasks.length > 1 ? "Task unclear" : tasks[0];
  return [confirmedEpic(entry), task, code].filter(Boolean).join(" · ");
}

function age(end: number | null, time?: number) {
  if (!time || !end || time > end) return "";
  const minutes = Math.floor((end - time) / 60000);
  return " · " + (minutes < 60 ? minutes + "m" : Math.floor(minutes / 60) + "h");
}

export function MissionControl({ priority, evidence, entries, directory, colors, onOpen, unknown, wide, initial = initialMission, onView }: Props) {
  const [view, setView] = useState(initial);
  const { filter, open, limit, seen, eventLimit } = view;
  const update = (patch: Partial<MissionView>) => {
    const next = { ...view, ...patch };
    setView(next);
    onView?.(next);
  };
  const inks = colors.surface0 && surfaceIsDark(colors) ? darkInk : lightInk;
  const all = threads(unknown ? [] : entries);
  const status = (thread: Thread): Status | null => {
    if (thread.band === "Needs you") return "Needs you";
    if (thread.band === "Errors") return "At risk";
    if (evidence?.stale?.has(thread.root.id)) return "Stale";
    if (evidence?.advanced?.has(thread.root.id)) return "Advanced";
    return null;
  };
  const selected = all.filter(t => !filter || status(t) === filter);
  const leadOnly = all.every(t => ["LSA", "ADAM"].includes(sessionRole(t.root).code ?? ""));
  const title = leadOnly ? "Lead chats" : "Chat groups";
  const end = evidenceTime(entries, directory);
  const complete = !unknown && directory.inventoryComplete === true && directory.live && directory.status === "ready" && !directory.staleReason;
  const count = (n: number) => complete ? String(n) : n ? n + "+" : "—";
  const shade = (key: Band) => readableInk(inks[bands.indexOf(key)]!, colors, 4.5);
  const groups = statuses.map(key => ({
    key, size: all.filter(t => status(t) === key).length,
    known: key === "Advanced" ? !!evidence?.advanced : key === "Stale" ? !!evidence?.stale : true,
  }));
  const statusInk = (key: Status) => shade(key === "Needs you" ? "Errors" : key === "At risk" ? "Needs you" : key === "Advanced" ? "Running" : "Quiet");
  const events = end == null ? [] : timeline(selected.flatMap(t => t.members), end);
  const bins = hourly(events, end ?? 0);
  const peak = Math.max(1, ...bins);
  const changes = events.filter(e => seen === null || e.at > seen);
  const panel = { backgroundColor: colors.surface1, borderColor: colors.border, borderWidth: 1, borderRadius: 12, padding: 12, gap: 8 };
  const heading = { color: colors.foreground, fontSize: 15, fontWeight: "600" as const };
  if (unknown) return <>{priority}<Copy colors={colors}>Session labels unavailable for this scope.</Copy></>;
  if (!all.length) return <>{priority}<Copy colors={colors}>{complete ? "No current chats." : "Waiting for a complete session inventory."}</Copy></>;
  return <View style={{ gap: 12 }}>
    <Copy small muted colors={colors}>{count(all.length)} {title.toLowerCase()} · {end == null ? "Time unknown" : "latest evidence " + new Date(end).toLocaleDateString() + " · " + clock(end) + " local"}{complete ? "" : " · partial"}</Copy>
    <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 6 }}>
      {groups.map(({ key, size, known }) => <Pressable key={key} accessibilityRole="button" accessibilityState={{ selected: key === filter, disabled: !known }}
        disabled={!known} aria-pressed={key === filter} accessibilityLabel={key + " · " + (known ? count(size) : "Unknown")}
        onPress={() => update({ filter: filter === key ? null : key, limit: 5, open: null, eventLimit: 3 })}
        style={{ flexGrow: 0, flexShrink: 0, minHeight: CONTROL_HEIGHT + 26, minWidth: CONTROL_HEIGHT + 4, justifyContent: "center", paddingHorizontal: 10, paddingVertical: 5, borderRadius: 12,
          backgroundColor: colors.surface1, borderWidth: 1, borderColor: filter === key ? statusInk(key) : colors.border }}>
        <Text style={{ color: statusInk(key), fontWeight: "700", fontSize: 22 }}>{known ? count(size) : "—"}</Text>
        <Copy colors={colors} small muted>{key}</Copy>
      </Pressable>)}
    </View>
    {priority}
    <View style={{ flexDirection: wide ? "row" : "column", alignItems: "stretch", gap: 12 }}>
      <View style={{ ...panel, ...(wide ? { flex: 3 } : {}) }}>
        <View style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", justifyContent: "space-between", gap: 6 }}>
          <Text accessibilityRole="header" style={{ ...heading, fontSize: 18 }}>{filter ?? title}</Text>
          <Pressable accessibilityRole="button" onPress={() => update({ filter: null, limit: all.length })}
            style={{ minHeight: CONTROL_HEIGHT + 4, minWidth: CONTROL_HEIGHT + 4, alignItems: "center", justifyContent: "center", paddingHorizontal: 8 }}>
            <Text style={{ color: shade("Running"), fontWeight: "600", fontSize: 13 }}>All {count(all.length)}</Text>
          </Pressable>
        </View>
        <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 10 }}>
          <View style={{ flex: 1, minWidth: 110 }}><Copy colors={colors} small muted>Goal / role</Copy></View>
          <View style={{ flex: 1, minWidth: 130, flexDirection: "row", flexWrap: "wrap", justifyContent: "space-between", columnGap: 8 }}>
            {["−24h", "−12h", end == null ? "Time unknown" : clock(end) + " local"].map(label => <Copy key={label} colors={colors} small muted>{label}</Copy>)}
          </View>
        </View>
        {selected.slice(0, limit).map(thread => {
          const { root, next, band, members } = thread;
          const signal = status(thread);
          const ink = signal ? statusInk(signal) : shade(band);
          const active = open === root.id;
          const signals = end == null ? [] : timeline(members, end);
          const row = hourly(signals, end ?? 0);
          const latest = signals[0];
          const summary = latest ? latest.label + " · " + clock(latest.at) : "No timed events in 24h";
          const goal = root.goal?.label ?? (next !== root ? next.goal?.label : undefined);
          const rowState = signal ?? bandLabel(next);
          return <View key={root.id} style={{ borderTopWidth: 1, borderColor: colors.border, paddingTop: 6 }}>
            <Pressable accessibilityRole="button" accessibilityState={{ expanded: active }} aria-expanded={active}
              accessibilityLabel={[root.title, goal, role(next), rowState, members.length + " sessions", summary].filter(Boolean).join(" · ")}
              onPress={() => update({ open: active ? null : root.id })} style={{ gap: 3, minHeight: CONTROL_HEIGHT + 4, paddingVertical: 4 }}>
              <View style={{ flexDirection: "row", gap: 10, alignItems: "center" }}>
                <View style={{ flex: 1, gap: 4 }}>
                  <Text numberOfLines={active ? undefined : 2} style={heading}>{root.title}</Text>
                  {goal ? <Copy colors={colors} small>{goal}</Copy> : null}
                  <Copy colors={colors} small muted>{role(next)}{age(end, latest?.at)}</Copy>
                </View>
                <View style={{ flex: 1, gap: 5 }}>
                  <View style={{ gap: 2, flexDirection: "row", height: 18, alignItems: "center" }}>
                    {row.map((n, i) => <View key={i} style={{ flex: 1, borderRadius: 2, height: n ? Math.min(18, 9 + 3 * n) : 4,
                      backgroundColor: n ? ink : colors.border }} />)}
                  </View>
                  <Text style={{ color: ink, fontSize: 13, fontWeight: "600" }}>
                    {rowState}{members.length > 1 ? " · " + members.length : ""} {active ? "▴" : "▾"}
                  </Text>
                </View>
              </View>
              {active ? <Copy small muted colors={colors}>{summary}</Copy> : null}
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
            <Copy small muted colors={colors}>{clock(end)} local</Copy>
          </View>
          <Copy colors={colors} small>{count(changes.length)} recorded{seen !== null ? " since " + clock(seen) : ""}</Copy>
          {changes.slice(0, eventLimit).map(({ at, label, entry }) => <Pressable key={entry.id + label}
            accessibilityRole="button" onPress={() => onOpen(entry)}
            style={{ minHeight: CONTROL_HEIGHT + 4, borderTopWidth: 1, borderColor: colors.border, paddingVertical: 6 }}>
            <Copy colors={colors} small muted>{clock(at)} · {label}</Copy>
            <Text numberOfLines={2} style={{ color: colors.foreground, fontSize: 14 }}>{entry.title} ›</Text>
          </Pressable>)}
          {changes.length > eventLimit ? <Action label={"Show more events · " + (changes.length - eventLimit)} colors={colors} onPress={() => update({ eventLimit: eventLimit + 20 })} /> : null}
          {complete && !filter && changes.length ? <Action label="Mark seen" colors={colors} onPress={() => { update({ seen: end, eventLimit: 3 }); }} /> : null}
          {seen !== null ? <Action colors={colors} label="Show full day" onPress={() => update({ seen: null })} /> : null}
        </>}
      </View>
    </View>
  </View>;
}

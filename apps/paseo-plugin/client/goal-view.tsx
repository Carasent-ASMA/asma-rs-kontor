import { useState } from "react";
import { Text, TextInput, View } from "react-native";
import { Icon } from "@getpaseo/plugin/client/react-native";
import { placesFit, type Goal, type GoalAction, type GoalDraft } from "../shared/goal";
import { Action, CONTROL_HEIGHT, Copy, Disclosure, IconButton, type Colors } from "./page-controls";

/** Each status has its own shape as well as its colour. */
type Display = Goal["status"] | "closed" | "waiting";
const STATUS: Record<Display, { word: string; icon: string; ink: (colors: Colors) => string }> = {
  start: { word: "Start?", icon: "CirclePlay", ink: (c) => c.statusWarning },
  working: { word: "Working", icon: "Target", ink: (c) => c.statusSuccess },
  needs: { word: "Needs you", icon: "CircleAlert", ink: (c) => c.statusWarning },
  checking: { word: "Checking", icon: "ScanSearch", ink: (c) => c.statusSuccess },
  paused: { word: "Paused", icon: "CirclePause", ink: (c) => c.foregroundMuted },
  waiting: { word: "Waiting", icon: "Clock", ink: (c) => c.foregroundMuted },
  closed: { word: "Closed", icon: "CircleStop", ink: (c) => c.foregroundMuted },
  done: { word: "Done", icon: "CircleCheck", ink: (c) => c.statusSuccess },
  stopped: { word: "Stopped", icon: "CircleStop", ink: (c) => c.foregroundMuted },
};
/** An open suggestion waits for the person, although the work goes on. */
export function shownStatus(goal: Goal): Display {
  if (goal.suggested) return "needs";
  if (goal.status === "done" && !goal.proven) return "closed";
  if (goal.button === "resume" || (goal.status === "checking" && goal.waiting)) return "waiting";
  return goal.status;
}
export function goalWord(goal: Goal) {
  const status = shownStatus(goal);
  return status === "closed" && goal.proven === false ? "Closed by you" : STATUS[status].word;
}
export function GoalMark({ status, colors, size = 16 }: { status: Display | null; colors: Colors; size?: number }) {
  // No goal yet: the same target, quiet.
  const { icon, ink } = status ? STATUS[status] : { icon: "Target", ink: (c: Colors) => c.foregroundMuted };
  return <Icon name={icon} size={size} color={ink(colors)} />;
}

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const two = (value: number) => String(value).padStart(2, "0");
/** UTC from the host, shown in this device's own time. */
export function when(utc: string, time = true): string {
  const date = new Date(utc);
  const year = date.getFullYear() === new Date().getFullYear() ? "" : ` ${date.getFullYear()}`;
  return Number.isNaN(date.getTime()) ? utc : `${date.getDate()} ${MONTHS[date.getMonth()]}${year}${time ? ` ${two(date.getHours())}:${two(date.getMinutes())}` : ""}`;
}
const local = (date: Date) => `${date.getFullYear()}-${two(date.getMonth() + 1)}-${two(date.getDate())} ${two(date.getHours())}:${two(date.getMinutes())}`;
/** "2026-12-31 18:00" in this device's time as UTC, or null when it is no real future time. */
export function utcOf(text: string, now = Date.now()): string | null {
  const [, y, m, d, h, min] = /^\s*(\d{4})-(\d\d)-(\d\d)\s+(\d\d):(\d\d)\s*$/.exec(text) ?? [];
  if (!y) return null;
  const date = new Date(Number(y), Number(m) - 1, Number(d), Number(h), Number(min));
  return local(date) === `${y}-${m}-${d} ${h}:${min}` && date.getTime() > now ? date.toISOString().replace(/\.\d{3}Z$/, "Z") : null;
}
function tomorrow() { const date = new Date(); date.setDate(date.getDate() + 1); date.setHours(18, 0, 0, 0); return local(date); }

const may = (goal: Pick<GoalDraft, "merge" | "release">) => ["Build, test and fix", goal.merge ? "merge" : "", goal.release ? `release to ${goal.release}` : ""].filter(Boolean).join(", ");
const runsText = (count: number | string) => `${count} Fleet run${Number(count) === 1 ? "" : "s"}`;
const limitText = ({ limit }: GoalDraft) => !limit ? "No limit" : "runs" in limit ? `At most ${runsText(limit.runs)}` : `Until ${when(limit.until)}`;

/** Only the lines that differ, old above new. */
export function changes(from: GoalDraft, to: GoalDraft): { label: string; before: string; after: string }[] {
  return [
    { label: "Name", before: from.name, after: to.name },
    { label: "Result", before: from.result, after: to.result },
    { label: "Team may", before: may(from), after: may(to) },
    { label: "Limit", before: limitText(from), after: limitText(to), differs: JSON.stringify(from.limit) !== JSON.stringify(to.limit) },
  ].filter((row) => row.differs ?? row.before !== row.after);
}

const field = (colors: Colors) => ({ minHeight: CONTROL_HEIGHT, paddingHorizontal: 10, paddingVertical: 9, borderRadius: 8, borderWidth: 1,
  borderColor: colors.border, backgroundColor: colors.surface0, color: colors.foreground, fontSize: 16, lineHeight: 22 });

const PLACES: [string, string][] = [["dev", "Dev"], ["stage", "Stage"], ["production", "Production"], ["this Mac", "This Mac"]];
const EMPTY: GoalDraft = { name: "", result: "", merge: false, release: false, limit: null };
/** With `starts`, saving is also the approval: the person sets the goal instead of answering a suggestion. */
export function GoalForm({ goal = EMPTY, colors, starts = false, busy = false, onSave, onCancel }: { goal?: GoalDraft; colors: Colors; starts?: boolean; busy?: boolean; onSave(draft: GoalDraft): unknown; onCancel(): void }) {
  const [name, setName] = useState(goal.name), [result, setResult] = useState(goal.result);
  const [merge, setMerge] = useState(goal.merge), [place, setPlace] = useState(goal.release || "");
  const places = place.split(",").map((part) => part.trim()).filter(Boolean), release = places.join(", ") || false;
  const [kind, setKind] = useState<"none" | "runs" | "until">(!goal.limit ? "none" : "runs" in goal.limit ? "runs" : "until");
  const [runs, setRuns] = useState(goal.limit && "runs" in goal.limit ? String(goal.limit.runs) : "20");
  const [until, setUntil] = useState(() => goal.limit && "until" in goal.limit ? local(new Date(goal.limit.until)) : tomorrow());
  const problem = name.trim().length < 3 || result.trim().length < 10 ? "Write a short name and one full sentence for the result." : kind === "runs" && !/^[1-9]\d{0,2}$/.test(runs) ? "Write a number from 1 to 999."
    : kind === "until" && !utcOf(until) ? "Write a future time like 2026-12-31 18:00."
    : !placesFit(places) ? "Name each place to release with one to three plain words and a comma between places." : "";
  const save = () => onSave({ name: name.trim(), result: result.trim(), merge, release, limit: kind === "runs" ? { runs: Number(runs) } : kind === "until" ? { until: utcOf(until)! } : null });
  const label = (text: string) => <Copy colors={colors} muted small>{text}</Copy>;
  return <View testID="kontor-goal-form" style={{ gap: 12 }}>
    <View style={{ gap: 4 }}>{label("Short name")}
      <TextInput accessibilityLabel="Short name" value={name} onChangeText={setName} maxLength={48} style={field(colors)} /></View>
    <View style={{ gap: 4 }}>{label("What must be true at the end?")}
      <TextInput accessibilityLabel="Result" value={result} onChangeText={setResult} multiline maxLength={600} style={{ ...field(colors), minHeight: 72, textAlignVertical: "top" }} /></View>
    <Disclosure small colors={colors} label={`Team may: ${may({ merge, release })} · ${kind === "none" ? "No limit" : kind === "runs" ? `At most ${runsText(runs)}` : `Until ${until}`}`}>
      <View style={{ gap: 12 }}>
        <View style={{ gap: 4 }}>{label("The team may build, test and fix. Also allow:")}
          <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
            <Action small colors={colors} label="Merge" selected={merge} icon={merge ? "Check" : "Plus"} onPress={() => setMerge(!merge)} />
          </View></View>
        <View style={{ gap: 4 }}>{label("Release to")}
          <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
            {PLACES.map(([id, text]) => <Action key={id} small colors={colors} label={text} selected={places.includes(id)} icon={places.includes(id) ? "Check" : "Plus"}
              onPress={() => setPlace((places.includes(id) ? places.filter((part) => part !== id) : [...places, id]).join(", "))} />)}
          </View>
          <TextInput accessibilityLabel="Release to" autoCapitalize="none" placeholder="No release. Or write another place." placeholderTextColor={colors.foregroundMuted} value={place} onChangeText={setPlace} maxLength={80} style={field(colors)} /></View>
        <View style={{ gap: 4 }}>{label("Limit")}
          <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
            <Action small colors={colors} label="No limit" selected={kind === "none"} onPress={() => setKind("none")} />
            <Action small colors={colors} label="Fleet runs" selected={kind === "runs"} onPress={() => setKind("runs")} />
            <Action small colors={colors} label="Date" selected={kind === "until"} onPress={() => setKind("until")} />
          </View>
          {kind === "runs" ? <TextInput accessibilityLabel="Most Fleet runs" value={runs} onChangeText={setRuns} inputMode="numeric" style={field(colors)} /> : null}
          {kind === "until" ? <TextInput accessibilityLabel="End date" value={until} onChangeText={setUntil} style={field(colors)} /> : null}</View>
      </View>
    </Disclosure>
    {!name && !result ? null : problem ? <Text accessibilityLiveRegion="polite" style={{ color: colors.statusDanger, fontSize: 13 }}>{problem}</Text>
      : <Copy colors={colors} muted small>{starts ? "Start is your approval for all of this work." : "The lead gets the new goal at once. Finished work stays."}</Copy>}
    <View style={{ flexDirection: "row", gap: 8 }}>
      <Action small colors={colors} label={starts ? "Start" : "Save"} icon={starts ? "Play" : "Check"} selected disabled={!!problem || busy} onPress={save} />
      <Action small colors={colors} label="Cancel" onPress={onCancel} />
    </View>
  </View>;
}

/** The whole goal: read it, edit it with the pen, and answer it. The host draws the popover, sheet or card around it. */
export function GoalView({ goal, colors, busy = false, onSave, onAction }: { goal: Goal; colors: Colors; busy?: boolean; onSave(draft: GoalDraft): unknown; onAction(action: GoalAction): unknown }) {
  const [editing, setEditing] = useState(false), [stopping, setStopping] = useState(false);
  if (editing) return <GoalForm goal={goal} colors={colors} busy={busy} onCancel={() => setEditing(false)} onSave={(draft) => { setEditing(false); return onSave(draft); }} />;
  const button = (label: string, action: GoalAction, icon?: string, main = false) =>
    <Action key={action} small colors={colors} label={label} icon={icon} disabled={busy} {...(main ? { selected: true } : {})} onPress={() => { setStopping(false); return onAction(action); }} />;
  const status = shownStatus(goal), waiting = goal.status === "start" || goal.status === "stopped", open = !waiting && goal.status !== "done";
  return <View testID="kontor-goal" style={{ gap: 10 }}>
    <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
      <GoalMark status={status} colors={colors} />
      <Text style={{ flex: 1, color: STATUS[status].ink(colors), fontSize: 13, fontWeight: "600" }}>{goalWord(goal)}</Text>
      <IconButton label="Edit goal" icon="Pencil" colors={colors} onPress={() => { setStopping(false); setEditing(true); }} />
    </View>
    <View style={{ gap: 4 }}>
      <Text accessibilityRole="header" style={{ color: colors.foreground, fontSize: 17, lineHeight: 22, fontWeight: "600" }}>{goal.name}</Text>
      <Copy colors={colors}>{goal.result}</Copy>
    </View>
    <Copy colors={colors}>{goal.now}</Copy>
    {goal.suggested ? <View testID="kontor-goal-change" style={{ gap: 8, padding: 10, borderRadius: 8, borderWidth: 1, borderColor: colors.statusWarning }}>
      <Copy colors={colors}>{`The lead suggests a change. ${goal.suggested.why}`.trim()}</Copy>
      {changes(goal, goal.suggested.draft).map((row) => <View key={row.label} style={{ gap: 2 }}>
        <Copy colors={colors} muted small>{row.label}</Copy>
        <Text style={{ color: colors.foregroundMuted, fontSize: 13, lineHeight: 20, textDecorationLine: "line-through" }}>{row.before}</Text>
        <Copy colors={colors}>{row.after}</Copy>
      </View>)}
      <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>{button("Use new goal", "accept", "Check", true)}{button("Keep current", "keep")}</View>
    </View> : null}
    <Copy colors={colors} muted small>{[goal.status === "done" || goal.status === "stopped" ? "No new work" : `Team may: ${may(goal)}`,
      goal.status === "done" || goal.status === "stopped" ? "" : limitText(goal),
      goal.started ? `${runsText(goal.runs)} under this goal since ${when(goal.started, false)}` : "", goal.verified ? `Last verified Fleet result ${goal.verified}` : "", goal.epic ?? ""].filter(Boolean).join(" · ")}</Copy>
    {stopping ? <View style={{ gap: 8 }}>
      <Copy colors={colors}>Stop this goal? Your approval ends and nothing new starts. Finished work stays.</Copy>
      <View style={{ flexDirection: "row", gap: 8 }}>{button("Stop goal", "stop", "CircleStop", true)}<Action small colors={colors} label="Keep going" onPress={() => setStopping(false)} /></View>
    </View> : <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
      {waiting ? button(goal.started ? "Start again" : "Start", "start", "Play", true) : null}
      {goal.status === "start" ? button("Not now", "decline") : null}
      {goal.status === "needs" && goal.button === "done" ? button("Close goal", "done", "CircleStop") : null}
      {goal.status === "paused" || goal.button === "resume" ? button("Resume", "resume", "Play", true) : null}
      {open && goal.status !== "paused" ? button("Pause", "pause", "Pause") : null}
      {open ? <Action small colors={colors} label="Stop" icon="CircleStop" onPress={() => setStopping(true)} /> : null}
    </View>}
    {goal.history.length ? <Disclosure small colors={colors} label={`History (${goal.history.length})`}>
      <View style={{ gap: 6 }}>{goal.history.map((row) => <Copy key={row.at + row.text} colors={colors} muted small>{`${when(row.at)} · ${row.text}`}</Copy>)}</View>
    </Disclosure> : null}
  </View>;
}

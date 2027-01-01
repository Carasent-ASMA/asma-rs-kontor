import { useEffect, useState, type ReactNode } from "react";
import { Pressable, Text, useWindowDimensions, View } from "react-native";
// Paseo registers input focus with the iOS sheet so it can move above the keyboard.
import { Icon, Modal, ScrollView, TextInput } from "@getpaseo/plugin/client/react-native";
import { canReplyToGoal, resultFits, placesFit, placesOf, type Goal, type GoalAction, type GoalDraft } from "../shared/goal";
import { goalWord, shownStatus, type Display } from "./goal-status";
export { goalActionLabel, goalWord, shownStatus } from "./goal-status";
import { Action, CONTROL_HEIGHT, Copy, Disclosure, IconButton, type Colors } from "./page-controls";

/** Each status has its own shape as well as its colour. */
const STATUS: Record<Display, { icon: string; ink: (colors: Colors) => string }> = {
  start: { icon: "CirclePlay", ink: (c) => c.statusWarning },
  working: { icon: "Target", ink: (c) => c.statusSuccess },
  needs: { icon: "CircleAlert", ink: (c) => c.statusWarning },
  checking: { icon: "ScanSearch", ink: (c) => c.statusSuccess },
  paused: { icon: "CirclePause", ink: (c) => c.foregroundMuted },
  waiting: { icon: "Clock", ink: (c) => c.foregroundMuted },
  closed: { icon: "CircleStop", ink: (c) => c.foregroundMuted },
  done: { icon: "CircleCheck", ink: (c) => c.statusSuccess },
  stopped: { icon: "CircleStop", ink: (c) => c.foregroundMuted },
};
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
// Mirror Fleet's _plain(..., paragraphs=True) before counting and submitting.
const HIDDEN = /[\x00-\x08\x0e-\x1b\x7f-\x84\x86-\x9f\u00ad\u034f\u061c\u115f\u1160\u17b4\u17b5\u180b-\u180f\u200b-\u200f\u202a-\u202e\u2060-\u206f\u2800\u3164\ufe00-\ufe0f\ufeff\uffa0\ufff0-\ufffb\u{1bca0}-\u{1bca3}\u{1d173}-\u{1d17a}\u{e0000}-\u{e0fff}]/gu;
const resultText = (text: string) => text.normalize("NFC").replace(HIDDEN, "").replace(/\u001f/g, " ")
  .replace(/\r\n?|[\v\f\u001c-\u001e\u0085\u2028\u2029]/g, "\n").trim();
type LimitReader = (input: Record<string, never>) => Promise<{ resultMaxWords: number | null }>;
/** With `starts`, saving is also the approval: the person sets the goal instead of answering a suggestion. */
export function GoalForm({ readLimits, goal = EMPTY, colors, starts = false, busy = false, moved = false, onSave, onCancel }: { readLimits?: LimitReader; goal?: GoalDraft; colors: Colors; starts?: boolean; busy?: boolean; moved?: boolean; onSave(draft: GoalDraft): unknown; onCancel(): void }) {
  const [name, setName] = useState(goal.name), [result, setResult] = useState(goal.result);
  const [merge, setMerge] = useState(goal.merge), [place, setPlace] = useState(goal.release || "");
  const places = placesOf(place), release = places.join(", ") || false;
  const [kind, setKind] = useState<"none" | "runs" | "until">(!goal.limit ? "none" : "runs" in goal.limit ? "runs" : "until");
  const [runs, setRuns] = useState(goal.limit && "runs" in goal.limit ? String(goal.limit.runs) : "20");
  const [until, setUntil] = useState(() => goal.limit && "until" in goal.limit ? local(new Date(goal.limit.until)) : tomorrow());
  // Only the standalone prototype has no Fleet connection. Refresh the setting on every edit.
  const [maxWords, setMaxWords] = useState<number | null | undefined>(readLimits ? undefined : 10_000);
  useEffect(() => {
    if (!readLimits) return;
    let live = true;
    void readLimits({}).then(({ resultMaxWords }) => { if (live) setMaxWords(resultMaxWords); })
      .catch(() => { if (live) setMaxWords(null); });
    return () => { live = false; };
  }, [readLimits]);
  const body = resultText(result);
  const parts = body.match(/\S+/gu) ?? [];
  const words = parts.length;
  const problem = maxWords === null ? "Couldn’t read the goal limit. Check orchestration/goals.yml and reopen the editor."
    : maxWords && words > maxWords ? `Shorten the result by ${words - maxWords} ${words - maxWords === 1 ? "word" : "words"}.`
    : !resultFits(body) ? "The result exceeds 512 KiB. Shorten it before saving."
    : name.trim().length < 3 || (words < 10 && Array.from(parts.join(" ").slice(0, 20)).length < 10) ? "Write a short name and a result of at least 10 characters."
    : kind === "runs" && !/^[1-9]\d{0,2}$/.test(runs) ? "Write a number from 1 to 999."
    : kind === "until" && !utcOf(until) ? "Write a future time like 2026-12-31 18:00."
    : !placesFit(places) ? "Name each place to release with one to three plain words and a comma between places." : "";
  const save = () => onSave({ name: name.trim(), result: body, merge, release, limit: kind === "runs" ? { runs: Number(runs) } : kind === "until" ? { until: utcOf(until)! } : null });
  const label = (text: string) => <Copy colors={colors} muted small>{text}</Copy>;
  return <View testID="kontor-goal-form" style={{ gap: 12 }}>
    <View style={{ gap: 4 }}>{label("Short name")}
      <TextInput accessibilityLabel="Short name" value={name} onChangeText={setName} maxLength={48} style={field(colors)} /></View>
    <View style={{ gap: 4 }}>{label("What must be true at the end?")}
      <TextInput accessibilityLabel="Result" value={result} onChangeText={setResult} multiline style={{ ...field(colors), minHeight: 100, maxHeight: 200, textAlignVertical: "top" }} />
      <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16, textAlign: "right" }}>
        {`${words.toLocaleString("en-US")}${maxWords ? " / " + maxWords.toLocaleString("en-US") : ""} words`}
      </Text></View>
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
    {moved ? <Text accessibilityLiveRegion="polite" testID="kontor-goal-moved" style={{ color: colors.statusWarning, fontSize: 13 }}>The goal changed while you were writing. Save replaces that change with your text. Cancel shows the change first.</Text> : null}
    {!name && !result ? null : problem ? <Text accessibilityLiveRegion="polite" style={{ color: colors.statusDanger, fontSize: 13 }}>{problem}</Text>
      : <Copy colors={colors} muted small>{starts ? "Start is your approval for all of this work." : "The lead gets the new goal at once. Finished work stays."}</Copy>}
    <View style={{ flexDirection: "row", gap: 8 }}>
      <Action small colors={colors} label={starts ? "Start" : "Save"} icon={starts ? "Play" : "Check"} selected disabled={!maxWords || !!problem || busy} onPress={save} />
      <Action small colors={colors} label="Cancel" onPress={onCancel} />
    </View>
  </View>;
}

/** The whole goal: read it, edit it with the pen, and answer it. The host draws the popover, sheet or card around it. */
/** Composer popovers are bounded canvases. Only the Paseo scroller shares native sheet gestures. */
export function GoalSurface({ sheet, colors, children, actions, replying }: {
  sheet?: boolean; colors: Colors; children: ReactNode; actions?: ReactNode; replying?: boolean;
}) {
  const { height, width } = useWindowDimensions();
  if (!sheet) return <>{children}{actions}</>;
  // Leave space for the host title, handle and bottom inset, including on a short landscape screen.
  const maxHeight = Math.max(144, Math.min(width < 600 ? 680 : 412, height * 0.8 - 112));
  const scrollActions = replying && maxHeight < 315;
  return <View testID="goal-surface" style={{ minHeight: 0, flexShrink: 1, maxHeight }}>
    <ScrollView testID="goal-scroll" keyboardShouldPersistTaps="handled" style={{ minHeight: 0, flexShrink: 1 }}
      contentContainerStyle={{ padding: 12, paddingBottom: 18, gap: 10 }}>
      {children}
      {scrollActions ? <View testID="goal-actions">{actions}</View> : null}
    </ScrollView>
    {actions && !scrollActions ? <View testID="goal-actions" style={{ padding: 12, borderTopWidth: 1, borderColor: colors.border }}>{actions}</View> : null}
  </View>;
}

/** A message asking for help does not authorize a goal change, even if it mentions another proposal. */
export function reviewPrompt(goal: Goal) {
  if (goal.suggested) return { kind: "Proposed change", title: "Review goal change" };
  if (goal.status === "start") return { kind: "Proposed goal", title: "Review goal" };
  if (goal.button === "worker") return { kind: "Worker on hold", title: "Review worker hold" };
  if (goal.button === "limit") return { kind: "Goal limit reached", title: "Review limit" };
  if (goal.button === "done") return { kind: "Close this goal?", title: "Review completion" };
  return { kind: "Message from the lead", title: "View question" };
}

/** Shared by the chat footer and the Questions lists. Opening the card never submits a decision. */
export function GoalReviewCard({ goal, colors, children, chat, shortcut }: { goal: Goal; colors: Colors; children: ReactNode | ((close: () => void) => ReactNode); chat?: string; shortcut?: boolean }) {
  const [open, setOpen] = useState(false);
  const { title } = reviewPrompt(goal);
  const proposal = !!goal.suggested || goal.status === "start";
  const ink = proposal ? colors.accentForeground : colors.foreground;
  return <View testID="goal-review-card" style={{ margin: shortcut ? 0 : 8 }}>
    <Pressable accessibilityRole="button" accessibilityLabel={`${title} · ${goal.name}`} onPress={() => setOpen(true)}
      style={({ pressed }) => ({ flexDirection: "row", alignItems: "center", gap: 10, paddingHorizontal: 12, paddingVertical: 8, minHeight: 52,
        opacity: pressed ? 0.75 : 1, borderRadius: 9, borderWidth: 1, borderColor: proposal ? colors.accent : colors.border,
        backgroundColor: proposal ? colors.accent : colors.surface1 })}>
      <Icon name={proposal ? "Target" : "MessageCircleQuestion"} color={ink} size={18} />
      <View style={{ flex: 1, gap: 2 }}>
        <Text style={{ color: ink, fontSize: 14, fontWeight: "600" }}>{title}</Text>
        <Text numberOfLines={shortcut ? 1 : 2} style={{ color: ink, fontSize: 13 }}>{goal.name}</Text>
      </View>
      <Icon name="ChevronRight" color={ink} size={18} />
    </Pressable>
    {open ? <Modal open title={chat ? `${title} · ${chat}` : title} onOpenChange={setOpen}>
      <Modal.Content scrollable={false} contentContainerStyle={{ padding: 0, gap: 0 }}>
        {typeof children === "function" ? children(() => setOpen(false)) : children}
      </Modal.Content>
    </Modal> : null}
  </View>;
}

export function GoalView({ readLimits, goal, colors, busy = false, onSave, onAction, onReply, onAnswer, onHold, sheet, message, connections }: { readLimits?: LimitReader; onAnswer?(text: string): Promise<{ sent: boolean; message: string | null }>; onReply?(): Promise<void>; connections?: ReactNode; sheet?: boolean; message?: ReactNode; goal: Goal; colors: Colors; busy?: boolean; onSave(draft: GoalDraft): Promise<boolean>; onHold?(held: boolean): void; onAction(action: GoalAction): unknown }) {
  // The goal and version the person started to edit. Their text stays until it is saved or cancelled, also when a new goal follows.
  const shown = `${goal.id} ${goal.version}`, [editing, setEditing] = useState<string | null>(null), [asked, setAsked] = useState<string | null>(null);
  const questionKey = JSON.stringify([goal.owner, goal.id, goal.version, goal.now]);
  const [draft, setDraft] = useState<{ key: string; text: string } | null>(null);
  const [feedback, setFeedback] = useState<{ key: string; sent: boolean; message: string } | null>(null);
  const stopping = asked === goal.id, setStopping = (stop: boolean) => setAsked(stop ? goal.id : null); // A question about one goal never stops the next one.
  useEffect(() => () => onHold?.(false), []); // Closing the sheet also ends the editing.
  if (editing !== null) return <GoalSurface colors={colors} sheet={sheet}><GoalForm readLimits={readLimits} goal={goal} colors={colors} busy={busy} moved={shown !== editing} onCancel={() => { setEditing(null); if (shown === editing) onHold?.(false); }}
    onSave={async (draft) => { if (await onSave(draft)) setEditing(null); }} />{message}</GoalSurface>;
  const button = (label: string, action: GoalAction, icon?: string, main = false) =>
    <Action key={action} small colors={colors} label={label} icon={icon} disabled={busy} {...(main ? { selected: true } : {})} onPress={() => { setStopping(false); return onAction(action); }} />;
  const status = shownStatus(goal), waiting = goal.status === "start" || goal.status === "stopped", open = !waiting && goal.status !== "done";
  const ordinary = canReplyToGoal(goal);
  const completion = goal.status === "needs" && goal.button === "done" && !goal.suggested;
  const moved = !!draft && (draft.key !== questionKey || !ordinary);
  const text = draft?.text ?? "";
  const feedbackHere = feedback?.key === questionKey ? feedback : null;
  const canSend = !!text.trim() && text.length <= 4000 && !busy && !moved && !feedbackHere?.sent;
  const answer = async () => {
    if (!canSend || !onAnswer) return;
    const result = await onAnswer(text.trim());
    if (result.sent) setDraft(null);
    setFeedback({ ...result, key: questionKey, message: result.message || (result.sent ? "Reply sent." : "Couldn’t send your reply. Try again.") });
  };
  const composer = <View testID="goal-inline-reply" style={{ gap: 6 }}>
    {moved ? <Copy small colors={colors}>The question changed. Check your draft before answering again.</Copy> : null}
    {feedbackHere && !(feedbackHere.sent && message) ? <Text accessibilityLiveRegion="polite" style={{ fontSize: 14, color: feedbackHere.sent ? colors.foreground : colors.statusWarning }}>{feedbackHere.message}</Text> : null}
    {feedbackHere && onReply ? <View style={{ alignSelf: "flex-start" }}>
      <Action colors={colors} label="Open chat" icon="MessageCircle" disabled={busy} onPress={onReply} />
    </View> : null}
    {!feedbackHere?.sent ? <>
      <TextInput accessibilityLabel="Reply to lead" placeholder="Reply to the lead…" placeholderTextColor={colors.foregroundMuted}
        multiline editable={!busy && !moved} value={text}
        style={{ ...field(colors), minHeight: 58, maxHeight: 106, textAlignVertical: "top" }}
        onChangeText={(value) => {
          if (busy || moved) return;
          setDraft(value ? { key: questionKey, text: value } : null);
          setFeedback(null);
          onHold?.(!!value);
        }} />
      {text.length > 4000 ? <Copy small colors={colors}>Shorten your reply by {text.length - 4000} characters.</Copy> : null}
      <View style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
        {moved ? <Action colors={colors} label="Discard draft" disabled={busy} onPress={() => { setDraft(null); setFeedback(null); onHold?.(false); }} /> : <>
          <View style={{ flex: 1 }}><Copy small muted colors={colors}>Replies don’t change permissions.</Copy></View>
          <Pressable accessibilityRole="button" accessibilityLabel="Send reply" accessibilityState={{ disabled: !canSend }}
            disabled={!canSend} onPress={answer} style={({ pressed }) => ({
              flexDirection: "row", alignItems: "center", justifyContent: "center", gap: 7, borderRadius: 10,
              minHeight: Math.max(CONTROL_HEIGHT, 44), paddingHorizontal: 15, backgroundColor: colors.accent, opacity: !canSend ? 0.45 : pressed ? 0.75 : 1
            })}>
            <Icon name="Send" color={colors.accentForeground} size={16} />
            <Text style={{ color: colors.accentForeground, fontWeight: "600", fontSize: 14 }}>{busy ? "Sending…" : "Send reply"}</Text>
          </Pressable>
        </>}
      </View>
    </> : null}
  </View>;
  const decision = goal.suggested ? <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
    {button("Use new goal", "accept", "Check", true)}{button("Keep current", "keep")}
  </View> : goal.status === "start" ? <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
    {button("Start", "start", "Play", true)}{button("Not now", "decline")}
  </View> : goal.button === "worker" && !stopping ? <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
    {button("Resume worker", "resume-worker", "Play", true)}{button("Keep on hold", "hold-worker")}
  </View> : completion && !stopping ? <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
    {button("Close goal", "done", "Archive", true)}
    {onReply ? <Action small colors={colors} label="Message lead" disabled={busy} onPress={onReply} /> : null}
  </View> : ordinary && onAnswer && !stopping && !moved ? composer : ordinary && onReply && !stopping && !moved ? <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
    <Action small colors={colors} selected label="Reply in chat" icon="MessageCircle" disabled={busy} onPress={onReply} />
    {button("I replied", "answered")}
  </View> : null;
  const controls = <>
    <Copy colors={colors} muted small>{[goal.status === "done" || goal.status === "stopped" ? "No new work" : `Team may: ${may(goal)}`,
      goal.status === "done" || goal.status === "stopped" ? "" : limitText(goal),
      goal.started ? `${runsText(goal.runs)} under this goal since ${when(goal.started, false)}` : "", goal.verified ? `Last verified Fleet result ${goal.verified}` : "", goal.epic ?? ""].filter(Boolean).join(" · ")}</Copy>
    {ordinary && onAnswer && !draft && !stopping && !feedbackHere ? <View style={{ flexDirection: "row", gap: 8, flexWrap: "wrap" }}>
      {onReply ? <Action small colors={colors} label="Open chat" icon="MessageCircle" disabled={busy} onPress={onReply} /> : null}
      {button("Already replied", "answered")}
      <Copy small muted colors={colors}>“Already replied” clears the question without sending a message. It grants no permissions.</Copy>
    </View> : null}
    {stopping ? <View style={{ gap: 8 }}>
      <Copy colors={colors}>Stop this goal? Your approval ends and nothing new starts. Finished work stays.</Copy>
      <View style={{ flexDirection: "row", gap: 8 }}>{button("Stop goal", "stop", "CircleStop", true)}<Action small colors={colors} label="Keep going" onPress={() => setStopping(false)} /></View>
    </View> : <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
      {goal.status === "stopped" ? button(goal.started ? "Start again" : "Start", "start", "Play", true) : null}
      {goal.status === "paused" || goal.button === "resume" ? button("Resume", "resume", "Play", true) : null}
      {open && goal.status !== "paused" ? button("Pause", "pause", "Pause") : null}
      {open ? <Action small colors={colors} label="Stop" icon="CircleStop" onPress={() => setStopping(true)} /> : null}
    </View>}
    {goal.history.length ? <Disclosure small colors={colors} label={`History (${goal.history.length})`}>
      <View style={{ gap: 6 }}>{goal.history.map((row) => <Copy key={row.at + row.text} colors={colors} muted small>{`${when(row.at)} · ${row.text}`}</Copy>)}</View>
    </Disclosure> : null}
  </>;
  const question = !goal.suggested && status === "needs";
  return <GoalSurface sheet={sheet} colors={colors} actions={decision} replying={ordinary}>
    {message}
    <View testID="kontor-goal" style={{ gap: 10 }}>
    <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
      <GoalMark status={status} colors={colors} />
      <Text style={{ flex: 1, color: STATUS[status].ink(colors), fontSize: 13, fontWeight: "600" }}>{completion ? "Your decision on completion" : goalWord(goal)}</Text>
      {goal.button === "worker" || busy ? null : <IconButton label="Edit goal" icon="Pencil" colors={colors} onPress={() => { setStopping(false); setEditing(shown); onHold?.(true); }} />}
    </View>
    <View style={{ gap: 4 }}>
      <Text accessibilityRole="header" style={{ color: colors.foreground, fontSize: 17, lineHeight: 22, fontWeight: "600" }}>{goal.name}</Text>
      {question ? <View testID="goal-question" style={{ gap: 6, padding: 10, borderRadius: 8, borderWidth: 1, borderColor: colors.statusWarning }}>
        <Text style={{ color: colors.statusWarning, fontSize: 14, fontWeight: "600" }}>{reviewPrompt(goal).kind}</Text>
        <Copy colors={colors}>{goal.now}</Copy>
        {ordinary && onAnswer && goal.recommendation ? <View style={{ gap: 6, paddingTop: 8, marginTop: 3, borderTopWidth: 1, borderColor: colors.border }}>
          <Text style={{ fontSize: 14, color: colors.foreground, fontWeight: "600" }}>Lead’s recommendation</Text>
          <Copy colors={colors}>{goal.recommendation}</Copy>
          {!text && !feedbackHere?.sent ? <View style={{ alignSelf: "flex-start" }}>
            <Action colors={colors} label="Use suggestion" icon="Pencil" disabled={busy} onPress={() => {
              setDraft({ key: questionKey, text: goal.recommendation! });
              setFeedback(null);
              onHold?.(true);
            }} />
          </View> : null}
        </View> : null}
        {completion ? <Copy colors={colors}>Tap Close goal to record “Closed by you” and stop any outstanding orders. No check is recorded as passed. For verification or changes, ask the lead. A message leaves this decision open.</Copy> : null}
        {ordinary && !onAnswer ? <Copy small muted colors={colors}>{onReply
          ? "Already answered? “I replied” clears only this question. It grants no permissions."
          : "Reply in this chat. Changes to a goal require a separate proposal."}</Copy> : null}
      </View> : null}
      {status === "waiting" && !question ? <Copy colors={colors}>{goal.now}</Copy> : null}
      {status === "needs" && goal.waiting?.text && goal.waiting.text !== goal.now
        ? <Copy colors={colors} small muted>{goal.waiting.text}</Copy> : null}
      {connections}
      {moved ? composer : null}
      {!goal.suggested && !(ordinary && onAnswer) ? <Copy colors={colors}>{goal.result}</Copy> : null}
    </View>
    {goal.suggested ? <View testID="kontor-goal-change" style={{ gap: 10, padding: 10, borderRadius: 8, borderWidth: 1, borderColor: colors.statusWarning }}>
      <Text style={{ color: colors.statusWarning, fontSize: 14, fontWeight: "600" }}>Proposed change</Text>
      {goal.suggested.why ? <Copy colors={colors}>{goal.suggested.why}</Copy> : null}
      {changes(goal, goal.suggested.draft).map((row) => <View key={row.label} style={{ gap: 4 }}>
        <Copy colors={colors} muted small>{row.label}</Copy>
        <Copy colors={colors}>{row.after}</Copy>
      </View>)}
      <Copy colors={colors} muted small>{`If accepted: ${may(goal.suggested.draft)} · ${limitText(goal.suggested.draft)}`}</Copy>
      <Disclosure colors={colors} label="Compare with current goal" small>
        <View style={{ gap: 6 }}>
          <Copy colors={colors}>{goal.name}</Copy>
          <Copy colors={colors}>{goal.result}</Copy>
          <Copy colors={colors} muted small>{`${may(goal)} · ${limitText(goal)}`}</Copy>
        </View>
      </Disclosure>
    </View> : null}
    {!question && status !== "waiting" ? <Copy colors={colors}>{goal.now}</Copy> : null}
    {ordinary && onAnswer ? <Disclosure colors={colors} label="Goal details">
      <View style={{ gap: 10 }}>
        <Copy colors={colors}>{goal.result}</Copy>
        {controls}
      </View>
    </Disclosure> : controls}
    </View>
  </GoalSurface>;
}

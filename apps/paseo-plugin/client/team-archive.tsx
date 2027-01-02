import { useEffect, useRef, useState } from "react";
import { ActivityIndicator, Pressable, Text, View, useWindowDimensions } from "react-native";
import { Icon, Modal, ScrollView } from "@getpaseo/plugin/client/react-native";
import { TEAM_ARCHIVE_LIMIT, selectable, type ArchiveResult, type SeatInfo, type SeatRef, type TeamRun } from "../shared/team-runs";
import { seatNames, seatState, states, tint } from "./team-seats";
import { readableInk, textPrimary } from "./session-status-ink";
import type { Colors } from "./page-controls";

export type TeamActions = {
  inspect(seat: SeatRef): Promise<SeatInfo>;
  archive(seat: SeatRef): Promise<ArchiveResult>;
  archiveBatch(seats: SeatRef[]): Promise<(ArchiveResult & { agentId: string })[]>;
  refresh(): Promise<unknown>;
};
export type Selection = { runs: TeamRun[]; ids: string[]; single?: boolean };
export function closedSeats(runs: TeamRun[]) {
  return runs.flatMap(r => r.slots.flatMap(s => s.state === "closed" && selectable(r, s) ? [s.agentId!] : []));
}

const row = { flexDirection: "row", alignItems: "center", gap: 8, flexWrap: "wrap" } as const;
const hit = { minHeight: 44, minWidth: 44, justifyContent: "center", alignItems: "center", borderRadius: 10 } as const;
const sessions = (count: number) => count + (count === 1 ? " session" : " sessions");

export function TeamArchive({ selection, actions, colors: c, close }: {
  selection: Selection; actions: TeamActions; colors: Colors; close(): void;
}) {
  // Freeze both labels and references. Polling must never substitute an assignment or renumber QA seats mid-review.
  const { width, fontScale } = useWindowDimensions();
  const [available, measure] = useState(width - 56);
  const [ids, choose] = useState(selection.ids);
  const [review, setReview] = useState(!!selection.single);
  const [results, setResults] = useState<Map<string, ArchiveResult>>();
  const [done, finish] = useState(false);
  const mounted = useRef(true), sending = useRef(false);
  useEffect(() => { mounted.current = true; return () => { mounted.current = false; }; }, []);
  const { runs } = selection;
  const closed = closedSeats(runs);
  const references = runs.flatMap(run => run.slots.flatMap(slot => {
    const ref = selectable(run, slot);
    return ref && ids.includes(ref.agentId) ? [ref] : [];
  }));
  const selected = [...new Map(references.map(seat => [seat.agentId, seat])).values()];
  const count = selected.length;
  const archived = [...results?.values() ?? []].filter(r => r.outcome === "archived").length;
  const stop = useRef(false);
  const [stopping, setStopping] = useState(false);
  const send = async () => {
    if (sending.current || !count) return;
    sending.current = true;
    const outcomes = new Map<string, ArchiveResult>();
    setResults(new Map());
    for (let start = 0; start < count; start += TEAM_ARCHIVE_LIMIT) {
      if (!mounted.current) return;
      const batch = selected.slice(start, start + TEAM_ARCHIVE_LIMIT);
      const uncertain = { outcome: "uncertain" as const, message: "Check Sessions before retrying." };
      if (stop.current) {
        for (const { agentId } of batch) outcomes.set(agentId, { outcome: "skipped", message: "Stopped before this batch." });
      } else {
        try {
          if (count === 1) outcomes.set(batch[0]!.agentId, await actions.archive(batch[0]!));
          else {
            const reply = await actions.archiveBatch(batch);
            for (const { agentId } of batch) {
              const matches = reply.filter(row => row.agentId === agentId);
              outcomes.set(agentId, matches.length === 1 ? matches[0]! : uncertain);
            }
          }
        } catch {
          for (const { agentId } of batch) outcomes.set(agentId, uncertain);
          stop.current = true;
        }
      }
      if (mounted.current) setResults(new Map(outcomes));
    }
    if (mounted.current) {
      finish(true);
      void actions.refresh().catch(() => {});
    }
  };
  const accent = readableInk(textPrimary(c), c, 5.5);
  const text = (value: string, bold = false, color = c.foreground, size = 14) =>
    <Text style={{ flexShrink: 1, fontSize: size, color: readableInk(color, c, 4.5), fontWeight: bold ? "600" : "400" }}>{value}</Text>;
  const button = (id: string, label: string, press: () => void, disabled = false) =>
    <Pressable testID={id} accessibilityRole="button" disabled={disabled} accessibilityState={{ disabled }}
      onPress={press} style={({ pressed }) => ({ ...hit, backgroundColor: pressed ? c.surface2 : "transparent", paddingHorizontal: 6 })}>
      {text(label, true, disabled ? c.foregroundMuted : accent, 14)}
    </Pressable>;
  const toggle = (group: string[]) => choose(prev => group.every(id => prev.includes(id))
    ? prev.filter(id => !group.includes(id)) : [...new Set([...prev, ...group])]);
  const title = done ? "Archive results" : results ? "Archiving…" : review ? "Review archive" : "Archive sessions";
  const primary = done ? "Done" : results ? results.size + " of " + count : !count ? "Select sessions"
    : (review ? "Archive " : "Review ") + sessions(count);
  const action = <Pressable accessibilityRole="button" testID="archive-primary" disabled={!count || !!results && !done}
        onPress={done ? close : review ? send : () => setReview(true)}
        style={({ pressed }) => ({ ...hit, flexGrow: 1, paddingHorizontal: 10, backgroundColor: !count ? c.surface2 : pressed ? "#125738" : "#18734c" })}>
        <Text accessibilityLiveRegion="polite" style={{ fontSize: 16, fontWeight: "600", color: count ? "#fff" : c.foreground }}>{primary}</Text>
      </Pressable>;
  const warning = selected.some(s => s.state === "blocked") &&
    text("Blocked sessions may still need follow-up. Check their chats before archiving.", true, c.statusWarning);
  const notice = text("History and files stay available. The lead stays open. You can’t undo this here.", false, c.foregroundMuted);
  const childNotice = text("Paseo may also archive a child created after the final check.", false, c.foregroundMuted, 13);
  if (selection.single) {
    const seat = selected[0]!;
    const run = runs.find(r => r.id === seat.run)!;
    const label = seatNames(run, run.slots.find(s => s.agentId === seat.agentId)!).label;
    const result = results?.get(seat.agentId);
    return <Modal title={results ? title : "Archive session?"} open onOpenChange={open => { if (!open && (!sending.current || done)) close(); }}>
      <Modal.Content contentContainerStyle={{ gap: 12, padding: 16 }}>
        {text(label + " · " + run.ticket + " · " + states[seat.state], true, c.foreground, 16)}
        {!results && warning}
        {!results && notice}
        {!results && childNotice}
        {result && text(result.outcome === "archived" ? result.message :
          (result.outcome === "skipped" ? "Skipped. " : "Unconfirmed. ") + result.message)}
        <View style={row}>
          {!results && button("archive-cancel", "Cancel", close)}
          {action}
        </View>
      </Modal.Content>
    </Modal>;
  }
  return <View testID="team-archive" style={{ flex: 1, minHeight: 0, backgroundColor: c.surface1 }}>
    <View style={{ ...row, padding: 12, borderBottomWidth: 1, borderColor: c.border }}>
      <Icon name="Archive" size={20} color={accent} />
      <View style={{ flex: 1, gap: 3 }} accessibilityLiveRegion="polite">
        {text(title, true, c.foreground, 20)}
        {text(done ? archived + " archived · " + (count - archived) + " to check" : results ? sessions(count) : "Teams in this lead chat", false, c.foregroundMuted, 13)}
      </View>
      {!results && button("archive-cancel", "Cancel", close)}
    </View>
    <ScrollView key={title} style={{ flex: 1 }} contentContainerStyle={{ gap: 12, padding: 14 }}>
      {review && !results && warning}
      {review && !results && notice}
      {!review && <View style={row}>
        {button("archive-closed", "Select closed (" + closed.length + ")", () => choose(prev => [...new Set([...prev, ...closed])]), !closed.length)}
        {button("archive-clear", "Clear", () => choose([]), !ids.length)}
      </View>}
      {results && !done && <View testID="archive-progress" style={row}>
        <ActivityIndicator size="small" color={accent} />
        {text(stopping ? "Finishing the current batch…" : "Checking and archiving sessions…")}
      </View>}
      {done && archived === count && text("All selected sessions were archived.", true, accent)}
      {runs.map(run => {
        const group = closedSeats([run]);
        const slots = run.slots.filter(s => {
          if (!review) return true;
          if (!s.agentId || !ids.includes(s.agentId)) return false;
          const result = results?.get(s.agentId);
          return !results || !!result && (result.outcome !== "archived" || result.runtimeWarning);
        });
        if (!slots.length) return null;
        const capacity = Math.max(1, Math.floor((available + 6) / (74 * fontScale + 6)));
        const columns = Math.ceil(slots.length / Math.ceil(slots.length / capacity));
        const cell = Math.floor((available + 6) / columns) - 7;
        const other = slots.filter(s => s.state !== "closed" || !selectable(run, s));
        return <View key={run.id} style={{ backgroundColor: c.surface2, padding: 12, gap: 8, borderRadius: 13, borderWidth: 1, borderColor: c.border }}>
          <View style={{ ...row, justifyContent: "space-between" }}>
            {text(run.ticket, true, c.foreground, 16)}
            {!review && !!group.length && button("closed-" + run.id,
              (group.every(id => ids.includes(id)) ? "Deselect" : "Select closed") + " (" + group.length + ")", () => toggle(group))}
          </View>
          {!!run.title && run.title !== run.ticket && text(run.title, false, c.foregroundMuted, 13)}
          <View onLayout={e => measure(e.nativeEvent.layout.width)} style={{ ...row, gap: 6 }}>
            {slots.map(slot => {
              const ref = selectable(run, slot), active = !!ref && ids.includes(ref.agentId);
              const label = seatNames(run, slot).label, state = states[seatState(run, slot)];
              const result = slot.agentId && results?.get(slot.agentId);
              if (review) return <View key={slot.id} style={{ width: "100%", gap: 3 }}>
                {text(label + " · " + state, true)}
                {result && text(result.outcome === "archived" ? result.message :
                  (result.outcome === "skipped" ? "Skipped. " : "Unconfirmed. ") + result.message, false,
                  result.outcome === "archived" ? accent : c.statusWarning)}
              </View>;
              return <Pressable key={slot.id} testID={"select-" + run.id + "-" + slot.id} disabled={!ref}
                accessibilityRole="checkbox" accessibilityLabel={[run.ticket, label, state].join(", ")}
                aria-checked={active} accessibilityState={{ checked: active, disabled: !ref }}
                onPress={() => ref && toggle([ref.agentId])}
                style={{ ...hit, flexDirection: "row", gap: 5, flexGrow: 1, flexBasis: cell, paddingHorizontal: 4, borderWidth: 1,
                  borderColor: active ? accent : c.border, backgroundColor: active ? tint(accent, c) : c.surface1 }}>
                <Icon name={!ref ? "Lock" : active ? "SquareCheck" : "Square"} size={16} color={active ? accent : c.foregroundMuted} />
                {text(label, true, active ? accent : ref ? c.foreground : c.foregroundMuted, 13)}
              </Pressable>;
            })}
          </View>
          {!review && !!other.length && text(other.map(s => seatNames(run, s).label + " · " + states[seatState(run, s)]
            + (selectable(run, s) ? "" : " (protected)")).join("   "), false, c.foregroundMuted, 13)}
        </View>;
      })}
      {!review && text("Only closed sessions are selected automatically. Changed or busy sessions are skipped.", false, c.foregroundMuted)}
      {review && !results && childNotice}
    </ScrollView>
    <View style={{ ...row, padding: 14, borderTopWidth: 1, borderColor: c.border }}>
      {review && !results && button("archive-back", "Back", () => setReview(false))}
      {results && !done && !stopping && count - results.size > TEAM_ARCHIVE_LIMIT &&
        button("archive-stop", "Stop after this batch", () => { stop.current = true; setStopping(true); })}
      {action}
    </View>
  </View>;
}

import { useRef, useState, type ReactNode } from "react";
import { Pressable, Text, View, useWindowDimensions, type ScrollView as NativeScroll } from "react-native";
import { Icon, ScrollView } from "@getpaseo/plugin/client/react-native";
import type { TeamRun, TeamSnapshot } from "../shared/team-runs";
import { readableInk, textPrimary } from "./session-status-ink";
import { TeamArchive, closedSeats, type Selection, type TeamActions } from "./team-archive";
import { TeamSeats, StateBadge, states, tint } from "./team-seats";
import { CONTROL_HEIGHT, type Colors } from "./page-controls";

const filters = { all: "All", needs: "Needs you", working: "Working", done: "Done" };
type Filter = keyof typeof filters;
export const runState = (run: TeamRun) => run.decision ? "needs" :
  run.slots.length && run.slots.every(s => s.state === "done") ? "done" :
  run.slots.some(s => s.state === "working") ? "working" :
  run.slots.some(s => s.state === "blocked" || s.state === "permission") ? "blocked" :
  run.slots.some(s => s.state === "unknown") ? "unknown" :
  run.slots.length && run.slots.every(s => s.state === "closed") ? "closed" : "idle";
export function teamChip(snapshot: TeamSnapshot) {
  const count = (key: string) => snapshot.runs.filter(r => runState(r) === key).length;
  const needs = count("needs"), active = count("working"), done = count("done");
  const related = [...(snapshot.ungrouped ?? []), ...(snapshot.backgroundSessions ?? [])];
  const sessions = [...snapshot.runs.flatMap(r => r.slots), ...related];
  const permissions = sessions.filter(s => s.state === "permission").length;
  const blocked = snapshot.runs.filter(r => r.slots.some(s => s.state === "blocked")).length;
  const otherErrors = related.filter(s => s.state === "blocked").length;
  return ["Teams " + snapshot.runs.length,
    permissions && permissions + (permissions === 1 ? " permission" : " permissions"),
    needs && needs + " need" + (needs === 1 ? "s" : "") + " you",
    blocked && blocked + " blocked", otherErrors && otherErrors + " other blocked",
    active && active + " working", count("unknown") && count("unknown") + " partial",
    done && done + " done", related.length && related.length + " other"].filter(Boolean).join(" · ");
}
export type TeamMemory = {
  focusedSeat?: string; filter: Filter; selected?: string; screen: "list" | "roster" | "decision"; y: number; detailY: number;
  draft?: { runId: string; key: string; text: string }; attempted?: Set<string>; feedback?: string;
};
export function createTeamMemory(): TeamMemory { return { filter: "all", screen: "list", y: 0, detailY: 0 }; }
type Props = {
  colors: Colors; snapshot: TeamSnapshot | null; error?: string; close(): void; memory: TeamMemory;
  actions?: TeamActions;
  onOpen(agentId: string): Promise<string | null>;
  onReply(run: TeamRun, text: string): Promise<{ sent: boolean; message: string | null }>;
};
const row = { flexDirection: "row", alignItems: "center", gap: 8 } as const;
const grow = { flex: 1, minWidth: 0 } as const;
const touchHeight = Math.max(CONTROL_HEIGHT, 44);
const hit = { minWidth: 44, minHeight: touchHeight, alignItems: "center", justifyContent: "center" } as const;
export function TeamsView({ colors: c, snapshot, error, memory: m, actions, close, onOpen, onReply }: Props) {
  const { width, fontScale } = useWindowDimensions();
  const [size, resize] = useState(width), [more, showMore] = useState(false);
  const [, redraw] = useState(0), [busy, setBusy] = useState(false);
  const [selection, select] = useState<Selection>();
  // Keep the original press target mounted through release. Otherwise touch
  // browsers send the follow-up click to the checkbox now under the finger.
  const held = useRef<Selection | null>(null);
  const releaseHold = () => {
    const pending = held.current;
    held.current = null;
    if (pending) setTimeout(() => select(pending), 50);
  };
  const list = useRef<NativeScroll>(null), detail = useRef<NativeScroll>(null);
  const update = (patch: Partial<TeamMemory>) => {
    if (patch.screen) m.focusedSeat = undefined;
    Object.assign(m, patch);
    redraw(n => n + 1);
  };
  const wide = size >= 760, narrow = size / fontScale < 370;
  const runs = snapshot?.runs ?? [], shown = runs.filter(r => m.filter === "all" || runState(r) === m.filter);
  const specialistCount = runs.reduce((n, r) => n + r.slots.filter(s => s.agentId).length, 0);
  const selected = runs.find(r => r.id === m.selected) ?? (wide ? shown[0] : undefined);
  const showList = wide || !selected || m.screen === "list";
  const showDecision = m.screen === "decision" && !!selected?.decision;
  const border = { borderBottomWidth: 1, borderColor: c.border };
  const txt = (text: ReactNode, color = c.foreground, size = 15, bold = false) =>
    <Text style={{ fontSize: size, fontWeight: bold ? "600" : "400", color: readableInk(color, c, 4.5), flexShrink: 1 }}>{text}</Text>;
  const icon = (name: string, color = c.foreground, size = 17) => <Icon name={name} color={color} size={size} />;
  const badge = (state: keyof typeof states) => <StateBadge colors={c} state={state} />;
  const control = (id: string, label: string, name: string, press: () => void) =>
    <Pressable testID={id} accessibilityRole="button" accessibilityLabel={label} onPress={press} style={hit}>
      <View style={{ ...hit, minHeight: 32, minWidth: 32, borderRadius: 18, backgroundColor: c.surface2 }}>{icon(name)}</View>
    </Pressable>;
  const button = (id: string, label: string, press: () => void, disabled = false) =>
    <Pressable testID={id} accessibilityRole="button" disabled={disabled} accessibilityState={{ disabled }} onPress={press}
      style={{ ...hit, backgroundColor: disabled ? c.surface2 : id === "review" ? "#ffc572" : "#18734c", borderRadius: 12, padding: 10 }}>
      <Text style={{ fontSize: 16, fontWeight: "600", color: disabled ? readableInk(c.foregroundMuted, c, 4.5) : id === "review" ? "#392409" : "#fff" }}>{label}</Text></Pressable>;
  const pick = (r: TeamRun, decision = false) => {
    update({ selected: r.id, screen: decision ? "decision" : "roster", detailY: 0, feedback: undefined });
    detail.current?.scrollTo({ y: 0, animated: false });
  };
  const open = async (id: string) => {
    if (busy) return;
    setBusy(true);
    try { const problem = await onOpen(id); if (problem) update({ feedback: problem }); }
    catch { update({ feedback: "Couldn’t confirm this chat. Refresh Teams or open it in Paseo." }); }
    finally { setBusy(false); }
  };
  const seats = (run: TeamRun, pane: "list" | "roster") =>
    <TeamSeats run={run} colors={c} pane={pane} focused={m.focusedSeat} busy={busy}
      actions={actions} releaseHold={releaseHold} select={(slot, single) => {
        const pending = { runs, ids: [slot.agentId!], single };
        if (single) select(pending);
        else held.current = pending;
      }}
      onFocusSeat={focusedSeat => update({ focusedSeat })} onOpen={open} />;
  const repeated = (r: TeamRun) => runs.some(other => r.id !== other.id && r.ticket === other.ticket);
  const keyLine = (r: TeamRun) => [r.title && r.title !== r.ticket && r.ticket, r.template, repeated(r) && new Date(r.started).toLocaleTimeString(),
    repeated(r) && r.id.slice(0, 6)].filter(Boolean).join("  ·  ");
  const card = (r: TeamRun) => {
    const state = runState(r), listed = r.slots.filter(s => s.agentId).length;
    const fullTitle = narrow || (r.title && r.title !== r.ticket);
    return <View key={r.id} style={{ ...border, paddingHorizontal: 16, paddingVertical: 7, gap: 2,
      backgroundColor: wide && selected === r ? c.surface2 : c.surface1 }}>
      <Pressable testID={"team-" + r.id} accessibilityRole="button" accessibilityLabel={[(r.title || r.ticket), keyLine(r), states[state], r.id].join(", ")}
        onLongPress={actions && !busy && closedSeats([r]).length ? () => { held.current = { runs, ids: closedSeats([r]) }; } : undefined}
        onPressOut={releaseHold}
        onPress={() => pick(r)} style={{ ...row, minHeight: Math.max(touchHeight, 46), gap: 10 }}>
        <View style={{ ...hit, minHeight: 34, minWidth: 34, borderRadius: 10, backgroundColor: tint(textPrimary(c), c) }}>
          {icon(state === "needs" ? "ShieldCheck" : "Layers", textPrimary(c), 18)}</View>
        <View style={{ ...grow, gap: 2 }}>
          {txt(r.title || r.ticket, c.foreground, 17, true)}
          <View style={{ ...row, flexWrap: "wrap", justifyContent: "space-between", gap: 4 }}>
            {txt(keyLine(r), c.foregroundMuted, 13)}
            {fullTitle && badge(state)}
          </View>
        </View>
        {!fullTitle && badge(state)}
      </Pressable>
      {seats(r, "list")}
      {listed < r.slots.length && txt(listed + " of " + r.slots.length + " listed · " + (r.slots.length - listed) + " unknown", c.foregroundMuted, 13)}
      {r.decision ? <Pressable accessibilityRole="button" testID={"alert-" + r.id} onPress={() => pick(r, true)}
        style={{ ...row, minHeight: touchHeight, justifyContent: "space-between" }}>
        {txt(r.decision.question, c.statusWarning, 15, true)}{icon("ChevronRight", c.statusWarning)}</Pressable> :
        state === "blocked" && txt(r.slots.find(s => s.state === "blocked" || s.state === "permission")?.detail, c.foregroundMuted, 14)}
    </View>;
  };
  function decision(r: TeamRun) {
    const d = r.decision!;
    const key = JSON.stringify([r.id, r.revision, d.goalId, d.version, d.question]);
    const chosen = m.draft?.key === key ? m.draft.text : null;
    const uncertain = m.attempted?.has(key);
    const send = async () => {
      if (!chosen || busy || m.attempted?.has(key)) return;
      update({ attempted: (m.attempted ?? new Set<string>()).add(key) }); setBusy(true);
      try {
        const result = await onReply(r, chosen);
        if (result.sent) update({ draft: undefined, feedback: result.message || "Direction sent.", screen: "list", selected: undefined });
        else update({ feedback: result.message || "Check the lead chat before replying again." });
      } catch { update({ feedback: "Delivery uncertain. Check the lead chat and queue." }); }
      finally { setBusy(false); }
    };
    return <>
      {txt(r.ticket + "  ·  " + (r.title || r.template), c.foregroundMuted, 14)}
      {txt(d.question, c.foreground, 23, true)}
      {txt(d.kind + " decision  ·  " + d.slot, c.statusWarning, 15, true)}
      {m.draft && !chosen && <View>{txt("Another decision has a saved draft.")}
        {button("clear-other", "Discard other draft", () => update({ draft: undefined }))}</View>}
      {txt(d.why)}{txt("Recommended — " + d.options[d.recommended]?.label + ". " + d.reason)}
      {d.options.map((option, i) => <Pressable testID={"option-" + i} key={option.label} accessibilityRole="radio" aria-checked={chosen === option.label}
        accessibilityState={{ checked: chosen === option.label }} disabled={busy || uncertain || !!m.draft && !chosen}
        onPress={() => update({ draft: { runId: r.id, key, text: option.label } })}
        style={{ ...row, minHeight: touchHeight, alignItems: "flex-start", gap: 10, padding: 14, borderRadius: 13,
          borderWidth: 1, borderColor: chosen === option.label ? c.statusSuccess : c.border, backgroundColor: c.surface2 }}>
        {icon(chosen === option.label ? "CircleDot" : "Circle", chosen === option.label ? c.statusSuccess : c.foregroundMuted, 19)}
        <View style={{ ...grow, gap: 6 }}>{txt(option.label, c.foreground, 16, true)}{txt(option.consequence, c.foregroundMuted, 15)}</View>
      </Pressable>)}
      {button("confirm", busy ? "Sending…" : uncertain ? "Check lead chat" : "Confirm direction", send, !chosen || busy || uncertain)}
      {txt("Replies give direction only. Permissions stay unchanged.", c.foregroundMuted, 13)}
    </>;
  }
  const roster = (r: TeamRun) => <>
    {txt(keyLine(r), c.foregroundMuted, 14)}
    {txt(r.title || r.ticket, c.foreground, 22, true)}
    {txt(r.slots.filter(s => s.state === "done").length + " of " + r.slots.length + " specialists done", c.foregroundMuted)}
    {r.decision && <View style={{ borderRadius: 14, padding: 14, gap: 12, borderWidth: 1, borderColor: c.statusWarning }}>
      {txt(r.decision.kind + " decision", c.statusWarning, 16, true)}
      {txt(r.decision.question + " " + r.decision.why)}
      {button("review", "Review options  →", () => pick(r, true))}
    </View>}
    {txt("Specialists", c.foreground, 17, true)}
    {seats(r, "roster")}
  </>;
  const changed = m.draft && !runs.some(r => r.decision && m.draft!.key === JSON.stringify([r.id,r.revision,r.decision.goalId,r.decision.version,r.decision.question]));
  const archive = actions && selection && <TeamArchive colors={c} selection={selection} actions={actions} close={() => select(undefined)} />;
  if (archive && !selection?.single) return archive;
  return <View testID="teams" onLayout={e => resize(e.nativeEvent.layout.width)} style={{ flex: 1, minHeight: 0, backgroundColor: c.surface1 }}>
    <View style={{ ...row, ...border, padding: 10, gap: 2 }}>
      {(!showList || showDecision) && control("back", "Back", "ChevronLeft", () => update({ screen: showDecision ? "roster" : "list", detailY: 0 }))}
      <View style={{ ...grow, paddingHorizontal: 6, gap: 3 }}>
        {txt(showDecision ? "Decision" : showList ? "Teams" : selected!.template, c.foreground, 21, true)}
        {showList && snapshot && txt(runs.length + (runs.length === 1 ? " team" : " teams") + " · " + specialistCount + (specialistCount === 1 ? " specialist" : " specialists"), c.foregroundMuted, 13)}
      </View>
      {actions && showList && !showDecision && !busy && runs.some(r => r.slots.some(s => s.stamp)) &&
        control("archive-many", "Archive sessions", "Archive", () => select({ runs, ids: [] }))}
      {control("info", "About Teams", "Info", () => showMore(!more))}
      {control("close", "Close Teams", "X", () => { m.focusedSeat = undefined; close(); })}
    </View>
    {more && <View style={{ padding: 12 }}>{txt("Teams group specialists by ticket under this lead. Idle and missing specialists do not count as done. Permission requests stay in Paseo. Use Archive to select sessions. Hold a seat to select it or hold a team to select its closed sessions.", c.foregroundMuted, 14)}</View>}
    {m.feedback && snapshot && <View accessibilityLiveRegion="polite" style={{ padding: 10 }}>{txt(m.feedback)}</View>}
    {changed && snapshot && <View style={{ ...row, padding: 10 }}>{txt("Question changed. Draft: " + m.draft?.text)}
      {button("discard", "Discard draft", () => update({ draft: undefined }))}</View>}
    {!snapshot ? <View style={{ padding: 16 }}>{txt(error || "Loading teams…")}</View> :
    <View style={{ ...grow, flexDirection: "row" }}>
      {showList && <View style={{ ...grow, borderRightWidth: wide ? 1 : 0, borderColor: c.border }}>
        <View style={{ ...row, ...border, paddingHorizontal: 10, gap: 2, flexWrap: "wrap", justifyContent: "space-between" }}>
          {(Object.keys(filters) as Filter[]).map(f => <Pressable accessibilityRole="tab" aria-selected={f === m.filter} accessibilityState={{ selected: f === m.filter }} testID={"filter-" + f}
            key={f} onPress={() => { update({ filter: f, screen: "list", selected: undefined, y: 0, detailY: 0 }); list.current?.scrollTo({ y: 0 }); }}
            style={{ ...hit, paddingHorizontal: 3, borderBottomWidth: 2, borderColor: f === m.filter ? c.statusSuccess : "transparent" }}>
            {txt(filters[f] + " " + runs.filter(r => f === "all" || runState(r) === f).length, f === m.filter ? c.foreground : c.foregroundMuted, narrow ? 12 : 14, true)}
          </Pressable>)}
        </View>
        <ScrollView ref={list} testID="list" onLayout={() => list.current?.scrollTo({ y: m.y, animated: false })}
          onScroll={e => { if (list.current && e.target === e.currentTarget) m.y = e.nativeEvent.contentOffset.y; }} scrollEventThrottle={16} style={grow}>
          {shown.map(card)}
          {!shown.length && <View style={{ padding: 16 }}>{txt(runs.length ? "No teams match this filter." : "No team runs yet.", c.foregroundMuted)}</View>}
          {m.filter === "all" && [
            { title: "Other subagents", items: snapshot.ungrouped },
            { title: "Background sessions", items: snapshot.backgroundSessions ?? [] },
          ].map(({ title, items }) => items.length > 0 && <View key={title} style={{ padding: 16, gap: 8 }}>
            {txt(title + " · " + items.length, c.foreground, 16, true)}
            {items.map(item => <Pressable key={item.agentId} accessibilityRole="button" disabled={busy} onPress={() => open(item.agentId)}
              style={{ ...row, ...border, minHeight: Math.max(touchHeight, 48) }}>
              <View style={grow}>{txt(item.title)}</View>
              {item.state && badge(item.state)}{icon("ChevronRight")}
            </Pressable>)}
          </View>)}
        </ScrollView>
      </View>}
      {selected && (!showList || wide) && <ScrollView ref={detail} testID="detail" key={selected.id + showDecision}
        onLayout={() => detail.current?.scrollTo({ y: m.detailY, animated: false })} onScroll={e => { if (detail.current && e.target === e.currentTarget) m.detailY = e.nativeEvent.contentOffset.y; }}
        scrollEventThrottle={16} style={grow} contentContainerStyle={{ padding: 16, gap: 14, paddingBottom: 32 }}>
        {showDecision ? decision(selected) : roster(selected)}
      </ScrollView>}
    </View>}
    {archive}
  </View>;
}

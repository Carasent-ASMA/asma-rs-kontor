import { useRef, useState, type ReactNode } from "react";
import { Pressable, ScrollView, Text, View } from "react-native-web";
import { GoalForm, GoalMark, GoalSurface, GoalReviewCard, GoalView, goalActionLabel, shownStatus } from "../../../paseo-plugin/client/goal-view";
import type { Goal, GoalAction, GoalDraft } from "../../../paseo-plugin/shared/goal";
import { GOAL_STATES, goalIn, type GoalState } from "../fixtures/goal";
import { logHostEvent } from "./event-log";
import { PluginPopover } from "./plugin-popover";
import { Icon } from "./sdk-react-native";
import { shellColors, themeName } from "./theme";

const params = new URLSearchParams(globalThis.location?.search ?? "");
const first = <T extends string>(name: string, options: readonly { id: T }[], fallback: T): T => options.find(({ id }) => id === params.get(name))?.id ?? fallback;
const accentBorder = themeName === "light" ? "#ececf1" : "#2F3534";

/** Paseo's chat screen, redrawn after 0.22.4 with fictional content. The goal itself is the plugin's own component. */
export function GoalDemo({ compact }: { compact: boolean }) {
  const colors = shellColors();
  const [state, setState] = useState<GoalState>(() => first("goal", GOAL_STATES, "working"));
  const [goal, setGoal] = useState<Goal | null>(() => goalIn(state));
  const [open, setOpen] = useState(() => params.get("open") === "1");
  const chip = useRef<HTMLElement | null>(null);
  /** The tap's own history line, on top. */
  const next = (now: Goal, status: Goal["status"], sentence: string, history: string): Goal =>
    ({ ...now, status, version: now.version + 1, suggested: null, button: null, now: sentence, started: now.started ?? new Date().toISOString(), history: [{ at: new Date().toISOString(), text: history }, ...now.history] });
  const act = (action: GoalAction) => {
    logHostEvent("goal", action);
    setGoal((now) => {
      if (!now) return now;
      if (action === "accept") return { ...next(now, "working", "The lead continues with the new goal.", "You accepted the lead's change."), ...now.suggested!.draft };
      if (action === "keep") return next(now, "working", "The lead continues with the current goal.", "You kept the current goal.");
      if (action === "start") return next(now, "working", "The lead plans the work and hires the team.", "You started the goal.");
      if (action === "done") return { ...next(now, "done", "You closed this goal without independent proof.", "You closed the goal."), proven: false };
      if (action === "answered") return next(now, "checking", now.waiting?.text ?? "Question answered. The lead is checking.", "Question cleared. Goal permissions unchanged.");
      if (action === "pause") return next(now, "paused", "Nothing new starts until you resume.", "You paused the goal.");
      if (action === "resume" && now.waiting) return next(now, "checking", goalIn("waiting")!.now, "You resumed the goal.");
      if (action === "resume") return next(now, "working", "The lead continues.", "You resumed the goal.");
      if (action === "stop") return next(now, "stopped", "You stopped this goal. Nothing new starts.", "You stopped the goal.");
      return null; // Not now: the suggestion goes away.
    });
    setOpen(false);
  };
  const save = (draft: GoalDraft) => {
    logHostEvent("goal", "saved");
    setGoal((now) => now ? { ...next(now, now.status, now.now, "You changed the goal."), ...draft } : next({ ...goalIn("start")!, ...draft }, "working", "The lead plans the work and hires the team.", "You started the goal."));
  };
  const view = (sheet = false) => goal ? <GoalView sheet={sheet} goal={goal} colors={colors} onAction={act} onAnswer={async () => { act("answered"); return { sent: true, message: null }; }} onReply={async () => setOpen(false)} onSave={async (draft) => { save(draft); return true; }} />
    : <GoalSurface sheet={sheet} colors={colors}><GoalForm colors={colors} starts onSave={save} onCancel={() => setOpen(false)} /></GoalSurface>;
  // Paseo cuts a long label at its end, so the status comes first and the name gives way.
  const label = goal ? `${goalActionLabel(goal)} · ${goal.name}` : "Goal";
  const pickState = (next: GoalState) => { setState(next); setGoal(goalIn(next)); setOpen(false); };
  const states = <ScrollView horizontal showsHorizontalScrollIndicator={false} accessibilityLabel="state" contentContainerStyle={{ gap: 6, paddingHorizontal: 8 }}>
    {GOAL_STATES.map((option) => <Pressable key={option.id} accessibilityRole="button" accessibilityState={{ selected: option.id === state }} testID={`goal-state-${option.id}`} onPress={() => pickState(option.id)}
      style={{ minHeight: 28, justifyContent: "center", paddingHorizontal: 8, borderRadius: 6, borderWidth: 1, borderColor: option.id === state ? colors.accent : colors.border, backgroundColor: option.id === state ? colors.surface2 : colors.surface0 }}>
      <Text style={{ color: colors.foreground, fontSize: 11 }}>{option.label}</Text>
    </Pressable>)}
  </ScrollView>;
  const icon = (name: string, accessibility: string, child?: ReactNode) => <Pressable accessibilityRole="button" accessibilityLabel={accessibility}
    style={{ width: 40, height: 40, alignItems: "center", justifyContent: "center" }}>{child ?? <Icon name={name} size={20} color={colors.foreground} />}</Pressable>;
  const island = { flexDirection: "row", alignItems: "center", borderRadius: 24, borderWidth: 1, borderColor: accentBorder, paddingHorizontal: 3, minHeight: 46 } as const;
  const tabs = <View style={{ width: 20, height: 20, borderRadius: 4, borderWidth: 1.5, borderColor: colors.foreground, alignItems: "center", justifyContent: "center" }}><Text style={{ color: colors.foreground, fontSize: 9, fontWeight: "600" }}>37</Text></View>;
  const names = <View style={{ flex: 1, minWidth: 0 }}>
    <Text numberOfLines={1} style={{ color: colors.foreground, fontSize: compact ? 16 : 14, fontWeight: "500" }}>ADHOC</Text>
    <Text numberOfLines={1} style={{ color: colors.foregroundMuted, fontSize: 12 }}>DESK • ADAM · <Text style={{ color: colors.statusSuccess }}>Example-Mac</Text></Text>
  </View>;
  const header = compact ? <View style={{ flexDirection: "row", alignItems: "center", gap: 10, paddingHorizontal: 12, paddingVertical: 8 }}>
    <View style={island}>{icon("Menu", "Open sidebar")}</View>
    {names}
    <View style={island}>
      {icon("", "37 open tabs", tabs)}{icon("PanelRight", "Side panel")}{icon("Ellipsis", "More")}
    </View>
  </View> : <View style={{ flexDirection: "row", alignItems: "center", gap: 8, minHeight: 48, paddingHorizontal: 14, borderBottomWidth: 1, borderColor: colors.border }}>
    {names}
    {icon("PanelRight", "Side panel")}
  </View>;
  const pill = (content: ReactNode, key: string) => <View key={key} style={{ flexDirection: "row", alignItems: "center", gap: 8, minHeight: 32, paddingHorizontal: 12, borderRadius: 16, borderWidth: 1, borderColor: accentBorder, backgroundColor: colors.surface1 }}>{content}</View>;
  const quiet = (text: string, ink = colors.foregroundMuted) => <Text style={{ color: ink, fontSize: 14 }}>{text}</Text>;
  const said = (text: string) => <Text style={{ color: colors.foreground, fontSize: 15, lineHeight: 23 }}>{text}</Text>;
  return <View testID="goal-demo" style={{ flex: 1 }}>
    <View style={{ paddingVertical: 6, backgroundColor: colors.surface1, borderBottomWidth: 1, borderColor: colors.border }}>{states}</View>
    {header}
    <ScrollView style={{ flex: 1 }} contentContainerStyle={{ padding: 16, gap: 16, width: "100%", maxWidth: 820, alignSelf: "center" }}>
      <View style={{ alignSelf: "flex-end", maxWidth: "85%", backgroundColor: colors.surface2, borderRadius: 16, paddingHorizontal: 14, paddingVertical: 10 }}>{said("Finish the progress dashboard and put it on my Mac.")}</View>
      {!goal ? said("I can start with the live status. Shall we agree on the goal first?") : goal.status === "start" ? <>{said("I suggest this goal. Tap Start once, and I take it to the release with my team.")}
        <View testID="goal-card" style={{ padding: 12, borderRadius: 10, borderWidth: 1, borderColor: colors.border, backgroundColor: colors.surface1 }}>{view()}</View></>
        : <>{said("The plan is ready. The builder starts with the live status, and an independent tester checks every step.")}
          {goal.status === "working" ? <Text testID="goal-notice" style={{ color: colors.foregroundMuted, fontSize: 13, lineHeight: 20 }}>{`Automatic Kontor notice, not from a person. The goal is not reached yet: ${goal.result} Continue with the next step.`}</Text> : null}
          {said(goal.suggested ? `I suggest a change to the goal. ${goal.suggested.why}` : goal.now)}</>}
      {goal?.suggested || goal?.status === "start" ? <GoalReviewCard goal={goal} colors={colors}>{view(true)}</GoalReviewCard> : null}
    </ScrollView>
    <View style={{ gap: 8, padding: 12, width: "100%", maxWidth: 852, alignSelf: "center" }}>
      <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
        <Pressable ref={chip as never} testID="goal-chip" accessibilityRole="button" accessibilityLabel={goal ? `Goal: ${label}` : "Set a goal for this chat"} onPress={() => setOpen(true)}
          style={{ flexDirection: "row", alignItems: "center", gap: 8, minHeight: 32, maxWidth: 240, paddingHorizontal: 12, borderRadius: 16, borderWidth: 1, borderColor: accentBorder, backgroundColor: colors.surface1 }}>
          <GoalMark status={goal && shownStatus(goal)} colors={colors} size={14} />
          <Text numberOfLines={1} style={{ flexShrink: 1, color: colors.foregroundMuted, fontSize: 14 }}>{label}</Text>
          <Icon name="ChevronUp" size={12} color={colors.foregroundMuted} />
        </Pressable>
        {pill(<><Icon name="CircleUser" size={14} color={colors.foregroundMuted} />{quiet("5h 24 · 7d 31")}</>, "usage")}
        {pill(<><Icon name="Building2" size={14} color={colors.foregroundMuted} />{quiet("Kontor")}</>, "kontor")}
        {pill(<>{quiet("+409", colors.statusSuccess)}{quiet("-324", colors.statusDanger)}</>, "diff")}
      </View>
      <View style={{ borderRadius: 20, borderWidth: 1, borderColor: accentBorder, backgroundColor: colors.surface1, padding: 14, gap: 14 }}>
        <Text style={{ color: colors.foregroundMuted, fontSize: 15 }}>Message (prototype: not sent)</Text>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
          <Icon name="Plus" size={20} color={colors.foreground} /><Text style={{ flex: 1, color: colors.foregroundMuted, fontSize: 14 }}>Opus 5.6 Extra high</Text>
          <Icon name="Mic" size={18} color={colors.foreground} />
          <View style={{ width: 34, height: 34, borderRadius: 17, backgroundColor: colors.accent, alignItems: "center", justifyContent: "center" }}><Icon name="ArrowUp" size={18} color={colors.accentForeground} /></View>
        </View>
      </View>
    </View>
    {open ? <PluginPopover raw title="Goal" anchor={chip} onClose={() => setOpen(false)}>{view(true)}</PluginPopover> : null}
  </View>;
}

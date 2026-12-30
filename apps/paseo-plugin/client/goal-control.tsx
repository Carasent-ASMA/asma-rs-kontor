import { useState } from "react";
import { Text, View } from "react-native";
import { useRpc, type PluginButtonContentProps, type PluginButtonIconProps, type PluginButtonRegistration, type PluginClientContext } from "@getpaseo/plugin/client";
import { goalCard, goalCardKind, goalTap, type Goal, type GoalAction, type GoalDraft } from "../shared/goal";
import { followGoals, goalOf, subscribeGoals, useGoal } from "./goal-store";
import { GoalForm, GoalMark, GoalView, goalWord, shownStatus } from "./goal-view";
import { Copy, type Colors } from "./page-controls";
import type { DirectoryEntry, DirectoryState } from "./session-directory";
import { bindHostDirectory } from "./use-session-directory";

export const GOAL_CONTROL_ID = "goal";

/** The goal of one lead chat with its buttons, in the chip's popover or sheet and in the chat's own card. */
export function GoalPanel({ agentId, colors, close }: { agentId: string; colors: Colors; close?(): void }) {
  const goal = useGoal(agentId), tap = useRpc(goalTap);
  const [busy, setBusy] = useState(false), [message, setMessage] = useState<string | null>(null);
  /** True when Kontor saved the tap. */
  async function send(action: GoalAction, draft?: GoalDraft): Promise<boolean> {
    if (busy) return false;
    setBusy(true);
    setMessage(null);
    try {
      const reply = await tap({ agentId, action, ...(goal ? { version: goal.version } : {}), ...(draft ? { draft } : {}) });
      setMessage(reply.message);
      if (!reply.message && action !== "save") close?.();
      return !reply.message;
    } catch { setMessage("Kontor did not answer. Look at the goal again before you repeat the tap."); }
    finally { setBusy(false); }
    return false;
  }
  return <View style={{ gap: 10 }}>
    {goal ? <GoalView key={goal.id} goal={goal} colors={colors} busy={busy} onAction={(action) => send(action)} onSave={(draft) => send("save", draft)} />
      : <><Copy colors={colors} muted small>This chat has no goal yet. Agree on one with the lead, or write a short name and one full sentence here.</Copy>
        <GoalForm colors={colors} starts busy={busy} onSave={(draft) => send("save", draft)} onCancel={() => close?.()} /></>}
    {message ? <Text accessibilityLiveRegion="polite" testID="kontor-goal-message" style={{ color: colors.statusWarning, fontSize: 13 }}>{message}</Text> : null}
  </View>;
}

function Content({ theme, close, ...target }: PluginButtonContentProps) {
  // The host's popover and sheet draw no margin of their own.
  return target.context === "agent" ? <View style={{ padding: 12, paddingBottom: 20 }}><GoalPanel agentId={target.agentId} colors={theme.colors} close={close} /></View> : null;
}

// One component per status keeps an unchanged icon mounted.
const iconFor = (status: Goal["status"] | null) => function GoalIcon({ theme, size }: PluginButtonIconProps) {
  return <GoalMark status={status} colors={theme.colors} size={size} />;
};
const ICONS = { none: iconFor(null), start: iconFor("start"), working: iconFor("working"), needs: iconFor("needs"), checking: iconFor("checking"),
  paused: iconFor("paused"), done: iconFor("done"), stopped: iconFor("stopped") };

export function goalChip(goal: Goal | null) {
  // Paseo cuts a long label at its end, so the status comes first and the name gives way.
  const label = goal ? `${goalWord(goal)} · ${goal.name}` : "Goal";
  return { label, title: goal ? `Goal: ${label}` : "Set a goal for this chat", icon: ICONS[goal ? shownStatus(goal) : "none"] };
}
/** A person's own lead chat. A worker reports to its lead and has no goal of its own. */
export const hasGoal = (entry: Pick<DirectoryEntry, "labels" | "parentAgentId" | "archivedAt" | "workspaceId">) =>
  entry.labels.role === "LSA" && !entry.parentAgentId && entry.archivedAt === null && !!entry.workspaceId?.trim();

/** One chip above the message box of every lead chat, the same on phone and desktop. */
export function contributeGoalControl(client: PluginClientContext): () => void {
  const chips = new Map<string, { workspaceId: string; registration: PluginButtonRegistration; shown: ReturnType<typeof goalChip> }>();
  let stopped = false, entries = new Map<string, DirectoryEntry>();
  const remove = (id: string) => { const chip = chips.get(id); chips.delete(id); chip?.registration.remove(); };
  function draw() {
    if (stopped) return;
    for (const id of [...chips.keys()]) if (!entries.has(id)) remove(id);
    for (const [id, entry] of entries) {
      const shown = goalChip(goalOf(id)), chip = chips.get(id), workspaceId = entry.workspaceId!.trim();
      try {
        if (chip?.workspaceId === workspaceId) {
          if (chip.shown.label !== shown.label || chip.shown.icon !== shown.icon) { chip.registration.update(shown); chip.shown = shown; }
          continue;
        }
        remove(id);
        chips.set(id, { workspaceId, shown, registration: client.addComposerPill({ id: GOAL_CONTROL_ID, workspaceId, agentId: id,
          button: { ...shown, behavior: { kind: "popover", Content } } }) });
      } catch (error) { console.error("Kontor could not show a goal chip", error); }
    }
  }
  const stopDirectory = bindHostDirectory((state: DirectoryState) => {
    const leads = new Map(state.entries.filter(hasGoal).map((entry) => [entry.id, entry]));
    // A first page or partial read may omit older chats. Only a complete list removes a chip, or a chat it lists without one.
    if (!(state.status === "ready" && state.inventoryComplete === true)) {
      const listed = new Set(state.entries.map(({ id }) => id));
      for (const [id, entry] of entries) if (!listed.has(id)) leads.set(id, entry);
    }
    entries = leads;
    draw();
  });
  const stopGoals = subscribeGoals(draw), stopFeed = followGoals(client);
  const stopCard = client.addTimelineRenderer?.({ kind: goalCardKind, version: 1, schema: goalCard,
    Component: ({ agentId, item: { data }, theme: { colors } }) => {
      const goal = useGoal(agentId), open = goal?.id === data.goalId && goal.version === data.version && (goal.status === "start" || goal.suggested);
      return open ? <View testID="kontor-goal-card" style={{ padding: 12, borderRadius: 10, borderWidth: 1, borderColor: colors.border, backgroundColor: colors.surface1 }}>
        <GoalPanel agentId={agentId} colors={colors} /></View>
        : <Text testID="kontor-goal-past" style={{ color: colors.foregroundMuted }}>{`Goal suggested: ${data.name}. The chip below shows the current goal.`}</Text>;
    } });
  return () => { stopped = true; stopDirectory(); stopGoals(); stopFeed(); stopCard?.(); for (const id of [...chips.keys()]) remove(id); };
}

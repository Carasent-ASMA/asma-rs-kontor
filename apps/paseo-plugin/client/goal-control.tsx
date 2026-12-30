import { useEffect, useState, type ComponentType } from "react";
import { Text, View } from "react-native";
import { useRpc, type PluginButtonContentProps, type PluginButtonIconProps, type PluginButtonRegistration, type PluginClientContext } from "@getpaseo/plugin/client";
import { goalCard, goalCardKind, goalTap, type Goal, type GoalAction, type GoalDraft } from "../shared/goal";
import { hasGoal, goalActionLabel, relatedChat, relatedLead } from "./goal-status";
export { hasGoal } from "./goal-status";
import { followGoals, goalOf, subscribeGoals, useGoal } from "./goal-store";
import { GoalForm, GoalMark, GoalReviewCard, GoalSurface, GoalView, goalWord, shownStatus } from "./goal-view";
import { Action, Copy, type Colors } from "./page-controls";
import type { DirectoryEntry, DirectoryState } from "./session-directory";
import { bindHostDirectory } from "./use-session-directory";

export const GOAL_CONTROL_ID = "goal";

type OpenLead = (id: string) => string | null;
let openLead: OpenLead | undefined;

/** The link only opens the owning session. The destination renders its own versioned controls. */
function GoalLink({ goal, colors, close }: { goal: Goal; colors: Colors; close?(): void }) {
  const [directory, setDirectory] = useState<DirectoryState | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => bindHostDirectory(setDirectory), []);
  const ref = relatedChat(goal)!;
  const entry = directory?.status === "ready" && directory.inventoryComplete && directory.live
    ? relatedLead(goal, directory.entries) : null;
  const other = useGoal(entry?.id ?? "");
  function open() {
    if (!entry || !openLead) return;
    const problem = openLead(entry.id);
    if (problem) setError(problem);
    else close?.();
  }
  return <View testID="goal-dependency" style={{ marginVertical: 6, padding: 10, gap: 6, borderWidth: 1, borderColor: colors.border, borderRadius: 10 }}>
    <Text style={{ color: colors.foreground, fontSize: 14, fontWeight: "600" }}>{other?.name ?? entry?.title ?? ref.key}</Text>
    <Copy colors={colors} small>{!entry || !openLead ? `Search Kontor for ${ref.key}. A single open lead chat could not be confirmed.`
      : pendingGoal(other) ? "Open that chat and review its proposal there."
      : other && shownStatus(other) === "needs" ? "Open that chat to see what the lead needs."
      : other ? `${goalWord(other)} · No proposal to approve there. ${other.now}` : "Open the lead chat to check its progress."}</Copy>
    {entry && openLead ? <Action small colors={colors} icon="ArrowUpRight" label={`Open ${ref.key}`} onPress={open} /> : null}
    {error ? <Copy colors={colors} small>{error}</Copy> : null}
  </View>;
}

/** The goal of one lead chat with its buttons, in the chip's popover or sheet and in the chat's own card. */
export function GoalPanel({ agentId, colors, close, sheet }: { sheet?: boolean; agentId: string; colors: Colors; close?(): void }) {
  const goal = useGoal(agentId), tap = useRpc(goalTap);
  const [busy, setBusy] = useState(false), [message, setMessage] = useState<string | null>(null);
  async function send(action: GoalAction, draft?: GoalDraft) {
    if (busy) return;
    setBusy(true);
    setMessage(null);
    try {
      const reply = await tap({ agentId, action, ...(goal ? { version: goal.version } : {}), ...(draft ? { draft } : {}) });
      setMessage(reply.message);
      if (!reply.message && action !== "save") close?.();
    } catch { setMessage("Kontor did not answer. Look at the goal again before you repeat the tap."); }
    finally { setBusy(false); }
  }
  const warning = message ? <Text accessibilityLiveRegion="polite" testID="kontor-goal-message"
    style={{ color: colors.statusWarning, fontSize: 13 }}>{message}</Text> : null;
  return goal ? <GoalView key={goal.id + goal.version} goal={goal} colors={colors} busy={busy} sheet={sheet} message={warning}
    dependency={relatedChat(goal) ? <GoalLink goal={goal} colors={colors} close={close} /> : null}
    onAction={(action) => send(action)} onSave={(draft) => send("save", draft)} />
    : <GoalSurface sheet={sheet} colors={colors}>
      {warning}
      <Copy colors={colors} muted small>This chat has no goal yet. Agree on one with the lead, or write a short name and one full sentence here.</Copy>
      <GoalForm colors={colors} starts busy={busy} onSave={(draft) => send("save", draft)} onCancel={() => close?.()} />
    </GoalSurface>;
}

function Content({ theme, close, ...target }: PluginButtonContentProps) {
  return target.context === "agent" ? <GoalPanel sheet agentId={target.agentId} colors={theme.colors} close={close} /> : null;
}

// Optional on older hosts, including the minimum SDK supported by this plugin.
type FooterProps = { agentId: string; theme: { colors: Colors } };
type FooterHost = { addChatFooterItem?(item: { id: string; Component: ComponentType<FooterProps> }): () => void };
export const pendingGoal = (goal: Goal | null) => !!goal && (goal.status === "start" || !!goal.suggested);

/** Bind the review to this exact chat and revision, never to the active chat or an ID found in a message. */
export function GoalQuestion({ agentId, colors, chat, shortcut }: { agentId: string; colors: Colors; chat?: string; shortcut?: boolean }) {
  const goal = useGoal(agentId);
  if (!goal || goal.owner !== agentId || (!pendingGoal(goal) && (shortcut || shownStatus(goal) !== "needs"))) return null;
  return <GoalReviewCard key={JSON.stringify([agentId, goal.id, goal.version])} goal={goal} colors={colors} chat={chat} shortcut={shortcut}>
    <GoalPanel sheet agentId={agentId} colors={colors} />
  </GoalReviewCard>;
}

function PendingGoal({ agentId, theme: { colors } }: FooterProps) {
  const goal = useGoal(agentId);
  if (goal && shownStatus(goal) === "waiting" && relatedChat(goal)) return <GoalLink goal={goal} colors={colors} />;
  return <GoalQuestion agentId={agentId} colors={colors} />;
}

// One component per status keeps an unchanged icon mounted.
const iconFor = (status: ReturnType<typeof shownStatus> | null) => function GoalIcon({ theme, size }: PluginButtonIconProps) {
  return <GoalMark status={status} colors={theme.colors} size={size} />;
};
const ICONS = { waiting: iconFor("waiting"), closed: iconFor("closed"), none: iconFor(null), start: iconFor("start"), working: iconFor("working"), needs: iconFor("needs"), checking: iconFor("checking"),
  paused: iconFor("paused"), done: iconFor("done"), stopped: iconFor("stopped") };

export function goalChip(goal: Goal | null) {
  // Paseo cuts a long label at its end, so the status comes first and the name gives way.
  const label = goal ? `${goalActionLabel(goal)} · ${goal.name}` : "Goal";
  return { label, title: goal ? `Goal: ${label}` : "Set a goal for this chat", icon: ICONS[goal ? shownStatus(goal) : "none"] };
}
/** One chip above the message box of every lead chat, the same on phone and desktop. */
export function contributeGoalControl(client: PluginClientContext, navigate?: OpenLead): () => void {
  openLead = navigate;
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
  const stopFooter = (client as FooterHost).addChatFooterItem?.({ id: "goal-review", Component: PendingGoal });
  const stopCard = client.addTimelineRenderer?.({ kind: goalCardKind, version: 1, schema: goalCard,
    Component: ({ agentId, item: { data }, theme: { colors } }) => {
      const goal = useGoal(agentId), open = goal?.id === data.goalId && goal.version === data.version && pendingGoal(goal);
      return open ? <View testID="kontor-goal-card" style={{ padding: 12, borderRadius: 10, borderWidth: 1, borderColor: colors.border, backgroundColor: colors.surface1 }}>
        <GoalPanel agentId={agentId} colors={colors} /></View>
        : <Text testID="kontor-goal-past" style={{ color: colors.foregroundMuted }}>{`Goal suggested: ${data.name}. The chip below shows the current goal.`}</Text>;
    } });
  return () => { if (openLead === navigate) openLead = undefined; stopped = true; stopDirectory(); stopGoals(); stopFeed(); stopFooter?.(); stopCard?.(); for (const id of [...chips.keys()]) remove(id); };
}

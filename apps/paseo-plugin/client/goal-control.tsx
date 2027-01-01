import { useEffect, useRef, useState, type ComponentType } from "react";
import { Pressable, Text, View } from "react-native";
import { useRpc, type PluginButtonContentProps, type PluginButtonIconProps, type PluginButtonRegistration, type PluginClientContext } from "@getpaseo/plugin/client";
import { goalCard, goalCardKind, goalTap, goalLimits, goalReply, type Goal, type GoalAction, type GoalDraft } from "../shared/goal";
import { hasGoal, goalActionLabel, goalLinks, goalNeedsInput, relatedChat, confirmedLead, waitingOn, type WaitingGoal } from "./goal-status";
export { hasGoal } from "./goal-status";
import { followGoals, goalOf, subscribeGoals, useGoal, useGoalMap } from "./goal-store";
import { GoalForm, GoalMark, GoalReviewCard, GoalSurface, GoalView, shownStatus } from "./goal-view";
import { Action, Copy, type Colors } from "./page-controls";
import type { DirectoryEntry, DirectoryState } from "./session-directory";
import { goalDisplay } from "./goal-chip";
import { optionalChip } from "./optional-chip";
import { bindHostDirectory } from "./use-session-directory";

export const GOAL_CONTROL_ID = "goal";

type OpenLead = (id: string) => string | null;
let openLead: OpenLead | undefined;
let composers: PluginClientContext["composers"] | undefined;

/** A wait is information, never a decision. Only the other chat can present its own actions. */
function GoalLinks({ goal, colors, close }: { goal: Goal; colors: Colors; close?(): void }) {
  const [directory, setDirectory] = useState<DirectoryState | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => bindHostDirectory(setDirectory), []);
  const goals = useGoalMap();
  const ref = relatedChat(goal);
  const entries = directory?.status === "ready" && directory.inventoryComplete && directory.live ? directory.entries : [];
  const incoming = goalLinks(entries, goals).get(goal.owner)?.waiting ?? [];
  if (!ref && !incoming.length) return null;
  const entry = ref ? confirmedLead(goal, entries, goals) : null;
  const other = entry && goals.get(entry.id);
  const local = entries.find(item => item.id === goal.owner);
  function open(id: string) {
    if (!openLead) return;
    const problem = openLead(id);
    if (problem) setError(problem);
    else close?.();
  }
  const heading = { color: colors.foreground, fontSize: 14, fontWeight: "600" } as const;
  return <View testID="goal-dependency" style={{ marginVertical: 6, padding: 10, gap: 8, borderWidth: 1, borderColor: colors.border, borderRadius: 10 }}>
    {ref ? <>
      <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
        <GoalMark status="waiting" colors={colors} />
        <Text style={{ ...heading, flex: 1 }}>{goal.waiting && goal.waiting.role !== "lead" && !entry ? `Waiting for ${goal.waiting.role} on ${goal.waiting.task}`
          : waitingOn(goal) ? `${goal.name} is waiting on ${ref.key}` : `Related chat · ${ref.key}`}</Text>
      </View>
      {other ? <Copy colors={colors}>{`${other.name} · ${goalActionLabel(other)}`}</Copy> : null}
      <Copy colors={colors} small>{goal.waiting && !entry ? "The original goal could not be confirmed. The lead needs to check who owns this task."
        : !entry || !openLead ? `Search Kontor for ${ref.key}. A single open lead chat could not be confirmed.`
        : entry.needsInput ? `Open ${ref.key} for a permission request.`
        : pendingGoal(other ?? null) ? `Review the proposal in ${ref.key}.`
        : other && goalNeedsInput(other) ? `Open ${ref.key} for the lead’s question.`
        : !other ? "Open the lead chat to check its progress."
        : local?.needsInput || goalNeedsInput(goal) ? "This chat has a separate request for you."
        : shownStatus(other) === "done" || shownStatus(other) === "closed" || shownStatus(other) === "stopped"
          ? "The other goal has ended. This lead still reports a wait."
          : "No action needed from you."}</Copy>
      {entry && openLead ? <Action small colors={colors} icon="ArrowUpRight" label={`Open ${ref.key}`} onPress={() => open(entry.id)} /> : null}
    </> : null}
    {incoming.length ? <>
      <Text style={heading}>{incoming.length === 1 ? "1 goal is waiting on this chat" : `${incoming.length} goals are waiting on this chat`}</Text>
      {incoming.map(item => <Pressable key={item.id} accessibilityRole="button" accessibilityLabel={`Open ${item.key ?? ""} ${item.name}`}
        disabled={!openLead} onPress={() => open(item.id)} style={{ minHeight: 44, justifyContent: "center", borderTopWidth: 1, borderColor: colors.border }}>
        <Text style={{ color: colors.foreground, fontSize: 14 }}>{[item.key, item.name].filter(Boolean).join(" · ")} ›</Text>
      </Pressable>)}
    </> : null}
    {error ? <Copy colors={colors} small>{error}</Copy> : null}
  </View>;
}

/** The goal of one lead chat with its buttons, in the chip's popover or sheet and in the chat's own card. `onHold`: stay open although the goal changed, because the person writes here or still has to read an answer. */
export function GoalPanel({ agentId, colors, close, sheet, onHold, fromList }: { fromList?: boolean; sheet?: boolean; onHold?(held: boolean): void; agentId: string; colors: Colors; close?(): void }) {
  const goal = useGoal(agentId), tap = useRpc(goalTap), readLimits = useRpc(goalLimits), answer = useRpc(goalReply);
  const [busy, setBusy] = useState(false), [message, setMessage] = useState<string | null>(null);
  // The version the person read here. A goal that changed meanwhile needs a second look before a tap approves it.
  const read = useRef<number | undefined>(undefined);
  read.current ??= goal?.version ?? 0;
  const heldAt = useRef(0);
  /** True when Kontor saved the tap. */
  async function send(action: GoalAction, draft?: GoalDraft): Promise<boolean> {
    if (busy) return false;
    const decides = !["save", "pause", "stop"].includes(action);
    if (decides && Math.abs(Date.now() - heldAt.current) < 1000) return false; // The second half of a double tap is no second look.
    if (goal && read.current !== goal.version && decides) {
      read.current = goal.version;
      heldAt.current = Date.now();
      onHold?.(true);
      setMessage("The goal changed while you had it open. Read it again before you tap.");
      return false;
    }
    setBusy(true);
    setMessage(null);
    onHold?.(true);
    try {
      const reply = await tap({ agentId, action, ...(goal ? { version: goal.version } : {}), ...(draft ? { draft } : {}) });
      setMessage(reply.message);
      // An answer that says nothing about a change does not count as read.
      if (reply.goal && (!reply.message || reply.message.startsWith("The goal changed"))) read.current = reply.goal.version;
      if (!reply.message) { onHold?.(false); if (action !== "save") close?.(); }
      return reply.saved;
    } catch { setMessage("Kontor did not answer. Look at the goal again before you repeat the tap."); }
    finally { setBusy(false); }
    return false;
  }
  const sending = useRef(false);
  async function replyHere(text: string) {
    if (!goal || goal.owner !== agentId || sending.current || busy) return { sent: false, message: "Wait for the current action." };
    sending.current = true;
    setBusy(true);
    setMessage(null);
    onHold?.(true);
    try {
      const result = await answer({ agentId, goalId: goal.id, version: goal.version, question: goal.now, text });
      if (result.sent && !result.message) { onHold?.(false); close?.(); }
      if (result.message && result.sent) setMessage(result.message);
      return result;
    } catch {
      return { sent: false, message: "Delivery unconfirmed. Check this chat before trying again." };
    } finally {
      sending.current = false;
      setBusy(false);
    }
  }
  // The selector names this lead even when another tab has focus. Never write or send a draft.
  async function reply() {
    if (busy || goal?.owner !== agentId) return;
    try {
      const target = composers?.({ agentId })[0];
      if (target?.context === "agent") {
        await target.focus();
        close?.();
        return;
      }
    } catch { /* Older hosts may require opening the session first. */ }
    if (!fromList && close) { close(); return; }
    const problem = openLead ? openLead(agentId) : "Open this lead’s chat to reply.";
    if (problem) setMessage(problem);
    else close?.();
  }
  const warning = message ? <Text accessibilityLiveRegion="polite" testID="kontor-goal-message"
    style={{ color: colors.statusWarning, fontSize: 13 }}>{message}</Text> : null;
  return goal ? <GoalView readLimits={readLimits} key={agentId} goal={goal} colors={colors} busy={busy} sheet={sheet} message={warning}
    onAnswer={goal.owner === agentId ? replyHere : undefined}
    onReply={goal.owner === agentId ? reply : undefined}
    connections={<GoalLinks goal={goal} colors={colors} close={close} />}
    onAction={(action) => send(action)} onSave={(draft) => send("save", draft)} onHold={onHold} />
    : <GoalSurface sheet={sheet} colors={colors}>
      {warning}
      <Copy colors={colors} muted small>This chat has no goal yet. You can keep working without one or add a goal here.</Copy>
      <GoalForm readLimits={readLimits} colors={colors} starts busy={busy} onSave={(draft) => send("save", draft)} onCancel={() => close?.()} />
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
  const goal = useGoal(agentId), [held, setHeld] = useState<string | null>(null);
  if (!goal || goal.owner !== agentId || (!held && (!goalNeedsInput(goal) || (shortcut && !pendingGoal(goal))))) return null;
  // A new version closes the review, but never while the person writes in it or has to read why a tap was refused.
  const revision = JSON.stringify([agentId, goal.id, goal.version]);
  return <GoalReviewCard key={held ?? revision} goal={goal} colors={colors} chat={chat} shortcut={shortcut}>
    {close => <GoalPanel sheet agentId={agentId} colors={colors} close={close} fromList={chat !== undefined}
      onHold={(hold) => setHeld(hold ? held ?? revision : null)} />}
  </GoalReviewCard>;
}

function PendingGoal({ agentId, theme: { colors } }: FooterProps) {
  const goal = useGoal(agentId);
  if (!goal) return null;
  return <>
    <GoalQuestion agentId={agentId} colors={colors} />
    <GoalLinks goal={goal} colors={colors} />
  </>;
}

// One component per status keeps an unchanged icon mounted.
const iconFor = (status: ReturnType<typeof shownStatus> | null) => function GoalIcon({ theme, size }: PluginButtonIconProps) {
  return <GoalMark status={status} colors={theme.colors} size={size} />;
};
const ICONS = { waiting: iconFor("waiting"), closed: iconFor("closed"), none: iconFor(null), start: iconFor("start"), working: iconFor("working"), needs: iconFor("needs"), checking: iconFor("checking"),
  paused: iconFor("paused"), done: iconFor("done"), stopped: iconFor("stopped") };

export function goalChip(goal: Goal | null, waiting: readonly WaitingGoal[] = []) {
  // Paseo cuts a long label at its end, so the status comes first and the name gives way.
  const suffix = waiting.length ? ` · Needed by ${waiting.length}` : "";
  const label = goal ? `${goalActionLabel(goal)}${suffix} · ${goal.name}` : "Goal";
  return { label, title: goal ? `Goal: ${label}` : "Set a goal for this chat", icon: ICONS[goal ? shownStatus(goal) : "none"] };
}
function contributeGoalPills(client: PluginClientContext) {
  const chips = new Map<string, { workspaceId: string; registration: PluginButtonRegistration; shown: ReturnType<typeof goalChip> }>();
  let confirmed = false, stopped = false, entries = new Map<string, DirectoryEntry>();
  const remove = (id: string) => {
    const chip = chips.get(id);
    chips.delete(id);
    try { chip?.registration.remove(); }
    catch (error) { console.error("Kontor could not remove a goal chip", error); }
  };
  function draw() {
    if (stopped) return;
    for (const id of [...chips.keys()]) if (!entries.has(id)) remove(id);
    const current = new Map<string, Goal>();
    for (const id of entries.keys()) {
      const goal = goalOf(id);
      if (goal) current.set(id, goal);
    }
    const links = confirmed ? goalLinks([...entries.values()], current) : null;
    for (const [id, entry] of entries) {
      const shown = goalChip(goalOf(id), links?.get(id)?.waiting), chip = chips.get(id), workspaceId = entry.workspaceId!.trim();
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
    confirmed = state.status === "ready" && state.inventoryComplete === true && state.live;
    const leads = new Map(state.entries.filter(hasGoal).map((entry) => [entry.id, entry]));
    // A first page or partial read may omit older chats. Only a complete list removes a chip, or a chat it lists without one.
    if (!(state.status === "ready" && state.inventoryComplete === true)) {
      const listed = new Set(state.entries.map(({ id }) => id));
      for (const [id, entry] of entries) if (!listed.has(id)) leads.set(id, entry);
    }
    entries = leads;
    draw();
  });
  const stopGoals = subscribeGoals(draw);
  return () => {
    stopped = true;
    stopDirectory();
    stopGoals();
    for (const id of [...chips.keys()]) remove(id);
  };
}

/** Review cards, replies and status updates must work without the composer shortcut. */
export function contributeGoalControl(client: PluginClientContext, navigate?: OpenLead): () => void {
  openLead = navigate;
  const resolve = client.composers?.bind(client);
  composers = resolve;
  const stopPills = optionalChip(client, "Goal", goalDisplay, () => contributeGoalPills(client));
  const stopFeed = followGoals(client);
  const stopFooter = (client as FooterHost).addChatFooterItem?.({ id: "goal-review", Component: PendingGoal });
  const stopCard = client.addTimelineRenderer?.({ kind: goalCardKind, version: 1, schema: goalCard,
    Component: ({ agentId, item: { data }, theme: { colors } }) => {
      const goal = useGoal(agentId), [held, setHeld] = useState(false);
      const open = held || (goal?.id === data.goalId && goal.version === data.version && pendingGoal(goal));
      return open ? <View testID="kontor-goal-card" style={{ padding: 12, borderRadius: 10, borderWidth: 1, borderColor: colors.border, backgroundColor: colors.surface1 }}>
        <GoalPanel agentId={agentId} colors={colors} onHold={setHeld} /></View>
        : <Text testID="kontor-goal-past" style={{ color: colors.foregroundMuted }}>{`Goal suggested: ${data.name}.`}</Text>;
    } });
  return () => {
    if (composers === resolve) composers = undefined;
    if (openLead === navigate) openLead = undefined;
    try { stopPills(); } finally { stopFeed(); stopFooter?.(); stopCard?.(); }
  };
}

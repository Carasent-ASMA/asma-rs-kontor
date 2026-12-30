import { useEffect, useReducer, useState } from "react";
import { Pressable, Text, View } from "react-native";
import { useSubscription, type PluginSubscriptionState } from "@getpaseo/plugin/client";
import { TextInput } from "@getpaseo/plugin/client/react-native";
import { myWorkJira, type MyWorkJiraEvent, type MyWorkJiraIdentity, type MyWorkJiraView } from "../shared/my-work-jira";
import type { Colors } from "./page-controls";

/** The longest a view may be shown, whatever its event claims: the reader's stale-permission window. */
export const MAX_VIEW_MS = 300_000;
/** Keys listed on one page; Previous and Next reach every other one, and the filter narrows them. */
export const MAX_LISTED = 24;
/** Long enough for a whole pasted `ws:` label of the longest key. */
export const MAX_FILTER = 3 + 128;
/** From this many keys on, the panel offers its local filter. */
export const FILTER_FROM = 9;

/** One verified read, bound to the exact site, account and project it came from. */
export interface HeldView {
  scope: string;
  identity: MyWorkJiraIdentity;
  view: MyWorkJiraView;
  expiresAtMs: number;
}

/**
 * The chosen key and the filter are private and ephemeral: local to this panel, never part of the global search,
 * the saved view or history, and dropped with the read they belong to.
 */
export interface PanelState {
  event: MyWorkJiraEvent | null;
  held: HeldView | null;
  chosen: string | null;
  filter: string;
  /** The page of the filtered keys; clamped when fewer remain. */
  page: number;
}

export type PanelAction =
  | { type: "event"; event: MyWorkJiraEvent; now: number }
  | { type: "expire"; held: HeldView }
  | { type: "offline" }
  | { type: "choose"; key: string }
  | { type: "filter"; text: string }
  | { type: "page"; page: number };

export const EMPTY_PANEL: PanelState = { event: null, held: null, chosen: null, filter: "", page: 0 };

/** A ready event whose read is not held keeps its identity and loses its payload: nothing stale stays in state. */
function withoutView(event: MyWorkJiraEvent): MyWorkJiraEvent {
  return event.state === "connected" && event.view ? { ...event, status: "expired", view: null } : event;
}

/** One page of the keys a filter matches, in order: every match is on some page. A pasted `ws:` prefix is ignored. */
export function listedKeys(workstreams: readonly string[], filter: string, page = 0): { keys: readonly string[]; page: number; pages: number; first: number; total: number } {
  const needle = filter.trim().toLowerCase().replace(/^ws:/, "");
  const matching = needle ? workstreams.filter((key) => key.includes(needle)) : workstreams;
  const pages = Math.max(1, Math.ceil(matching.length / MAX_LISTED));
  const current = Math.min(Math.max(0, Math.trunc(page) || 0), pages - 1);
  const first = current * MAX_LISTED;
  return { keys: matching.slice(first, first + MAX_LISTED), page: current, pages, first, total: matching.length };
}

const scopeOf = (identity: MyWorkJiraIdentity) => `${identity.cloudId}/${identity.accountId}/${identity.project.id}`;

/**
 * Only a current, ready read is held; any other event drops it. A read of another scope replaces it; the chosen
 * key and the filter survive only within the same scope, the key only while that scope still offers it. An ended or
 * unavailable pairing is final: a late event on it restores nothing, and only a new subscription pairs again.
 */
export function panelReducer(state: PanelState, action: PanelAction): PanelState {
  switch (action.type) {
    case "event": {
      const { event, now } = action;
      if (state.event?.state === "ended" || state.event?.state === "unavailable") return state;
      let held: HeldView | null = null;
      if (event.state === "connected" && event.status === "ready" && event.view) {
        const claimed = Date.parse(event.view.expiresAt);
        // The reader's own deadline, never restarted on arrival, and believed only up to the stale window from now:
        // this device's clock may differ from the host's, and no read lives longer than that window.
        const expiresAtMs = Number.isFinite(claimed) ? Math.min(claimed, now + MAX_VIEW_MS) : Number.NaN;
        if (expiresAtMs > now) held = { scope: scopeOf(event.identity), identity: event.identity, view: event.view, expiresAtMs };
      }
      const same = held !== null && state.held?.scope === held.scope;
      return {
        event: held ? event : withoutView(event),
        held,
        chosen: held !== null && same && state.chosen !== null && held.view.workstreams.includes(state.chosen) ? state.chosen : null,
        filter: same ? state.filter : "",
        page: same ? state.page : 0,
      };
    }
    case "expire":
      // Fenced: only the read this timer was set for expires; a newer one stays. Its payload goes with it.
      return state.held === action.held ? { event: state.event && withoutView(state.event), held: null, chosen: null, filter: "", page: 0 } : state;
    case "offline":
      return EMPTY_PANEL;
    case "choose":
      if (!state.held?.view.workstreams.includes(action.key)) return state;
      return { ...state, chosen: state.chosen === action.key ? null : action.key };
    case "filter":
      return state.held ? { ...state, filter: action.text.slice(0, MAX_FILTER), page: 0 } : state;
    case "page":
      return state.held ? { ...state, page: listedKeys(state.held.view.workstreams, state.filter, action.page).page } : state;
  }
}

/** What may show at `now`: a held read only while its subscription is live and before its own expiry. */
export function visibleView(state: PanelState, subscription: PluginSubscriptionState["status"], now: number): HeldView | null {
  return state.held && subscription === "live" && now < state.held.expiresAtMs ? state.held : null;
}

const plural = (count: number, noun: string) => `${count} ${noun}${count === 1 ? "" : "s"}`;
const who = (identity: MyWorkJiraIdentity) => `${identity.displayName || "your account"} · ${identity.project.key} on ${identity.site}`;
/** The one way to read again: the connected terminal, which nobody else can press. Nothing reads on a timer. */
export const READ_AGAIN = "Press Enter in the connected terminal to read again; it waits if Jira asked to.";

/**
 * What the panel says. No access, no workstreams, refreshing and unavailable stay distinct, and none of them
 * names anything Jira did not return for this person.
 */
export function myWorkJiraText(state: PanelState, visible: HeldView | null, subscription: PluginSubscriptionState["status"]): { line: string; detail: string | null } {
  const { event } = state;
  if (subscription === "error" || subscription === "closed") return { line: "Jira: unavailable", detail: "The connection to this Paseo host ended, so nothing from Jira is shown. Close and connect again to pair a new terminal." };
  if (subscription === "connecting" || event === null) return { line: "Jira: connecting to this Paseo host…", detail: null };
  switch (event.state) {
    case "unavailable":
      return { line: "Jira: unavailable on this host", detail: "My work cannot open its private local channel here, so no terminal can pair." };
    case "pairing":
      return { line: `Jira: your code is ${event.code}`, detail: [
        "1. On this same computer (the one running this Paseo host), open a terminal signed in as you, where your asma-cli Jira settings work.",
        "2. Run: python3 <Kontor plugin folder>/scripts/connect-my-work.py (the folder `paseo plugin ls` lists for kontor; it needs kontor-viewer-reader on PATH, or pass --reader).",
        `3. Check the Jira account, site and project it shows, then type this code before ${new Date(event.expiresAt).toLocaleTimeString()}.`,
        "The code works once, only for your own user on this machine; sending it anywhere else does nothing.",
      ].join("\n") };
    case "confirming":
      return { line: `Jira: confirm ${event.words} in your terminal`, detail: "Your terminal shows a number too. Answer y there only if it is this one; nothing about your account reaches My work before that." };
    case "ended":
      return { line: "Jira: not connected", detail: {
        expired: "The code expired before a terminal used it.",
        refused: "Too many wrong codes; this one no longer works.",
        cancelled: "The terminal stopped without connecting.",
        disconnected: "The terminal closed the connection.",
        invalid: "The terminal sent something unexpected, so the connection ended.",
        revoked: "Jira refused this account or project, or the terminal no longer signs in as the person who confirmed. Nothing from it is shown; connect again once access is back.",
      }[event.reason] };
    case "connected": {
      if (event.status === "refreshing") return { line: `Jira: reading your epics (${who(event.identity)})`, detail: null };
      if (event.status === "unavailable") return { line: `Jira: unavailable (${who(event.identity)})`, detail: `Jira did not answer; nothing older is shown. ${READ_AGAIN}` };
      if (!visible) return { line: `Jira: unavailable (${who(event.identity)})`, detail: `The last read is too old to show. ${READ_AGAIN}` };
      const { workstreams, unlabelled, conflicting, invalid } = visible.view;
      const skipped = [unlabelled ? `${plural(unlabelled, "epic")} without a ws: label` : null, conflicting ? `${plural(conflicting, "epic")} with more than one` : null,
        invalid ? `${plural(invalid, "epic")} with an invalid one` : null].filter((part): part is string => part !== null).join(", ");
      return { line: `Jira: ${workstreams.length ? `${plural(workstreams.length, "workstream")} in your epics` : "no workstreams in your epics"} (${who(visible.identity)})`,
        detail: `${skipped ? `Not offered: ${skipped}. ` : ""}Valid until ${new Date(visible.expiresAtMs).toLocaleTimeString()}. Missing one? ${READ_AGAIN}` };
    }
  }
}

function Button({ label, testID, colors, disabled, current, onPress }: { label: string; testID: string; colors: Colors; disabled?: boolean; current?: boolean; onPress: () => void }) {
  return <Pressable testID={testID} accessibilityRole="button" accessibilityLabel={label} accessibilityState={{ disabled: !!disabled, selected: !!current }} disabled={disabled} onPress={onPress}
    style={{ alignSelf: "flex-start", maxWidth: "100%", minHeight: 36, justifyContent: "center", borderWidth: 1, borderColor: current ? colors.foreground : colors.border, borderRadius: 6, paddingHorizontal: 10, paddingVertical: 4, opacity: disabled ? 0.5 : 1 }}>
    <Text style={{ color: colors.foreground, fontSize: 12, fontWeight: current ? "600" : "400" }}>{label}</Text>
  </Pressable>;
}

/** The viewer's own keys for one verified scope: a local filter, a bounded list, and the chosen label to copy. */
export function PrivateWorkstreams({ visible, state, colors, compact, disabled, onChoose, onFilter, onPage }: { visible: HeldView; state: PanelState; colors: Colors; compact?: boolean; disabled?: boolean; onChoose(key: string): void; onFilter(text: string): void; onPage(page: number): void }) {
  const { workstreams } = visible.view;
  const { keys, page, pages, first, total } = listedKeys(workstreams, state.filter, state.page);
  return <View testID="my-work-jira-private" style={{ gap: 6 }}>
    <Text style={{ color: colors.foregroundMuted, fontSize: 11, lineHeight: 16 }}>{`Your workstreams in ${visible.identity.project.key} on ${visible.identity.site}. Only here, not in the search or choices above. While this read is valid the host also keeps these keys in a private file of its own; disconnecting removes it, and a crash can leave an expired copy.`}</Text>
    {workstreams.length === 0
      ? <Text testID="my-work-jira-empty" style={{ color: colors.foregroundMuted, fontSize: 11, lineHeight: 16 }}>None of your epics in this project has exactly one valid ws: label.</Text>
      : <>
        {workstreams.length >= FILTER_FROM ? <TextInput testID="my-work-jira-filter" value={state.filter} onChangeText={onFilter} placeholder="Filter your workstreams" placeholderTextColor={colors.foregroundMuted}
          accessibilityLabel="Filter your Jira workstreams" autoCapitalize="none" autoCorrect={false} editable={!disabled}
          style={{ minHeight: 36, borderRadius: 7, borderWidth: 1, borderColor: colors.border, color: colors.foreground, paddingHorizontal: 10, fontSize: compact ? 16 : 12 }} /> : null}
        <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 6 }}>
          {keys.map((key) => <Button key={key} testID={`my-work-jira-key-${key}`} label={`ws:${key}`} colors={colors} disabled={disabled} current={state.chosen === key} onPress={() => onChoose(key)} />)}
        </View>
        <Text testID="my-work-jira-count" style={{ color: colors.foregroundMuted, fontSize: 11, lineHeight: 16 }}>
          {keys.length === 0 ? "No workstream matches this filter." : pages > 1 ? `${first + 1}–${first + keys.length} of ${total} shown.` : `${keys.length} shown.`}
        </Text>
        {pages > 1 ? <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 6 }}>
          <Button testID="my-work-jira-previous" label="Previous" colors={colors} disabled={disabled || page === 0} onPress={() => onPage(page - 1)} />
          <Button testID="my-work-jira-next" label="Next" colors={colors} disabled={disabled || page === pages - 1} onPress={() => onPage(page + 1)} />
        </View> : null}
      </>}
    {state.chosen ? <Text testID="my-work-jira-chosen" selectable style={{ color: colors.foreground, fontSize: 12, lineHeight: 18 }}>{`ws:${state.chosen}`}</Text> : null}
    {state.chosen ? <Text style={{ color: colors.foregroundMuted, fontSize: 11, lineHeight: 16 }}>Select the label above to copy it, for example into a Jira search.</Text> : null}
  </View>;
}

/** Mounted only after Connect; unmounting releases the subscription, which ends the pairing and the terminal's session. */
function Pairing({ colors, compact, disabled, onClose }: { colors: Colors; compact?: boolean; disabled?: boolean; onClose(): void }) {
  const [state, dispatch] = useReducer(panelReducer, EMPTY_PANEL);
  const subscription = useSubscription(myWorkJira, {}, (event) => dispatch({ type: "event", event, now: Date.now() }));
  // Offline, reconnecting or closed: nothing held survives, and a re-subscribe starts unbound.
  useEffect(() => { if (subscription.status !== "live") dispatch({ type: "offline" }); }, [subscription.status]);
  // The client's own expiry: no message is needed for a read to stop showing.
  const { held } = state;
  useEffect(() => {
    if (!held) return;
    const timer = setTimeout(() => dispatch({ type: "expire", held }), Math.max(0, held.expiresAtMs - Date.now()));
    return () => clearTimeout(timer);
  }, [held]);
  const visible = visibleView(state, subscription.status, Date.now());
  const { line, detail } = myWorkJiraText(state, visible, subscription.status);
  const over = state.event?.state === "ended" || state.event?.state === "unavailable" || subscription.status === "error" || subscription.status === "closed";
  return <View style={{ gap: 4 }}>
    <Text testID="my-work-jira-line" selectable style={{ color: colors.foreground, fontSize: 12 }}>{line}</Text>
    {detail ? <Text testID="my-work-jira-detail" selectable style={{ color: colors.foregroundMuted, fontSize: 11, lineHeight: 16 }}>{detail}</Text> : null}
    {visible ? <PrivateWorkstreams visible={visible} state={state} colors={colors} compact={compact} disabled={disabled}
      onChoose={(key) => dispatch({ type: "choose", key })} onFilter={(text) => dispatch({ type: "filter", text })} onPage={(page) => dispatch({ type: "page", page })} /> : null}
    <Button testID="my-work-jira-disconnect" label={over ? "Close" : "Disconnect"} colors={colors} disabled={disabled} onPress={onClose} />
  </View>;
}

/** My work's own-Jira connection: nothing pairs, reads or shows until the person chooses Connect. */
export function MyWorkJira({ colors, compact, disabled }: { colors: Colors; compact?: boolean; disabled?: boolean }) {
  const [connecting, setConnecting] = useState(false);
  return connecting
    ? <Pairing colors={colors} compact={compact} disabled={disabled} onClose={() => setConnecting(false)} />
    : <View style={{ gap: 4 }}>
      <Text testID="my-work-jira-line" style={{ color: colors.foregroundMuted, fontSize: 11, lineHeight: 16 }}>Jira: not connected. Connect to see the workstreams of your own Jira epics here, paired from a terminal on this same computer.</Text>
      <Button testID="my-work-jira-connect" label="Connect Jira" colors={colors} disabled={disabled} onPress={() => setConnecting(true)} />
    </View>;
}

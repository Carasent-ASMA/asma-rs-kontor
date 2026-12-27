import { useEffect } from "react";
import { View } from "react-native";
import { defineSettings } from "@getpaseo/plugin";
import { useSettings } from "@getpaseo/plugin/client";
import { z } from "zod";
import { Action, Card, Copy, type Colors } from "./page-controls";

export const hideChatTabsSettings = defineSettings({
  id: "hide-chat-tabs", scope: "device", version: 1,
  schema: z.object({ hideChatTabs: z.boolean().default(false) }).strict(),
});

type StyleElement = { textContent: string | null; setAttribute(name: string, value: string): void; remove(): void };
type PageDocument = { head: { appendChild(element: StyleElement): void }; createElement(tag: "style"): StyleElement };
const pageDocument = () => (globalThis as { document?: PageDocument }).document;

/**
 * Paseo's workspace page keeps one tab row per pane, so the rule hides a row only when its selected tab is a chat or
 * a new chat; files, terminals, browsers and unknown kinds keep theirs.
 * ponytail: these test ids and aria-selected are Paseo's private DOM, not a plugin promise. If Paseo renames them the
 * tabs simply show again; the upgrade path is Paseo's own setting once it has one.
 */
export const HIDE_CHAT_TABS_SELECTOR = [
  '[data-testid="workspace-tabs-row"]:has([data-testid^="workspace-tab-agent_"][aria-selected="true"])',
  '[data-testid="workspace-tabs-row"]:has([data-testid^="workspace-tab-draft_"][aria-selected="true"])',
].join(", ");
export const HIDE_CHAT_TABS_CSS = `${HIDE_CHAT_TABS_SELECTOR} { display: none !important; }`;
const STYLE_ATTRIBUTE = "data-kontor-hide-chat-tabs";

/** One counted <style> element for every mounted Kontor sidebar view, removed when the last one lets go. */
let mounted = 0;
let style: StyleElement | null = null;

function holdStyle(document: PageDocument): () => void {
  mounted += 1;
  if (!style) {
    style = document.createElement("style");
    style.setAttribute(STYLE_ATTRIBUTE, "");
    style.textContent = HIDE_CHAT_TABS_CSS;
    document.head.appendChild(style);
  }
  let released = false;
  return () => {
    if (released) return;
    released = true;
    mounted -= 1;
    if (mounted === 0 && style) { style.remove(); style = null; }
  };
}

/** Adds the rule while this Kontor sidebar view is mounted and shown with the device setting on; off or unreadable leaves none. */
export function useHideChatTabs(shown = true): void {
  const state = useSettings(hideChatTabsSettings);
  const on = shown && state.status === "ready" && state.values.hideChatTabs;
  useEffect(() => {
    const document = on ? pageDocument() : undefined;
    return document ? holdStyle(document) : undefined;
  }, [on]);
}

export function HideChatTabsCard({ colors }: { colors: Colors }) {
  const state = useSettings(hideChatTabsSettings);
  const supported = pageDocument() !== undefined;
  const on = state.status === "ready" ? state.values.hideChatTabs : null;
  const note = state.status === "loading" ? "Reading the setting…"
    : state.status !== "ready" ? `The setting could not be read: ${state.error}`
    : state.saveError ? `Not saved: ${state.saveError}` : null;
  return <Card title="Hide chat tabs" colors={colors}>
    <Copy colors={colors}>{supported ? "Hides Paseo's tabs while a chat is open and the Kontor list is shown; the tabs return for a file or terminal." : "This works in the desktop and web app."}</Copy>
    {note ? <Copy colors={colors}>{note}</Copy> : null}
    <View style={{ flexDirection: "row", flexWrap: "wrap" }}>
      {([["Off", false], ["On", true]] as const).map(([label, hideChatTabs]) => <Action key={label} colors={colors} label={label} accessibilityLabel={`Hide chat tabs: ${label}`}
        selected={on === hideChatTabs} disabled={!supported || state.status !== "ready" || state.saving}
        onPress={() => { if (state.status === "ready") void state.save({ hideChatTabs }, state.revision); }} />)}
      {state.status === "invalid" ? <Action colors={colors} label="Reset the setting" disabled={state.saving} onPress={() => { void state.reset(); }} /> : null}
    </View>
  </Card>;
}

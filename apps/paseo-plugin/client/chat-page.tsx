import { useEffect, useState, useSyncExternalStore, type ComponentType } from "react";
import { View } from "react-native";
import { defineSettings } from "@getpaseo/plugin";
import { useAgent, useSettings, type PluginOpenScreenInput, type PluginScreenProps } from "@getpaseo/plugin/client";
import * as paseoUi from "@getpaseo/plugin/client/ui";
import { z } from "zod";
import { sharedStore } from "./installations";
import { Action, Card, Copy, IconButton, type Colors } from "./page-controls";

/** Kontor's own page around one native chat: Paseo draws the tab row on its workspace page only. */
export const CHAT_SCREEN_ID = "chat";

type AgentChatProps = { agentId: string; hostId?: string };
/** Paseo's native chat, offered to plugins from 0.20; undefined in an older app, where chats keep opening in the workspace. */
export const agentChat = () => (paseoUi as { AgentChat?: ComponentType<AgentChatProps> }).AgentChat;

export const chatPageSettings = defineSettings({
  id: "chat-page", scope: "device", version: 1,
  schema: z.object({ withoutTabs: z.boolean().default(false) }).strict(),
});
/** Off while the setting is loading or unreadable: the workspace is where a chat opens by default. */
export function useChatsWithoutTabs(): boolean {
  const state = useSettings(chatPageSettings);
  return state.status === "ready" && state.values.withoutTabs && agentChat() !== undefined;
}

export type ShownChat = { readonly hostId: string; readonly agentId: string };
/**
 * Kontor's open pages in this app, the last opened on top. Paseo keeps a page mounted under every page opened after it,
 * so without this each chat visited would stay loaded behind the current one.
 */
const pages = sharedStore<readonly { readonly chat: ShownChat | null }[]>("kontor.pages@1", []);
const topPage = () => pages.get().at(-1);
/** Registers this page and says whether it is Kontor's top one. A page that shows no chat passes none. */
export function useTopPage(chat?: ShownChat): boolean {
  const { hostId, agentId } = chat ?? {};
  const [page, setPage] = useState<ReturnType<typeof topPage>>();
  useEffect(() => {
    const entry = { chat: hostId && agentId ? { hostId, agentId } : null };
    pages.set([...pages.get(), entry]);
    setPage(entry);
    return () => pages.set(pages.get().filter((other) => other !== entry));
  }, [hostId, agentId]);
  const top = useSyncExternalStore(pages.subscribe, topPage);
  return page !== undefined && page === top;
}
/**
 * The chat on Kontor's top page. Paseo's sidebar slot only reports the chat its own workspace page shows.
 * ponytail: Paseo's New workspace page reports nothing either, so the last chat stays marked there.
 */
export const useShownChat = () => useSyncExternalStore(pages.subscribe, topPage)?.chat ?? null;

/** Paseo asks for a page's title outside React. Kept here and not in the page's address, which a hosted web app sends to its server. */
const titles = new Map<string, string>();
export const chatPageTitle = (params: Readonly<Record<string, string>>) => titles.get(`${params.hostId}:${params.agentId}`) ?? "Chat";
export function chatScreen({ hostId, agentId }: ShownChat, title?: string): PluginOpenScreenInput {
  if (title?.trim()) titles.set(`${hostId}:${agentId}`, title.trim());
  return { screenId: CHAT_SCREEN_ID, params: { hostId, agentId } };
}

/** Paseo's workspace address with that chat's tab open; a fresh load leaves the chat page behind it in history. */
export function workspaceChatUrl(hostId: string, agentId: string, workspaceId: string): string {
  return `/h/${encodeURIComponent(hostId)}/workspace/${encodeURIComponent(workspaceId)}?open=${encodeURIComponent(`agent:${agentId}`)}`;
}

export function ChatPage({ theme: { colors }, host, layout, params, navigation }: PluginScreenProps) {
  const { agentId, hostId = host.id } = params;
  const top = useTopPage(agentId ? { hostId, agentId } : undefined);
  const agent = useAgent(agentId ?? "");
  const AgentChat = agentChat();
  if (!top) return <View style={{ flex: 1, backgroundColor: colors.surface0 }} />;
  return <View testID="kontor-chat-page" style={{ flex: 1, minHeight: 0, backgroundColor: colors.surface0 }}>
    {agentId && AgentChat ? <AgentChat key={`${hostId}:${agentId}`} agentId={agentId} hostId={hostId} />
      : <View style={{ padding: 12, paddingRight: 64 }}><Copy colors={colors}>{agentId ? "This Paseo app cannot show a chat here. Open it in the workspace." : "Choose a chat in the Kontor sidebar."}</Copy></View>}
    {/* Over the chat instead of in a row of its own: the page exists to give that height back. */}
    {agentId && navigation ? <View style={{ position: "absolute", top: 8, right: 16, borderRadius: 7, backgroundColor: colors.surface0 }}>
      <IconButton label="Open in workspace" icon="PanelsTopLeft" colors={colors} onPress={() => {
        const location = (globalThis as { location?: { assign?: (url: string) => void } }).location;
        // Paseo's own navigation pops the chat page out of history; a fresh load keeps Back returning to it.
        if (layout.platform === "web" && agent?.workspaceId && location?.assign) location.assign(workspaceChatUrl(hostId, agentId, agent.workspaceId));
        else if (navigation) navigation.openAgent({ agentId, serverId: hostId });
      }} />
    </View> : null}
  </View>;
}

export function ChatPageSettingsCard({ colors }: { colors: Colors }) {
  const state = useSettings(chatPageSettings);
  const supported = agentChat() !== undefined;
  const on = state.status === "ready" ? state.values.withoutTabs : null;
  const note = state.status === "loading" ? "Reading the setting…"
    : state.status !== "ready" ? `The setting could not be read: ${state.error}`
    : state.saveError ? `Not saved: ${state.saveError}` : null;
  return <Card title="Chats without tabs" colors={colors}>
    <Copy colors={colors}>{supported ? "Chats from the Kontor sidebar open on a page without Paseo's tab row." : "This needs Paseo 0.20 or newer."}</Copy>
    {note ? <Copy colors={colors}>{note}</Copy> : null}
    <View style={{ flexDirection: "row", flexWrap: "wrap" }}>
      {([["Off", false], ["On", true]] as const).map(([label, withoutTabs]) => <Action key={label} colors={colors} label={label} accessibilityLabel={`Chats without tabs: ${label}`}
        selected={on === withoutTabs} disabled={!supported || state.status !== "ready" || state.saving}
        onPress={() => { if (state.status === "ready") void state.save({ withoutTabs }, state.revision); }} />)}
      {state.status === "invalid" ? <Action colors={colors} label="Reset the setting" disabled={state.saving} onPress={() => { void state.reset(); }} /> : null}
    </View>
    <Copy colors={colors} muted small>This device only. Task and subagent lists, files and terminals stay in the workspace.</Copy>
  </Card>;
}

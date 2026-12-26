import type { ComponentType } from "react";
import type { PluginButton, PluginTimelineRendererContribution } from "paseo-sdk/client";
import { callPluginRpc } from "paseo-sdk/host";
import contribute from "../../../paseo-plugin/index.client";
import { logHostEvent } from "./event-log";
import { fakePaseo, HOST_ID, invokeOtherRpc, invokeRpc, otherKontor, otherServer, remotePaseo } from "./runtime";

/**
 * Calls the plugin's real `contribute()` entry with a fixture client context, once
 * per server with a Kontor, and keeps what it registers: the screen, the sidebar
 * row and views, command items and the per-session composer pills. Contribution kinds the plugin does not use are
 * accepted and ignored.
 */
type Screen = { id: string; title: unknown; Component: ComponentType<any> };
type SidebarItem = { id: string; title: string; Component: ComponentType<any> };
export type Pill = { id: string; workspaceId: string; agentId: string; button: PluginButton };
export type HostRoute =
  | { kind: "screen"; screenId: string; params: Record<string, string>; hostId?: string }
  | { kind: "agent"; agentId: string; hostId?: string }
  | { kind: "workspace"; workspaceId: string };

const screens = new Map<string, Screen>();
const sidebar: SidebarItem[] = [];
let sidebarViews: Array<SidebarItem & { serverId: string }> = [];
const pills = new Map<string, Pill>();
const timelineRenderers = new Map<string, PluginTimelineRendererContribution>();
const listeners = new Set<() => void>();
let version = 0;
function changed() { version += 1; for (const listener of listeners) listener(); }
export function subscribeRegistry(listener: () => void) { listeners.add(listener); return () => listeners.delete(listener); }
export function registryVersion() { return version; }
export function contributedScreen(id: string, serverId = HOST_ID) { return screens.get(`${serverId}/${id}`); }
export function contributedSidebar(): readonly SidebarItem[] { return sidebar; }
/** Paseo's sidebar view, chosen by id in the app's settings: of several installations offering it, the first by server draws it. */
export function contributedSidebarView() {
  return [...sidebarViews].sort((left, right) => left.serverId.localeCompare(right.serverId)).find((view) => view.id === "kontor-sidebar") ?? null;
}
export function pillsFor(agentId: string): Pill[] {
  return [...pills.values()].filter((pill) => pill.agentId === agentId && pill.button.visible !== false);
}
/** The plugin timeline renderer registered for one item kind on a server. */
export function contributedTimelineRenderer(kind: string, serverId = HOST_ID): PluginTimelineRendererContribution | undefined {
  return timelineRenderers.get(`${serverId}\u0000${kind}`);
}

let openScreenHandler: (route: HostRoute) => void = () => undefined;
export function setOpenScreenHandler(handler: (route: HostRoute) => void) { openScreenHandler = handler; }

const cleanup = () => undefined;
const createClient = (serverId: string) => { const main = serverId === HOST_ID, client = {
  paseo: main ? fakePaseo : remotePaseo,
  rpc: (contract: never, input: unknown) => callPluginRpc(contract, main ? invokeRpc : invokeOtherRpc, input as never),
  openScreen(input: { screenId: string; params?: Record<string, string> }) {
    logHostEvent("openScreen", `${input.screenId} ${JSON.stringify(input.params ?? {})}`);
    openScreenHandler({ kind: "screen", screenId: input.screenId, params: input.params ?? {}, hostId: serverId });
  },
  openSurface(id: string) { client.openScreen({ screenId: id }); },
  openSettings() { return undefined; },
  playAudio: async () => undefined,
  addScreen(contribution: Screen) { const key = `${serverId}/${contribution.id}`; screens.set(key, contribution); changed(); return () => { screens.delete(key); changed(); }; },
  // Paseo shows one row for the same item of several installations.
  addSidebarHeaderItem(contribution: SidebarItem) { if (main) { sidebar.push(contribution); changed(); } return cleanup; },
  addSidebarFooterItem: () => cleanup,
  addSidebarView(contribution: SidebarItem) {
    const view = { ...contribution, serverId };
    sidebarViews.push(view); changed();
    return () => { sidebarViews = sidebarViews.filter((other) => other !== view); changed(); };
  },
  addSettingsScreen: () => cleanup,
  addWorkspacePanel: () => cleanup,
  addCommandCenterItem: () => cleanup,
  addSlashCommand: () => cleanup,
  addAttachmentSource: () => cleanup,
  addTheme: () => cleanup,
  addTimelineTransformer: () => cleanup,
  addTimelineRenderer(contribution: PluginTimelineRendererContribution) {
    const key = `${serverId}\u0000${contribution.kind}`;
    timelineRenderers.set(key, contribution);
    changed();
    return () => { if (timelineRenderers.get(key) === contribution) { timelineRenderers.delete(key); changed(); } };
  },
  addSurface: () => cleanup,
  addSidebarItem: () => cleanup,
  openPanel: () => undefined,
  addHeaderButton: () => ({ update: () => undefined, remove: () => undefined }),
  addComposerPill(contribution: Pill) {
    if (!main) return { update: cleanup, remove: cleanup };
    const key = `${contribution.agentId}:${contribution.id}`;
    pills.set(key, { ...contribution });
    changed();
    return {
      update(patch: Partial<PluginButton>) { const current = pills.get(key); if (current) { pills.set(key, { ...current, button: { ...current.button, ...patch } }); changed(); } },
      remove() { if (pills.delete(key)) changed(); },
    };
  },
}; return client; };

for (const serverId of otherKontor ? [HOST_ID, otherServer] : [HOST_ID]) contribute(createClient(serverId) as never);

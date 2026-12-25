import { useEffect, useMemo, useRef, useState } from "react";
import { Pressable, ScrollView, Text, View } from "react-native";
import {
  useAgents,
  useHosts,
  useWorkspaces,
  type AgentRef,
  type PluginHostSummary,
  type PluginOpenScreenInput,
  type PluginSidebarViewProps,
  type WorkspaceRef,
} from "@getpaseo/plugin/client";
import { Icon, useToast } from "@getpaseo/plugin/client/react-native";
import { ServerChoices, selectSessionServer, serverName, useSessionServer } from "./session-server";
import { AnchoredMenu } from "./anchored-menu";
import { ControlHelpProvider } from "./control-help";
import { useChatsWithoutTabs, useShownChat, type ShownChat } from "./chat-page";
import { drawSidebarFor, useInstallations, type Installation } from "./installations";
import { recordVisit } from "./recent-sessions";
import { SidebarFailureBoundary } from "./sidebar-failure";
import { handOffOpen, openCreatedSession, openSessionById, openTakeoverSuccessor, withdrawHandOff, type HandOffTarget, type SessionNavigation } from "./session-actions";
import { useStartSwitch } from "./start-switch-sheet";
import { useSessionDirectory } from "./use-session-directory";
import { CONTROL_HEIGHT } from "./page-controls";
import { outlineFrame } from "./session-status-ink";

/**
 * Paseo draws one view per id for the whole app, from the first installation in host order. Every Kontor offering this
 * id also knows how to step aside for the shown server's own one, so an older build elsewhere never keeps the sidebar.
 */
export const KONTOR_SIDEBAR_VIEW_ID = "kontor-sidebar";
/** Ids of builds that never step aside: with the server picker, and before it. */
export const LEGACY_SIDEBAR_VIEW_IDS = ["kontor-servers", "kontor"] as const;

/**
 * Paseo's own client state supplies the refs its navigation accepts: `useAgents` and `useWorkspaces` return the refs
 * the app interns for this host, so Kontor never reconstructs a ref key by hand. The hooks exist from 0.16, and the
 * sidebar view only mounts on an app that has `addSidebarView`.
 */
export type SidebarRefs = {
  readonly agents: ReadonlyMap<string, AgentRef>;
  readonly workspaces: ReadonlyMap<string, WorkspaceRef>;
};

/** Kontor opens sessions by id; the sidebar slot navigates by ref. Paseo closes the compact sidebar itself after either call. */
export function screenNavigation(hostId: string, navigation: PluginSidebarViewProps["navigation"], refs: SidebarRefs): SessionNavigation {
  const unavailable = (entity: "session" | "workspace") => new Error(`That ${entity} is no longer listed on this host. Refresh the list and try again.`);
  return {
    openAgent: ({ agentId, serverId }) => {
      const ref = refs.agents.get(agentId);
      if (!ref || ref.hostId !== (serverId ?? hostId)) throw unavailable("session");
      navigation.openAgent(ref);
    },
    openWorkspace: ({ workspaceId, serverId }) => {
      const ref = refs.workspaces.get(workspaceId);
      if (!ref || ref.hostId !== (serverId ?? hostId)) throw unavailable("workspace");
      navigation.openWorkspace(ref);
    },
  };
}

/** Hands one request to Kontor's screen, as the composer popover does; a refused open withdraws it and says why. */
export function openKontor(openScreen: (input: PluginOpenScreenInput) => void, screenId: string, key: string, handoffHost?: string): string | null {
  try { openScreen({ screenId, params: { target: key, ...(handoffHost ? { handoffHost } : {}) } }); return null; }
  catch (error) { withdrawHandOff(key); return error instanceof Error && error.message ? error.message : "Paseo could not open Kontor."; }
}

/** The shown host rides along so a screen opened on another host can browse it instead of ignoring the tile. */
type OpenKontor = (key: string, handoffHost: string) => string | null;
/** Opens one chat on Kontor's own page, which has no tab row. */
type OpenChat = (chat: ShownChat, title?: string) => void;

/**
 * Follow the focused session or workspace until the user picks a server. Keep a missing selection
 * offline so a disconnect never silently redirects the user to a different server.
 */
export function sidebarHost(active: { readonly agent: { readonly hostId: string } | null; readonly workspace: { readonly hostId: string } | null }, hosts: readonly PluginHostSummary[], selected?: string): {
  hostId: string; label: string; status: PluginHostSummary["status"];
} | null {
  const hostId = selected ?? active.agent?.hostId ?? active.workspace?.hostId ?? (hosts.find((host) => host.status === "online") ?? hosts[0])?.serverId ?? null;
  if (!hostId) return null;
  const host = hosts.find((candidate) => candidate.serverId === hostId);
  return { hostId, label: host?.label ?? hostId, status: host?.status ?? "offline" };
}

/** The session in front of the user: Paseo reports its own workspace page's, and nothing at all on Kontor's chat page. */
function useShownSession({ agent, workspace }: PluginSidebarViewProps["active"]): { readonly hostId: string; readonly id: string } | null {
  const chat = useShownChat();
  return agent ?? (workspace || !chat ? null : { hostId: chat.hostId, id: chat.agentId });
}

export function KontorSidebarView(props: PluginSidebarViewProps & { onOpenKontor: OpenKontor; onOpenChat: OpenChat; installation: Installation }) {
  const hosts = useHosts();
  const host = sidebarHost({ agent: useShownSession(props.active), workspace: props.active.workspace }, hosts, useSessionServer());
  const hostId = host?.hostId, installations = useInstallations();
  useEffect(() => { if (hostId) drawSidebarFor(hostId); }, [hostId, installations]);
  if (!host) return <Text style={{ color: props.theme.colors.foregroundMuted, fontSize: 12, lineHeight: 16, padding: 12 }}>No Paseo host connected.</Text>;
  // That server's own Kontor takes over, so New chat, projects and every action here are its own. Until this one has
  // joined it cannot step aside, so it goes on listing that server's sessions instead of leaving the sidebar empty.
  const drawer = installations.get(host.hostId);
  if (drawer && drawer !== props.installation && [...installations.values()].includes(props.installation)) return null;
  // Inside the hand-over above: a list that fails must not keep another server's own Kontor from taking the sidebar.
  return <SidebarFailureBoundary colors={props.theme.colors} resetKey={JSON.stringify([host.hostId, props.active.agent?.id])}>
    <HostSidebar key={host.hostId} {...props} hosts={hosts} hostId={host.hostId} hostLabel={host.label} hostStatus={host.status} />
  </SidebarFailureBoundary>;
}

/**
 * The third surface of Kontor's Start or switch body, after the screen's sheet and the composer popover: the same state
 * tiles, search and session directory. A server without its own Kontor in this app offers native session navigation only.
 * Unlike the popover it has native navigation, so a row opens its session directly and stays put beside the conversation.
 * The server picker belongs to the sidebar. It never writes the organization or project settings.
 * The session the focused pane shows on this host is a Last visited visit, recorded when the view mounts and whenever
 * that session changes, whatever opened it. While another sidebar view is selected or the sidebar is collapsed this
 * view is not mounted, so nothing is recorded.
 */
function HostSidebar({ theme, layout, active, navigation, dismiss, onOpenKontor, onOpenChat, hosts, hostId, hostLabel, hostStatus }: PluginSidebarViewProps & {
  onOpenKontor: OpenKontor; onOpenChat: OpenChat; hosts: readonly PluginHostSummary[]; hostId: string; hostLabel: string; hostStatus: PluginHostSummary["status"];
}) {
  const directory = useSessionDirectory({ hostId, hostStatus, claimOwner: false });
  const toast = useToast();
  const root = useRef<View | null>(null);
  const trigger = useRef<View | null>(null);
  const [size, setSize] = useState({ width: 0, height: 0 });
  const [choosing, setChoosing] = useState(false);
  const { colors } = theme;
  const selectable = hosts.some(host => host.serverId !== hostId);
  const agentRefs = useAgents({ hosts: [hostId] });
  const workspaceRefs = useWorkspaces({ hosts: [hostId] });
  const refs = useMemo<SidebarRefs>(() => ({
    agents: new Map(agentRefs.map((ref) => [ref.id, ref])),
    workspaces: new Map(workspaceRefs.map((ref) => [ref.id, ref])),
  }), [agentRefs, workspaceRefs]);
  const withoutTabs = useChatsWithoutTabs(), { entries } = directory.state;
  const open = useMemo(() => screenNavigation(hostId, withoutTabs ? { ...navigation, openAgent: (ref) => {
    onOpenChat({ hostId: ref.hostId, agentId: ref.id }, entries.find((entry) => entry.id === ref.id)?.title);
    dismiss();
  } } : navigation, refs), [hostId, navigation, refs, withoutTabs, onOpenChat, dismiss, entries]);
  const shown = useShownSession(active);
  const shownId = shown?.hostId === hostId ? shown.id : null;
  // Keyed on the id: the host hands a new `active.agent` object on every render, which would re-stamp the visit each time.
  useEffect(() => { if (shownId !== null) recordVisit(hostId, shownId); }, [hostId, shownId]);
  const openPage = (target: Extract<HandOffTarget, { kind: "overview" | "view" }>) => {
    const failure = onOpenKontor(handOffOpen(hostId, target), hostId);
    if (failure) toast.error(failure); else dismiss();
  };
  const { header, body, footer, overlay } = useStartSwitch({
    sidebar: true, root, rootSize: size, compact: layout.compact, colors: theme.colors, hostId, hostStatus, directory: directory.state, canOpen: true, frameHeight: size.height,
    currentId: shownId,
    initialScope: active.workspace?.hostId === hostId ? { workspaceId: active.workspace.id } : {},
    onOpen: (entry) => {
      const result = openSessionById({ entries: directory.state.entries, id: entry.id, serverId: hostId, navigation: open });
      if (!result.ok) toast.error(result.message);
    },
    onOpenTakeover: (outcome) => openTakeoverSuccessor({ outcome, serverId: hostId, navigation: open }),
    isListed: id => refs.agents.get(id)?.hostId === hostId,
    onOpenCreated: (outcome) => openCreatedSession({ outcome, serverId: hostId, navigation: open }),
    onOverview: () => openPage({ kind: "overview" }),
    onShowView: (view) => openPage({ kind: "view", ...view }),
    onClose: dismiss,
  });
  return <ControlHelpProvider colors={theme.colors}>
    <View ref={root} collapsable={false} testID="kontor-sidebar-view" onLayout={({ nativeEvent: { layout: { width, height } } }) => setSize({ width, height })}
      style={{ flex: 1, minHeight: 0, gap: 4, paddingHorizontal: 8, paddingTop: 8, backgroundColor: theme.colors.surface0 }}>
      {selectable ? <Pressable ref={trigger} testID="kontor-server-switch" accessibilityRole="button"
        accessibilityLabel={`Switch server, ${serverName(hosts, hostId, hostLabel)}, ${hostStatus}`} accessibilityState={{ expanded: choosing }}
        onPress={() => setChoosing(open => !open)}
        style={({ pressed }) => ({ flexDirection: "row", alignItems: "center", gap: 6, minHeight: CONTROL_HEIGHT, ...outlineFrame(colors, false, 9),
          backgroundColor: pressed ? colors.surface2 : colors.surface1, borderRadius: 7 })}>
        <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>Server</Text>
        <Text testID="kontor-sidebar-host" numberOfLines={1} ellipsizeMode="middle"
          style={{ flex: 1, color: colors.foreground, fontSize: 13, fontWeight: "600" }}>{serverName(hosts, hostId, hostLabel)}</Text>
        <Text style={{ color: hostStatus === "online" ? colors.foregroundMuted : colors.statusWarning, fontSize: 12, lineHeight: 16 }}>{hostStatus}</Text>
        <Icon name="ChevronDown" size={15} color={colors.foregroundMuted} />
      </Pressable> : <Text testID="kontor-sidebar-host" accessibilityLabel={`Sessions on ${hostLabel} (${hostStatus})`} numberOfLines={1}
        style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16, paddingHorizontal: 1 }}>{`${hostLabel} · ${hostStatus}`}</Text>}
      {header}{body}{footer}{overlay}
      {selectable && choosing ? <AnchoredMenu testID="kontor-server-menu" label="Switch server" anchor={trigger} root={root} rootSize={size}
        placement={{ align: "stretch", width: size.width, maxHeight: 360 }} colors={colors} onClose={() => setChoosing(false)}>
        <ScrollView keyboardShouldPersistTaps="handled">
          <ServerChoices hosts={hosts} colors={colors} selected={hostId}
            onSelect={id => { setChoosing(false); selectSessionServer(id); }} />
        </ScrollView>
      </AnchoredMenu> : null}
    </View>
  </ControlHelpProvider>;
}

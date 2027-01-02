import { contributeChipOrder } from "./client/chip-settings";
import { nativePills, hasPillItems, webPills } from "./client/hide-subagents";
import { contributeTeams } from "./client/team-control";
import { createElement, useEffect } from "react";
import type {
  PluginClientContext,
  PluginScreenProps,
  PluginSidebarItemProps,
  PluginSidebarViewContribution,
} from "@getpaseo/plugin/client";
import { useHosts } from "@getpaseo/plugin/client";
import { SidebarRow } from "@getpaseo/plugin/client/ui";
import { contributeKontorChip } from "./client/kontor-chip";
import { contributePromotionCommand } from "./client/promotion-command";
import { registerTopicOffer } from "./client/topic-offer";
import { registerLimitNote } from "./client/limit-switch";
import { KontorScreen } from "./client/kontor-screen";
import { contributePlanControl } from "./client/plan-control";
import { handOffOpen } from "./client/session-actions";
import { contributeGoalControl } from "./client/goal-control";
import { installationOf, joinInstallations, type Installation } from "./client/installations";
import { readPagesUntilJoined } from "./client/session-pages";
import { sessionServer, subscribeSessionServer } from "./client/session-server";
import { KONTOR_SIDEBAR_VIEW_ID, KontorSidebarView, LEGACY_SIDEBAR_VIEW_IDS, openKontor } from "./client/sidebar-view";
import { SWITCH_SHEET } from "./client/start-switch-sheet";
import {
  disposeRetainedDirectories,
  startHostDirectory,
} from "./client/use-session-directory";
import { forgetWorkspaceDirectories } from "./client/use-workspace-directory";

import { registerSummaryAttachments, SummaryAttachmentAvailability } from "./client/summary-attachments";
import { HostMonitorFooterItem } from "./client/host-monitor/footer";
import { readProjectHost } from "./shared/project-folders";
import { readSessionPage } from "./shared/session-page";
import { readSessionSubagents } from "./shared/session-subagents";

export const SESSIONS_SCREEN_ID = "sessions";
export const SESSIONS_SIDEBAR_ID = "sessions";
export const SESSIONS_COMMAND_ID = "sessions";
export const BACK_COMMAND_ID = "back-to-kontor";
export const SWITCH_COMMAND_ID = "start-or-switch";
export const HOST_MONITOR_FOOTER_ID = "host-monitor";
const JOIN_RETRY_MS = 5_000;

/** The part of Paseo's sidebar view controller used here. It exists from 0.21; before that the old id keeps working. */
type SidebarViewController = {
  isActive(viewId: string): boolean;
  select(viewId: string): Promise<void>;
  subscribe(listener: () => void): () => void;
};

function runCleanup(
  label: string,
  action: () => void | Promise<void>,
): void {
  try {
    void Promise.resolve(action()).catch((error) => {
      console.error(`Kontor ${label} cleanup failed`, error);
    });
  } catch (error) {
    console.error(`Kontor ${label} cleanup failed`, error);
  }
}

// A new request must reach the screen even when Paseo reuses the mounted route.
function overviewEntry() {
  return { screenId: SESSIONS_SCREEN_ID, params: { tab: "Overview", at: String(Date.now()) } };
}

/** Overview of the server chosen in Kontor: on its own Kontor when it has one in this app, otherwise here. */
function openOverview(openScreen: PluginClientContext["openScreen"]) {
  const chosen = installationOf(sessionServer());
  if (chosen) chosen.open(); else openScreen(overviewEntry());
}

function SessionsSidebarItem({
  host,
  currentScreen,
  openScreen,
}: PluginSidebarItemProps) {
  const hostStatus = useHosts().find((candidate) => candidate.serverId === host.id)?.status ?? "offline";
  useEffect(() => {
    startHostDirectory(host.id, hostStatus);
  }, [host.id, hostStatus]);
  return (
    <SidebarRow
      icon="Building2"
      label="Kontor"
      active={currentScreen?.screenId === SESSIONS_SCREEN_ID}
      onPress={() => openOverview(openScreen)}
    />
  );
}

export default function contribute(client: PluginClientContext): () => void {
  const summaryAttachments = registerSummaryAttachments(client);
  const SummaryScreen = (props: PluginScreenProps) => createElement(SummaryAttachmentAvailability.Provider, { value: summaryAttachments.available }, createElement(KontorScreen, { ...props, teamPills: hasPillItems(client), webPills: webPills(client), mobileClient: nativePills(client) ? client : undefined }));
  contributePromotionCommand(client);
  const cleanups = [
    registerTopicOffer(client, SESSIONS_SCREEN_ID),
    registerLimitNote(client),
    client.addScreen({
      id: SESSIONS_SCREEN_ID,
      title: "Kontor",
      Component: SummaryScreen,
    }),
    client.addSidebarHeaderItem({
      id: SESSIONS_SIDEBAR_ID,
      title: "Kontor",
      Component: SessionsSidebarItem,
    }),
    client.addCommandCenterItem({
      id: SESSIONS_COMMAND_ID,
      title: "Open Kontor",
      icon: "Building2",
      keywords: ["sessions", "agents", "navigator", "kontor"],
      context: "global",
      onSelect({ openScreen }) {
        openOverview(openScreen);
      },
    }),
    // The composer's Kontor pill as a command, for the Command Center of an opened session.
    client.addCommandCenterItem({
      id: BACK_COMMAND_ID,
      title: "Back to Kontor",
      icon: "ArrowLeft",
      keywords: ["back", "return", "kontor", "sessions"],
      context: "agent",
      onSelect({ openScreen }) {
        openOverview(openScreen);
      },
    }),
    client.addCommandCenterItem({
      id: SWITCH_COMMAND_ID,
      title: "Start or switch Kontor session…",
      icon: "History",
      keywords: ["recent", "switch", "jump", "last", "visited", "new", "start", "lsa", "adam", "kontor", "sessions"],
      context: "global",
      onSelect({ openScreen }) {
        openScreen({ screenId: SESSIONS_SCREEN_ID, params: { sheet: SWITCH_SHEET, at: String(Date.now()) } });
      },
    }),
  ];
  let stopped = false;
  let ownServerId: string | undefined;
  let stopFooter: (() => void) | undefined;
  const offerFooter = () => {
    stopFooter ??= client.addSidebarFooterItem({
      id: HOST_MONITOR_FOOTER_ID,
      title: "Host monitor",
      Component: HostMonitorFooterItem,
    });
  };
  const withdrawFooter = () => {
    const stop = stopFooter;
    stopFooter = undefined;
    stop?.();
  };
  // Paseo draws a plugin footer item from the route's host or its remembered host, not from Kontor's chosen server.
  // Only the chosen server's Kontor offers the monitor, so its readings and settings follow the server picker.
  const followSessionServer = () => {
    if (stopped) return;
    const chosen = sessionServer();
    if (ownServerId === undefined || chosen === undefined || chosen === ownServerId) offerFooter();
    else withdrawFooter();
  };
  offerFooter();
  const stopFollowingSessionServer = subscribeSessionServer(followSessionServer);
  const chips = contributeChipOrder(client);
  cleanups.push(chips.stop);
  const stopGoalControl = contributeGoalControl(chips.forChip("Goal"), agentId => {
    if (!ownServerId) return "Kontor is still connecting to this host.";
    const key = handOffOpen(ownServerId, { kind: "session", agentId });
    return openKontor(input => client.openScreen(input), SESSIONS_SCREEN_ID, key, ownServerId);
  });
  const stopReturnControl = contributeKontorChip(chips.forChip("Kontor"), SESSIONS_SCREEN_ID, summaryAttachments.available);
  const stopPlanControl = contributePlanControl(chips.forChip("Plan"), SESSIONS_SCREEN_ID);
  const controller = (client as PluginClientContext & { readonly sidebarView?: SidebarViewController }).sidebarView;
  // Paseo lists every offered id and lets a plugin see and move only a choice of an id it offers. So the old ids are
  // offered just long enough to look for a saved choice of one and move it.
  // ponytail: drop the old ids once no host runs a build that has only them.
  let adopting = false;
  const present: Array<() => void> = [], older: Array<() => void> = [];
  const offer = (into: Array<() => void>, ids: readonly string[]) => { if (!into.length) into.push(...ids.map((id) => client.addSidebarView({ ...sidebarView, id }))); };
  const withdraw = (from: Array<() => void>) => from.splice(0).forEach((remove) => runCleanup("sidebar view", remove));
  const adoptLegacyChoice = () => {
    if (!present.length) return;
    offer(older, LEGACY_SIDEBAR_VIEW_IDS);
    if (!controller) return; // An older Paseo cannot move a choice, so there the old ids stay.
    if (!LEGACY_SIDEBAR_VIEW_IDS.some((id) => controller.isActive(id))) return withdraw(older);
    if (adopting) return;
    adopting = true; // Stays true after a failure: Paseo may announce the rolled back choice, which would call this again.
    controller.select(KONTOR_SIDEBAR_VIEW_ID).then(() => { adopting = false; adoptLegacyChoice(); }, (error: unknown) => console.error("Kontor sidebar view could not be selected", error));
  };
  const installation: Installation = {
    show() { if (present.length) return; offer(present, [KONTOR_SIDEBAR_VIEW_ID]); adoptLegacyChoice(); },
    hide() { withdraw(present); withdraw(older); },
    open() { client.openScreen(overviewEntry()); },
    readPage: (input) => client.rpc(readSessionPage, input),
    readSubagents: (input) => client.rpc(readSessionSubagents, input),
  };
  const sidebarView: Omit<PluginSidebarViewContribution, "id"> = {
    title: "Kontor",
    description: "Start or switch: session states, search and your desks, epics and workspaces.",
    Component: (props) => createElement(KontorSidebarView, {
      ...props, installation,
      onOpenKontor: (key: string, handoffHost: string) => openKontor((input) => client.openScreen(input), SESSIONS_SCREEN_ID, key, handoffHost),
    }),
  };
  const stopAdopting = controller?.subscribe(adoptLegacyChoice);
  installation.show();
  let leave: (() => void) | undefined, retry: ReturnType<typeof setTimeout> | undefined;
  const join = () => void client.rpc(readProjectHost, {}).then(
    (serverId) => {
      if (stopped) return;
      ownServerId = serverId;
      followSessionServer();
      leave = joinInstallations(serverId, installation);
      readPagesUntilJoined(null);
      // The composer pills follow this server's session list. Paseo may never draw this installation's own row or screen.
      startHostDirectory(serverId);
      cleanups.push(contributeTeams(chips.forChip("Teams"), serverId));
    },
    () => { if (!stopped) retry = setTimeout(join, JOIN_RETRY_MS); });
  // Without plugin calls this app cannot say which server this Kontor belongs to; its sidebar then works alone.
  if (typeof client.rpc === "function") {
    readPagesUntilJoined(installation.readPage);
    join();
  }
  return () => {
    runCleanup("summary attachments", summaryAttachments.remove);
    runCleanup("retained directories", () => disposeRetainedDirectories());
    readPagesUntilJoined(null);
    runCleanup("workspace directories", forgetWorkspaceDirectories);
    if (stopAdopting) runCleanup("sidebar view choice", stopAdopting);
    stopped = true;
    runCleanup("session server choice", stopFollowingSessionServer);
    clearTimeout(retry);
    // Leaves first: the other installations offer their sidebar again before this one disappears.
    if (leave) runCleanup("installation", leave);
    installation.hide();
    runCleanup("plan control", stopPlanControl);
    runCleanup("return control", stopReturnControl);
    runCleanup("goal control", stopGoalControl);
    for (const cleanup of cleanups) {
      runCleanup("contribution", cleanup);
    }
    runCleanup("host monitor footer", withdrawFooter);
  };
}

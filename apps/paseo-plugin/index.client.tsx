import { createElement, useEffect } from "react";
import type {
  PluginClientContext,
  PluginScreenProps,
  PluginSidebarItemProps,
  PluginSidebarViewContribution,
} from "@getpaseo/plugin/client";
import { useHosts } from "@getpaseo/plugin/client";
import { SidebarRow } from "@getpaseo/plugin/client/ui";
import { contributeReturnControl } from "./client/return-control";
import { contributePromotionCommand } from "./client/promotion-command";
import { registerTopicOffer } from "./client/topic-offer";
import { KontorScreen } from "./client/kontor-screen";
import { contributePlanControl } from "./client/plan-control";
import { KONTOR_SIDEBAR_VIEW_ID, KontorSidebarView, LEGACY_SIDEBAR_VIEW_ID, openKontor } from "./client/sidebar-view";
import { SWITCH_SHEET } from "./client/start-switch-sheet";
import {
  disposeRetainedDirectories,
  startHostDirectory,
} from "./client/use-session-directory";
import { forgetWorkspaceDirectories } from "./client/use-workspace-directory";

import { registerSummaryAttachments, SummaryAttachmentAvailability } from "./client/summary-attachments";
import { HostMonitorFooterItem } from "./client/host-monitor/footer";

export const SESSIONS_SCREEN_ID = "sessions";
export const SESSIONS_SIDEBAR_ID = "sessions";
export const SESSIONS_COMMAND_ID = "sessions";
export const BACK_COMMAND_ID = "back-to-kontor";
export const SWITCH_COMMAND_ID = "start-or-switch";
export const HOST_MONITOR_FOOTER_ID = "host-monitor";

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
      onPress={() => openScreen(overviewEntry())}
    />
  );
}

export default function contribute(client: PluginClientContext): () => void {
  const summaryAttachments = registerSummaryAttachments(client);
  const SummaryScreen = (props: PluginScreenProps) => createElement(SummaryAttachmentAvailability.Provider, { value: summaryAttachments.available }, createElement(KontorScreen, props));
  contributePromotionCommand(client);
  const cleanups = [
    registerTopicOffer(client, SESSIONS_SCREEN_ID),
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
        openScreen(overviewEntry());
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
        openScreen(overviewEntry());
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
    client.addSidebarFooterItem({
      id: HOST_MONITOR_FOOTER_ID,
      title: "Host monitor",
      Component: HostMonitorFooterItem,
    }),
  ];
  const stopReturnControl = contributeReturnControl(client, SESSIONS_SCREEN_ID, summaryAttachments.available);
  const stopPlanControl = contributePlanControl(client, SESSIONS_SCREEN_ID);
  const sidebarView: Omit<PluginSidebarViewContribution, "id"> = {
    title: "Kontor",
    description: "Start or switch: session states, search and your desks, epics and workspaces.",
    Component: (props) => createElement(KontorSidebarView, {
      ...props,
      onOpenKontor: (key: string, handoffHost: string) => openKontor((input) => client.openScreen(input), SESSIONS_SCREEN_ID, key, handoffHost),
    }),
  };
  const stopSidebarView = client.addSidebarView({ ...sidebarView, id: KONTOR_SIDEBAR_VIEW_ID });
  // Owning the old id is what lets this installation see and move a saved choice of it.
  // ponytail: both ids are listed in Settings and either one works; drop the old id once no host runs a build that has only it.
  const stopLegacySidebarView = client.addSidebarView({ ...sidebarView, id: LEGACY_SIDEBAR_VIEW_ID });
  const controller = (client as PluginClientContext & { readonly sidebarView?: SidebarViewController }).sidebarView;
  // One attempt at a time, and none after a failure: Paseo may announce the rolled back choice, which would call this again.
  let adopting = false;
  const adoptLegacyChoice = () => {
    if (adopting || !controller?.isActive(LEGACY_SIDEBAR_VIEW_ID)) return;
    adopting = true;
    controller.select(KONTOR_SIDEBAR_VIEW_ID).then(() => { adopting = false; }, (error: unknown) => console.error("Kontor sidebar view could not be selected", error));
  };
  const stopAdopting = controller?.subscribe(adoptLegacyChoice);
  adoptLegacyChoice();
  return () => {
    runCleanup("summary attachments", summaryAttachments.remove);
    runCleanup("retained directories", () => disposeRetainedDirectories());
    runCleanup("workspace directories", forgetWorkspaceDirectories);
    if (stopAdopting) runCleanup("sidebar view choice", stopAdopting);
    runCleanup("sidebar view", stopSidebarView);
    runCleanup("legacy sidebar view", stopLegacySidebarView);
    runCleanup("plan control", stopPlanControl);
    runCleanup("return control", stopReturnControl);
    for (const cleanup of cleanups) {
      runCleanup("contribution", cleanup);
    }
  };
}

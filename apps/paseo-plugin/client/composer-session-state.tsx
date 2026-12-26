import type { PluginButtonIconProps } from "@getpaseo/plugin/client";
import { Icon } from "@getpaseo/plugin/client/react-native";
import { View } from "react-native";
import type { DirectoryEntry, DirectoryState } from "./session-directory";
import { sessionState, STATE_LABELS, type OrganizationState } from "./session-organization";
import { sessionStatusInk } from "./session-status-ink";
import { ComposerPulse } from "./composer-pulse";

/** Kontor's building mark, as in the sidebar, in the state's ink, muted while only last known; the title names the state. */
function stateIcon(state: OrganizationState, lastKnown: boolean) {
  const status = state === "failed" ? "error" : state;
  return function ComposerSessionIcon({ theme, size }: PluginButtonIconProps) {
    return <View accessible={false} accessibilityElementsHidden importantForAccessibility="no-hide-descendants" aria-hidden>
      {state === "running" && !lastKnown
        ? <ComposerPulse colors={theme.colors} size={size} />
        : <Icon name="Building2" size={size}
          color={lastKnown ? theme.colors.foregroundMuted : sessionStatusInk(status, theme.colors)} />}
    </View>;
  };
}

function iconsFor(state: OrganizationState) {
  return { current: stateIcon(state, false), lastKnown: stateIcon(state, true) };
}

// Stable component identities keep ordinary metadata updates from remounting the icon.
const icons: Record<OrganizationState, ReturnType<typeof iconsFor>> = {
  needs_input: iconsFor("needs_input"),
  failed: iconsFor("failed"),
  running: iconsFor("running"),
  waiting: iconsFor("waiting"),
  attention: iconsFor("attention"),
  idle: iconsFor("idle"),
  initializing: iconsFor("initializing"),
  closed: iconsFor("closed"),
};

/** Presentation of this exact directory entry, never a second state evaluator or read. */
export function composerSessionPresentation(
  entry: DirectoryEntry,
  directory: Pick<DirectoryState, "live">,
  title: string,
) {
  const state = sessionState(entry);
  return {
    title: `${title} · ${directory.live ? "" : "Last known: "}${STATE_LABELS[state]}`,
    icon: directory.live ? icons[state].current : icons[state].lastKnown,
  };
}

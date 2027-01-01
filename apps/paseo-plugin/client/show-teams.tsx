import { View } from "react-native";
import { defineSettings } from "@getpaseo/plugin";
import { useSettings } from "@getpaseo/plugin/client";
import { z } from "zod";
import { Action, Card, Copy, type Colors } from "./page-controls";

// Separate from hide-subagents-chip so an existing device never opts in on upgrade.
export const teamsDisplay = defineSettings({
  id: "show-teams-chip", scope: "device", version: 1,
  schema: z.object({ show: z.boolean().default(false) }).strict(),
});

export function ShowTeamsCard({ colors, supported }: { colors: Colors; supported: boolean }) {
  const state = useSettings(teamsDisplay);
  const note = state.status === "loading" ? "Reading the setting…"
    : state.status !== "ready" ? `The setting could not be read: ${state.error}`
    : state.saveError ? `Not saved: ${state.saveError}` : null;
  return <Card title="Show Teams chip" colors={colors}>
    <Copy colors={colors}>{supported
      ? "Show Teams in lead chats on this device. Off keeps Paseo’s Subagents chip visible."
      : "Update Paseo to use the Teams chip on this device."}</Copy>
    {supported && note ? <Copy colors={colors}>{note}</Copy> : null}
    {supported ? <View style={{ flexDirection: "row", flexWrap: "wrap" }}>
      {([["Off", false], ["On", true]] as const).map(([label, show]) => <Action key={label} colors={colors} label={label}
        accessibilityLabel={`Show Teams chip: ${label}`} selected={state.status === "ready" && state.values.show === show}
        disabled={state.status !== "ready" || state.saving}
        onPress={() => { if (state.status === "ready" && !state.saving) void state.save({ show }, state.revision); }} />)}
      {state.status === "invalid" ? <Action colors={colors} label="Reset the setting" disabled={state.saving} onPress={() => { void state.reset(); }} /> : null}
    </View> : null}
  </Card>;
}

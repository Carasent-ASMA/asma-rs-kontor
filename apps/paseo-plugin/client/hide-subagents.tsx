import { createElement, useEffect, useState, type ComponentType } from "react";
import { View } from "react-native";
import { defineSettings, type PluginAgentSnapshot } from "@getpaseo/plugin";
import { useAgents, useSettings, type PluginClientContext } from "@getpaseo/plugin/client";
import { z } from "zod";
import { readSessionSubagents } from "../shared/session-subagents";
import type { TeamSnapshot } from "../shared/team-runs";
import { Action, Card, Copy, type Colors } from "./page-controls";

export const subagentDisplay = defineSettings({
  id: "hide-subagents-chip", scope: "device", version: 1,
  schema: z.object({ hide: z.boolean().default(false) }).strict(),
});

// The SDK floor predates declarative pills. The per-tab API also works on
// mobile, where the optional CSS for the native trigger is unavailable.
export type Tab = { host: { id: string }; workspaceId: string; agentId: string };
type Pills = { addComposerPillItem(item: { id: string; title: string; Component: ComponentType<Tab> }): () => void };
export function hasPillItems(client: PluginClientContext): client is PluginClientContext & Pills {
  return typeof (client as Partial<Pills>).addComposerPillItem === "function";
}
export function webPills(client: PluginClientContext) {
  const web = globalThis as { document?: unknown; CSS?: { supports?(value: string): boolean } };
  return !!web.document && !!web.CSS?.supports?.("selector(:has(~ div > style))") && hasPillItems(client);
}

// Paseo 0.23.2 private DOM. A style element in the same row is its own marker.
// React removes it with the tab. Changed host markup, open menus and missing
// Teams buttons all leave the native trigger intact.
export const hideRule = '[data-testid="composer-track-scroll"] [data-testid="subagents-track-header"][aria-expanded="false"]' +
  ':has(~ div > style[data-kontor-teams]):has(~ div > button[role="button"][aria-label^="Teams "]:not([aria-disabled="true"]):not(:disabled)) { display: none !important; }';

export function covered(snapshot: TeamSnapshot, children: readonly { hostId: string; id: string }[]) {
  if (!snapshot.allChildrenListed || !children.length || snapshot.ungrouped.length) return false;
  const slots = snapshot.runs.flatMap(run => run.slots);
  const ids = new Set(slots.map(s => s.agentId));
  return new Set(children.map(c => c.id)).size === children.length && slots.length === children.length && ids.size === slots.length &&
    slots.every(s => s.agentId && s.state !== "unknown" && s.state !== "permission") &&
    children.every(child => child.hostId === snapshot.serverId && ids.has(child.id));
}

export function SubagentDisplay({ snapshot, client }: { snapshot: TeamSnapshot; client: PluginClientContext }) {
  const preference = useSettings(subagentDisplay);
  const child = (a: PluginAgentSnapshot) => !a.background && a.parentAgent?.hostId === snapshot.serverId &&
    a.parentAgent.id === snapshot.lead;
  const children = useAgents({ where: child });
  // A new permission can leave the set of child refs unchanged between Teams polls.
  const pending = useAgents({ where: a => child(a) && (a.attentionReason === "permission" ||
    ("pendingPermissions" in a && Array.isArray(a.pendingPermissions) && a.pendingPermissions.length > 0)) });
  const eligible = preference.status === "ready" && preference.values.hide && !pending.length && covered(snapshot, children);
  const [until, setUntil] = useState(0);
  useEffect(() => {
    if (!until) return;
    const timer = setTimeout(() => setUntil(0), Math.max(0, until - Date.now()));
    return () => clearTimeout(timer);
  }, [until]);
  // Provider-created helpers do not appear in useAgents. Recheck them on
  // each Teams poll. Expire the last answer even if a refresh never returns.
  useEffect(() => {
    if (!eligible) { setUntil(0); return; }
    let current = true;
    const deadline = Date.now() + 12_000;
    void client.rpc(readSessionSubagents, { hostId: snapshot.serverId, sessionIds: [snapshot.lead] }).then(result => {
      const row = result?.sessions.length === 1 ? result.sessions[0] : null;
      if (current) setUntil(row?.id === snapshot.lead && row.empty && row.working === 0 ? deadline : 0);
    }).catch(() => { if (current) setUntil(0); });
    return () => { current = false; };
  }, [client, eligible, snapshot]);
  return eligible && until > Date.now() ? createElement("style", { "data-kontor-teams": "" }, hideRule) : null;
}

export function HideSubagentsCard({ colors, supported }: { colors: Colors; supported: boolean }) {
  const state = useSettings(subagentDisplay);
  const note = state.status === "loading" ? "Reading the setting…"
    : state.status !== "ready" ? `The setting could not be read: ${state.error}`
    : state.saveError ? `Not saved: ${state.saveError}` : null;
  return <Card title="Hide Subagents chip" colors={colors}>
    <Copy colors={colors}>{supported
      ? "Hide Paseo’s Subagents chip when Teams covers the whole chat. Switch off to use Paseo’s archive and detach actions."
      : "Available in the desktop app and web browsers with composer support. Native mobile apps keep the Subagents chip."}</Copy>
    {supported && note ? <Copy colors={colors}>{note}</Copy> : null}
    {supported ? <View style={{ flexDirection: "row", flexWrap: "wrap" }}>
      {([["Off", false], ["On", true]] as const).map(([label, hide]) => <Action key={label} colors={colors} label={label}
        accessibilityLabel={`Hide Subagents chip: ${label}`} selected={state.status === "ready" && state.values.hide === hide}
        disabled={state.status !== "ready" || state.saving}
        onPress={() => { if (state.status === "ready" && !state.saving) void state.save({ hide }, state.revision); }} />)}
      {state.status === "invalid" ? <Action colors={colors} label="Reset the setting" disabled={state.saving} onPress={() => { void state.reset(); }} /> : null}
    </View> : null}
  </Card>;
}

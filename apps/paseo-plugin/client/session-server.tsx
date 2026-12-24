import { useSyncExternalStore } from "react";
import { Text, View } from "react-native";
import type { PluginHostSummary } from "@getpaseo/plugin/client";
import { MenuItem } from "./anchored-menu";
import { installationOf, sharedStore } from "./installations";
import type { Colors } from "./page-controls";

// One browsing choice for this Paseo app, shared by every Kontor installation in it (the sidebar, the screen and
// the composer popover can come from different hosts' installations). Never persist it in the customer's settings.
const selection = sharedStore<string | undefined>("kontor.session-server.selection@1", undefined);
export const sessionServer = selection.get;
export const subscribeSessionServer = selection.subscribe;
export const useSessionServer = () => useSyncExternalStore(selection.subscribe, selection.get);
export const selectSessionServer = selection.set;
/** Chooses a server from `hostId`'s full Kontor page: another server's own Kontor opens when it has one in this app. */
export function openSessionServer(serverId: string, hostId: string) {
  selectSessionServer(serverId);
  if (serverId !== hostId) installationOf(serverId)?.open();
}

export function serverName(hosts: readonly PluginHostSummary[], id: string, label: string) {
  return hosts.some(other => other.label === label && other.serverId !== id) ? label + " · " + id : label;
}

export function ServerChoices({ hosts, selected, colors, query = "", onSelect }: {
  hosts: readonly PluginHostSummary[]; selected: string; colors: Colors; query?: string; onSelect(id: string): void;
}) {
  const entries = hosts.filter(host => serverName(hosts, host.serverId, host.label).toLocaleLowerCase().includes(query.trim().toLocaleLowerCase()));
  if (!entries.length) return null;
  return <View testID="kontor-server-choices">
    <Text accessibilityRole="header" style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16, fontWeight: "600", paddingHorizontal: 10, paddingVertical: 5 }}>Servers</Text>
    {entries.map(host => <MenuItem key={host.serverId} tall colors={colors}
      label={serverName(hosts, host.serverId, host.label)} detail={host.serverId === selected ? "✓ " + host.status : host.status}
      accessibilityLabel={`${serverName(hosts, host.serverId, host.label)}, ${host.status}`}
      selected={host.serverId === selected} onPress={() => onSelect(host.serverId)} />)}
  </View>;
}

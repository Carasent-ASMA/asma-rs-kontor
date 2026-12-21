import { useSyncExternalStore } from "react";
import { Text, View } from "react-native";
import type { PluginHostSummary } from "@getpaseo/plugin/client";
import { MenuItem } from "./anchored-menu";
import type { Colors } from "./page-controls";

// One browsing choice for this plugin instance. Never persist it in the customer's settings
// or change the Paseo installation that supplies the plugin's commands.
let selection: string | undefined;
const listeners = new Set<() => void>();
function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}
const snapshot = () => selection;
export function useSessionServer() {
  return useSyncExternalStore(subscribe, snapshot);
}
export function selectSessionServer(serverId: string | undefined) {
  if (selection === serverId) return;
  selection = serverId;
  listeners.forEach(listener => listener());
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
    <Text accessibilityRole="header" style={{ color: colors.foregroundMuted, fontSize: 12, fontWeight: "600", paddingHorizontal: 10, paddingVertical: 5 }}>Servers</Text>
    {entries.map(host => <MenuItem key={host.serverId} tall colors={colors}
      label={serverName(hosts, host.serverId, host.label)} detail={host.serverId === selected ? "✓ " + host.status : host.status}
      accessibilityLabel={`${serverName(hosts, host.serverId, host.label)}, ${host.status}`}
      selected={host.serverId === selected} onPress={() => onSelect(host.serverId)} />)}
  </View>;
}

import { useSyncExternalStore } from "react";
import { Text, View } from "react-native";
import type { PluginHostSummary } from "@getpaseo/plugin/client";
import { MenuItem } from "./anchored-menu";
import type { Colors } from "./page-controls";

// One browsing choice for this Paseo app, shared by every Kontor installation in it (the sidebar, the screen and
// the composer popover can come from different hosts' installations). Paseo evaluates each installation's client
// bundle separately, so module scope is per installation; the app's global scope is the one thing they share.
// Never persist it in the customer's settings or change the Paseo installation that supplies the plugin's commands.
type SelectionStore = { value: string | undefined; listeners: Set<() => void> };
const STORE_KEY = Symbol.for("kontor.session-server.selection@1");
function store(): SelectionStore {
  const holder = globalThis as Record<symbol, unknown>;
  const existing = holder[STORE_KEY] as SelectionStore | undefined;
  if (existing) return existing;
  const created: SelectionStore = { value: undefined, listeners: new Set() };
  holder[STORE_KEY] = created;
  return created;
}
function subscribe(listener: () => void) {
  const current = store();
  current.listeners.add(listener);
  return () => { current.listeners.delete(listener); };
}
const snapshot = () => store().value;
export function useSessionServer() {
  return useSyncExternalStore(subscribe, snapshot);
}
export function selectSessionServer(serverId: string | undefined) {
  const current = store();
  if (current.value === serverId) return;
  current.value = serverId;
  current.listeners.forEach(listener => listener());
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

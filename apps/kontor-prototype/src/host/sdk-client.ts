/**
 * Fixture stand-in for the host-supplied `@getpaseo/plugin/client` module.
 * The Paseo compiler leaves this specifier external and the app injects its
 * own implementation; here the real SDK hooks (usePaseo, useAgent,
 * useWorkspace, useRpc) are reused unchanged and only the host-owned
 * functions are replaced by the fixture runtime.
 */
import { createContext, useCallback, useContext, useSyncExternalStore } from "react";
import type { ZodType } from "zod";
import { currentHostStatus, fakePaseo, fixtureSessions, otherServer, remotePaseo, remoteSessions, HOST_ID, HOST_LABEL, hostMonitorSnapshot, keyboardSnapshot, limitSwitchSnapshot, saveHostMonitor, saveKeyboard, saveLimitSwitch, saveSettings, settingsSnapshot, foldersSnapshot, subscribeFolders, saveFolders, subscribeHost, subscribeHostMonitor, subscribeKeyboard, subscribeLimitSwitch, subscribeSettings, topicOfferSnapshot, subscribeTopicOffer, saveTopicOffer } from "./runtime";
import { DEFAULT_ORGANIZATION_SETTINGS } from "../../../paseo-plugin/shared/organization";
import { logHostEvent } from "./event-log";

export { usePaseo, useAgent, useWorkspace, useRpc } from "paseo-sdk/client";

type HostSummary = { readonly serverId: string; readonly label: string; readonly status: "idle" | "connecting" | "online" | "offline" | "error" };
let hostsCache: { status: string; value: readonly HostSummary[] } | null = null;
function hostsSnapshot(): readonly HostSummary[] {
  const status = currentHostStatus();
  if (hostsCache?.status !== status) {
    const value: HostSummary[] = [{ serverId: HOST_ID, label: HOST_LABEL, status }];
    if (new URLSearchParams(window.location.search).get("hosts") === "2") value.push(HOST_ID === "srv_personal"
      ? { serverId: "srv_prototype", label: "Prototype host", status: "online" }
      : { serverId: "srv_personal", label: "Personal host", status: "online" });
    hostsCache = { status, value };
  }
  return hostsCache.value;
}

export function useHosts(): readonly HostSummary[] {
  return useSyncExternalStore(subscribeHost, hostsSnapshot);
}

export function getPaseoClient(serverId: string) {
  if (serverId === otherServer && hostsSnapshot().some(host => host.serverId === serverId)) return remotePaseo;
  if (serverId !== HOST_ID) throw new Error(`Unknown prototype host ${serverId}`);
  return fakePaseo;
}

type FixtureRef<Kind extends string> = { readonly kind: Kind; readonly key: string; readonly hostId: string; readonly id: string };
const fixtureRef = <Kind extends string>(kind: Kind, id: string, hostId = HOST_ID): FixtureRef<Kind> => ({ kind, key: JSON.stringify([hostId, id]), hostId, id });

/** Paseo interns an entity by host and id; the fixture host builds the same refs from its own rows. */
export function useAgents(query?: { readonly hosts?: readonly string[] }): readonly FixtureRef<"agent">[] {
  return hostsSnapshot().filter(host => !query?.hosts || query.hosts.includes(host.serverId)).flatMap(host =>
    (host.serverId === HOST_ID ? fixtureSessions() : remoteSessions).map(row => fixtureRef("agent", row.agent.id, host.serverId)));
}

export function useWorkspaces(query?: { readonly hosts?: readonly string[] }): readonly FixtureRef<"workspace">[] {
  if (query?.hosts && !query.hosts.includes(HOST_ID)) return [];
  return [...new Set(fixtureSessions().map((row) => row.agent.workspaceId).filter((id): id is string => !!id))].map((id) => fixtureRef("workspace", id));
}

export async function openExternalUrl(url: string): Promise<void> {
  logHostEvent("openExternalUrl", url);
}

type SettingsDefinition = { id: string; schema: ZodType };
type SettingsSnapshot = { values: unknown; revision: string; saving: boolean };
type SettingsDocument = { snapshot(): SettingsSnapshot; subscribe(listener: () => void): () => void; save(values: unknown, revision: string): Promise<boolean> };
/** A stable snapshot per document, replaced only when its revision or saving state changes. */
function cachedSnapshot(read: () => SettingsSnapshot): () => SettingsSnapshot {
  let cache: SettingsSnapshot | null = null;
  return () => {
    const next = read();
    if (cache?.revision !== next.revision || cache.saving !== next.saving) cache = next;
    return cache;
  };
}
/** Settings without a scenario: they live in page memory and reset on reload. */
function memoryDocument(name: "other" | "other-folders" | "hide-chat-tabs" | "composer-chip-order" | `show-${"teams" | "goal" | "plan" | "kontor"}-chip`, initial: unknown): SettingsDocument {
  let current: SettingsSnapshot = { values: initial, revision: `${name}-1`, saving: false };
  const listeners = new Set<() => void>();
  return {
    snapshot: () => current,
    subscribe(listener) { listeners.add(listener); return () => { listeners.delete(listener); }; },
    async save(values, revision) {
      if (revision !== current.revision) return false;
      current = { values, revision: `${name}-${Number(revision.slice(name.length + 1)) + 1}`, saving: false };
      logHostEvent(`${name}.settings.save`, current.revision);
      for (const listener of listeners) listener();
      return true;
    },
  };
}
const DOCUMENTS: Record<string, SettingsDocument> = {
  "composer-chip-order": memoryDocument("composer-chip-order", { order: ["Teams", "Goal", "Plan", "Kontor"] }),
  "show-plan-chip": memoryDocument("show-plan-chip", { show: true }),
  "show-teams-chip": memoryDocument("show-teams-chip", { show: true }),
  "show-goal-chip": memoryDocument("show-goal-chip", { show: true }),
  "show-kontor-chip": memoryDocument("show-kontor-chip", { show: false }),
  organization: { snapshot: cachedSnapshot(settingsSnapshot), subscribe: subscribeSettings, save: saveSettings },
  "organization-folders": { snapshot: cachedSnapshot(foldersSnapshot), subscribe: subscribeFolders, save: saveFolders },
  keyboard: { snapshot: cachedSnapshot(keyboardSnapshot), subscribe: subscribeKeyboard, save: saveKeyboard },
  "host-monitor": { snapshot: cachedSnapshot(hostMonitorSnapshot), subscribe: subscribeHostMonitor, save: saveHostMonitor },
  "topic-offer": { snapshot: cachedSnapshot(topicOfferSnapshot), subscribe: subscribeTopicOffer, save: saveTopicOffer },
  "limit-switch": { snapshot: cachedSnapshot(limitSwitchSnapshot), subscribe: subscribeLimitSwitch, save: saveLimitSwitch },
  "hide-chat-tabs": memoryDocument("hide-chat-tabs", { hideChatTabs: false }),
};

/** The server whose Kontor draws a surface; Paseo gives each installation its own settings. */
export const InstallationServer = createContext(HOST_ID);
const OTHER_ORGANIZATION = memoryDocument("other", DEFAULT_ORGANIZATION_SETTINGS);
const OTHER_FOLDERS = memoryDocument("other-folders", { folders: false });

/** The plugin's settings documents — organization, keyboard, host-monitor, topic-offer, limit-switch and hide-chat-tabs — exist in the fixture host. */
export function useSettings(definition: SettingsDefinition) {
  const other = useContext(InstallationServer) === otherServer;
  const document = other && definition.id === "organization" ? OTHER_ORGANIZATION : other && definition.id === "organization-folders" ? OTHER_FOLDERS : DOCUMENTS[definition.id];
  if (!document) throw new Error(`Unknown settings ${definition.id}`);
  const snapshot = useSyncExternalStore(document.subscribe, document.snapshot);
  const save = useCallback((values: unknown, revision: string) => document.save(values, revision), [document]);
  return {
    status: "ready" as const, values: snapshot.values, revision: snapshot.revision,
    saving: snapshot.saving, saveError: null, save,
    reset: async () => false, reload: async () => undefined,
  };
}

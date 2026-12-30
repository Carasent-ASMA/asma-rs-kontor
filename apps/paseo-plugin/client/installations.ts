import { useSyncExternalStore } from "react";
import type { SessionPage, SessionPageInput } from "../shared/session-page";
import type { SessionSubagents, SessionSubagentsInput } from "../shared/session-subagents";

/**
 * One value for every Kontor installation in this Paseo app. Paseo evaluates each server's client bundle separately,
 * so module scope is per installation; the app's global scope is the one thing they share.
 */
export function sharedStore<T>(name: string, initial: T) {
  type Store = { value: T; listeners: Set<() => void> };
  const key = Symbol.for(name), holder = globalThis as unknown as Record<symbol, Store | undefined>;
  const store = () => holder[key] ??= { value: initial, listeners: new Set() };
  return {
    get: () => store().value,
    set(value: T) {
      const current = store();
      if (Object.is(current.value, value)) return;
      current.value = value;
      current.listeners.forEach((listener) => listener());
    },
    subscribe(listener: () => void) {
      const { listeners } = store();
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
  };
}

/** One connected server's own Kontor in this app. */
export type Installation = {
  /** Offers its sidebar view to Paseo, or takes it back; repeating either changes nothing. */
  readonly show: () => void;
  readonly hide: () => void;
  /** Opens its Kontor screen on Overview. */
  readonly open: () => void;
  /** One light page of its server's sessions (see `readSessionPage`); absent in a build from before that call. */
  readonly readPage?: (input: SessionPageInput) => Promise<SessionPage>;
  /** How many subagents its server's sessions have working (see `readSessionSubagents`); absent in a build from before that call. */
  readonly readSubagents?: (input: SessionSubagentsInput) => Promise<SessionSubagents>;
};

/**
 * Every Kontor in this app by its server. Paseo draws the sidebar view of the first installation that offers it and
 * binds everything in it to that installation's server, so the shown server's own Kontor has to be the one drawing.
 * Raise the version when `sidebarHost` starts answering differently: two installations that disagree about the shown
 * server would hand the sidebar back and forth.
 */
const installations = sharedStore<ReadonlyMap<string, Installation>>("kontor.installations@1", new Map());
export const useInstallations = () => useSyncExternalStore(installations.subscribe, installations.get);
/** `serverId`'s own Kontor in this app, if it has one. */
export const installationOf = (serverId: string | undefined) => serverId ? installations.get().get(serverId) : undefined;

/** Joins as `serverId`'s Kontor. Leaving offers every other sidebar again, so Paseo never finds none. */
export function joinInstallations(serverId: string, installation: Installation): () => void {
  installations.set(new Map(installations.get()).set(serverId, installation));
  return () => {
    const rest = new Map(installations.get());
    if (rest.get(serverId) !== installation) return;
    rest.delete(serverId);
    installations.set(rest);
    rest.forEach((other) => other.show());
  };
}

/** Lets `serverId`'s own Kontor draw the sidebar. Without one, whichever installation draws now keeps it. */
export function drawSidebarFor(serverId: string) {
  const chosen = installationOf(serverId);
  if (!chosen) return;
  // Offered before the others withdraw: with no view under the chosen id Paseo would fall back to its own sidebar.
  chosen.show();
  installations.get().forEach((other) => { if (other !== chosen) other.hide(); });
}

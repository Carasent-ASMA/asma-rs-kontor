import { useEffect } from "react";
import { useSettings, type PluginClientContext } from "@getpaseo/plugin/client";
import { hasPillItems } from "./hide-subagents";
import type { teamsDisplay } from "./show-teams";

/** One set of imperative pills per installation, shared by visible panes.
 * The composer contribution reads the preference even on native clients. */
export function optionalChip(client: PluginClientContext, name: "Kontor" | "Goal", setting: typeof teamsDisplay,
  start: () => () => void, dispose?: () => void) {
  let stopped = false, viewers = 0;
  let release: (() => void) | undefined;
  function hide() {
    const stop = release;
    release = undefined;
    stop?.();
  }
  function Display() {
    const state = useSettings(setting);
    const enabled = state.status === "ready" && state.values.show === true;
    useEffect(() => {
      if (!enabled || stopped) return;
      release ??= start();
      viewers++;
      return () => { if (--viewers === 0) hide(); };
    }, [enabled]);
    return null;
  }
  let remove: (() => void) | undefined;
  try {
    if (hasPillItems(client)) remove = client.addComposerPillItem({
      id: `${name.toLowerCase()}-display`, title: `${name} display`, Component: Display,
    });
  } catch { /* An unsupported host keeps the chip off. */ }
  return () => {
    if (stopped) return;
    stopped = true;
    dispose?.();
    try { hide(); } finally { remove?.(); }
  };
}

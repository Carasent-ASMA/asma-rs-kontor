import { useEffect } from "react";
import { defineSettings } from "@getpaseo/plugin";
import { useSettings, type PluginClientContext } from "@getpaseo/plugin/client";
import { z } from "zod";
import { hasPillItems } from "./hide-subagents";
import { contributeReturnControl } from "./return-control";
import { withdrawHandOff } from "./session-actions";
import { ShowChipCard } from "./show-teams";
import type { Colors } from "./page-controls";

export const kontorDisplay = defineSettings({
  id: "show-kontor-chip", scope: "device", version: 1,
  schema: z.object({ show: z.boolean().default(false) }).strict(),
});

export function ShowKontorCard({ colors, supported }: { colors: Colors; supported: boolean }) {
  return <ShowChipCard colors={colors} supported={supported} name="Kontor" setting={kontorDisplay}
    description="Open Start or switch from a chat on this device. The sidebar and Command Center stay available." />;
}

/** Each installation has one shared set of return pills, even in split panes.
 * Only the composer contribution needs to be mounted to read a device setting. */
export function contributeKontorChip(client: PluginClientContext, screenId: string, attachments: boolean) {
  let stopped = false, viewers = 0;
  let release: ReturnType<typeof contributeReturnControl> | undefined;
  function hide() {
    const stop = release;
    release = undefined;
    stop?.("hidden");
  }
  function Display() {
    const state = useSettings(kontorDisplay);
    const enabled = state.status === "ready" && state.values.show === true;
    useEffect(() => {
      if (!enabled || stopped) return;
      release ??= contributeReturnControl(client, screenId, attachments);
      viewers++;
      return () => { if (--viewers === 0) hide(); };
    }, [enabled]);
    return null;
  }
  let remove: (() => void) | undefined;
  try {
    if (hasPillItems(client)) remove = client.addComposerPillItem({
      id: "kontor-display", title: "Kontor display", Component: Display,
    });
  } catch { /* Older clients retain the sidebar and Command Center. */ }
  return () => {
    if (stopped) return;
    stopped = true;
    withdrawHandOff();
    try { hide(); } finally { remove?.(); }
  };
}

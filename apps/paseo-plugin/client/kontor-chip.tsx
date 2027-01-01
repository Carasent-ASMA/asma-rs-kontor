import { defineSettings } from "@getpaseo/plugin";
import type { PluginClientContext } from "@getpaseo/plugin/client";
import { z } from "zod";
import { optionalChip } from "./optional-chip";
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

export function contributeKontorChip(client: PluginClientContext, screenId: string, attachments: boolean) {
  return optionalChip(client, "Kontor", kontorDisplay, () => {
    const stop = contributeReturnControl(client, screenId, attachments);
    return () => stop("hidden");
  }, withdrawHandOff);
}

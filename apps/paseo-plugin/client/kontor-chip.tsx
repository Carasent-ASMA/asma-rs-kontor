import type { PluginClientContext } from "@getpaseo/plugin/client";
import { defineSettings } from "@getpaseo/plugin";
import { z } from "zod";
import { optionalChip } from "./optional-chip";
import { contributeReturnControl } from "./return-control";
import { withdrawHandOff } from "./session-actions";

export const kontorDisplay = defineSettings({
  id: "show-kontor-chip", scope: "device", version: 1,
  schema: z.object({ show: z.boolean().default(false) }).strict(),
});

export function contributeKontorChip(client: PluginClientContext, screenId: string, attachments: boolean) {
  return optionalChip(client, "Kontor", kontorDisplay, () => {
    const stop = contributeReturnControl(client, screenId, attachments);
    return () => stop("hidden");
  }, withdrawHandOff);
}

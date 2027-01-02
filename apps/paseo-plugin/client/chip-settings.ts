import { hasPillItems } from "./hide-subagents";
import { useEffect } from "react";
import { defineSettings } from "@getpaseo/plugin";
import { useSettings, type PluginClientContext } from "@getpaseo/plugin/client";
import { z } from "zod";
import { composerOrder, defaultOrder } from "./chip-order";

export const chipOrder = defineSettings({
  id: "composer-chip-order", scope: "device", version: 1,
  schema: z.object({
    order: z.array(z.enum(defaultOrder)).length(defaultOrder.length)
      .refine(names => new Set(names).size === defaultOrder.length).default([...defaultOrder]),
  }).strict(),
});

export const planDisplay = defineSettings({
  id: "show-plan-chip", scope: "device", version: 1,
  schema: z.object({ show: z.boolean().default(true) }).strict(),
});

export function contributeChipOrder(client: PluginClientContext) {
  const chips = composerOrder(client);
  function Display() {
    const order = useSettings(chipOrder);
    const plan = useSettings(planDisplay);
    const names = order.status === "ready" ? order.values.order : order.status === "loading" ? undefined : defaultOrder;
    const show = plan.status === "ready" ? plan.values.show : plan.status === "loading" ? undefined : true;
    useEffect(() => {
      if (names && show !== undefined) chips.apply(names, show);
    }, [names, show]);
    return null;
  }
  let stop: (() => void) | undefined;
  try {
    if (hasPillItems(client)) stop = client.addComposerPillItem({ id: "composer-chip-order", title: "Composer chip order", Component: Display });
  } catch { /* Older hosts keep Open plan available in the default order. */ }
  return { forChip: chips.forChip, stop: () => stop?.() };
}

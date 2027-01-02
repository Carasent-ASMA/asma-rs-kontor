import { defineSettings } from "@getpaseo/plugin";
import { z } from "zod";

export const goalDisplay = defineSettings({
  id: "show-goal-chip", scope: "device", version: 1,
  schema: z.object({ show: z.boolean().default(false) }).strict(),
});

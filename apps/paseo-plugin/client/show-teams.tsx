import { defineSettings } from "@getpaseo/plugin";
import { z } from "zod";

// Separate from hide-subagents-chip so an existing device never opts in on upgrade.
export const teamsDisplay = defineSettings({
  id: "show-teams-chip", scope: "device", version: 1,
  schema: z.object({ show: z.boolean().default(false) }).strict(),
});

import { defineSettings } from "@getpaseo/plugin";
import { z } from "zod";
import { ShowChipCard } from "./show-teams";
import type { Colors } from "./page-controls";

export const goalDisplay = defineSettings({
  id: "show-goal-chip", scope: "device", version: 1,
  schema: z.object({ show: z.boolean().default(false) }).strict(),
});

export function ShowGoalCard({ colors, supported }: { colors: Colors; supported: boolean }) {
  return <ShowChipCard colors={colors} supported={supported} name="Goal" setting={goalDisplay}
    description="Set or review a Goal from a lead chat. Goals are optional for chat. Off leaves existing Goals unchanged." />;
}

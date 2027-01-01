import { defineRpc } from "@getpaseo/plugin";
import { z } from "zod";

/** Sessions one call may ask about; a longer list is read in several calls. */
export const SUBAGENT_SESSIONS_MAX = 50;

/**
 * How many subagents each session has working now. Paseo's session record counts background tasks but not subagents,
 * and its plugin API cannot list them. Counts only: a subagent's title and description stay on the server.
 * A session Paseo gave no answer for is left out: unknown, never 0.
 * `null`: this Kontor cannot count that server's subagents, because it is another server or takes no local connection.
 */
export const readSessionSubagents = defineRpc({
  name: "sessions.subagents",
  input: z.object({
    hostId: z.string().min(1).max(256), sessionIds: z.array(z.string().min(1).max(256)).min(1).max(SUBAGENT_SESSIONS_MAX),
  }).strict(),
  output: z.object({
    sessions: z.array(z.object({ id: z.string(), working: z.number().int().nonnegative(), empty: z.boolean().optional() })),
  }).nullable(),
});
export type SessionSubagentsInput = z.infer<typeof readSessionSubagents.input>;
export type SessionSubagents = z.infer<typeof readSessionSubagents.output>;

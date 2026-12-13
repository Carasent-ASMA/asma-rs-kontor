import { defineRpc } from "@getpaseo/plugin";
import { z } from "zod";
import { capabilitySchema } from "./session-navigator";

const id = z.string().min(1).max(200);

/** Read only when Take over opens. No session or message is sent for this check. */
export const readSwitchCapability = defineRpc({
  name: "sessions.provider-switch-capability",
  input: z.object({}).strict(),
  output: capabilitySchema,
});

/**
 * One in-place native provider switch, sent on the session's own host through the public host connector. The
 * switch starts a turn, so `text` is the operator's own deliberate message — never fabricated. The outcome is
 * read back from the host: `switched` is verified, `queued` has not happened yet, `uncertain` may have happened
 * and must be checked before anything is sent again, `refused` sent nothing.
 */
export const switchProvider = defineRpc({
  name: "sessions.provider-switch",
  input: z.object({
    agentId: id,
    /** The provider (and model, when known) the session was on when the picker opened; a move since refuses. */
    expectedProvider: z.string().min(1).max(200),
    expectedModel: z.string().max(500).nullable(),
    expectedWorkspaceId: z.string().max(200).nullable(),
    provider: z.string().min(1).max(200),
    model: z.string().max(500).nullable().optional(),
    thinkingOptionId: z.string().max(200).nullable().optional(),
    modeId: z.string().max(200).nullable().optional(),
    /** Listed model settings the operator chose; an in-place switch cannot carry them, so Kontor refuses loudly instead of dropping them. */
    providerOptions: z.record(z.string(), z.unknown()).optional(),
    text: z.string().min(1).max(8000),
  }).strict(),
  output: z.object({
    state: z.enum(["switched", "queued", "uncertain", "refused"]),
    message: z.string().min(1).max(2000),
    agentId: id,
    provider: z.string().max(200).nullable(),
    model: z.string().max(500).nullable(),
  }).strict(),
});
export type SwitchOutcome = z.infer<typeof switchProvider.output>;

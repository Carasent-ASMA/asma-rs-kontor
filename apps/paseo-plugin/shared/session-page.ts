import { defineRpc } from "@getpaseo/plugin";
import { z } from "zod";

/**
 * One page of a server's own session list, with only the fields a row reads. A native record also carries the session's
 * whole provider options and resume data, which can be megabytes, and a phone cannot react to touch while it decrypts them.
 * `null`: this Kontor cannot send that server's list, because it is another server or takes no local connection; its
 * pages then come from Paseo.
 */
export const readSessionPage = defineRpc({
  name: "sessions.page",
  input: z.object({
    hostId: z.string().min(1).max(256), includeArchived: z.boolean(),
    limit: z.number().int().min(1).max(200), cursor: z.string().min(1).optional(),
  }).strict(),
  output: z.object({
    entries: z.array(z.object({ agent: z.looseObject({ id: z.string() }), project: z.looseObject({}).nullable() })),
    pageInfo: z.object({ hasMore: z.boolean(), nextCursor: z.string().nullable() }),
  }).nullable(),
});
export type SessionPageInput = z.infer<typeof readSessionPage.input>;
export type SessionPage = z.infer<typeof readSessionPage.output>;

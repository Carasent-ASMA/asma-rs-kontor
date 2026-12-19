import { defineSubscription } from "@getpaseo/plugin";
import { z } from "zod";

/** A workstream key as the catalog accepts it (`config::valid_workstream`). */
export const WORKSTREAM_KEY = /^[a-z](?:[a-z0-9]|-(?=[a-z0-9])){0,127}$/;

/**
 * The reader's walk returns at most 5,000 level-one epics (kontor-jira `DEFAULT_MAX_ISSUES`) and fails rather than stop
 * early, so a complete view has at most that many distinct keys; every one of them is delivered.
 */
export const MAX_VIEW_KEYS = 5000;

const text = z.string().max(1024); // the reader keeps 255 characters; one character can take two UTF-16 units

/** Who Jira verified, as the person's own terminal helper reported it after both sides confirmed. */
export const myWorkJiraIdentitySchema = z.object({
  site: z.string().min(1).max(253),
  cloudId: z.string().regex(/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/),
  accountId: z.string().min(1).max(128).regex(/^[A-Za-z0-9:_-]+$/),
  displayName: text,
  project: z.object({ id: z.string().regex(/^[1-9][0-9]{0,19}$/), key: z.string().regex(/^[A-Z][A-Z0-9_]{0,79}$/), name: text }).strict(),
}).strict();

export type MyWorkJiraIdentity = z.infer<typeof myWorkJiraIdentitySchema>;

/**
 * The viewer's own level-one epics in that project, as workstream keys and visible counts. `expiresAt` is the reader's
 * deadline for this read, set from the sweep that verified it and carried unchanged; a receiver never extends it.
 */
export const myWorkJiraViewSchema = z.object({
  workstreams: z.array(z.string().regex(WORKSTREAM_KEY)).max(MAX_VIEW_KEYS),
  unlabelled: z.number().int().nonnegative(),
  conflicting: z.number().int().nonnegative(),
  invalid: z.number().int().nonnegative(),
  expiresAt: z.string(),
}).strict();

export type MyWorkJiraView = z.infer<typeof myWorkJiraViewSchema>;

/**
 * One My work subscription's private Jira connection.
 *
 * - `unavailable`: this host has no private channel for My work, so nothing can pair;
 * - `pairing`: the code to type into the person's own terminal helper, valid until `expiresAt`;
 * - `confirming`: the number the terminal must also show; nothing about the account is known yet;
 * - `connected`: the verified identity and the latest read. `refreshing` has no view yet,
 *   `ready` carries the view (no workstreams is an empty list), `unavailable` (a rate limit or
 *   an outage) carries none, and `expired` means the last view passed its validity, or arrived
 *   without a believable one, and no fresh one replaced it;
 * - `ended`: this pairing is over, `revoked` when Jira refused the account or project or the
 *   connection no longer reads as the confirmed person. Connect again starts a new one; nothing
 *   carries over.
 */
export const myWorkJiraEventSchema = z.discriminatedUnion("state", [
  z.object({ state: z.literal("unavailable") }).strict(),
  z.object({ state: z.literal("pairing"), code: z.string(), expiresAt: z.string() }).strict(),
  z.object({ state: z.literal("confirming"), words: z.string() }).strict(),
  z.object({
    state: z.literal("connected"),
    identity: myWorkJiraIdentitySchema,
    status: z.enum(["refreshing", "ready", "unavailable", "expired"]),
    view: myWorkJiraViewSchema.nullable(),
  }).strict(),
  z.object({ state: z.literal("ended"), reason: z.enum(["expired", "refused", "cancelled", "disconnected", "invalid", "revoked"]) }).strict(),
]);

export type MyWorkJiraEvent = z.infer<typeof myWorkJiraEventSchema>;

export const myWorkJira = defineSubscription({ name: "my-work.jira", input: z.object({}).strict(), event: myWorkJiraEventSchema });

import { defineRpc, defineSubscription } from "@getpaseo/plugin";
import { z } from "zod";

/** The one visible goal of a lead chat. `lead_goal.py` in the kontor-fleet program owns the file and every rule. */
const WORD = "[0-9A-Za-z\\u00c0-\\u024f][0-9A-Za-z\\u00c0-\\u024f_/'\\u2019-]*(\\.[0-9A-Za-z\\u00c0-\\u024f_/-]+)*";
const PLACE = new RegExp(`^${WORD}( ${WORD})?( ${WORD})?$`);
/** The places of one text, written the way Kontor saves them. */
export const placesOf = (text: string) => text.normalize("NFC").replace(/[\u00ad\u200b-\u200f\u202a-\u202e\u2060-\u206f\ufeff]/g, "")
  .split(",").map((part) => part.trim().replace(/\s+/g, " ").replace(/[. ]+$/, "")).filter(Boolean);
/** Same rule as `_places` in kontor_fleet/lead_goal.py, which decides. The form only warns before the text is lost. */
export const placesFit = (places: readonly string[]) => places.join(", ").length <= 120
  && places.every((place) => PLACE.test(place) && !/^(none|no|yes|true|false)$/i.test(place));

// The selected Fleet configuration controls new drafts. A lower limit must never hide saved goals.
export const RESULT_BYTES = 512 * 1024;
export const resultFits = (text: string) => text.length <= RESULT_BYTES && new TextEncoder().encode(text).length <= RESULT_BYTES;
export const goalLimits = defineRpc({ name: "goals.limits", input: z.object({}).strict(),
  output: z.object({ resultMaxWords: z.number().int().positive().nullable() }) });

export const goalDraft = z.object({
  name: z.string().min(1).max(48),
  result: z.string().min(1).refine(resultFits),
  merge: z.boolean(),
  /** Where the team may release, in the person's words, or false. Goals from before this choice say true for this Mac. */
  release: z.union([z.boolean(), z.string().min(1).max(120)]).transform((place) => place === true ? "this Mac" : place),
  /** Null means no limit, the default. `until` is UTC, for example 2026-12-31T17:00:00Z. */
  limit: z.union([z.object({ runs: z.number().int().positive() }).strict(), z.object({ until: z.string() }).strict()]).nullable(),
}).strict();
export type GoalDraft = z.infer<typeof goalDraft>;

export const goalSchema = goalDraft.extend({
  owner: z.string(), id: z.string(), version: z.number().int(),
  status: z.enum(["start", "working", "needs", "checking", "paused", "done", "stopped"]),
  /** One sentence: what happens now, or the question for the person. */
  proven: z.boolean().optional(), verified: z.number().int().nonnegative().optional(),
  waiting: z.union([
    z.object({ epic: z.string(), task: z.string(), role: z.enum(["QA", "AUD"]), owner: z.string(), source: z.string().optional(), text: z.string().optional() }),
    z.object({ role: z.literal("lead"), key: z.string(), owner: z.string(), source: z.string(), text: z.string() }),
  ]).optional(),
  handoffKey: z.string().optional(), recommendation: z.string().optional(),
  askedAt: z.string().optional(), now: z.string(), epic: z.string().nullable(), runs: z.number().int(), started: z.string().nullable(),
  /** A change the lead suggests. Work continues under the current goal until the person answers. */
  suggested: z.object({ draft: goalDraft, why: z.string() }).nullable(),
  button: z.enum(["resume", "done", "limit", "worker"]).nullable(),
  history: z.array(z.object({ at: z.string(), text: z.string() })),
}).strip();
export type Goal = z.infer<typeof goalSchema>;

/** Older leads reported dependencies as progress text. This hint never identifies an owner. */
export function reportedDependency(now: string) {
  return now.match(/^Waiting for (?:goal |the )?([A-Z][A-Z0-9_]*-[1-9][0-9]*)\b/)?.[1]
    ?? now.match(/\b[Ii]n the ([A-Z][A-Z0-9_]*-[1-9][0-9]*) chat\b/)?.[1];
}

/** Fleet owns the decision. Offer a reply only for a question distinct from any pending check. */
export function canReplyToGoal(goal: Goal) {
  return goal.status === "needs" && !goal.button && !goal.suggested && !!goal.now.trim()
    && !goal.handoffKey && !reportedDependency(goal.now)
    && (!goal.waiting || (!!goal.waiting.text?.trim() && goal.waiting.text !== goal.now));
}

export const goalAction = z.enum(["save", "start", "decline", "accept", "keep", "pause", "resume", "stop", "done", "answered", "resume-worker", "hold-worker"]);
export type GoalAction = z.infer<typeof goalAction>;

export const goalsFeed = defineSubscription({ name: "goals.feed", input: z.object({}).strict(), event: z.object({ goals: z.array(goalSchema) }) });
/** An ordinary reply to one current question. Only the calling owner's session may send it. */
export const goalReply = defineRpc({ name: "goals.reply",
  input: z.object({ agentId: z.uuid(), goalId: z.string().min(1).max(128), version: z.number().int().positive(),
    team: z.object({ serverId: z.string().min(1), workspaceId: z.string().min(1), runId: z.uuid(), revision: z.number().int().positive() }).strict().optional(),
    question: z.string().min(1).max(4000), text: z.string().min(1).max(4000).refine(text => !!text.trim()) }).strict(),
  output: z.object({ sent: z.boolean(), message: z.string().nullable() }) });
export const goalTap = defineRpc({ name: "goals.tap",
  input: z.object({ agentId: z.uuid(), action: goalAction, version: z.number().int().optional(), draft: goalDraft.optional() }).strict(),
  /** The goal after the tap, whether the tap was saved, and a sentence only when something needs the person's attention. */
  output: z.object({ goal: goalSchema.nullable(), saved: z.boolean(), message: z.string().nullable() }) });

export const goalCardKind = "kontor-goal";
export const goalCard = z.object({ goalId: z.string(), version: z.number().int(), name: z.string() }).strict();

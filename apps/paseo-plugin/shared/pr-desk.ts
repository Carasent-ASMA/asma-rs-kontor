import { ISSUE_KEY } from "./tracker-key";
import { defineRpc } from "@getpaseo/plugin";
import { z } from "zod";

const count = z.number().int().nonnegative();
const short = z.string().max(96);
const seat = z.string().min(1).max(24).regex(/^[A-Za-z0-9][A-Za-z0-9 _-]*$/);
const day = z.object({ date: short, reviewed: count.nullable(), corrected: count.nullable(), merged: count.nullable(), medianDays: z.number().nullable() });
const instant = z.iso.datetime({ offset: true }).max(48);
const event = z.object({
  at: instant, label: z.enum(["Queued", "Returned to queue", "Review coordinator started", "Commit updated",
    "Stage updated", "Review budget updated", "Ready mark cleared", "Relevance check", "Review requested", "Review started"]),
});
const row = z.object({
  ref: z.string().regex(/^(?!\.{1,2}#)[\w.-]+#[1-9]\d*$/).max(150), key: z.union([z.literal(""), z.string().max(32).regex(ISSUE_KEY)]),
  forgeOwner: z.string().regex(/^[a-zA-Z0-9][a-zA-Z0-9-]{0,38}$/).optional(),
  trackerSite: z.url({ protocol: /^https$/ }).optional(),
  prVerified: z.boolean(), since: instant.nullable(), events: z.array(event).max(4),
  limit: z.object({ spent: count.nullable(), allowed: count.nullable(), at: instant.nullable() }).nullable(),
  completedAt: instant.nullable(), reviewedAt: instant.nullable(), confirmed: count.nullable(),
  stage: short, head: short, github: short, ci: short, draft: z.boolean(), minutes: count.nullable(),
  ready: z.boolean(), ordered: z.boolean(), attempted: z.boolean(), takeover: z.boolean(),
  reviewExhausted: z.boolean(), correctionExhausted: z.boolean(), attempts: count.nullable(),
  setup: short, mergeIssue: short, changed: z.boolean(), flagged: z.boolean(),
  blockers: count, alerts: count.nullable(), round: short,
  coverageMissing: z.array(seat).max(12).default([]),
});
const availability = z.object({
  reviewer: z.enum(["covered", "general", "none"]),
  missing: z.array(seat).max(12).default([]),
  at: instant.nullable().default(null),
});
export const deskSnapshot = z.object({
  asOf: instant, readAt: instant, stale: z.boolean(), rows: z.array(row).max(500), alertsAvailable: z.boolean(),
  trend: z.object({ days: z.array(day).length(7), reviewAt: short.nullable(), deliveryAt: short.nullable(), partial: z.boolean() }).nullable(),
  availability: availability.nullable().default(null),
});
export type DeskRow = z.infer<typeof row>;
export type DeskSnapshot = z.infer<typeof deskSnapshot>;
export const readDesk = defineRpc({ name: "pr-desk.read", input: z.object({}).strict(), output: deskSnapshot.nullable() });

export const deskFilters = {
  ready: (r: DeskRow) => r.ready,
  decisions: (r: DeskRow) => r.takeover || r.reviewExhausted || r.correctionExhausted,
  orders: (r: DeskRow) => r.ordered,
  setup: (r: DeskRow) => !!r.setup,
  failed: (r: DeskRow) => r.stage === "failed",
  held: (r: DeskRow) => !!r.setup && r.stage !== "failed",
  aged: (r: DeskRow) => (r.minutes ?? 0) >= 1440,
  queue: (r: DeskRow) => r.stage === "queued",
  quiet: (r: DeskRow) => ["reviewing", "re-review", "fixing"].includes(r.stage) && (r.minutes ?? 0) >= 1440,
  blockers: (r: DeskRow) => r.blockers > 0,
  changed: (r: DeskRow) => r.changed,
  relevance: (r: DeskRow) => r.flagged,
  alerts: (r: DeskRow) => !!r.alerts,
  exhausted: (r: DeskRow) => r.reviewExhausted || r.correctionExhausted,
  coverage: (r: DeskRow) => r.coverageMissing.length > 0,
};

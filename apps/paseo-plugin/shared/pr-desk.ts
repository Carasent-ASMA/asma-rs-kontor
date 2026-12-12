import { defineRpc } from "@getpaseo/plugin";
import { z } from "zod";

const count = z.number().int().nonnegative();
const short = z.string().max(96);
const day = z.object({ date: short, reviewed: count.nullable(), corrected: count.nullable(), merged: count.nullable(), medianDays: z.number().nullable() });
const row = z.object({
  ref: z.string().regex(/^[\w.-]+#[1-9]\d*$/).max(150), key: z.string().regex(/^(ASMA-[1-9]\d*)?$/),
  stage: short, head: short, github: short, ci: short, draft: z.boolean(), minutes: count.nullable(),
  ready: z.boolean(), ordered: z.boolean(), attempted: z.boolean(), takeover: z.boolean(),
  reviewExhausted: z.boolean(), correctionExhausted: z.boolean(), attempts: count,
  setup: short, mergeIssue: short, changed: z.boolean(), flagged: z.boolean(),
  blockers: count, alerts: count.nullable(), round: short,
});
export const deskSnapshot = z.object({
  asOf: short, stale: z.boolean(), rows: z.array(row).max(500), alertsAvailable: z.boolean(),
  trend: z.object({ days: z.array(day).length(7), reviewAt: short.nullable(), deliveryAt: short.nullable(), partial: z.boolean() }).nullable(),
});
export type DeskRow = z.infer<typeof row>;
export type DeskSnapshot = z.infer<typeof deskSnapshot>;
export const readDesk = defineRpc({ name: "pr-desk.read", input: z.object({}).strict(), output: deskSnapshot.nullable() });

export const deskFilters = {
  ready: (r: DeskRow) => r.ready,
  decisions: (r: DeskRow) => r.takeover || r.reviewExhausted || r.correctionExhausted,
  orders: (r: DeskRow) => r.ordered,
  setup: (r: DeskRow) => !!r.setup,
  queue: (r: DeskRow) => r.stage === "queued",
  quiet: (r: DeskRow) => ["reviewing", "re-review", "fixing"].includes(r.stage) && (r.minutes ?? 0) >= 1440,
  blockers: (r: DeskRow) => r.blockers > 0,
  changed: (r: DeskRow) => r.changed,
  relevance: (r: DeskRow) => r.flagged,
  alerts: (r: DeskRow) => !!r.alerts,
  exhausted: (r: DeskRow) => r.reviewExhausted || r.correctionExhausted,
};

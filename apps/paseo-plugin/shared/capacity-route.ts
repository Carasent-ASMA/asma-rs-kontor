import { z } from "zod";

export const SWITCH_REASONS = ["unknown", "limit", "signed_out", "manual", "default", "removed", "disabled",
  "enabled", "exhausted", "room", "pacing", "near_limit"] as const;
export const SWITCH_OUTCOMES = ["switched", "pending", "continued", "stayed", "reset"] as const;
export const ROUTE_READINESS_STATES = ["ready", "limited", "checking", "disabled", "signed_out", "unknown"] as const;

export const capacitySwitchReasonSchema = z.enum(SWITCH_REASONS);
export const capacitySwitchOutcomeSchema = z.enum(SWITCH_OUTCOMES);

const opaque = z.string().regex(/^[A-Za-z0-9_-]{8,64}$/);
const model = z.string().max(64).nullable();
export const capacityRouteChangeSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("account"), from: opaque.nullable(), to: opaque }).strict(),
  z.object({
    kind: z.literal("provider"), from: z.string().max(48), to: z.string().max(48),
    fromModel: model, toModel: model, automatic: z.literal(true).optional(), sourceAccount: opaque.optional(),
  }).strict(),
]);
export type CapacityRouteChange = z.infer<typeof capacityRouteChangeSchema>;

/** A recorded route event returned by the durable host-scoped evidence store. */
export const recordedRouteEventSchema = z.object({
  chat: opaque,
  at: z.iso.datetime({ offset: true }),
  reason: capacitySwitchReasonSchema,
  outcome: capacitySwitchOutcomeSchema,
  continuation: z.boolean(),
  route: capacityRouteChangeSchema.optional(),
}).strict();
export type RecordedRouteEvent = z.infer<typeof recordedRouteEventSchema>;

export const routeReadinessSchema = z.object({
  accountKey: opaque,
  state: z.enum(ROUTE_READINESS_STATES),
  observedAt: z.iso.datetime({ offset: true }),
}).strict();
export type RouteReadiness = z.infer<typeof routeReadinessSchema>;

/** A saved Kontor move receipt shown in the period view without opening the
 * chat. `matched` is true only when a recorded timeline provider switch proves
 * the exact move; an unmatched receipt is never a proven automatic takeover. */
export const recordedMoveReceiptSchema = z.object({
  chat: opaque,
  start: z.iso.datetime({ offset: true }),
  end: z.iso.datetime({ offset: true }),
  from: z.string().max(48),
  to: z.string().max(48),
  fromModel: model,
  toModel: model,
  matched: z.boolean(),
}).strict();
export type RecordedMoveReceipt = z.infer<typeof recordedMoveReceiptSchema>;

export const routeEvidenceSummarySchema = z.object({
  state: z.enum(["recorded", "absent", "unavailable"]).optional(),
  events: z.array(recordedRouteEventSchema).max(100),
  receipts: z.array(recordedMoveReceiptSchema).max(100),
  readiness: z.array(routeReadinessSchema).max(100),
  partial: z.boolean(),
}).strict();
export type RouteEvidenceSummary = z.infer<typeof routeEvidenceSummarySchema>;

import { defineRpc } from "@getpaseo/plugin";
import { z } from "zod";
import { capacityHistorySchema, historyRangeSchema } from "./capacity-history";

const id = z.string().regex(/^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$/);
const scope = z.object({ hostId: id, agentId: id.nullable() }).strict();
export type CapacityScope = z.infer<typeof scope>;
const time = z.iso.datetime({ offset: true }).nullable();
// A host-scoped, worker-persistent opaque key. Null means this row has no
// stable identity (for example the host's order-based basic fallback).
const opaqueKey = z.string().regex(/^[A-Za-z0-9_-]{8,64}$/).nullable().default(null);
const window = z.object({
  key: opaqueKey,
  label: z.string().max(64),
  left: z.number().min(0).max(100).nullable(),
  reset: time,
}).strict();

// Report references are opaque and stable across worker restarts. A native
// report and a ZeroSub account have separate namespaces, even if they share a
// provider.
const row = z.object({
  key: opaqueKey,
  label: z.string().max(64),
  status: z.enum(["reported", "unavailable", "no_quota", "not_fetched", "error", "limited", "checking", "disabled", "signed_out", "ready"]),
  manual: z.boolean(),
  cached: z.boolean(),
  asOf: time,
  until: time,
  windows: z.array(window).max(32),
  balances: z.array(z.object({
    unit: z.enum(["credits", "usd", "tokens", "requests"]), remaining: z.number(), reset: time,
  }).strict()).max(32).optional(),
}).strict();
export type CapacityRow = z.infer<typeof row>;
const reports = z.object({ rows: z.array(row).max(100), partial: z.boolean(), basic: z.boolean() }).strict();
export type CapacityReports = z.infer<typeof reports>;
const routing = z.object({
  rows: z.array(row).max(100),
  observedAt: z.iso.datetime().optional(),
  routes: z.array(z.object({ agentId: id, account: z.string().max(64) }).strict()).max(10000).optional(),
  destination: z.string().max(64).nullable(),
}).strict();
export type AccountRouting = z.infer<typeof routing>;
const routeChange = z.discriminatedUnion("kind", [
  z.object({kind:z.literal("account"), from:opaqueKey, to:opaqueKey}).strict(),
  z.object({kind:z.literal("provider"), from:z.string().max(48), to:z.string().max(48),
    fromModel:z.string().max(64).nullable(), toModel:z.string().max(64).nullable(),
    automatic:z.literal(true).optional(), sourceAccount:opaqueKey.optional()}).strict(),
]);
const event = z.object({
  route: routeChange.optional(),
  at: z.iso.datetime({ offset: true }),
  reason: z.enum(["unknown", "limit", "signed_out", "manual", "default", "removed", "disabled", "enabled", "exhausted", "room", "pacing", "near_limit"]),
  outcome: z.enum(["switched", "pending", "continued", "stayed", "reset"]),
  continuation: id.nullable(),
  recorded: z.literal(true).optional(),
}).strict();
export type AccountSwitch = z.infer<typeof event>;
const history = z.object({ events: z.array(event).max(100), partial: z.boolean(),
  recordedState: z.enum(["recorded", "absent", "unavailable"]).optional() }).strict();
export type AccountHistory = z.infer<typeof history>;

function read<T extends z.ZodType>(name: string, data: T) {
  return defineRpc({ name, input: scope, output: z.discriminatedUnion("status", [
    scope.extend({ status: z.literal("ok"), data }),
    scope.extend({ status: z.enum(["unavailable", "unsupported", "timeout"]) }),
  ]) });
}

export const readCapacity = read("capacity.usage", reports);
export const readRouting = read("capacity.routing", routing);
export const readSwitches = read("capacity.history", history);

const host = scope.extend({ agentId: z.null() });
const period = host.extend({ days: z.union([z.literal(0), z.literal(7), z.literal(30)]) });
export type Period = z.infer<typeof period>["days"];
const amount = z.object({ currency: z.enum(["USD", "CNY"]), value: z.number() }).strict();
// Only a validated host-key measurement has an observation time. A successful
// connection listing says nothing about when either provider was read.
const balance = z.discriminatedUnion("status", [
  z.object({
    status: z.literal("measured"), asOf: z.iso.datetime(),
    amounts: z.array(amount).min(1).max(2), available: z.boolean().nullable(),
  }).strict(),
  z.object({ status: z.enum(["disabled", "not_configured", "unsupported", "unavailable", "quota"]) }).strict(),
]);
const provider = z.object({
  label: z.string().min(1).max(48),
  connected: z.boolean(),
  balance,
}).strict();
export type Provider = z.infer<typeof provider>;
const providers = z.object({
  rows: z.array(provider).max(102), partial: z.boolean(),
}).strict();
export type Providers = z.infer<typeof providers>;
const count = z.int().nonnegative();
const counters = z.object({
  steps: count, input: count, output: count, reasoning: count, read: count, write: count,
  cost: z.number().positive().nullable(),
}).strict();
export type Counters = z.infer<typeof counters>;
const stats = z.object({
  asOf: z.iso.datetime(), partial: z.boolean(), total: counters,
  sessions: count.nullable(), range: z.object({ from: count, to: count }).strict().nullable(),
  unpriced: count, models: z.array(counters.extend({ provider: provider.shape.label, model: z.string().max(64) })).max(100),
}).strict();
export type Stats = z.infer<typeof stats>;

const historyInput = host.extend({ range: historyRangeSchema }).strict();
export type CapacityHistoryInput = z.infer<typeof historyInput>;
export const readTimeline = defineRpc({ name: "capacity.timeline", input: historyInput, output: z.discriminatedUnion("status", [
  historyInput.extend({ status: z.literal("ok"), data: capacityHistorySchema }),
  historyInput.extend({ status: z.enum(["unavailable", "unsupported", "timeout"]) }),
]) });

export const readProviders = defineRpc({ name: "capacity.providers", input: host, output: z.discriminatedUnion("status", [
  host.extend({ status: z.literal("ok"), data: providers }),
  host.extend({ status: z.enum(["unavailable", "unsupported", "timeout"]) }),
]) });
export const readStats = defineRpc({ name: "capacity.stats", input: period, output: z.discriminatedUnion("status", [
  period.extend({ status: z.literal("ok"), data: stats }),
  period.extend({ status: z.enum(["unavailable", "unsupported", "timeout"]) }),
]) });

import { defineRpc } from "@getpaseo/plugin";
import { z } from "zod";

const id = z.string().regex(/^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$/);
const scope = z.object({ hostId: id, agentId: id.nullable() }).strict();
export type CapacityScope = z.infer<typeof scope>;
const time = z.iso.datetime({ offset: true }).nullable();
const window = z.object({
  label: z.string().max(64),
  left: z.number().min(0).max(100).nullable(),
  reset: time,
}).strict();

// Report references are opaque, local to one worker. A native report and a
// ZeroSub account have separate namespaces, even if they share a provider.
const row = z.object({
  label: z.string().max(64),
  status: z.enum(["reported", "unavailable", "no_quota", "not_fetched", "error", "limited", "checking", "disabled", "signed_out", "ready"]),
  manual: z.boolean(),
  cached: z.boolean(),
  asOf: time,
  until: time,
  windows: z.array(window).max(32),
}).strict();
export type CapacityRow = z.infer<typeof row>;
const reports = z.object({ rows: z.array(row).max(100), partial: z.boolean(), basic: z.boolean() }).strict();
export type CapacityReports = z.infer<typeof reports>;
const routing = z.object({
  rows: z.array(row).max(100),
  destination: z.string().max(64).nullable(),
}).strict();
export type AccountRouting = z.infer<typeof routing>;
const event = z.object({
  at: z.iso.datetime({ offset: true }),
  reason: z.enum(["limit", "signed_out", "manual", "default", "removed", "disabled", "enabled", "exhausted", "room", "pacing", "near_limit"]),
  outcome: z.enum(["switched", "pending", "continued", "stayed", "reset"]),
  continuation: id.nullable(),
}).strict();
export type AccountSwitch = z.infer<typeof event>;
const history = z.object({ events: z.array(event).max(100), partial: z.boolean() }).strict();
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

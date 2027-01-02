import { z } from "zod";

// Only private, host-scoped account keys from the existing ZeroSub history.
const account = z.string().regex(/^a[0-9a-f]{17}$/);
const id = z.string().min(1).max(128);
const instant = z.iso.datetime({ offset: true });
const amount = z.number().int().nonnegative().safe();
const role = z.enum(["ADAM", "LSA", "SWE", "QA", "AUD", "TPM", "SA", "REV", "ECW",
  "ADVISOR", "COMMITTEE", "DIRECT", "OTHER", "Keeper", "PR Desk"]);
export const capacityRecordsSchema = z.object({
  asOf: instant,
  usage: z.array(z.object({ id, at: instant, account, role: role.nullable(), tokens: amount }).strict()).max(4096),
  charges: z.array(z.object({ id, at: instant, account, kind: z.enum(["subscription", "metered"]),
    currency: z.string().regex(/^[A-Z]{3}$/), minor: amount }).strict()).max(512),
  waits: z.array(z.object({ chat: id, account, ready: instant, started: instant.nullable(),
    cause: z.enum(["limit", "outage"]) }).strict()).max(1024),
  outages: z.array(z.object({ provider: z.string().min(1).max(48), start: instant, end: instant }).strict()).max(256),
}).strict();
export type CapacityRecords = z.infer<typeof capacityRecordsSchema>;

import { constants } from "node:fs";
import { open } from "node:fs/promises";
import { join } from "node:path";
import { z } from "zod";
import { capacityRecordsSchema } from "../shared/capacity-records";
import { safeProviderName } from "./capacity-reports";
import type { OpaqueIdentity } from "./opaque-identity";

const MAX_BYTES = 1024 * 1024;
const inputSchema = capacityRecordsSchema.extend({ version: z.literal(1), hostId: z.string().min(1).max(128) });
const currencies = new Set(Intl.supportedValuesOf("currency"));

function distinct<T extends { id: string }>(rows: T[]) {
  const seen = new Map<string, T>();
  for (const row of rows) {
    const existing = seen.get(row.id);
    if (existing && JSON.stringify(existing) !== JSON.stringify(row)) throw new Error();
    seen.set(row.id, row);
  }
  return [...seen.values()];
}

// A fixed optional companion in the history service's private directory.
// No client-specified paths. Keep the independent quota series readable on any import failure.
export async function readCapacityRecords(root: string, hostId: string, identity: OpaqueIdentity,
  from: number, to: number, now: number) {
  let file;
  try {
    file = await open(join(root, "records.json"), constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
    const info = await file.stat();
    if (!info.isFile() || info.nlink !== 1 || info.uid !== process.getuid?.() ||
        (info.mode & 0o077) !== 0 || info.size > MAX_BYTES) throw new Error();
    const bytes = Buffer.alloc(info.size + 1);
    const { bytesRead } = await file.read(bytes, 0, bytes.length, 0);
    const after = await file.stat();
    if (bytesRead !== info.size || after.size !== info.size || after.ctimeMs !== info.ctimeMs) throw new Error();
    const record = inputSchema.parse(JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(bytes.subarray(0, bytesRead))));
    const asOf = Date.parse(record.asOf);
    if (record.hostId !== hostId || asOf > now) throw new Error();
    const at = (date: string) => {
      const stamp = Date.parse(date);
      if (!Number.isFinite(stamp) || stamp > asOf) throw new Error();
      return stamp;
    };
    const inRange = (date: string) => at(date) >= from && at(date) < to;
    const overlaps = (start: string, end: string) => {
      const a = at(start), b = at(end);
      if (b <= a) throw new Error();
      return a < to && b > from;
    };
    const opaque = (kind: string, id: string) => identity.key("window", hostId, "capacity-record", kind, id);
    const facts = {
      asOf: record.asOf,
      usage: distinct(record.usage).filter(row => inRange(row.at))
        .map(row => ({ ...row, id: opaque("usage", row.id) })),
      charges: distinct(record.charges).filter(row => {
        if (!currencies.has(row.currency)) throw new Error();
        return inRange(row.at);
      }).map(row => ({ ...row, id: opaque("charge", row.id) })),
      waits: record.waits.filter(row => row.started ? overlaps(row.ready, row.started) : inRange(row.ready))
        .map(row => ({ ...row, chat: opaque("chat", row.chat) })),
      outages: record.outages.filter(row => {
        if (!safeProviderName(row.provider)) throw new Error();
        return overlaps(row.start, row.end);
      }),
    };
    return { recordState: "recorded" as const, facts };
  } catch (error) {
    return { recordState: (error as NodeJS.ErrnoException)?.code === "ENOENT" ? "absent" as const : "unavailable" as const };
  } finally {
    await file?.close().catch(() => {});
  }
}

type Json = null | boolean | number | string | Json[] | { [key: string]: Json };

interface BlockCounters {
  read: number | null;
  write: number | null;
}

function asRecord(value: Json | undefined): Record<string, Json> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value) ? value as Record<string, Json> : null;
}

function asString(value: Json | undefined): string | null {
  return typeof value === "string" && value.length > 0 ? value : null;
}

function parseNumber(value: Json | undefined): number | null {
  if (typeof value === "number" && Number.isFinite(value)) return value;
  if (typeof value === "string" && value.trim() !== "") {
    const parsed = Number(value);
    return Number.isFinite(parsed) ? parsed : null;
  }
  return null;
}

function childEntries(node: Record<string, Json>): Record<string, Json>[] {
  const children = node.IORegistryEntryChildren ?? node._children;
  if (!Array.isArray(children)) return [];
  return children.map((child) => asRecord(child)).filter((child): child is Record<string, Json> => child !== null);
}

/**
 * Reads one IORegistry entry's statistics. On macOS `ioreg -a` converts to a JSON
 * object with "Bytes (Read)" and "Bytes (Write)"; array-of-records is tolerated
 * for older fixtures.
 */
function statisticsBytes(node: Record<string, Json>): BlockCounters {
  const statistics = node.Statistics;
  const records: Record<string, Json>[] = [];
  const object = asRecord(statistics);
  if (object) records.push(object);
  if (Array.isArray(statistics)) {
    for (const entry of statistics) {
      const record = asRecord(entry);
      if (record) records.push(record);
    }
  }
  let read: number | null = null;
  let write: number | null = null;
  for (const record of records) {
    if ("Bytes (Read)" in record) read = parseNumber(record["Bytes (Read)"]);
    if ("Bytes (Write)" in record) write = parseNumber(record["Bytes (Write)"]);
  }
  return { read, write };
}

function isBlockDriver(node: Record<string, Json>): boolean {
  return asString(node.IOClass) === "IOBlockStorageDriver" || asString(node.class) === "IOBlockStorageDriver";
}

function mergeCounters(
  out: Map<string, BlockCounters>,
  bsdName: string,
  stats: BlockCounters,
): void {
  const current = out.get(bsdName) ?? { read: null, write: null };
  out.set(bsdName, {
    read: stats.read ?? current.read,
    write: stats.write ?? current.write,
  });
}

/**
 * The driver's own node carries no BSD name; the whole-disk IOMedia child under
 * `IORegistryEntryChildren` carries "BSD Name": disk0/disk4. Every node below a
 * driver belongs to that physical store's counters.
 */
function walk(node: Record<string, Json>, inherited: BlockCounters | null, out: Map<string, BlockCounters>): void {
  const driver = isBlockDriver(node);
  const stats = driver ? statisticsBytes(node) : inherited;
  const bsdName = asString(node["BSD Name"]) ?? asString(node.BSD_Name);
  if (bsdName && stats && (stats.read !== null || stats.write !== null)) {
    mergeCounters(out, bsdName, stats);
  }
  for (const child of childEntries(node)) walk(child, stats, out);
}

/** Parses IOReg JSON (plutil -convert json) for per-BSD byte counters. */
export function parseIoregBlockStatistics(root: Json | null | undefined): Map<string, { read: number; write: number }> {
  const out = new Map<string, BlockCounters>();
  if (Array.isArray(root)) {
    for (const entry of root) {
      const record = asRecord(entry);
      if (record) walk(record, null, out);
    }
  } else {
    const record = asRecord(root ?? null);
    if (record) walk(record, null, out);
  }
  const finalized = new Map<string, { read: number; write: number }>();
  for (const [bsd, stats] of out) {
    if (stats.read !== null && stats.write !== null) finalized.set(bsd, { read: stats.read, write: stats.write });
  }
  return finalized;
}

/** Reduces a disk identifier such as disk4s2 to its whole-disk driver name disk4. */
export function wholeDiskName(bsdName: string): string {
  const match = /^(disk\d+)/.exec(bsdName.trim());
  return match?.[1] ?? bsdName.trim();
}

/**
 * Maps a physical store (for example disk4s2 from diskutil info) to a BSD
 * counter key. Exact matches win; otherwise the whole-disk driver name. If the
 * result is ambiguous (no unique driver key), report null rather than guess.
 */
export function bsdNameForPhysicalStore(
  stats: Map<string, { read: number; write: number }>,
  physicalStore: string,
): string | null {
  const cleaned = physicalStore.trim();
  if (!cleaned) return null;
  if (stats.has(cleaned)) return cleaned;
  const whole = wholeDiskName(cleaned);
  if (whole !== cleaned && stats.has(whole)) return whole;
  const matches = [...stats.keys()].filter((key) => wholeDiskName(key) === whole);
  return matches.length === 1 ? matches[0]! : null;
}

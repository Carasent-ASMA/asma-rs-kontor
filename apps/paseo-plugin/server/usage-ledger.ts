import { createHash } from "node:crypto";
import { stat } from "node:fs/promises";
import { statsPath, readReportFile, REPORT_MAX_BYTES } from "./tokenomics";
import type { TokenomicsQuery } from "../shared/tokenomics";
import { emptyUsage, usageLedgerSchema, usageView, type UsageLedger, type UsageView } from "../shared/usage-ledger";

export type LedgerSnapshot = { data: UsageLedger; revision: string };
let cached: { key: string; snapshot: LedgerSnapshot } | null = null;
/** The ledger is a few megabytes and every tap re-reads it, so one validated copy is kept until the file changes. */
export async function readUsageLedger(root: string): Promise<LedgerSnapshot> {
  const path = await statsPath(root, "usage.json"), { mtimeMs, size } = await stat(path), key = `${path}:${mtimeMs}:${size}`;
  if (cached?.key === key) return cached.snapshot;
  const raw = await readReportFile(path, REPORT_MAX_BYTES), data = usageLedgerSchema.parse(JSON.parse(raw));
  const { facts, active } = data, order = facts.map((_, i) => i).sort((a, b) => facts[a]![0] - facts[b]![0]);
  data.facts = order.map((i) => facts[i]!); if (active) data.active = order.map((i) => active[i]!);
  cached = { key, snapshot: { data, revision: createHash("sha256").update(raw).digest("hex") } };
  return cached.snapshot;
}
export async function readUsageView(root: string | null, query: TokenomicsQuery): Promise<UsageView> {
  if (!root) return emptyUsage("Tokenomics source is not configured on this host.");
  try { const { data, revision } = await readUsageLedger(root); return usageView(data, query, revision); }
  catch (error) {
    return emptyUsage(error && typeof error === "object" && "code" in error && error.code === "ENOENT"
      ? "This host has no usage ledger yet. The next daily check creates it." : "The usage ledger is unreadable or malformed. Refresh after the next daily check.");
  }
}

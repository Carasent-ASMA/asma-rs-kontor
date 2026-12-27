import { createHash } from "node:crypto";
import { stat } from "node:fs/promises";
import { parseLiveAssignment, readLiveReport, statsPath, readReportFile, REPORT_MAX_BYTES } from "./tokenomics";
import type { TokenomicsLive, TokenomicsQuery } from "../shared/tokenomics";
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
/** Task timelines may join verified PR timestamps from the existing validated native delivery snapshot. */
const needsDelivery = (query: TokenomicsQuery): boolean => query.usage.by === "ticket" || query.usage.path.some((step) => step.by === "ticket" && step.value);
async function readDelivery(root: string): Promise<TokenomicsLive["delivery"] | null> {
  try { return parseLiveAssignment(await readLiveReport(root)).delivery; } catch { return null; }
}
export async function readUsageView(root: string | null, query: TokenomicsQuery): Promise<UsageView> {
  if (!root) return emptyUsage("Tokenomics source is not configured on this host.");
  try {
    const { data, revision } = await readUsageLedger(root);
    const delivery = data.active !== undefined && needsDelivery(query) ? await readDelivery(root) : undefined;
    return usageView(data, query, revision, undefined, Date.now(), delivery);
  } catch (error) {
    return emptyUsage(error && typeof error === "object" && "code" in error && error.code === "ENOENT"
      ? "This host has no usage ledger yet. The next daily check creates it." : "The usage ledger is unreadable or malformed. Refresh after the next daily check.");
  }
}

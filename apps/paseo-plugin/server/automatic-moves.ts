import type { PluginServerContext } from "@getpaseo/plugin/server";
import type { RouteEvidenceService } from "./capacity-route-evidence";

// Keep the cause in this worker and, when a private route store is supplied,
// durably beside it. No extra timeline writes, model prompts, account labels or
// turn content. Losing a receipt leaves the cause unknown.
type Receipt = {
  fromModel: string | null; toModel: string | null;
  host: string; agent: string; row: string; from: string; to: string; start: number; end: number;
};
const receipts = new WeakMap<PluginServerContext, Receipt[]>();

export async function rememberMove(server: PluginServerContext, entry: Receipt,
  durable?: RouteEvidenceService | null): Promise<boolean> {
  if (!entry.host || entry.row.length > 256 || entry.end < entry.start) return false;
  const items = receipts.get(server) ?? [];
  if (!items.some(item => JSON.stringify(item) === JSON.stringify(entry))) {
    if (items.length >= 1024) items.shift();
    items.push(entry);
    receipts.set(server, items);
  }
  if (!durable) return true;
  try { return await durable.rememberMove(entry); }
  catch { return false; }
}

export function confirmedMove(server: PluginServerContext | undefined, host: string, agent: string,
  row: string, from: unknown, to: unknown, at: number) {
  if (!server) return;
  const matches = receipts.get(server)?.filter(item => item.host === host && item.agent === agent && item.row === row);
  const match = matches?.length === 1 ? matches[0] : undefined;
  if (match && match.from === from && match.to === to && match.start <= at && at <= match.end) return match;
}

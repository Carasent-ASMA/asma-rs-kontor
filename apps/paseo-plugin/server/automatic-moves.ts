import type { PluginServerContext } from "@getpaseo/plugin/server";

// Keep the cause in this worker only. No extra timeline writes, model prompts,
// account labels or turn content. Losing a receipt leaves the cause unknown.
type Receipt = {
  fromModel: string | null; toModel: string | null;
  host: string; agent: string; row: string; from: string; to: string; start: number; end: number;
};
const receipts = new WeakMap<PluginServerContext, Receipt[]>();

export function rememberMove(server: PluginServerContext, entry: Receipt) {
  if (!entry.host || entry.row.length > 256 || entry.end < entry.start) return;
  const items = receipts.get(server) ?? [];
  if (items.length >= 1024) items.shift();
  items.push(entry);
  receipts.set(server, items);
}

export function confirmedMove(server: PluginServerContext | undefined, host: string, agent: string,
  row: string, from: unknown, to: unknown, at: number) {
  if (!server) return;
  const matches = receipts.get(server)?.filter(item => item.host === host && item.agent === agent && item.row === row);
  const match = matches?.length === 1 ? matches[0] : undefined;
  if (match && match.from === from && match.to === to && match.start <= at && at <= match.end) return match;
}

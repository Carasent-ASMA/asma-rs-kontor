import type { AccountSwitch } from "../shared/ai-capacity";
import type { Span } from "./account-limits";

export type TraceScope = Span & {
  keys: string[];
  filtered: boolean;
  intervals: { key: string; spans: Span[] }[];
};

export function traceEvents(events: AccountSwitch[], scope?: TraceScope) {
  return events.flatMap(event => {
    const route = event.route;
    const at = Date.parse(event.at);
    if (scope && !(at >= scope.start && at < scope.end)) return [];
    const source = route?.kind === "account" ? route.from : route?.automatic ? route.sourceAccount : null;
    if (scope?.filtered && !scope.keys.some(key => key === source ||
      (route?.kind === "account" && key === route.to))) return [];
    const changed = !!(event.outcome === "switched" && route?.from && route.to && route.from !== route.to);
    const inBlock = !!(source && scope?.intervals.some(row =>
      row.key === source && row.spans.some(span => at >= span.start && at < span.end)));
    return [{event, changed, inBlock}];
  });
}

// Only evidence with explicit historical attribution belongs here. Current
// routing cannot assign yesterday's usage, and API estimates are not charges.
export type CapacityFacts = {
  waits: {chat:string; account:string; ready:string; started:string|null; cause:"limit"|"outage"}[];
  usage: {id:string; account:string; at:string; role:string|null; tokens:number}[];
  charges: {id:string; account:string; at:string; kind:"subscription"|"metered"; currency:string; minor:number}[];
  outages: {provider:string; start:string; end:string}[];
};

function unique<T extends { id:string }>(items: T[]) {
  const byId = new Map<string,T|null>();
  for (const item of items) {
    if (!item.id) continue;
    if (!byId.has(item.id)) byId.set(item.id,item);
    else if (JSON.stringify(byId.get(item.id)) !== JSON.stringify(item)) byId.set(item.id,null);
  }
  return [...byId.values()].filter((row):row is T => row !== null);
}

const timestamp = (value:string) => /T.*(?:Z|[+-]\d\d:\d\d)$/.test(value) ? Date.parse(value) : NaN;
export function reportedFacts(facts: CapacityFacts | undefined, scope: TraceScope) {
  const selected = (key:string) => !scope.filtered || scope.keys.includes(key);
  const visible = (row:{at:string;account:string}) =>
    selected(row.account) && timestamp(row.at) >= scope.start && timestamp(row.at) < scope.end;
  const clip = (from:string, to:string) => {
    const start = Math.max(timestamp(from), scope.start), end = Math.min(timestamp(to), scope.end);
    return start < end ? {start,end} : null;
  };
  const byChat = new Map<string,Span[]>();
  for (const wait of facts?.waits ?? []) {
    if (wait.cause !== "limit" || !wait.started || !wait.chat || !selected(wait.account)) continue;
    const span = clip(wait.ready,wait.started);
    if (!span) continue;
    const spans = byChat.get(wait.chat) ?? [];
    spans.push(span);
    byChat.set(wait.chat,spans);
  }
  let totalMs = 0;
  for (const spans of byChat.values()) {
    let through = scope.start;
    for (const {start,end} of spans.sort((a,b) => a.start-b.start)) {
      totalMs += Math.max(0,end-Math.max(start,through));
      through = Math.max(through,end);
    }
  }
  const totals = new Map<string,number>();
  let total = 0;
  for (const row of unique(facts?.usage ?? []).filter(visible)) {
    if (!Number.isSafeInteger(row.tokens) || row.tokens < 0) continue;
    const role = row.role || "Unassigned";
    totals.set(role,(totals.get(role) ?? 0) + row.tokens);
    total += row.tokens;
  }
  const roles = total && Number.isSafeInteger(total) ? [...totals].map(([role,tokens]) =>
    ({role,tokens,percent:100*tokens/total})).sort((a,b) => b.tokens-a.tokens) : [];
  const charges = unique(facts?.charges ?? []).filter(c => visible(c) &&
    (c.kind === "subscription" || c.kind === "metered") && /^[A-Z]{3}$/.test(c.currency) && Number.isSafeInteger(c.minor) && c.minor >= 0);
  // Provider incidents are independent of an account filter.
  const incidents = new Map<string,Span & {provider:string}>();
  for (const row of facts?.outages ?? []) {
    const span = clip(row.start,row.end);
    if (span) incidents.set(JSON.stringify([row.provider,span]),{...span,provider:row.provider});
  }
  return {delay:totalMs || null, waits:byChat, roles, charges, outages:[...incidents.values()]};
}

import type { AccountSwitch } from "../shared/ai-capacity";
import type { Span } from "./account-limits";

export type TraceScope = Span & {
  keys: string[];
  filtered: boolean;
  intervals: { key: string; spans: Span[]; provider?: string | null }[];
  /** Selected provider filter names when a provider filter is active. */
  providers?: string[];
  /** Recorded vendor incidents for this period, used only for evidence-and-time links. */
  outages?: { provider: string; start: string; end: string }[];
};

export type OutageIncident = { provider: string; start: string; end: string };

/** A route event is linked to a recorded incident only when the provider
 * matches and the event time falls inside the recorded interval. Proximity
 * never establishes a cause. */
export function linkedIncident(provider: string | null, at: number, outages: readonly OutageIncident[] | undefined) {
  if (!provider || !outages?.length) return null;
  const match = outages.find(incident => incident.provider === provider &&
    at >= Date.parse(incident.start) && at < Date.parse(incident.end));
  return match ? { provider: match.provider, start: match.start, end: match.end } : null;
}

export function traceEvents(events: AccountSwitch[], scope?: TraceScope) {
  return events.flatMap(event => {
    const route = event.route;
    const at = Date.parse(event.at);
    if (scope && !(at >= scope.start && at < scope.end)) return [];
    const source = route?.kind === "account" ? route.from : route?.automatic ? route.sourceAccount : null;
    if (scope?.filtered) {
      const providerMatch = route?.kind === "provider" && !!scope.providers?.length &&
        (scope.providers.includes(route.from) || scope.providers.includes(route.to));
      const accountMatch = scope.keys.some(key => key === source ||
        (route?.kind === "account" && key === route.to));
      if (!accountMatch && !providerMatch) return [];
    }
    const changed = !!(event.outcome === "switched" && route?.from && route.to && route.from !== route.to);
    const inBlock = !!(source && scope?.intervals.some(row =>
      row.key === source && row.spans.some(span => at >= span.start && at < span.end)));
    const provider = route?.kind === "provider" ? route.from
      : source ? scope?.intervals.find(row => row.key === source)?.provider ?? null : null;
    const inOutage = linkedIncident(provider, at, scope?.outages);
    return [{ event, changed, inBlock, inOutage }];
  });
}

// Only evidence with explicit historical attribution belongs here. Current
// routing cannot assign yesterday's usage, and API estimates are not charges.
export type CapacityFacts = {
  /** Import snapshot time; a snapshot older than the period leaves a missing tail. */
  asOf?: string | null;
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
type SpanMap = Map<string, Span[]>;

function addSpan(map: SpanMap, chat: string, span: Span) {
  const spans = map.get(chat) ?? [];
  spans.push(span);
  map.set(chat, spans);
}
function mergedSpans(spans: readonly Span[]): Span[] {
  const merged: Span[] = [];
  for (const span of [...spans].sort((a, b) => a.start - b.start || a.end - b.end)) {
    const last = merged.at(-1);
    if (last && span.start <= last.end) last.end = Math.max(last.end, span.end);
    else merged.push({ ...span });
  }
  return merged;
}
function mergedMap(map: SpanMap): SpanMap {
  return new Map([...map].map(([chat, spans]) => [chat, mergedSpans(spans)]));
}
function unionMs(map: SpanMap) {
  let total = 0;
  for (const spans of map.values()) for (const span of mergedSpans(spans)) total += span.end - span.start;
  return total;
}

export function reportedFacts(facts: CapacityFacts | undefined, scope: TraceScope) {
  const selected = (key:string) => !scope.filtered || scope.keys.includes(key);
  const visible = (row:{at:string;account:string}) =>
    selected(row.account) && timestamp(row.at) >= scope.start && timestamp(row.at) < scope.end;
  const clip = (from:string, to:string) => {
    const start = Math.max(timestamp(from), scope.start), end = Math.min(timestamp(to), scope.end);
    return start < end ? {start,end} : null;
  };
  const limitRaw: SpanMap = new Map(), outageRaw: SpanMap = new Map(), allRaw: SpanMap = new Map();
  const incomplete = { limit: false, outage: false };
  const waitRows: { chat: string; account: string; cause: "limit" | "outage"; span: Span }[] = [];
  for (const wait of facts?.waits ?? []) {
    if (!wait || (wait.cause !== "limit" && wait.cause !== "outage") || !wait.chat || !selected(wait.account)) continue;
    const ready = timestamp(wait.ready);
    const started = wait.started ? timestamp(wait.started) : NaN;
    if (!Number.isFinite(ready) || !wait.started || !Number.isFinite(started) || started < ready) {
      incomplete[wait.cause] = true;
      continue;
    }
    const span = clip(wait.ready, wait.started);
    if (!span) continue;
    addSpan(wait.cause === "limit" ? limitRaw : outageRaw, wait.chat, span);
    addSpan(allRaw, wait.chat, span);
    waitRows.push({ chat: wait.chat, account: wait.account, cause: wait.cause, span });
  }
  const limitWaits = mergedMap(limitRaw), outageWaits = mergedMap(outageRaw), waits = mergedMap(allRaw);
  const limitMs = unionMs(limitWaits), outageMs = unionMs(outageWaits), allMs = unionMs(waits);
  const anyIncomplete = incomplete.limit || incomplete.outage;
  const delay = anyIncomplete ? null : allMs || null;
  const limitDelay = incomplete.limit ? null : limitMs || null;
  const outageDelay = incomplete.outage ? null : outageMs || null;
  // The import is a point-in-time snapshot. A small grace covers the normal
  // read/render delay for a fresh import; a snapshot materially older than the
  // period end leaves a missing tail, so recorded waits are a lower bound.
  const asOf = facts?.asOf ? timestamp(facts.asOf) : NaN;
  const stale = Number.isFinite(asOf) && scope.end - asOf > 60_000;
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
  // Provider incidents are independent of an account filter. Each incident
  // lists only explicit outage waits on accounts of the same provider whose
  // recorded wait overlaps the incident interval; this is a time link, not a cause.
  const incidents = new Map<string,OutageIncident & { linkedChats: number; linkedMs: number }>();
  for (const row of facts?.outages ?? []) {
    const span = clip(row.start,row.end);
    if (!span || !row.provider) continue;
    const keyValue = JSON.stringify([row.provider,span]);
    if (incidents.has(keyValue)) continue;
    const linked: SpanMap = new Map();
    for (const wait of waitRows) {
      if (wait.cause !== "outage") continue;
      const provider = scope.intervals.find(interval => interval.key === wait.account)?.provider ?? null;
      if (provider !== row.provider) continue;
      const from = Math.max(wait.span.start, span.start), to = Math.min(wait.span.end, span.end);
      if (from < to) addSpan(linked, wait.chat, { start: from, end: to });
    }
    incidents.set(keyValue, {
      provider: row.provider, start: new Date(span.start).toISOString(), end: new Date(span.end).toISOString(),
      linkedChats: linked.size, linkedMs: unionMs(linked),
    });
  }
  return {
    delay, limitDelay, outageDelay, incomplete, stale,
    waits, limitWaits, outageWaits,
    roles, charges, outages: [...incidents.values()],
  };
}

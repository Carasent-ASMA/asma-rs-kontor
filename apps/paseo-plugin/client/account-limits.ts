import { accountBlockEstimates, observationSpans, type CapacityHistory, type HistorySeries } from "../shared/capacity-history";

export type Span = { start: number; end: number };
export const durationMs = (spans: readonly Span[]) => spans.reduce((n, s) => n + s.end - s.start, 0);

/** A closed interval needs two real state changes and uninterrupted evidence from this account.
 * A change to limitedUntil is not another entry and is never proof of when it ended. */
export function accountLimits(data: CapacityHistory, providers: readonly string[], accounts: readonly string[]) {
  const start = Date.parse(data.from), end = Date.parse(data.to);
  const grouped = new Map<string, HistorySeries[]>();
  for (const series of data.series) {
    if (series.source !== "zerosub") continue;
    const rows = grouped.get(series.accountKey) ?? [];
    rows.push(series);
    grouped.set(series.accountKey, rows);
  }
  const unresolved = new Set(accounts.filter(key => !grouped.has(key)));
  const limits = data.limits.filter(x => Date.parse(x.at) >= start && Date.parse(x.at) < end);
  for (const row of limits) if (!grouped.has(row.accountKey)) grouped.set(row.accountKey, []);
  if (!(start < end)) grouped.clear();
  const rows = [...grouped].flatMap(([key, series]) => {
    if (accounts.length && !accounts.includes(key)) return [];
    const names = new Set(series.map(s => s.provider));
    if (providers.length) {
      if (names.size !== 1) {
        // The row could belong to this selection. Never give its limits to
        // a provider or claim the remaining accounts exhausted together.
        if (!names.size || providers.some(name => names.has(name))) unresolved.add(key);
        return [];
      }
      if (!providers.includes(series[0]!.provider)) return [];
    }
    const transitions = limits.filter(x => x.accountKey === key);
    const unique = new Map<number, string>();
    for (const row of transitions) {
      const at = Date.parse(row.at);
      if (unique.has(at) && unique.get(at) !== row.state) unique.set(at, "conflict");
      else unique.set(at, row.state);
    }
    const conflict = names.size > 1 || [...unique.values()].includes("conflict");
    const coverage = observationSpans(series, data.sampleIntervalMs, new Date(start), new Date(end))
      .map(s => ({ start: Date.parse(s.from), end: Date.parse(s.to) }));
    const blocks = conflict ? [] : accountBlockEstimates(transitions);
    const spans: Span[] = [];
    for (const block of blocks) {
      if (!block.endedAt || data.truncated) continue;
      const a = Date.parse(block.observedAt), b = Date.parse(block.endedAt);
      if (b > a && coverage.some(s => s.start <= a && s.end >= b)) spans.push({ start: a, end: b });
    }
    const partial = conflict || data.partial || data.truncated || durationMs(coverage) < end - start ||
      blocks.length !== spans.length || transitions.some(t => t.state === "ready" && !blocks.some(b => b.endedAt === t.at));
    const weekly = series.filter(s => s.window === "Weekly").flatMap(s => s.points)
      .filter(p => p.quality === "observed" && p.used !== null && Date.parse(p.at) >= start && Date.parse(p.at) < end);
    const peak = weekly.reduce<number | null>((max, p) => Math.max(max ?? 0, p.used!), null);
    return [{ key, coverage, blocks, spans, partial, conflict, peak: conflict ? null : peak, limitedMs: durationMs(spans) }];
  }).sort((a, b) => b.blocks.length - a.blocks.length || b.limitedMs - a.limitedMs || a.key.localeCompare(b.key));
  const edges = rows.flatMap(row => row.spans.flatMap(({ start, end }) => [{ at: start, d: 1 }, { at: end, d: -1 }]))
    .sort((a,b) => a.at - b.at);
  let active = 0, prev = start, elapsedMs = 0, together = 0;
  for (const edge of edges) {
    if (active > 0) elapsedMs += edge.at - prev;
    if (active === rows.length) together += edge.at - prev;
    active += edge.d;
    prev = edge.at;
  }
  const partial = unresolved.size > 0 || !rows.length || rows.some(row => row.partial);
  return { start, end, rows, partial, unattributed: unresolved.size, elapsedMs, overlapMs: !partial && rows.length > 1 ? together : null,
    count: rows.reduce((n,r) => n + r.blocks.length, 0), accountMs: rows.reduce((n,r) => n + r.limitedMs, 0) };
}

export function formatObservedTime(ms: number, partial: boolean) {
  if (!ms) return partial ? "Unknown" : "0m";
  const mins = Math.floor(ms / 60000);
  const label = mins >= 60 ? Math.floor(mins / 60) + "h " + mins % 60 + "m" : mins ? mins + "m" : "<1m";
  return partial ? label + " observed" : label;
}

/** Request whole local calendar days. Clip all readings and transitions to
 * exactly the same half-open interval, including across a daylight change. */
export function historyWindow(data: CapacityHistory, start: number, end: number): CapacityHistory {
  const inside = ({ at }: { at: string }) => Date.parse(at) >= start && Date.parse(at) < end;
  const iso = (ms: number) => new Date(ms).toISOString();
  return {
    ...data, from: iso(start), to: iso(end),
    partial: data.partial || Date.parse(data.from) > start || Date.parse(data.to) < end,
    series: data.series.map(row => ({ ...row, points: row.points.filter(inside) })),
    limits: data.limits.filter(inside),
    coverage: data.coverage.flatMap(row => {
      const a = Math.max(start, Date.parse(row.from)), b = Math.min(end, Date.parse(row.to));
      return a < b ? [{ ...row, from: iso(a), to: iso(b) }] : [];
    }),
  };
}

/** A local calendar selection includes the end of today. Future time is
 * outside the evidence window, never missing observation time. */
export function elapsedHistory(data: CapacityHistory, now: number) {
  const from = Date.parse(data.from);
  if (from >= now) return null;
  return Date.parse(data.to) > now ? historyWindow(data, from, now) : data;
}

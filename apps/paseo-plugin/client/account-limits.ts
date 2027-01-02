import {
  accountBlockEstimates, clipLimitTransitions, observationSpans, resetCrossings,
  type CapacityHistory, type HistoryBlockEstimate, type HistoryPoint, type HistorySeries,
} from "../shared/capacity-history";

export type Span = { start: number; end: number };
export const durationMs = (spans: readonly Span[]) => spans.reduce((n, s) => n + s.end - s.start, 0);

export type BlockProof = "observed" | "open" | "reset-crossing" | "uncovered" | "truncated";
export type AccountBlock = HistoryBlockEstimate & {
  carried: boolean;
  proven: boolean;
  proof: BlockProof;
  span: Span | null;
};

/** A closed interval needs two real state changes and uninterrupted evidence from this account.
 * A change to limitedUntil is not another entry and is never proof of when it ended.
 * A limit carried in from before the period is clipped to the period and is not a new hit.
 * A reset crossing inside a block withholds the interval even if another window observed it. */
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
  const allLimits = data.limits.filter(x => Number.isFinite(Date.parse(x.at)));
  for (const row of allLimits) if (!grouped.has(row.accountKey)) grouped.set(row.accountKey, []);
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
    const transitionsAll = allLimits.filter(x => x.accountKey === key);
    const transitions = clipLimitTransitions(transitionsAll, start, end);
    const unique = new Map<number, string>();
    for (const row of transitions) {
      const at = Date.parse(row.at);
      if (unique.has(at) && unique.get(at) !== row.state) unique.set(at, "conflict");
      else unique.set(at, row.state);
    }
    const conflict = names.size > 1 || [...unique.values()].includes("conflict");
    const coverage = observationSpans(series, data.sampleIntervalMs, new Date(start), new Date(end))
      .map(s => ({ start: Date.parse(s.from), end: Date.parse(s.to) }));
    const crossings = resetCrossings(series).map(span => ({
      start: Date.parse(span.from), end: Date.parse(span.to),
      resetAt: span.reset ? Date.parse(span.reset) : null, seriesKey: span.seriesKey,
    }));
    const observedTimes = new Map(series.map(item => [item.key, [...item.points]
      .filter(point => !point.endpoint && point.quality === "observed" && point.used !== null)
      .map(point => Date.parse(point.at)).sort((left, right) => left - right)]));
    const withholdsDuration = (crossing: (typeof crossings)[number], clipStart: number, clipEnd: number,
      blockEnd: number | null) => {
      if (!(crossing.start < clipEnd && crossing.end > clipStart)) return false;
      if (crossing.resetAt === null) return true;
      // A reset before the block start or after its observed end is not an
      // interior crossing. The observation bracket may merely span the boundary.
      if (!(crossing.resetAt > clipStart && crossing.resetAt <= clipEnd)) return false;
      // A block ending at its own observed reset is proven to its ready sample:
      // the reset event falls in the final observation gap leading to blockEnd.
      // An earlier interior crossing (for example a weekly reset) still withholds.
      if (blockEnd !== null && clipEnd === blockEnd) {
        const lastBefore = [...(observedTimes.get(crossing.seriesKey) ?? [])].reverse()
          .find(at => at < blockEnd);
        if (lastBefore !== undefined && crossing.resetAt > lastBefore && crossing.resetAt <= blockEnd) return false;
      }
      return true;
    };
    const rawBlocks = conflict ? [] : accountBlockEstimates(transitions);
    const blocks: AccountBlock[] = [];
    const spans: Span[] = [];
    let hits = 0;
    for (const block of rawBlocks) {
      const a = Date.parse(block.observedAt), b = block.endedAt ? Date.parse(block.endedAt) : null;
      if (b !== null && b <= start) continue;
      const carried = a < start;
      if (!carried && a >= end) continue;
      if (!carried) hits += 1;
      let proof: BlockProof = "observed";
      let span: Span | null = null;
      if (b === null) proof = "open";
      else if (data.truncated) proof = "truncated";
      else {
        const clipStart = Math.max(a, start), clipEnd = Math.min(b, end);
        if (clipEnd > clipStart) {
          const covered = coverage.some(s => s.start <= clipStart && s.end >= clipEnd);
          const crossed = crossings.some(s => withholdsDuration(s, clipStart, clipEnd, b));
          if (crossed) proof = "reset-crossing";
          else if (!covered) proof = "uncovered";
          else {
            proof = "observed";
            span = { start: clipStart, end: clipEnd };
          }
        }
      }
      if (proof === "observed" && span) spans.push(span);
      blocks.push({ ...block, carried, proven: proof === "observed", proof, span });
    }
    const inPeriod = transitions.filter(t => {
      const at = Date.parse(t.at);
      return at >= start && at < end;
    });
    const readyUnmatched = inPeriod.some(t => t.state === "ready" &&
      !rawBlocks.some(block => block.endedAt === t.at));
    const partial = conflict || data.partial || data.truncated || durationMs(coverage) < end - start ||
      blocks.some(block => !block.proven) || readyUnmatched;
    const weekly = series.filter(s => s.window === "Weekly").flatMap(s => s.points)
      .filter(p => !p.endpoint && p.quality === "observed" && p.used !== null &&
        Date.parse(p.at) >= start && Date.parse(p.at) < end);
    const peak = weekly.reduce<number | null>((max, p) => Math.max(max ?? 0, p.used!), null);
    return [{
      key, provider: names.size === 1 ? [...names][0]! : null,
      coverage, blocks, spans, partial, conflict, peak: conflict ? null : peak,
      limitedMs: durationMs(spans), hits,
    }];
  }).sort((a, b) => b.blocks.length - a.blocks.length || b.limitedMs - a.limitedMs || a.key.localeCompare(b.key));
  const edges = rows.flatMap(row => row.spans.flatMap(({ start: a, end: b }) => [{ at: a, d: 1 }, { at: b, d: -1 }]))
    .sort((a, b) => a.at - b.at);
  let active = 0, prev = start, elapsedMs = 0, together = 0;
  for (const edge of edges) {
    if (active > 0) elapsedMs += edge.at - prev;
    if (active === rows.length) together += edge.at - prev;
    active += edge.d;
    prev = edge.at;
  }
  const partial = unresolved.size > 0 || !rows.length || rows.some(row => row.partial);
  return {
    start, end, rows, partial, unattributed: unresolved.size, elapsedMs,
    overlapMs: !partial && rows.length > 1 ? together : null,
    count: rows.reduce((n, r) => n + r.hits, 0),
    accountMs: rows.reduce((n, r) => n + r.limitedMs, 0),
  };
}

export function formatObservedTime(ms: number, partial: boolean) {
  if (!ms) return partial ? "Unknown" : "0m";
  const mins = Math.floor(ms / 60000);
  const label = mins >= 60 ? Math.floor(mins / 60) + "h " + mins % 60 + "m" : mins ? mins + "m" : "<1m";
  return partial ? label + " observed" : label;
}

/** Keep boundary evidence at the exclusive end but never return it as an
 * in-period observation. A regular observation exactly at `end` becomes
 * coverage-only evidence for this window. */
function clipPoint(point: HistoryPoint, start: number, end: number): HistoryPoint | null {
  const at = Date.parse(point.at);
  if (point.endpoint) return at === end ? point : null;
  if (at < start || at > end) return null;
  if (at === end) return point.quality === "observed" && point.used !== null ? { ...point, endpoint: true as const } : null;
  return point;
}

/** Request whole local calendar days. Clip all readings and transitions to
 * exactly the same half-open interval, including across a daylight change. */
export function historyWindow(data: CapacityHistory, start: number, end: number): CapacityHistory {
  const iso = (ms: number) => new Date(ms).toISOString();
  return {
    ...data, from: iso(start), to: iso(end),
    partial: data.partial || Date.parse(data.from) > start || Date.parse(data.to) < end,
    series: data.series.map(row => ({
      ...row,
      points: row.points.flatMap(point => {
        const clipped = clipPoint(point, start, end);
        return clipped ? [clipped] : [];
      }),
    })),
    limits: clipLimitTransitions(data.limits, start, end),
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

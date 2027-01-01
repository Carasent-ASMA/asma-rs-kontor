import { z } from "zod";
import { capacityRecordsSchema } from "./capacity-records";
import { routeEvidenceSummarySchema } from "./capacity-route";

/** The only ranges the History control offers; the server also caps custom spans. */
export const HISTORY_PRESETS = ["7d", "14d", "28d", "3m", "12m"] as const;
export type HistoryPreset = (typeof HISTORY_PRESETS)[number];
export const MAX_HISTORY_DAYS = 400;

const localDate = z.string().regex(/^\d{4}-\d{2}-\d{2}$/);
const offset = z.int().min(-840).max(840);
/**
 * Every selection, including "last X", reaches the server as inclusive local
 * calendar dates with the browser's offset on each boundary day. The server
 * therefore validates one path and a DST change cannot move a boundary.
 */
export const historyRangeSchema = z.object({
  from: localDate, to: localDate, fromOffsetMinutes: offset,
  /** Offset at local midnight on the day after `to`, the exclusive end day. */
  endOffsetMinutes: offset,
}).strict();
export type HistoryRange = z.infer<typeof historyRangeSchema>;
export type HistorySpan = { from: Date; to: Date };

const timestamp = z.iso.datetime({ offset: true });
const pct = z.number().min(0).max(100);
const opaque = z.string().regex(/^[A-Za-z0-9_-]{8,64}$/);
const source = z.enum(["paseo", "zerosub"]);

export const HISTORY_POINT_QUALITY = ["observed", "stale", "cached", "future"] as const;
export type HistoryPointQuality = (typeof HISTORY_POINT_QUALITY)[number];
export const historyPointSchema = z.object({
  at: timestamp,
  collectedAt: timestamp,
  /** Only an observed reading carries a percentage. Stale, cached and
   * future readings keep their quality and never expose a value. */
  used: pct.nullable(),
  reset: timestamp.nullable(),
  quality: z.enum(HISTORY_POINT_QUALITY),
  /** Start of the continuously observed interval ending at `at`, when the
   * store can prove one through compacted buckets. Never inferred from a
   * sampler heartbeat or from an hourly/daily point alone. */
  observedFrom: timestamp.nullable().optional(),
  /** An observation at (or a continuous bracket of) the exclusive period end.
   * It proves continuity to the boundary only and is never counted as usage,
   * an episode or an event. */
  endpoint: z.literal(true).optional(),
}).strict().refine(point => (point.quality === "observed") === (point.used !== null), {
  message: "Only observed points carry a used percentage.",
}).refine(point => point.observedFrom == null || (point.quality === "observed" && Date.parse(point.observedFrom) < Date.parse(point.at)), {
  message: "observedFrom must precede an observed point.",
});
export type HistoryPoint = z.infer<typeof historyPointSchema>;

export const historySeriesSchema = z.object({
  key: opaque,
  accountKey: opaque,
  provider: z.string().min(1).max(48),
  accountTag: z.string().min(1).max(16),
  window: z.string().min(1).max(64),
  source,
  points: z.array(historyPointSchema).max(4096),
}).strict();
export type HistorySeries = z.infer<typeof historySeriesSchema>;

const coverageSchema = z.object({
  from: timestamp, to: timestamp, source, status: z.enum(["ok", "partial"]),
}).strict();
export type HistoryCoverage = z.infer<typeof coverageSchema>;

const limitSchema = z.object({
  accountKey: opaque, at: timestamp, until: timestamp.nullable(), state: z.enum(["limited", "ready"]),
}).strict();
export type HistoryLimit = z.infer<typeof limitSchema>;

export const capacityHistorySchema = z.object({
  recordState: z.enum(["absent", "unavailable", "recorded"]).optional(),
  facts: capacityRecordsSchema.optional(),
  routeEvidence: routeEvidenceSummarySchema.optional(),
  from: timestamp,
  to: timestamp,
  series: z.array(historySeriesSchema).max(128),
  coverage: z.array(coverageSchema).max(1000),
  limits: z.array(limitSchema).max(1000),
  partial: z.boolean(),
  truncated: z.boolean(),
  /** True when older observations are kept at hourly/daily peak resolution. */
  reduced: z.boolean(),
  sampleIntervalMs: z.number().int().positive(),
}).strict();
export type CapacityHistory = z.infer<typeof capacityHistorySchema>;

export function parseLocalDate(value: string): { year: number; month: number; day: number } | null {
  const match = /^(\d{4})-(\d{2})-(\d{2})$/.exec(value);
  if (!match) return null;
  const year = Number(match[1]), month = Number(match[2]), day = Number(match[3]);
  const date = new Date(Date.UTC(year, month - 1, day));
  if (date.getUTCFullYear() !== year || date.getUTCMonth() !== month - 1 || date.getUTCDate() !== day) return null;
  return { year, month, day };
}

function dayStart(day: { year: number; month: number; day: number }, offsetMinutes: number) {
  return Date.UTC(day.year, day.month - 1, day.day) + offsetMinutes * 60_000;
}

/**
 * Custom From/To are inclusive local calendar days. `offsetMinutes` is the
 * browser's `getTimezoneOffset()` for that day, so both ends stay local across
 * a daylight-saving change. Invalid, reversed or over-long spans return null.
 */
export function customHistoryRange(input: HistoryRange): HistorySpan | null {
  const from = parseLocalDate(input.from), to = parseLocalDate(input.to);
  if (!from || !to) return null;
  const start = dayStart(from, input.fromOffsetMinutes);
  // `to` is inclusive: the exclusive end is local midnight on the next
  // calendar day, using that day's offset across a DST change.
  const endDay = shiftDays(to, -1);
  const end = dayStart(endDay, input.endOffsetMinutes);
  const span = end - start;
  if (!Number.isFinite(span) || span <= 0 || span > MAX_HISTORY_DAYS * 86400000) return null;
  return { from: new Date(start), to: new Date(end) };
}

/** Resolve one wire range; all ranges use the same validated calendar path. */
export function resolveHistoryRange(input: HistoryRange): HistorySpan | null {
  return customHistoryRange(input);
}

const pad = (value: number) => String(value).padStart(2, "0");
const dateKey = (year: number, month: number, day: number) => `${year}-${pad(month)}-${pad(day)}`;
function daysInMonth(year: number, month: number) {
  return new Date(Date.UTC(year, month, 0)).getUTCDate();
}
function shiftMonths(today: { year: number; month: number; day: number }, months: number) {
  const total = today.year * 12 + (today.month - 1) - months;
  const year = Math.floor(total / 12), month = total % 12 + 1;
  return { year, month, day: Math.min(today.day, daysInMonth(year, month)) };
}
function shiftDays(today: { year: number; month: number; day: number }, days: number) {
  const date = new Date(Date.UTC(today.year, today.month - 1, today.day - days));
  return { year: date.getUTCFullYear(), month: date.getUTCMonth() + 1, day: date.getUTCDate() };
}

export type HistoryLastUnit = "days" | "weeks" | "months";

/** Arbitrary "last X days/weeks/months" on inclusive local calendar dates. */
export function lastCalendarDates(value: number, unit: HistoryLastUnit, todayValue: string): { from: string; to: string } | null {
  const today = parseLocalDate(todayValue);
  if (!today || !Number.isInteger(value) || value < 1) return null;
  const from = unit === "days" ? shiftDays(today, value - 1)
    : unit === "weeks" ? shiftDays(today, value * 7 - 1)
      : shiftMonths(today, value);
  const fromTime = Date.UTC(from.year, from.month - 1, from.day);
  const toTime = Date.UTC(today.year, today.month - 1, today.day);
  const days = (toTime - fromTime) / 86400000 + 1;
  if (!Number.isFinite(days) || days < 1 || days > MAX_HISTORY_DAYS) return null;
  return { from: dateKey(from.year, from.month, from.day), to: dateKey(today.year, today.month, today.day) };
}

/** The local calendar dates for a preset; the UI supplies each day's offset. */
export function presetCalendarDates(preset: HistoryPreset, todayValue: string): { from: string; to: string } | null {
  const value = preset === "7d" ? 7 : preset === "14d" ? 14 : preset === "28d" ? 4 : preset === "3m" ? 3 : 12;
  return lastCalendarDates(value, preset === "28d" ? "weeks" : preset.endsWith("m") ? "months" : "days", todayValue);
}

function qualityRank(quality: HistoryPointQuality) {
  return quality === "observed" ? 3 : quality === "stale" ? 2 : quality === "cached" ? 1 : 0;
}

/**
 * Same numeric observation instant is one point. A quality upgrade is allowed
 * only when the reading is identical; a conflicting duplicate is rejected so a
 * stale value can never become an observed percentage.
 */
export function mergePoint(points: HistoryPoint[], point: HistoryPoint): boolean {
  const at = Date.parse(point.at);
  const index = points.findIndex(existing => Date.parse(existing.at) === at);
  if (index < 0) {
    points.push(point);
    return true;
  }
  const existing = points[index]!;
  const sameReading = existing.used === point.used && existing.reset === point.reset;
  if (!sameReading) return false;
  if (qualityRank(point.quality) > qualityRank(existing.quality)) {
    points[index] = { ...existing, quality: point.quality, collectedAt: point.collectedAt };
  }
  return false;
}

export function sortPoints(points: HistoryPoint[]) {
  return [...points].sort((left, right) => Date.parse(left.at) - Date.parse(right.at));
}

export type HistoryEpisode = {
  seriesKey: string;
  accountKey: string;
  provider: string;
  accountTag: string;
  window: string;
  start: string;
  end: string | null;
  reset: string | null;
  state: "recovered" | "reset" | "unknown";
  confirmed: boolean;
};

const RESET_DRIFT_MS = 5 * 60_000;
/** A reading gap above twice the cadence (capped at one hour) breaks coverage. */
export const COVERAGE_GAP_CAP_MS = 60 * 60_000;
export function coverageGapMs(sampleIntervalMs: number) {
  return Math.min(Math.max(2 * sampleIntervalMs, 60_000), COVERAGE_GAP_CAP_MS);
}
/** Reject partial numeric parses such as 1.5 or 2x for a whole count. */
export function parseWholeCount(value: string, min = 1, max = 400): number | null {
  const raw = value.trim();
  if (!/^\d{1,4}$/.test(raw)) return null;
  const count = Number(raw);
  return Number.isInteger(count) && count >= min && count <= max ? count : null;
}
export const sameReset = (left: string | null, right: string | null) =>
  left === right || (!!left && !!right && Math.abs(Date.parse(left) - Date.parse(right)) <= RESET_DRIFT_MS);

/** One episode per reset cycle, never one per repeated at-limit sample. A
 * reset timestamp that drifts by a few minutes stays the same cycle. */
export function limitEpisodes(series: HistorySeries): HistoryEpisode[] {
  const points = sortPoints(series.points).filter(point => !point.endpoint && point.quality === "observed" && point.used !== null);
  const cycles: HistoryPoint[][] = [];
  let current: HistoryPoint[] = [], currentReset: string | null = null;
  for (const point of points) {
    if (!current.length || sameReset(currentReset, point.reset)) {
      current.push(point);
      currentReset = currentReset ?? point.reset;
    } else {
      cycles.push(current);
      current = [point];
      currentReset = point.reset;
    }
  }
  if (current.length) cycles.push(current);
  const episodes: HistoryEpisode[] = [];
  for (const cycle of cycles) {
    const atLimit = cycle.filter(point => point.used! >= 100);
    if (!atLimit.length) continue;
    const start = atLimit[0]!;
    const recovered = cycle.find(point => Date.parse(point.at) > Date.parse(start.at) && point.used! < 100);
    const reset = start.reset;
    const end = recovered?.at ?? (reset && Date.parse(reset) > Date.parse(start.at) ? reset : null);
    episodes.push({
      seriesKey: series.key, accountKey: series.accountKey, provider: series.provider,
      accountTag: series.accountTag, window: series.window, start: start.at, end, reset,
      state: recovered ? "recovered" : end ? "reset" : "unknown", confirmed: true,
    });
  }
  return episodes.sort((left, right) => Date.parse(left.start) - Date.parse(right.start));
}

/** `limitedUntil` is the host's account block estimate, never a proven human wait. */
export type HistoryBlockEstimate = {
  accountKey: string;
  observedAt: string;
  until: string | null;
  /** A later ready sample proves the observed block ended, not the full wait. */
  endedAt: string | null;
};

export const REAL_WAIT_UNAVAILABLE = "No proven human wait is available. limitedUntil is an account block estimate, not a wait duration.";

export function accountBlockEstimates(limits: HistoryLimit[]): HistoryBlockEstimate[] {
  const byAccount = new Map<string, HistoryLimit[]>();
  for (const limit of limits) byAccount.set(limit.accountKey, [...(byAccount.get(limit.accountKey) ?? []), limit]);
  const estimates: HistoryBlockEstimate[] = [];
  for (const rows of byAccount.values()) {
    let open: { observedAt: string; until: string | null } | null = null;
    for (const row of [...rows].sort((left, right) => Date.parse(left.at) - Date.parse(right.at))) {
      if (row.state === "limited") {
        if (!open) open = { observedAt: row.at, until: row.until };
        else if (row.until !== open.until) open.until = row.until;
      } else if (row.state === "ready" && open) {
        estimates.push({ accountKey: row.accountKey, observedAt: open.observedAt, until: open.until, endedAt: row.at });
        open = null;
      }
    }
    if (open) estimates.push({ accountKey: rows[0]!.accountKey, observedAt: open.observedAt, until: open.until, endedAt: null });
  }
  return estimates.sort((left, right) => Date.parse(left.observedAt) - Date.parse(right.observedAt));
}

export type HistoryCycle = {
  reset: string;
  start: string | null;
  durationMs: number | null;
  peak: number;
  observations: number;
  coveredSpanMs: number;
  maxGapMs: number | null;
  eligible: boolean;
};

export type HistoryRecurring = {
  cycles: HistoryCycle[];
  eligible: number;
  under25: number;
  under50: number;
  saturated: number;
  under25Recurring: boolean;
  under50Recurring: boolean;
  saturationRecurring: boolean;
  classification: "under25" | "under50" | "saturation" | "mixed" | "normal" | "insufficient";
};

export type HistoryCoverageInterval = { from: string; to: string; reset: string | null };

/**
 * Continuous observed intervals in one series. A gap of more than twice the
 * cadence (capped at one hour), an unknown/stale/cached/future reading or a
 * reset change breaks the run. `observedFrom` carries a run start through
 * compaction; it is never synthesized from hourly or daily points alone.
 */
export function observedCoverageIntervals(series: HistorySeries, sampleIntervalMs: number): HistoryCoverageInterval[] {
  const maxGap = coverageGapMs(sampleIntervalMs);
  const intervals: { from: number; to: number; reset: string | null }[] = [];
  let previous: HistoryPoint | null = null;
  let breakAt = Number.NEGATIVE_INFINITY;
  for (const point of sortPoints(series.points)) {
    const at = Date.parse(point.at);
    if (point.quality !== "observed" || point.used === null) {
      breakAt = Math.max(breakAt, at);
      previous = null;
      continue;
    }
    // A reset change breaks at the last observation before the new cycle, not
    // at this retained point: a carried span may begin after the previous
    // observation but before the first compacted point of the new cycle.
    if (previous && !sameReset(previous.reset, point.reset)) breakAt = Math.max(breakAt, Date.parse(previous.at));
    if (previous && sameReset(previous.reset, point.reset)) {
      const gap = at - Date.parse(previous.at);
      if (gap > 0 && gap <= maxGap) intervals.push({ from: Date.parse(previous.at), to: at, reset: point.reset });
    }
    const from = point.observedFrom ? Date.parse(point.observedFrom) : NaN;
    // A carried span must not cross an explicit unknown reading or a reset
    // change, including one inserted after the original observation.
    if (Number.isFinite(from) && from < at && from > breakAt) intervals.push({ from, to: at, reset: point.reset });
    previous = point;
  }
  intervals.sort((left, right) => left.from - right.from || left.to - right.to);
  const merged: { from: number; to: number; reset: string | null }[] = [];
  for (const item of intervals) {
    const last = merged.at(-1);
    if (last && sameReset(last.reset, item.reset) && item.from <= last.to) last.to = Math.max(last.to, item.to);
    else merged.push({ ...item });
  }
  return merged.map(item => ({ from: new Date(item.from).toISOString(), to: new Date(item.to).toISOString(), reset: item.reset }));
}

function clippedMs(intervals: readonly HistoryCoverageInterval[], start: number, end: number) {
  const clipped = intervals
    .map(item => ({ from: Math.max(start, Date.parse(item.from)), to: Math.min(end, Date.parse(item.to)) }))
    .filter(item => item.to > item.from)
    .sort((left, right) => left.from - right.from || left.to - right.to);
  const merged: { from: number; to: number }[] = [];
  for (const item of clipped) {
    const last = merged.at(-1);
    if (last && item.from <= last.to) last.to = Math.max(last.to, item.to);
    else merged.push({ ...item });
  }
  return merged;
}

/**
 * Cycle evidence uses only fully elapsed, well-covered independent reset
 * cycles. Coverage is the union of actual continuous observed intervals, not
 * the first-to-last distance. A sparse weekly series, a current cycle, a
 * range-clipped cycle or a hole-heavy cycle never establishes a pattern. A
 * mixed set keeps both findings explicit, and missing/unknown readings never
 * support a downgrade hint.
 */
export function recurringUse(series: HistorySeries, now = Date.now(), range?: HistorySpan, sampleIntervalMs = 10 * 60_000): HistoryRecurring {
  const points = sortPoints(series.points).filter(point => !point.endpoint && point.quality === "observed" && point.used !== null && point.reset);
  const cycles: { reset: string; points: HistoryPoint[] }[] = [];
  for (const point of points) {
    const last = cycles.at(-1);
    if (last && sameReset(last.reset, point.reset)) {
      last.points.push(point);
      last.reset = point.reset!;
    } else cycles.push({ reset: point.reset!, points: [point] });
  }
  const intervals = observedCoverageIntervals(series, sampleIntervalMs);
  const result: HistoryCycle[] = [];
  let previous: string | null = null;
  for (const cycle of cycles) {
    const reset = cycle.reset;
    const start = previous ? Date.parse(previous) : null;
    const end = Date.parse(reset);
    const durationMs = start === null ? null : end - start;
    const cycleIntervals = start === null ? [] : intervals.filter(item => sameReset(item.reset, reset));
    const covered = start === null ? [] : clippedMs(cycleIntervals, start, end);
    const coveredSpanMs = covered.reduce((sum, item) => sum + item.to - item.from, 0);
    const holes: number[] = [];
    if (start !== null && durationMs !== null) {
      let cursor = start;
      for (const item of covered) {
        if (item.from > cursor) holes.push(item.from - cursor);
        cursor = Math.max(cursor, item.to);
      }
      if (cursor < end) holes.push(end - cursor);
    }
    const maxGapMs = holes.length ? Math.max(...holes) : null;
    const first = covered[0] ?? null, last = covered.at(-1) ?? null;
    const elapsed = end <= now;
    const inRange = !range || (start !== null && start >= range.from.getTime() && end <= range.to.getTime());
    const usableDuration = durationMs !== null && durationMs > 0 && durationMs <= 31 * 86400000;
    const nearStart = start !== null && first !== null && first.from - start <= Math.max(0.1 * durationMs!, 5 * 60_000);
    const nearReset = last !== null && end - last.to <= Math.max(0.1 * durationMs!, 5 * 60_000);
    const eligible = elapsed && inRange && usableDuration && covered.length > 0 &&
      coveredSpanMs >= 0.7 * durationMs! && (maxGapMs === null || maxGapMs <= 0.25 * durationMs!) &&
      nearStart && nearReset;
    result.push({
      reset, start: previous, durationMs, peak: Math.max(0, ...cycle.points.map(point => point.used!)),
      observations: cycle.points.length, coveredSpanMs, maxGapMs, eligible: !!eligible,
    });
    previous = reset;
  }
  const eligible = result.filter(cycle => cycle.eligible);
  const under25 = eligible.filter(cycle => cycle.peak <= 25).length;
  const under50 = eligible.filter(cycle => cycle.peak <= 50).length;
  const saturated = eligible.filter(cycle => cycle.peak >= 90).length;
  const mixed = under50 >= 1 && saturated >= 1;
  const under25Recurring = eligible.length >= 2 && under25 >= 2 && saturated === 0 && !mixed;
  const under50Recurring = eligible.length >= 2 && under50 >= 2 && saturated === 0 && !mixed;
  const saturationRecurring = eligible.length >= 2 && saturated >= 2 && under50 === 0 && !mixed;
  const classification = eligible.length < 2 || mixed ? (mixed ? "mixed" : "insufficient")
    : under25Recurring ? "under25"
      : saturationRecurring ? "saturation"
        : under50Recurring ? "under50" : "normal";
  return {
    cycles: result, eligible: eligible.length, under25, under50, saturated,
    under25Recurring, under50Recurring, saturationRecurring, classification,
  };
}

/** Coverage is clipped to the visible range and merged when adjacent. */
export function clipCoverage(coverage: HistoryCoverage[], from: Date, to: Date): HistoryCoverage[] {
  const source = coverage.filter(item => Date.parse(item.to) > from.getTime() && Date.parse(item.from) < to.getTime())
    .map(item => ({
      ...item,
      from: new Date(Math.max(Date.parse(item.from), from.getTime())).toISOString(),
      to: new Date(Math.min(Date.parse(item.to), to.getTime())).toISOString(),
    }))
    .sort((left, right) => Date.parse(left.from) - Date.parse(right.from));
  const merged: HistoryCoverage[] = [];
  for (const item of source) {
    const last = merged.at(-1);
    if (last && last.source === item.source && last.status === item.status && Date.parse(item.from) <= Date.parse(last.to) + 60_000) {
      last.to = item.to;
    } else merged.push({ ...item });
  }
  return merged;
}

/**
 * Chart runs break at a reviewed gap, a reset boundary (allowing small reset
 * clock drift), a non-observed reading, or an observation farther apart than
 * the sampling cadence can justify. A first single observation is rendered even
 * though its source timestamp precedes the collection segment's start.
 */
export function chartRuns(series: HistorySeries, _coverage: HistoryCoverage[], sampleIntervalMs: number): HistoryPoint[][] {
  // Connection decisions use the observations themselves. A source heartbeat
  // cannot extend coverage, and a first single observation always renders.
  const maxGap = coverageGapMs(sampleIntervalMs);
  const runs: HistoryPoint[][] = [];
  let run: HistoryPoint[] = [];
  let previous: HistoryPoint | null = null;
  for (const point of sortPoints(series.points)) {
    if (point.endpoint) continue;
    if (point.quality !== "observed" || point.used === null) {
      if (run.length) runs.push(run);
      run = [];
      previous = point;
      continue;
    }
    const resetChanged = !!previous && !sameReset(previous.reset, point.reset);
    const afterReset = !!previous?.reset && Date.parse(point.at) > Date.parse(previous.reset) + RESET_DRIFT_MS;
    const bridged = !!previous && !!point.observedFrom &&
      Date.parse(point.observedFrom) <= Date.parse(previous.at) + maxGap;
    const gap = !!previous && !bridged && Date.parse(point.at) - Date.parse(previous.at) > maxGap;
    if (!previous || resetChanged || afterReset || gap) {
      if (run.length) runs.push(run);
      run = [point];
    } else {
      run.push(point);
    }
    previous = point;
  }
  if (run.length) runs.push(run);
  return runs;
}

export function coveredMs(coverage: HistoryCoverage[], from: Date, to: Date): number {
  return clipCoverage(coverage, from, to).reduce((sum, item) =>
    sum + Math.max(0, Date.parse(item.to) - Date.parse(item.from)), 0);
}

export type ObservationSpan = { from: string; to: string };

export type HistoryWindowFilter = "weekly" | "five" | "model" | "all";

/** Weekly and 5-hour windows are exact labels; model windows are the separate
 * "Weekly · <model>" series and never mix with the plain weekly window. */
export function matchesWindowFilter(series: HistorySeries, filter: HistoryWindowFilter): boolean {
  if (filter === "all") return true;
  if (filter === "weekly") return series.window === "Weekly";
  if (filter === "five") return series.window === "5 hours";
  return series.window.startsWith("Weekly · ");
}

/** One series per account first, preferring a plain weekly window, then fill
 * with the remaining windows up to the chart limit. */
export function defaultHistorySeries(candidates: readonly HistorySeries[], limit = 8): HistorySeries[] {
  const byAccount = new Map<string, HistorySeries[]>();
  for (const item of candidates) byAccount.set(item.accountKey, [...(byAccount.get(item.accountKey) ?? []), item]);
  const picks: HistorySeries[] = [];
  for (const rows of byAccount.values()) {
    const preferred = rows.find(item => item.window === "Weekly") ?? rows.find(item => item.window === "5 hours") ?? rows[0];
    if (preferred && picks.length < limit) picks.push(preferred);
  }
  const ordered = [...candidates].sort((left, right) =>
    Number(right.window === "Weekly") - Number(left.window === "Weekly") ||
    left.provider.localeCompare(right.provider) || left.accountTag.localeCompare(right.accountTag) || left.window.localeCompare(right.window));
  for (const item of ordered) {
    if (picks.length >= limit) break;
    if (!picks.some(existing => existing.key === item.key)) picks.push(item);
  }
  return picks.slice(0, limit);
}

/**
 * The actual continuous observed-reading spans of the selected series, merged
 * as a union. Overlapping series never add coverage twice, and sampler
 * heartbeats never claim coverage. Intervals come from adjacent readings at
 * the effective cadence and from bounded `observedFrom` evidence preserved
 * through compaction.
 */
export function observationSpans(series: readonly HistorySeries[], sampleIntervalMs: number, from: Date, to: Date): ObservationSpan[] {
  const start = from.getTime(), end = to.getTime();
  const spans: { from: number; to: number }[] = [];
  for (const item of series) {
    for (const interval of observedCoverageIntervals(item, sampleIntervalMs)) {
      const clipped = { from: Math.max(start, Date.parse(interval.from)), to: Math.min(end, Date.parse(interval.to)) };
      if (clipped.to > clipped.from) spans.push(clipped);
    }
  }
  spans.sort((left, right) => left.from - right.from || left.to - right.to);
  const merged: { from: number; to: number }[] = [];
  for (const span of spans) {
    const last = merged.at(-1);
    if (last && span.from <= last.to) last.to = Math.max(last.to, span.to);
    else merged.push({ ...span });
  }
  return merged.map(span => ({ from: new Date(span.from).toISOString(), to: new Date(span.to).toISOString() }));
}

export function observationCoveredMs(spans: readonly ObservationSpan[]): number {
  return spans.reduce((sum, span) => sum + Math.max(0, Date.parse(span.to) - Date.parse(span.from)), 0);
}

export type ResetCrossing = {
  from: string;
  to: string;
  /** The observed reset timestamp of the cycle that ended at this crossing. */
  reset: string | null;
  seriesKey: string;
};

/** Consecutive observed readings whose reset cycle changed. The interval
 * between them crosses a reset. A reset observed inside a block withholds its
 * duration even when another quota window happened to observe over it. */
export function resetCrossings(series: readonly HistorySeries[]): ResetCrossing[] {
  const spans: { from: number; to: number; reset: string | null; seriesKey: string }[] = [];
  for (const item of series) {
    const points = sortPoints(item.points).filter(point => !point.endpoint && point.quality === "observed" && point.used !== null);
    let previous: HistoryPoint | null = null;
    for (const point of points) {
      if (previous && !sameReset(previous.reset, point.reset)) {
        const from = Date.parse(previous.at), to = Date.parse(point.at);
        if (to > from) spans.push({ from, to, reset: previous.reset, seriesKey: item.key });
      }
      previous = point;
    }
  }
  return spans.map(span => ({
    from: new Date(span.from).toISOString(), to: new Date(span.to).toISOString(),
    reset: span.reset, seriesKey: span.seriesKey,
  }));
}

export function resetCrossingSpans(series: readonly HistorySeries[]): { from: string; to: string }[] {
  return resetCrossings(series).map(span => ({ from: span.from, to: span.to }));
}

/** Keep the last transition carried into a window plus every transition inside
 * the half-open window. A carried state is evidence, not a new entry. */
export function clipLimitTransitions(limits: readonly HistoryLimit[], start: number, end: number): HistoryLimit[] {
  const carried = new Map<string, HistoryLimit>();
  const inside: HistoryLimit[] = [];
  for (const item of limits) {
    const at = Date.parse(item.at);
    if (at < start) {
      const prior = carried.get(item.accountKey);
      if (!prior || Date.parse(prior.at) <= at) carried.set(item.accountKey, item);
    } else if (at < end) inside.push(item);
  }
  return [...carried.values(), ...inside].sort((left, right) => Date.parse(left.at) - Date.parse(right.at));
}

export function humanDuration(ms: number): string {
  if (!Number.isFinite(ms) || ms < 0) return "Unknown";
  if (ms < 60_000) return "<1 min";
  const minutes = Math.round(ms / 60_000);
  if (minutes < 60) return `${minutes} min`;
  const hours = Math.round(minutes / 6) / 10;
  if (hours < 48) return `${hours} h`;
  return `${Math.round(hours / 24)} d`;
}

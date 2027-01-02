import { randomUUID } from "node:crypto";
import { constants } from "node:fs";
import { lstat, mkdir, open, rename } from "node:fs/promises";
import { dirname, isAbsolute, join, resolve } from "node:path";
import { z } from "zod";
import type { CapacityRow } from "../shared/ai-capacity";
import {
  capacityHistorySchema, clipCoverage, coverageGapMs, resolveHistoryRange, sameReset, sortPoints,
  type CapacityHistory, type HistoryCoverage, type HistoryLimit, type HistoryPoint,
  type HistoryPointQuality, type HistoryRange, type HistorySeries,
} from "../shared/capacity-history";
import { readCapacityRecords } from "./capacity-records";
import { readConfig } from "./config";
import { safeHistoryProviderName, safeWindowLabel, type HistoryRouting } from "./capacity-reports";
import { createOpaqueIdentity, type OpaqueIdentity } from "./opaque-identity";

const instant = z.number().int().min(0).max(8.64e15);
const key = z.string().min(1).max(64);
const pct = z.number().min(0).max(100);
const tag = z.string().regex(/^[0-9a-f]{8}$/);
const origin = z.enum(["paseo", "zerosub"]);

const MAX_POINTS = 40_000;
const MAX_POINTS_PER_SERIES = 8_192;
const MAX_SERIES = 512;
const MAX_SEGMENTS = 2_000;
const MAX_LIMITS = 2_000;
const MAX_BYTES = 8 * 1024 * 1024;
const MAX_OUTPUT_SERIES = 128;
const MAX_OUTPUT_POINTS = 4_096;
const RETENTION_DAYS = 400;
const FULL_RESOLUTION_DAYS = 7;
const HOURLY_RESOLUTION_DAYS = 90;
const STALE_MS = 15 * 60_000;
export const DEFAULT_CAPACITY_SAMPLE_MS = 10 * 60_000;
export const MIN_CAPACITY_SAMPLE_MS = 60_000;
export const MAX_CAPACITY_SAMPLE_MS = 24 * 60 * 60_000;

const storedPoint = z.object({
  s: key, a: instant, c: instant, u: pct.nullable(), r: instant.nullable(),
  q: z.enum(["observed", "stale", "cached", "future"]),
  /** Start of the continuously observed interval ending at `a`. */
  f: instant.nullable().default(null),
}).strict().refine(point => (point.q === "observed") === (point.u !== null), {
  message: "Only observed stored points carry a percentage.",
}).refine(point => point.f === null || (point.q === "observed" && point.f < point.a), {
  message: "Stored observedFrom must precede an observed point.",
});
const storedSeries = z.object({
  host: key, source: origin, provider: z.string().min(1).max(48),
  account: key, tag, window: z.string().min(1).max(64),
}).strict().refine(series => safeHistoryProviderName(series.provider) && safeWindowLabel(series.window), {
  message: "Stored capacity metadata is not an allowlisted provider and normalized window.",
});
const storedSegment = z.object({ host: key, source: origin, from: instant, to: instant, status: z.enum(["ok", "partial"]) }).strict();
const storedLimit = z.object({ host: key, account: key, at: instant, until: instant.nullable(), state: z.enum(["limited", "ready"]) }).strict();
const storeSchema = z.object({
  version: z.literal(1),
  points: z.array(storedPoint).max(MAX_POINTS),
  series: z.record(key, storedSeries),
  segments: z.array(storedSegment).max(MAX_SEGMENTS),
  limits: z.array(storedLimit).max(MAX_LIMITS),
  truncated: z.boolean(),
  reduced: z.boolean(),
}).strict();
type Store = z.infer<typeof storeSchema>;
type StorePoint = Store["points"][number];
type StoreSeries = Store["series"][string];
type StoreLimit = Store["limits"][number];

export class HistoryUnavailable extends Error {}
export class HistoryRangeInvalid extends Error {}

const emptyStore = (): Store => ({
  version: 1, points: [], series: {}, segments: [], limits: [], truncated: false, reduced: false,
});
const owned = (info: { uid: number; mode: number }, mask: number) =>
  (process.getuid?.() === undefined || info.uid === process.getuid?.()) && (Number(info.mode) & mask) === 0;
const iso = (ms: number) => new Date(ms).toISOString();

export function capacitySampleIntervalMs(env: NodeJS.ProcessEnv = process.env): number {
  const raw = env.KONTOR_PLUGIN_CAPACITY_SAMPLE_MS?.trim();
  if (!raw) return DEFAULT_CAPACITY_SAMPLE_MS;
  const parsed = Number.parseInt(raw, 10);
  return Number.isInteger(parsed) && parsed >= MIN_CAPACITY_SAMPLE_MS && parsed <= MAX_CAPACITY_SAMPLE_MS
    ? parsed : DEFAULT_CAPACITY_SAMPLE_MS;
}

export type CapacityHistoryService = {
  readonly identity: OpaqueIdentity | null;
  readonly sampleIntervalMs: number;
  isAvailable(): boolean;
  recordReports(input: { hostId: string; rows: readonly CapacityRow[]; partial: boolean; at: number }): Promise<boolean>;
  recordRouting(input: { hostId: string; routing: HistoryRouting; at: number }): Promise<boolean>;
  read(input: { hostId: string; range: HistoryRange }): Promise<CapacityHistory>;
};

type Options = {
  home?: string;
  identity?: OpaqueIdentity | null;
  sampleIntervalMs?: number;
  now?: () => number;
};

/**
 * Live freshness at collection time: only a reported/ready reading younger
 * than 15 minutes, without a passed reset, is an observed percentage. Any
 * future timestamp, cached/error reply or disabled/checking/signed-out account
 * is unknown and carries no value.
 */
function readingQuality(row: CapacityRow, source: "paseo" | "zerosub", at: number): HistoryPointQuality | null {
  const observed = row.asOf ? Date.parse(row.asOf) : NaN;
  if (!Number.isFinite(observed)) return null;
  if (observed > at) return "future";
  if (row.cached) return "cached";
  const allowed = source === "paseo" ? row.status === "reported" : row.status === "ready" || row.status === "limited";
  const passedReset = row.windows.some(window => !!window.reset && Date.parse(window.reset) <= at);
  return !allowed || at - observed >= STALE_MS || passedReset ? "stale" : "observed";
}

/**
 * Bounded host-local capacity observations. The store is one private JSON file
 * written atomically; a single promise chain serializes writers in this worker.
 * Readers validate the directory, file ownership, mode, size, schema and the
 * allowlisted provider/window metadata before returning anything.
 */
export function createCapacityHistory(options: Options = {}): CapacityHistoryService {
  const config = readConfig();
  const home = options.home ?? config.paseoHome ?? dirname(config.paseoWorktreesRoot);
  const sampleIntervalMs = options.sampleIntervalMs ?? capacitySampleIntervalMs();
  const now = options.now ?? Date.now;
  let identity = options.identity;
  const getIdentity = () => identity === undefined ? (identity = createOpaqueIdentity(home)) : identity;
  const root = isAbsolute(home) ? join(resolve(home), "plugin-state", "kontor", "capacity-history-v1") : "";
  const file = root ? join(root, "history.json") : "";
  if (!root) {
    return {
      identity: null, sampleIntervalMs, isAvailable: () => false,
      recordReports: async () => false, recordRouting: async () => false,
      read: async () => { throw new HistoryUnavailable(); },
    };
  }

  async function privateRoot(): Promise<boolean> {
    try {
      const info = await lstat(root);
      if (!info.isDirectory() || info.isSymbolicLink() || !owned(info, 0o077)) throw new HistoryUnavailable();
      return true;
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "ENOENT") return false;
      throw error instanceof HistoryUnavailable ? error : new HistoryUnavailable();
    }
  }

  async function readStore(): Promise<Store> {
    if (!await privateRoot()) return emptyStore();
    let handle;
    try {
      handle = await open(file, constants.O_RDONLY | constants.O_NOFOLLOW);
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "ENOENT") return emptyStore();
      throw new HistoryUnavailable();
    }
    try {
      const info = await handle.stat();
      if (!info.isFile() || info.size > MAX_BYTES || !owned(info, 0o077)) throw new HistoryUnavailable();
      const bytes = await handle.readFile();
      if (bytes.length > MAX_BYTES) throw new HistoryUnavailable();
      return storeSchema.parse(JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(bytes)));
    } catch (error) {
      throw error instanceof HistoryUnavailable ? error : new HistoryUnavailable();
    } finally {
      await handle.close().catch(() => {});
    }
  }

  async function ensureRoot() {
    try { await mkdir(root, { recursive: true, mode: 0o700 }); }
    catch (error) { if ((error as NodeJS.ErrnoException).code !== "EEXIST") throw new HistoryUnavailable(); }
    if (!await privateRoot()) throw new HistoryUnavailable();
  }

  async function writeStore(store: Store) {
    await ensureRoot();
    const bytes = JSON.stringify(storeSchema.parse(store));
    if (Buffer.byteLength(bytes) > MAX_BYTES) throw new HistoryUnavailable();
    const temporary = `${file}.${randomUUID()}.tmp`;
    const handle = await open(temporary, "wx", 0o600);
    try {
      await handle.writeFile(bytes);
      await handle.sync();
    } finally {
      await handle.close();
    }
    await rename(temporary, file);
  }

  let writer: Promise<unknown> = Promise.resolve();
  function mutate(apply: (store: Store) => void): Promise<boolean> {
    const task = writer.then(async () => {
      if (!getIdentity()) return false;
      const store = await readStore();
      apply(store);
      prune(store, now());
      await writeStore(store);
      return true;
    }).catch(() => false);
    writer = task;
    return task;
  }

  function seriesFor(store: Store, hostId: string, row: CapacityRow, source: "paseo" | "zerosub", window: CapacityRow["windows"][number], identity: OpaqueIdentity): StoreSeries | null {
    if (!window.key || !row.key) return null;
    const provider = row.label.split(" · ")[0] ?? "Other";
    // Display-only providers such as OpenCode are shown live but never written
    // to history.json, so the prior plugin version can still read and write it.
    if (!safeHistoryProviderName(provider) || !safeWindowLabel(window.label)) return null;
    const existing = store.series[window.key];
    if (existing && (existing.host !== hostId || existing.account !== row.key || existing.window !== window.label || existing.source !== source)) return null;
    const value: StoreSeries = {
      host: hostId, source, provider,
      account: row.key, tag: identity.tag(row.key), window: window.label,
    };
    store.series[window.key] = value;
    return value;
  }

  /** The start of the continuous run carried into this reading, if an
   * observed point at the effective cadence immediately precedes it. */
  function observedFromFor(store: Store, seriesKey: string, at: number, reset: number | null) {
    const previous = store.points.filter(point => point.s === seriesKey && point.a < at)
      .sort((left, right) => left.a - right.a).at(-1);
    if (!previous || previous.q !== "observed") return null;
    const previousReset = previous.r !== null ? iso(previous.r) : null;
    const currentReset = reset !== null ? iso(reset) : null;
    if (!sameReset(previousReset, currentReset) || at - previous.a > coverageGapMs(sampleIntervalMs)) return null;
    return previous.f ?? previous.a;
  }

  function addPoints(store: Store, hostId: string, rows: readonly CapacityRow[], source: "paseo" | "zerosub", at: number, identity: OpaqueIdentity) {
    for (const row of rows) {
      if (!row.key) continue;
      const quality = readingQuality(row, source, at);
      if (!quality) continue;
      for (const window of row.windows) {
        if (!window.left && window.left !== 0) continue;
        const series = seriesFor(store, hostId, row, source, window, identity);
        if (!series) continue;
        const reset = quality === "observed" ? (window.reset ? Date.parse(window.reset) : null) : null;
        const point: StorePoint = {
          s: window.key!, a: Date.parse(row.asOf!), c: at,
          u: quality === "observed" ? 100 - window.left : null,
          r: reset, q: quality,
          f: quality === "observed" ? observedFromFor(store, window.key!, Date.parse(row.asOf!), reset) : null,
        };
        const current = store.points.find(existing => existing.s === point.s && existing.a === point.a);
        if (!current) {
          store.points.push(point);
          continue;
        }
        const sameReading = current.u === point.u && current.r === point.r;
        if (!sameReading) continue; // Conflicting duplicate: keep the first observation.
        if (qualityRank(point.q) > qualityRank(current.q)) {
          current.q = point.q;
          current.c = point.c;
          current.f = point.f;
        }
      }
    }
  }

  function addSegment(store: Store, hostId: string, source: "paseo" | "zerosub", at: number, status: "ok" | "partial") {
    const last = [...store.segments].reverse().find(segment => segment.host === hostId && segment.source === source);
    if (last && last.status === status && at - last.to >= 0 && at - last.to <= sampleIntervalMs + 60_000) {
      last.to = at;
      return;
    }
    store.segments.push({ host: hostId, source, from: at, to: at, status });
  }

  function addLimits(store: Store, hostId: string, rows: readonly CapacityRow[], at: number) {
    for (const row of rows) {
      if (!row.key) continue;
      const latest = store.limits.filter(item => item.host === hostId && item.account === row.key)
        .sort((left, right) => left.at - right.at).at(-1);
      const until = row.until ? Date.parse(row.until) : null;
      if (row.status === "limited" && (!latest || latest.state !== "limited" || latest.until !== until)) {
        store.limits.push({ host: hostId, account: row.key, at, until, state: "limited" });
      } else if (row.status === "ready" && latest?.state === "limited") {
        store.limits.push({ host: hostId, account: row.key, at, until: null, state: "ready" });
      }
    }
  }

  function prune(store: Store, at: number) {
    const cutoff = at - RETENTION_DAYS * 86400000;
    store.points = store.points.filter(point => point.c >= cutoff);
    sanitize(store);
    ensureObservedFrom(store, sampleIntervalMs);
    downsample(store, at);
    const bySeries = new Map<string, StorePoint[]>();
    for (const point of store.points) {
      const list = bySeries.get(point.s);
      if (list) list.push(point);
      else bySeries.set(point.s, [point]);
    }
    const capped = new Set<string>();
    for (const [seriesKey, points] of bySeries) {
      if (points.length <= MAX_POINTS_PER_SERIES) continue;
      const keep = new Set(points.sort((left, right) => left.a - right.a).slice(-MAX_POINTS_PER_SERIES));
      for (const point of points) if (!keep.has(point)) capped.add(`${point.s}|${point.a}|${point.c}`);
      store.truncated = true;
    }
    if (capped.size) store.points = store.points.filter(point => !capped.has(`${point.s}|${point.a}|${point.c}`));
    if (store.points.length > MAX_POINTS) {
      store.points.sort((left, right) => left.c - right.c);
      store.points = store.points.slice(-MAX_POINTS);
      store.truncated = true;
    }
    const used = new Set(store.points.map(point => point.s));
    for (const seriesKey of Object.keys(store.series)) if (!used.has(seriesKey)) delete store.series[seriesKey];
    if (Object.keys(store.series).length > MAX_SERIES) {
      const latest = new Map<string, number>();
      for (const point of store.points) latest.set(point.s, Math.max(latest.get(point.s) ?? 0, point.c));
      const keep = new Set([...latest].sort((left, right) => right[1] - left[1]).slice(0, MAX_SERIES).map(([seriesKey]) => seriesKey));
      for (const seriesKey of Object.keys(store.series)) if (!keep.has(seriesKey)) delete store.series[seriesKey];
      store.points = store.points.filter(point => keep.has(point.s));
      store.truncated = true;
    }
    store.segments = store.segments.filter(segment => segment.to >= cutoff);
    if (store.segments.length > MAX_SEGMENTS) { store.segments = store.segments.slice(-MAX_SEGMENTS); store.truncated = true; }
    store.limits = store.limits.filter(item => item.at >= cutoff);
    if (store.limits.length > MAX_LIMITS) { store.limits = store.limits.slice(-MAX_LIMITS); store.truncated = true; }
  }

  return {
    get identity() { return getIdentity(); },
    sampleIntervalMs,
    isAvailable: () => getIdentity() !== null,
    async recordReports({ hostId, rows, partial, at }) {
      const identity = getIdentity();
      if (!identity) return false;
      return mutate(store => {
        addPoints(store, hostId, rows, "paseo", at, identity);
        addSegment(store, hostId, "paseo", at, partial ? "partial" : "ok");
      });
    },
    async recordRouting({ hostId, routing, at }) {
      const identity = getIdentity();
      if (!identity) return false;
      return mutate(store => {
        addPoints(store, hostId, routing.rows, "zerosub", at, identity);
        addLimits(store, hostId, routing.rows, at);
        addSegment(store, hostId, "zerosub", at, "ok");
      });
    },
    async read({ hostId, range }) {
      const identity = getIdentity();
      if (!identity) throw new HistoryUnavailable();
      const span = resolveHistoryRange(range);
      if (!span) throw new HistoryRangeInvalid();
      const from = span.from.getTime(), to = span.to.getTime();
      const store = await readStore();
      const bySeries = new Map<string, HistoryPoint[]>();
      const storedBySeries = new Map<string, StorePoint[]>();
      for (const point of store.points) {
        const series = store.series[point.s];
        if (!series || series.host !== hostId) continue;
        const stored = storedBySeries.get(point.s);
        if (stored) stored.push(point);
        else storedBySeries.set(point.s, [point]);
        if (point.a < from || point.a >= to) continue;
        const list = bySeries.get(point.s) ?? [];
        list.push({
          at: iso(point.a), collectedAt: iso(point.c),
          used: point.q === "observed" ? point.u : null,
          reset: point.q === "observed" && point.r !== null ? iso(point.r) : null,
          quality: point.q,
          ...(point.f !== null ? { observedFrom: iso(point.f) } : {}),
        });
        bySeries.set(point.s, list);
      }
      // The exclusive end reading is coverage evidence only. A real observation
      // at `to`, or the first real observed bracket after `to` within allowed
      // cadence and the same reset cycle, may extend coverage to `to`; it never
      // supplies in-period usage or events. A bracketing value is never exposed.
      const maxGap = coverageGapMs(sampleIntervalMs);
      for (const [seriesKey, points] of bySeries) {
        const sorted = sortPoints(points);
        const last = sorted.at(-1);
        if (!last || last.endpoint) continue;
        const all = [...(storedBySeries.get(seriesKey) ?? [])].sort((left, right) => left.a - right.a);
        const previous = all.filter(point => point.a < to).at(-1);
        const atOrAfter = all.find(point => point.a >= to);
        const exact = atOrAfter?.a === to && atOrAfter.q === "observed" ? atOrAfter : undefined;
        const bracket = !all.some(point => point.a === to) && atOrAfter !== undefined && atOrAfter.a > to &&
          atOrAfter.q === "observed" ? atOrAfter : undefined;
        const continuation = exact ?? bracket;
        // The last stored point before `to` must be the last returned observed
        // point and must continue the same reset cycle within the cadence.
        if (continuation && previous && previous.a === Date.parse(last.at) && previous.q === "observed" &&
          last.quality === "observed" && sameReset(previous.r !== null ? iso(previous.r) : null,
          continuation.r !== null ? iso(continuation.r) : null) && continuation.a - previous.a <= maxGap) {
          bySeries.set(seriesKey, [...sorted, {
            at: iso(to), collectedAt: iso(continuation.c),
            used: bracket ? previous.u : continuation.u,
            reset: continuation.r !== null ? iso(continuation.r) : null,
            quality: "observed", endpoint: true as const,
            ...(!bracket && continuation.f !== null ? { observedFrom: iso(continuation.f) } : {}),
          }]);
        }
      }
      let partial = store.truncated;
      const series: HistorySeries[] = [];
      for (const [seriesKey, points] of bySeries) {
        const meta = store.series[seriesKey]!;
        const sorted = sortPoints(points);
        if (sorted.length > MAX_OUTPUT_POINTS) partial = true;
        series.push({
          key: seriesKey, accountKey: meta.account, provider: meta.provider,
          accountTag: meta.tag, window: meta.window, source: meta.source,
          points: sorted.slice(-MAX_OUTPUT_POINTS),
        });
      }
      series.sort((left, right) => left.provider.localeCompare(right.provider) ||
        left.accountTag.localeCompare(right.accountTag) || left.window.localeCompare(right.window) || left.key.localeCompare(right.key));
      if (series.length > MAX_OUTPUT_SERIES) partial = true;
      const coverage: HistoryCoverage[] = clipCoverage(store.segments
        .filter(segment => segment.host === hostId)
        .map(segment => ({ from: iso(segment.from), to: iso(segment.to), source: segment.source, status: segment.status })), span.from, span.to);
      if (coverage.length > 1000) partial = true;
      const hostLimits = store.limits.filter(item => item.host === hostId);
      const carried = new Map<string, StoreLimit>();
      const inRange: StoreLimit[] = [];
      for (const item of hostLimits) {
        if (item.at < from) {
          const prior = carried.get(item.account);
          if (!prior || prior.at <= item.at) carried.set(item.account, item);
        } else if (item.at < to) inRange.push(item);
      }
      // A limit already active at the start is carried state, not a new entry
      // in this period. Only a limited carried state can open a block.
      const selected = [...carried.values()].filter(item => item.state === "limited").concat(inRange);
      if (selected.length > 1000) partial = true;
      const limits: HistoryLimit[] = selected
        .sort((left, right) => left.at - right.at)
        .slice(-1000)
        .map(item => ({ accountKey: item.account, at: iso(item.at), until: item.until !== null ? iso(item.until) : null, state: item.state }));
      const records = await privateRoot() ? await readCapacityRecords(root, hostId, identity, from, to, now())
        : { recordState: "absent" as const };
      return capacityHistorySchema.parse({
        ...records,
        from: span.from.toISOString(), to: span.to.toISOString(),
        series: series.slice(0, MAX_OUTPUT_SERIES), coverage: coverage.slice(-1000),
        limits, partial, truncated: store.truncated, reduced: store.reduced, sampleIntervalMs,
      });
    },
  };
}

function qualityRank(quality: StorePoint["q"]) {
  return quality === "observed" ? 3 : quality === "stale" ? 2 : quality === "cached" ? 1 : 0;
}

/** Drop individual metadata that is not an allowlisted provider/window pair,
 * and drop points that no longer have a series. A later schema validation stops
 * the atomic replacement, so the previous valid store is never overwritten. */
function sanitize(store: Store) {
  for (const [seriesKey, series] of Object.entries(store.series)) {
    if (!safeHistoryProviderName(series.provider) || !safeWindowLabel(series.window)) delete store.series[seriesKey];
  }
  for (const point of store.points) {
    if (point.q !== "observed") point.f = null;
    if (point.f !== null && (!Number.isInteger(point.f) || point.f >= point.a || point.f < 0)) point.f = null;
  }
  store.points = store.points.filter(point => !!store.series[point.s]);
}

/** Backfill continuous evidence for older full-resolution points before
 * compaction. A legacy hourly/daily point has no such evidence and stays
 * isolated; a sampler heartbeat is never a point at all. */
function ensureObservedFrom(store: Store, sampleIntervalMs: number) {
  const groups = new Map<string, StorePoint[]>();
  for (const point of store.points) {
    const list = groups.get(point.s);
    if (list) list.push(point);
    else groups.set(point.s, [point]);
  }
  for (const points of groups.values()) {
    let previous: StorePoint | null = null;
    let breakAt = Number.NEGATIVE_INFINITY;
    for (const point of points.sort((left, right) => left.a - right.a)) {
      if (point.q !== "observed") {
        breakAt = Math.max(breakAt, point.a);
        point.f = null;
        previous = null;
        continue;
      }
      const reset = point.r !== null ? iso(point.r) : null;
      const previousReset = previous?.r !== null && previous?.r !== undefined ? iso(previous.r) : null;
      const changedReset = !!previous && !sameReset(previousReset, reset);
      // Break at the last observation before the reset, not at this retained
      // (possibly compacted) point: a legitimate span may start after the
      // previous cycle's last observation and before this point.
      if (changedReset) breakAt = Math.max(breakAt, previous!.a);
      const existing = point.f !== null && point.f < point.a ? point.f : null;
      if (existing !== null && existing > breakAt) {
        // A carried span is retained only while no explicit contradictory
        // reading (unknown, other reset or out-of-order cache) lies inside it.
        point.f = existing;
      } else if (previous && !changedReset && point.a - previous.a > 0 &&
        point.a - previous.a <= coverageGapMs(sampleIntervalMs)) {
        point.f = previous.f ?? previous.a;
      } else point.f = null;
      previous = point;
    }
  }
}

/** Keep full resolution for a week, hourly peak+latest to 90 days, then daily. */
function downsample(store: Store, at: number) {
  const full = at - FULL_RESOLUTION_DAYS * 86400000;
  const hourly = at - HOURLY_RESOLUTION_DAYS * 86400000;
  const kept: StorePoint[] = [];
  const buckets = new Map<string, StorePoint[]>();
  for (const point of store.points) {
    if (point.c >= full) {
      kept.push(point);
      continue;
    }
    const bucket = point.c >= hourly ? Math.floor(point.a / 3600000) : Math.floor(point.a / 86400000);
    const key = `${point.s}|${bucket}|${point.r ?? 0}`;
    buckets.set(key, [...(buckets.get(key) ?? []), point]);
  }
  for (const points of buckets.values()) {
    const observed = points.filter(point => point.q === "observed");
    const peak = [...observed].sort((left, right) => (right.u ?? -1) - (left.u ?? -1))[0];
    const latest = [...points].sort((left, right) => left.a - right.a).at(-1)!;
    const latestObserved = [...observed].sort((left, right) => left.a - right.a).at(-1);
    // The latest observed point carries the continuous `f` evidence through
    // this bucket even when a later stale point is the bucket's latest.
    const keep = [...new Set([peak, latestObserved, latest].filter((point): point is StorePoint => !!point))];
    kept.push(...keep);
    if (points.length > keep.length) store.reduced = true;
  }
  store.points = kept;
}

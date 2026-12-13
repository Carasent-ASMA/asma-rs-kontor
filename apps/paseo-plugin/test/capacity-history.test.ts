import { createHash } from "node:crypto";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CapacityRow } from "../shared/ai-capacity";
import {
  accountBlockEstimates, chartRuns, customHistoryRange, defaultHistorySeries, lastCalendarDates, limitEpisodes,
  matchesWindowFilter, observationCoveredMs, observationSpans, presetCalendarDates, REAL_WAIT_UNAVAILABLE,
  recurringUse, type HistoryPoint, type HistoryRange, type HistorySeries,
} from "../shared/capacity-history";
import { createCapacityHistory, HistoryUnavailable } from "../server/capacity-history";
import type { OpaqueIdentity } from "../server/opaque-identity";

const NOW = Date.parse("2026-12-13T12:00:00Z");
const iso = (ms: number) => new Date(ms).toISOString();
const range: HistoryRange = { from: "2026-12-01", to: "2026-12-13", fromOffsetMinutes: 0, endOffsetMinutes: 0 };
const identity: OpaqueIdentity = {
  key: (kind, host, ...parts) => kind[0] + createHash("sha256").update(JSON.stringify([host, ...parts])).digest("hex").slice(0, 17),
  tag: key => key.slice(-8),
};

function row(account = "account_12345678", window = "window_12345678", over: Partial<CapacityRow> = {}): CapacityRow {
  return {
    key: account, label: "Codex · Report abcdef12", status: "reported", manual: false, cached: false,
    asOf: iso(NOW - 60_000), until: null,
    windows: [{ key: window, label: "Weekly", left: 40, reset: iso(NOW + 3_600_000) }],
    ...over,
  };
}

describe("capacity history store", () => {
  let home: string;
  beforeEach(() => {
    home = mkdtempSync(join(tmpdir(), "kontor-capacity-history-"));
    vi.stubEnv("PASEO_HOME", home);
    vi.stubEnv("KONTOR_PLUGIN_PASEO_HOME", home);
  });
  afterEach(() => {
    vi.unstubAllEnvs();
    rmSync(home, { recursive: true, force: true });
  });
  const service = (overrides: { now?: () => number } = {}) =>
    createCapacityHistory({ home, identity, sampleIntervalMs: 600_000, now: overrides.now ?? (() => NOW) });

  it("persists stable points, dedupes by observation time and survives a restart", async () => {
    const first = service();
    expect(await first.recordReports({ hostId: "local", rows: [row()], partial: false, at: NOW })).toBe(true);
    expect(await first.recordReports({ hostId: "local", rows: [row()], partial: false, at: NOW + 60_000 })).toBe(true);
    const result = await first.read({ hostId: "local", range });
    expect(result.series).toHaveLength(1);
    expect(result.series[0]).toMatchObject({ provider: "Codex", accountTag: "12345678", window: "Weekly", source: "paseo" });
    expect(result.series[0]!.points).toEqual([{
      at: iso(NOW - 60_000), collectedAt: iso(NOW), used: 60, reset: iso(NOW + 3_600_000), quality: "observed",
    }]);
    const restarted = service();
    expect(await restarted.read({ hostId: "local", range })).toEqual(result);
    const dir = join(home, "plugin-state", "kontor", "capacity-history-v1");
    expect(statSync(dir).mode & 0o777).toBe(0o700);
    expect(statSync(join(dir, "history.json")).mode & 0o777).toBe(0o600);
    expect(readFileSync(join(dir, "history.json"), "utf8")).not.toContain("redacted@example.invalid");
  });

  it("never exposes cached, stale, future or disallowed readings as percentages", async () => {
    const history = service();
    const rows = [
      row("account_ca000001", "window_ca000001", { cached: true }),
      row("account_fa000001", "window_fa000001", { asOf: iso(NOW + 1_000) }),
      row("account_5a000001", "window_5a000001", { asOf: iso(NOW - 900_000) }),
      row("account_4e000001", "window_4e000001", { windows: [{ key: "window_4e000001", label: "Weekly", left: 40, reset: iso(NOW - 1_000) }] }),
      row("account_d0000001", "window_d0000001", { status: "disabled" }),
      row("account_51000001", "window_51000001", { status: "signed_out" }),
      row("account_c0000001", "window_c0000001", { status: "checking" }),
      row("account_e0000001", "window_e0000001", { status: "error" }),
    ];
    expect(await history.recordReports({ hostId: "local", rows, partial: false, at: NOW })).toBe(true);
    const result = await history.read({ hostId: "local", range });
    expect(result.series).toHaveLength(rows.length);
    for (const series of result.series) {
      expect(series.points).toHaveLength(1);
      expect(series.points[0]).toMatchObject({ used: null, reset: null });
      expect(series.points[0]!.quality).not.toBe("observed");
    }
  });

  it("rejects a conflicting duplicate and never upgrades a stale value", async () => {
    const history = service();
    expect(await history.recordReports({ hostId: "local", rows: [row()], partial: false, at: NOW })).toBe(true);
    expect(await history.recordReports({ hostId: "local", rows: [row("account_12345678", "window_12345678", {
      windows: [{ key: "window_12345678", label: "Weekly", left: 80, reset: iso(NOW + 3_600_000) }],
    })], partial: false, at: NOW })).toBe(true);
    const result = await history.read({ hostId: "local", range });
    expect(result.series[0]!.points[0]).toMatchObject({ used: 60, quality: "observed" });
  });

  it("keeps older observations at reduced hourly/daily peak resolution", async () => {
    const dir = join(home, "plugin-state", "kontor", "capacity-history-v1");
    mkdirSync(dir, { recursive: true, mode: 0o700 });
    const reset = NOW + 7 * 86400000;
    const points = [];
    for (let t = NOW - 10 * 86400000; t < NOW - 3600000; t += 600_000) {
      points.push({ s: "window_12345678", a: t, c: t, u: 40 + (t % 10), r: reset, q: "observed" });
    }
    writeFileSync(join(dir, "history.json"), JSON.stringify({
      version: 1,
      points,
      series: { window_12345678: { host: "local", source: "paseo", provider: "Codex", account: "account_12345678", tag: "abcdef12", window: "Weekly" } },
      segments: [{ host: "local", source: "paseo", from: NOW - 10 * 86400000, to: NOW - 3600000, status: "ok" }],
      limits: [], truncated: false, reduced: false,
    }), { mode: 0o600 });
    const history = service();
    expect(await history.recordReports({ hostId: "local", rows: [row()], partial: false, at: NOW })).toBe(true);
    const result = await history.read({ hostId: "local", range });
    expect(result.reduced).toBe(true);
    expect(result.series[0]!.points.length).toBeLessThan(points.length);
    expect(result.series[0]!.points.length).toBeGreaterThan(24);
    expect(result.series[0]!.points.some(point => Date.parse(point.at) < NOW - 8 * 86400000)).toBe(true);
  });

  it("validates inclusive local calendar ranges, DST offsets and arbitrary last X", () => {
    const dst = customHistoryRange({ from: "2026-03-28", to: "2026-03-30", fromOffsetMinutes: -60, endOffsetMinutes: -120 })!;
    expect(dst.from.toISOString()).toBe("2026-03-27T23:00:00.000Z");
    expect(dst.to.toISOString()).toBe("2026-03-30T22:00:00.000Z");
    const spring = customHistoryRange({ from: "2026-03-29", to: "2026-03-29", fromOffsetMinutes: -60, endOffsetMinutes: -120 })!;
    expect(spring.from.toISOString()).toBe("2026-03-28T23:00:00.000Z");
    expect(spring.to.toISOString()).toBe("2026-03-29T22:00:00.000Z");
    expect(spring.to.getTime() - spring.from.getTime()).toBe(23 * 3600000);
    const autumn = customHistoryRange({ from: "2026-10-25", to: "2026-10-25", fromOffsetMinutes: -120, endOffsetMinutes: -60 })!;
    expect(autumn.from.toISOString()).toBe("2026-10-24T22:00:00.000Z");
    expect(autumn.to.toISOString()).toBe("2026-10-25T23:00:00.000Z");
    expect(autumn.to.getTime() - autumn.from.getTime()).toBe(25 * 3600000);
    expect(customHistoryRange({ from: "2026-02-30", to: "2026-03-01", fromOffsetMinutes: 0, endOffsetMinutes: 0 })).toBeNull();
    expect(customHistoryRange({ from: "2026-03-02", to: "2026-03-01", fromOffsetMinutes: 0, endOffsetMinutes: 0 })).toBeNull();
    expect(customHistoryRange({ from: "2025-01-01", to: "2026-12-01", fromOffsetMinutes: 0, endOffsetMinutes: 0 })).toBeNull();
    expect(lastCalendarDates(5, "weeks", "2026-12-13")).toEqual({ from: "2026-11-09", to: "2026-12-13" });
    expect(lastCalendarDates(2, "months", "2026-05-31")).toEqual({ from: "2026-03-31", to: "2026-05-31" });
    expect(presetCalendarDates("3m", "2026-05-31")).toEqual({ from: "2026-02-28", to: "2026-05-31" });
    expect(lastCalendarDates(401, "days", "2026-12-13")).toBeNull();
  });

  it("refuses a tampered or non-private store", async () => {
    const dir = join(home, "plugin-state", "kontor", "capacity-history-v1");
    mkdirSync(dir, { recursive: true, mode: 0o700 });
    const file = join(dir, "history.json");
    writeFileSync(file, JSON.stringify({
      version: 1, points: [], limits: [], truncated: false, reduced: false, segments: [],
      series: { window_12345678: { host: "local", source: "paseo", provider: "Secret vendor", account: "account_12345678", tag: "abcdef12", window: "Weekly" } },
    }), { mode: 0o600 });
    await expect(service().read({ hostId: "local", range })).rejects.toBeInstanceOf(HistoryUnavailable);
    chmodSync(file, 0o644);
    await expect(service().read({ hostId: "local", range })).rejects.toBeInstanceOf(HistoryUnavailable);
  });
});

const point = (at: number, used: number | null, reset: number | null, quality: HistoryPoint["quality"] = "observed"): HistoryPoint => ({
  at: iso(at), collectedAt: iso(at), used, reset: reset === null ? null : iso(reset), quality,
});
const series = (points: HistoryPoint[], over: Partial<HistorySeries> = {}): HistorySeries => ({
  key: "window_12345678", accountKey: "account_12345678", provider: "Codex", accountTag: "abcdef12",
  window: "Weekly", source: "paseo", points, ...over,
});

describe("capacity history evidence", () => {
  it("dedupes at-limit episodes and never claims a proven human wait", () => {
    const reset = NOW + 86400000;
    const episodes = limitEpisodes(series([
      point(NOW - 7200000, 100, reset),
      point(NOW - 3600000, 100, reset),
      point(NOW, 50, reset),
      point(NOW + 3600000, 100, reset + 86400000),
      point(NOW + 7200000, null, null, "stale"),
    ]));
    expect(episodes).toHaveLength(2);
    expect(episodes[0]).toMatchObject({ state: "recovered", start: iso(NOW - 7200000), end: iso(NOW), confirmed: true });
    expect(episodes[1]).toMatchObject({ state: "reset", reset: iso(reset + 86400000) });
    const estimates = accountBlockEstimates([
      { accountKey: "account_12345678", at: iso(NOW), until: iso(NOW + 3600000), state: "limited" },
      { accountKey: "account_12345678", at: iso(NOW + 60000), until: iso(NOW + 3600000), state: "limited" },
      { accountKey: "account_12345678", at: iso(NOW + 1200000), until: null, state: "ready" },
    ]);
    expect(estimates).toEqual([{ accountKey: "account_12345678", observedAt: iso(NOW), until: iso(NOW + 3600000), endedAt: iso(NOW + 1200000) }]);
    expect(REAL_WAIT_UNAVAILABLE).toMatch(/not a wait duration/i);
  });

  it("requires fully elapsed, well-covered independent cycles for recurring use", () => {
    const base = Date.parse("2026-01-01T00:00:00Z");
    const points: HistoryPoint[] = [];
    for (let cycle = 0; cycle < 5; cycle++) {
      const start = base + cycle * 7 * 86400000;
      for (const offset of [3600000, 1 * 86400000, 2 * 86400000, 3 * 86400000, 4 * 86400000, 5 * 86400000, 6 * 86400000, 7 * 86400000 - 3600000]) points.push(point(start + offset, 20, start + 7 * 86400000));
    }
    const low = recurringUse(series(points), base + 40 * 86400000);
    expect(low).toMatchObject({ eligible: 4, under25: 4, under25Recurring: true, classification: "under25" });
    expect(recurringUse(series(points), base + 15 * 86400000)).toMatchObject({ eligible: 1, under25Recurring: false, classification: "insufficient" });
    const sparse = points.filter((item, index) => index % 5 !== 0);
    expect(recurringUse(series(sparse), base + 40 * 86400000).eligible).toBeLessThan(4);
    const mixed = [
      ...points.slice(0, 16),
      ...points.slice(16).map(item => ({ ...item, used: 100 })),
    ];
    expect(recurringUse(series(mixed), base + 40 * 86400000)).toMatchObject({ classification: "mixed", under25Recurring: false, saturationRecurring: false });
    const drift = points.slice(0, 4).map(item => ({ ...item, reset: item.reset ? iso(Date.parse(item.reset) + 120000) : null }));
    expect(recurringUse(series(drift), base + 30 * 86400000).cycles).toHaveLength(1);
  });



  it("keeps plain weekly, five-hour and separate model windows distinct", () => {
    const windows = ["5 hours", "Weekly", "Weekly · Opus", "Hourly"].map(window => series([], { window, key: `window_${window.length}_${window}` }));
    expect(windows.filter(item => matchesWindowFilter(item, "weekly")).map(item => item.window)).toEqual(["Weekly"]);
    expect(windows.filter(item => matchesWindowFilter(item, "five")).map(item => item.window)).toEqual(["5 hours"]);
    expect(windows.filter(item => matchesWindowFilter(item, "model")).map(item => item.window)).toEqual(["Weekly · Opus"]);
    expect(windows.filter(item => matchesWindowFilter(item, "all"))).toHaveLength(4);
  });

  it("defaults to one weekly series per account, then fills to the chart limit", () => {
    const accounts = ["account_a", "account_b", "account_c", "account_d", "account_e", "account_f", "account_g", "account_h", "account_i"];
    const candidates = accounts.flatMap((accountKey, index) => [
      series([point(NOW, 10, NOW + 86400000)], { accountKey, key: `window_${index}_weekly`, window: "Weekly", accountTag: accountKey.slice(-1) }),
      series([point(NOW, 20, NOW + 86400000)], { accountKey, key: `window_${index}_five`, window: "5 hours", accountTag: accountKey.slice(-1) }),
    ]);
    const picked = defaultHistorySeries(candidates);
    expect(picked).toHaveLength(8);
    expect(picked.slice(0, 8).filter(item => item.window === "Weekly")).toHaveLength(8);
    expect(new Set(picked.map(item => item.accountKey)).size).toBe(8);
    const weeklyOnly = defaultHistorySeries(candidates.filter(item => item.window === "Weekly"));
    expect(weeklyOnly.every(item => item.window === "Weekly")).toBe(true);
    expect(defaultHistorySeries(candidates, 3)).toHaveLength(3);
  });

  it("unions actual observed-reading spans instead of summing series or sampler heartbeats", () => {
    const a = series([
      point(NOW, 10, NOW + 86400000), point(NOW + 600000, 20, NOW + 86400000),
      point(NOW + 1200000, 30, NOW + 86400000), point(NOW + 4200000, 40, NOW + 86400000),
    ]);
    const b = series([
      point(NOW + 300000, 5, NOW + 86400000), point(NOW + 900000, 15, NOW + 86400000),
      point(NOW + 1500000, 25, NOW + 86400000),
    ], { key: "window_87654321", accountKey: "account_87654321", accountTag: "87654321" });
    const spans = observationSpans([a, b], 600000, new Date(NOW - 60000), new Date(NOW + 7200000));
    expect(spans).toHaveLength(1);
    expect(observationCoveredMs(spans)).toBe(25 * 60000);
    expect(observationSpans([series([point(NOW, 20, null)])], 600000, new Date(NOW - 60000), new Date(NOW + 60000))).toEqual([]);
  });

  it("renders a first single observation and breaks at coverage gaps, resets and unknown readings", () => {
    const t = NOW;
    const covered = [
      { from: iso(t + 300000), to: iso(t + 1500000), source: "paseo" as const, status: "ok" as const },
      { from: iso(t + 3600000), to: iso(t + 4200000), source: "paseo" as const, status: "ok" as const },
    ];
    const runs = chartRuns(series([
      point(t, 30, t + 86400000),
      point(t + 600000, 40, t + 86400000),
      point(t + 1200000, 50, t + 86400000),
      point(t + 3900000, 100, t + 172800000),
      point(t + 4000000, null, null, "stale"),
    ]), covered, 600000);
    expect(runs).toHaveLength(2);
    expect(runs[0]!.map(item => item.used)).toEqual([30, 40, 50]);
    expect(runs[1]!.map(item => item.used)).toEqual([100]);
  });
});

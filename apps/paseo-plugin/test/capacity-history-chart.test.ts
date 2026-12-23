import { describe, expect, it, vi } from "vitest";
vi.mock("react-native", () => ({ Pressable: "Pressable", Text: "Text", View: "View" }));
vi.mock("@getpaseo/plugin/client/ui", () => ({ Icon: "Icon" }));
import type { HistorySeries } from "../shared/capacity-history";
import { historyChartScene, nearestHistoryPoint, pointerPoint } from "../client/capacity-history-chart";
import type { Colors } from "../client/page-controls";

const colors = {
  surface0: "#ffffff", surface1: "#ffffff", surface2: "#f1f1f1", border: "#cccccc",
  foreground: "#111111", foregroundMuted: "#666666", accent: "#0055cc", statusWarning: "#a00000",
} as unknown as Colors;
const from = "2026-12-13T10:00:00.000Z", to = "2026-12-13T12:00:00.000Z";
const series = (over: Partial<HistorySeries> = {}): HistorySeries => ({
  key: "window_11111111", accountKey: "account_11111111", provider: "Codex", accountTag: "11111111",
  window: "5 hours", source: "paseo", points: [
    { at: "2026-12-13T10:00:00.000Z", collectedAt: "2026-12-13T10:00:00.000Z", used: 20, reset: to, quality: "observed" },
    { at: "2026-12-13T10:10:00.000Z", collectedAt: "2026-12-13T10:10:00.000Z", used: 30, reset: to, quality: "observed" },
    { at: "2026-12-13T10:20:00.000Z", collectedAt: "2026-12-13T10:20:00.000Z", used: 45, reset: to, quality: "observed" },
    { at: "2026-12-13T11:40:00.000Z", collectedAt: "2026-12-13T11:40:00.000Z", used: 90, reset: "2026-12-14T00:00:00.000Z", quality: "observed" },
  ],
  ...over,
});

describe("capacity history chart", () => {
  it("draws a shared used-percent/time scale, visible gaps, resets and non-colour line styles", () => {
    const scene = historyChartScene({
      series: [series(), series({ key: "window_22222222", accountKey: "account_22222222", accountTag: "22222222", window: "Weekly" })],
      coverage: [], from, to, sampleIntervalMs: 600000, width: 320, colors,
      label: item => `Codex · Account ${item.accountTag.endsWith("1") ? "A" : "B"} · ${item.accountTag.slice(0, 4)}`,
    });
    const svg = scene.parts.join("");
    expect(scene.parts.length).toBeGreaterThan(20);
    expect(svg.match(/Used %/g)).toHaveLength(1);
    expect(svg.match(/Local time/g)).toHaveLength(1);
    expect(svg).toContain("0%");
    expect(svg).toContain("100%");
    expect(svg).toContain("No observation");
    expect(svg).toContain("stroke-dasharray");
    expect(scene.legend).toHaveLength(3);
    expect(scene.legend[1]!.label.startsWith("┄")).toBe(true);
    expect(scene.legend[1]!.label).toContain("Codex · Account");
    expect(scene.legend[1]!.label).toContain("2222");
    expect(scene.legend.at(-1)!.label).toContain("Reset boundary");
    expect(scene.hits.every(hit => !/·\s[0-9a-f]{8}\s·/.test(hit.label))).toBe(true);
    expect(scene.hits.length).toBeGreaterThan(0);
    const hit = scene.hits[0]!;
    expect(scene.hits).toContain(nearestHistoryPoint(scene, hit.x + hit.width / 2, hit.y + hit.height / 2));
    expect(nearestHistoryPoint(scene, 0, 0, 2)).toBeNull();
  });

  it.each([[1, 280, 2], [1, 390, 2], [2, 280, 2], [2, 390, 3], [2, 460, 4], [2, 700, 4], [2, 760, 6], [7, 280, 3], [7, 390, 4], [7, 700, 6]])("keeps the time labels of %s days at %s wide apart: %s labels", (days, width, labels) => {
    const start = Date.parse(from);
    const scene = historyChartScene({ series: [series()], coverage: [], from, to: new Date(start + days * 86400000).toISOString(), sampleIntervalMs: 600000, width, colors });
    const spans = scene.parts.filter((part) => part.startsWith("<text") && part.includes(`y="${scene.height - 8}"`)).map((part) => {
      const at = Number(/ x="([\d.]+)"/.exec(part)![1]), anchor = /text-anchor="(\w+)"/.exec(part)?.[1] ?? "start", wide = days <= 2 ? 90 : 42;
      const left = anchor === "middle" ? at - wide / 2 : anchor === "end" ? at - wide : at;
      return [left, left + wide] as const;
    });
    expect(spans).toHaveLength(labels);
    spans.slice(1).forEach(([left], index) => expect(left).toBeGreaterThan(spans[index]![1]));
  });

  it("reads finite native tap coordinates with a web offset fallback", () => {
    expect(pointerPoint({ locationX: 35, locationY: 176 })).toEqual({ x: 35, y: 176 });
    expect(pointerPoint({ locationX: undefined, locationY: undefined, offsetX: 35, offsetY: 176 })).toEqual({ x: 35, y: 176 });
    expect(pointerPoint({ locationX: Number.NaN, locationY: Number.POSITIVE_INFINITY, offsetX: 35, offsetY: 176 })).toEqual({ x: 35, y: 176 });
    expect(pointerPoint({ locationX: Number.NaN, offsetX: "35" })).toBeNull();
  });

  it("renders a first single observation without any coverage heartbeat", () => {
    const scene = historyChartScene({
      series: [series({ points: [series().points[0]!] })],
      coverage: [], from, to, sampleIntervalMs: 600000, width: 390, colors,
    });
    expect(scene.hits).toHaveLength(1);
    expect(scene.legend[0]!.label).toContain("20% latest");
  });

  it("keeps dense hit targets independent of marker decimation", () => {
    const points = Array.from({ length: 983 }, (_, index) => {
      const at = new Date(Date.parse("2026-12-01T00:00:00Z") + index * 600000).toISOString();
      return { at, collectedAt: at, used: index % 101, reset: "2026-12-20T00:00:00Z", quality: "observed" as const };
    });
    const scene = historyChartScene({
      series: [series({ points })], coverage: [], from: "2026-12-01T00:00:00Z", to: "2026-12-08T00:00:00Z",
      sampleIntervalMs: 600000, width: 1440, colors,
    });
    expect(scene.parts.join("")).not.toContain("NaN");
    const centers = [...new Set(scene.hits.map(hit => hit.x + hit.width / 2))].sort((left, right) => left - right);
    expect(centers.length).toBeGreaterThan(100);
    expect(Math.max(...centers.slice(1).map((value, index) => value - centers[index]!))).toBeLessThan(20);
    expect(scene.parts.filter(part => part.startsWith("<circle")).length).toBe(0);
  });

  it("keeps an isolated single-point run visible and tappable in a dense series", () => {
    const points = Array.from({ length: 600 }, (_, index) => {
      const at = new Date(Date.parse("2026-12-01T00:00:00Z") + index * 120000).toISOString();
      return { at, collectedAt: at, used: 20, reset: null, quality: "observed" as const };
    });
    points.push({ at: "2026-12-01T22:00:00.000Z", collectedAt: "2026-12-01T22:00:00.000Z", used: 40, reset: null, quality: "observed" as const });
    const scene = historyChartScene({
      series: [series({ points })], coverage: [], from: "2026-12-01T00:00:00Z", to: "2026-12-02T00:00:00Z",
      sampleIntervalMs: 600000, width: 390, colors,
    });
    expect(scene.parts.filter(part => part.startsWith("<circle")).length).toBe(1);
    expect(scene.hits.some(hit => hit.x + hit.width / 2 > scene.width - 80)).toBe(true);
  });
});

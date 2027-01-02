import type { HistoryCoverage, HistoryPoint, HistorySeries } from "../shared/capacity-history";
import { chartRuns, observationSpans } from "../shared/capacity-history";
import { chartColors, type ChartScene } from "./tokenomics-charts";
import type { Colors } from "./page-controls";
import { percent } from "./provider-view";

export type HistoryChartInput = {
  series: readonly HistorySeries[];
  coverage: readonly HistoryCoverage[];
  from: string;
  to: string;
  sampleIntervalMs: number;
  width: number;
  colors: Colors;
  /** Human-readable account label, e.g. the live row name plus a short stable tag. */
  label?: (series: HistorySeries) => string;
};

const esc = (value: unknown) => String(value).replaceAll("&", "&amp;").replaceAll("<", "&lt;")
  .replaceAll(">", "&gt;").replaceAll('"', "&quot;").replaceAll("'", "&apos;");
const n = (value: number) => { if (!Number.isFinite(value)) throw new Error("Chart coordinate is not finite"); return Math.round(value * 100) / 100; };
const shape = (tag: "rect" | "path" | "line" | "circle", attrs: Record<string, string | number>) =>
  `<${tag} ${Object.entries(attrs).map(([key, value]) => `${key}="${typeof value === "number" ? n(value) : esc(value)}"`).join(" ")}/>`;
const text = (x: number, y: number, value: unknown, color: string, anchor = "start", size = 12, weight = 400) =>
  `<text x="${n(x)}" y="${n(y)}" fill="${esc(color)}" font-size="${size}" font-family="system-ui" font-weight="${weight}" text-anchor="${anchor}">${esc(value)}</text>`;
const localTime = (ms: number, withTime: boolean) => {
  const date = new Date(ms);
  return date.toLocaleDateString(undefined, { month: "short", day: "numeric" }) +
    (withTime ? " " + date.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" }) : "");
};

/** The union of actual observed-reading spans; overlapping series never add coverage twice. */
function observedSpans(series: readonly HistorySeries[], sampleIntervalMs: number, from: number, to: number) {
  return observationSpans(series, sampleIntervalMs, new Date(from), new Date(to))
    .map(span => ({ from: Date.parse(span.from), to: Date.parse(span.to) }))
    .sort((left, right) => left.from - right.from);
}

/**
 * A shared 0–100 used-percent / local-time chart. Reset boundaries and
 * unsampled coverage gaps break the line; only observed percentages are drawn.
 */
export function historyChartScene(input: HistoryChartInput): ChartScene {
  const { series, coverage, from, to, sampleIntervalMs, width, colors } = input;
  const labelOf = input.label ?? ((item: HistorySeries) => `${item.provider} · ${item.accountTag}`);
  const narrow = width < 390;
  const height = narrow ? 248 : 284, ml = narrow ? 34 : 42, mr = 10, mt = 18, mb = 30;
  const plotW = Math.max(1, width - ml - mr), plotH = Math.max(1, height - mt - mb);
  const fromMs = Date.parse(from), toMs = Date.parse(to), span = Math.max(1, toMs - fromMs);
  const x = (ms: number) => ml + (Math.min(toMs, Math.max(fromMs, ms)) - fromMs) / span * plotW;
  const y = (used: number) => mt + (1 - Math.min(100, Math.max(0, used)) / 100) * plotH;
  const palette = chartColors(colors);
  const scene: ChartScene = { width, height, parts: [], hits: [], legend: [] };
  if (width < 100 || !series.length) return scene;

  // A clearly labelled band for every interval with no observed reading in
  // any selected series. Source sampler heartbeats alone never claim coverage.
  const sampled = observedSpans(series, sampleIntervalMs, fromMs, toMs);
  const gaps: { from: number; to: number }[] = [];
  let cursor = fromMs;
  for (const segment of sampled) {
    if (segment.from > cursor) gaps.push({ from: cursor, to: segment.from });
    cursor = Math.max(cursor, segment.to);
  }
  if (cursor < toMs) gaps.push({ from: cursor, to: toMs });
  for (const gap of gaps) {
    if (gap.to - gap.from < 60_000) continue;
    const x1 = x(gap.from), x2 = x(gap.to);
    scene.parts.push(shape("rect", { x: x1, y: mt, width: Math.max(1, x2 - x1), height: plotH, fill: colors.surface2, opacity: 0.7 }));
    if (x2 - x1 > 84) scene.parts.push(text((x1 + x2) / 2, mt + 14, "No observation", palette.muted, "middle", 12));
  }

  scene.parts.push(text(ml, mt - 6, "Used %", palette.muted, "start", 12, 600));
  scene.parts.push(text(width - mr, mt - 6, "Local time", palette.muted, "end", 12, 600));
  for (const value of [0, 25, 50, 75, 100]) {
    const lineY = y(value);
    scene.parts.push(shape("line", { x1: ml, x2: width - mr, y1: lineY, y2: lineY, stroke: colors.border }));
    scene.parts.push(text(ml - 5, lineY + 4, `${value}%`, palette.muted, "end", 12));
  }
  const singleDay = span <= 86400000;
  const withTime = span <= 2 * 86400000;
  // A label with its time is about 90 wide, so those ranges need more room per label than plain dates.
  const tickCount = singleDay ? (width >= 620 ? 3 : 2) : withTime && width < 320 ? 2
    : width < (withTime ? 460 : 360) ? 3 : width < (withTime ? 720 : 700) ? 4 : 6;
  for (let index = 0; index < tickCount; index++) {
    const time = fromMs + span * (index / (tickCount - 1));
    scene.parts.push(text(x(time), height - 8, localTime(time, withTime), palette.muted, index === 0 ? "start" : index === tickCount - 1 ? "end" : "middle", 12));
  }

  const dashes = ["", "6 3", "2 3", "9 3 2 3", "4 2"];
  const dashMarks = ["", "┄ ", "┈ ", "┉ ", "┄ "];
  const resetTimes = new Set<number>();
  let resetSeen = false;
  series.forEach((item, index) => {
    const color = palette.series[index % palette.series.length]!;
    const dash = dashes[index % dashes.length]!;
    const dashMark = dashMarks[index % dashMarks.length]!;
    const observed = [...item.points].filter(point => !point.endpoint && point.quality === "observed" && point.used !== null)
      .sort((left, right) => Date.parse(left.at) - Date.parse(right.at));
    if (observed.length > 1) {
      for (let pointIndex = 1; pointIndex < observed.length; pointIndex++) {
        const previous = observed[pointIndex - 1]!, current = observed[pointIndex]!;
        if (!previous.reset || !current.reset) continue;
        if (Math.abs(Date.parse(previous.reset) - Date.parse(current.reset)) <= 5 * 60_000) continue;
        const resetAt = Date.parse(previous.reset);
        if (resetAt < fromMs || resetAt > toMs || resetTimes.has(resetAt)) continue;
        resetTimes.add(resetAt);
        const resetX = x(resetAt);
        scene.parts.push(shape("line", { x1: resetX, x2: resetX, y1: mt, y2: height - mb, stroke: palette.muted, "stroke-dasharray": "3 3", opacity: 0.45 }));
        scene.parts.push(shape("circle", { cx: resetX, cy: mt, r: 2.5, fill: palette.muted }));
        resetSeen = true;
      }
    }
    const runs = chartRuns(item, [...coverage], sampleIntervalMs);
    const points = runs.flat();
    const dense = points.length > 300;
    for (const run of runs) {
      if (run.length > 1) {
        const stepPath = Math.max(1, Math.ceil(run.length / 800));
        const drawn = run.filter((_point, pointIndex) => pointIndex % stepPath === 0 || pointIndex === run.length - 1);
        const d = "M" + drawn.map(point => `${n(x(Date.parse(point.at)))},${n(y(point.used!))}`).join("L");
        scene.parts.push(shape("path", { d, fill: "none", stroke: color, "stroke-width": 2, "stroke-linejoin": "round", "stroke-linecap": "round", ...(dash ? { "stroke-dasharray": dash } : {}) }));
      }
      // Hits are independent of marker rendering: first/last and a point about
      // every eight pixels keep long dense lines inspectable throughout. A
      // one-point run always gets a hit and a visible dot, even in a dense series.
      let lastHitX: number | null = null;
      run.forEach((point, pointIndex) => {
        const px = x(Date.parse(point.at)), py = y(point.used!);
        if (!dense || run.length === 1) {
          scene.parts.push(shape("circle", { cx: px, cy: py, r: 2.6, fill: color, stroke: colors.surface1, "stroke-width": 1 }));
        }
        const first = pointIndex === 0, last = pointIndex === run.length - 1;
        if (!first && !last && lastHitX !== null && px - lastHitX < 8) return;
        lastHitX = px;
        scene.hits.push({
          x: px - 11, y: py - 11, width: 22, height: 22,
          label: `${labelOf(item)} · ${item.window}`,
          values: [
            `Used ${percent(point.used!)}`,
            `Observed ${new Date(point.at).toLocaleString()}`,
            point.reset ? `Reset ${new Date(point.reset).toLocaleString()}` : "Reset unknown",
          ],
        });
      });
    }
    const latest = observed.at(-1);
    scene.legend.push({
      label: `${dashMark}${labelOf(item)} · ${item.window}${latest ? ` · ${percent(latest.used!)} latest` : " · no observed value"}`,
      color,
    });
  });
  if (resetSeen) scene.legend.push({ label: "┄ Reset boundary", color: palette.muted, line: true });
  return scene;
}

export type PointerLike = { locationX?: unknown; locationY?: unknown; offsetX?: unknown; offsetY?: unknown };

/** Web press events can omit locationX/Y; fall back to offsetX/Y. Never use a
 * non-finite coordinate or touch the DOM. */
export function pointerPoint(event: PointerLike): { x: number; y: number } | null {
  const finite = (primary: unknown, fallback: unknown) => {
    const value = typeof primary === "number" && Number.isFinite(primary) ? primary
      : typeof fallback === "number" && Number.isFinite(fallback) ? fallback : null;
    return value;
  };
  const x = finite(event.locationX, event.offsetX), y = finite(event.locationY, event.offsetY);
  return x === null || y === null ? null : { x, y };
}

/** The nearest drawn point for a pointer/tap in chart coordinates. */
export function nearestHistoryPoint(scene: ChartScene, x: number, y: number, radius = 24) {
  let best: ChartScene["hits"][number] | null = null, bestDistance = radius * radius;
  for (const hit of scene.hits) {
    const cx = hit.x + hit.width / 2, cy = hit.y + hit.height / 2;
    const distance = (cx - x) ** 2 + (cy - y) ** 2;
    if (distance <= bestDistance) { best = hit; bestDistance = distance; }
  }
  return best;
}

export type { ChartScene, HistoryPoint, HistorySeries };

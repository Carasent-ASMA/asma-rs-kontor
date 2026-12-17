import { isValidElement, type ReactElement, type ReactNode } from "react";
import { describe, expect, it, vi } from "vitest";
import type { HostMonitorStats } from "../shared/host-monitor";

const state = vi.hoisted(() => ({
  hostStatus: "online" as "online" | "offline",
  settings: { status: "ready", values: { enabled: true } } as unknown,
  data: null as HostMonitorStats | null,
  footerData: undefined as HostMonitorStats | null | undefined,
  pointerCoarse: true,
}));

vi.mock("react", async (original) => ({
  ...await original<typeof import("react")>(),
  useCallback: (fn: unknown) => fn,
  useEffect: () => {},
  useState: <T,>(initial: T) => [typeof initial === "function" ? (initial as () => T)() : initial, () => {}],
}));
vi.mock("react-native", () => ({ Easing: { linear: (t: number) => t }, View: "View", Text: "Text", Pressable: "Pressable" }));
vi.mock("@getpaseo/plugin/client/react-native", () => ({ Icon: "Icon" }));
vi.mock("@getpaseo/plugin/client", () => ({
  useHosts: () => [{ serverId: "host-a", status: state.hostStatus }],
  useRpc: () => async () => state.data,
}));
vi.mock("@tanstack/react-query", () => ({
  useQuery: () => ({ data: state.data }),
  useQueryClient: () => ({ removeQueries: vi.fn() }),
}));
vi.mock("../client/page-controls", () => ({
  get COARSE_POINTER() { return state.pointerCoarse; },
}));
vi.mock("../client/use-host-monitor-settings", () => ({
  useHostMonitorSettings: () => ({ state: state.settings, save: async () => true }),
}));
vi.mock("../client/host-monitor/stats-ui", async (original) => ({
  ...await original<typeof import("../client/host-monitor/stats-ui")>(),
  // Controlled hook seam: footerData can return stale enabled stats even while disabled.
  useHostMonitorStats: (_hostId: string, hostStatus: string, enabled: boolean) => ({
    data: state.footerData !== undefined
      ? state.footerData
      : enabled && hostStatus === "online"
        ? state.data
        : undefined,
  }),
}));

import { HostMonitorPopover } from "../client/host-monitor/popover";
import {
  chooseHostMonitorLayout,
  HOST_MONITOR_SIDEBAR_PADDING,
  HostMonitorFooterItem,
  hostMonitorMetrics,
  hostMonitorLineWidth,
} from "../client/host-monitor/footer";
import { formatPercent } from "../client/host-monitor/format";

const COLORS = {
  surface1: "#111",
  surface2: "#222",
  border: "#333",
  foreground: "#fff",
  foregroundMuted: "#aaa",
  accent: "#0af",
  statusWarning: "#fa0",
  statusDanger: "#f00",
  statusSuccess: "#0f0",
};
const THEME = { colors: COLORS } as never;
const HOST = { id: "host-a", label: "Host A" };

function stats(overrides: Partial<HostMonitorStats> = {}): HostMonitorStats {
  const available = 2.89 * 1024 ** 4;
  const used = 1 * 1024 ** 4;
  return {
    enabled: true,
    platformSupported: true,
    hostname: "studio-mac.local",
    uptimeSeconds: 3 * 86400 + 4 * 3600,
    cpuCount: 10,
    loadAverage: [1.25, 0.5, 0.25],
    memory: { totalBytes: 32 * 1024 ** 3, usedBytes: 16 * 1024 ** 3, cachedBytes: 4 * 1024 ** 3, pressure: "normal" },
    systemDisk: {
      label: "Internal SSD",
      totalBytes: used + available,
      usedBytes: used,
      availableBytes: available,
      percent: (used / (used + available)) * 100,
      apfsContainer: true,
    },
    externalDisk: {
      label: "Drive A",
      state: "online",
      totalBytes: 4 * 1024 ** 4,
      usedBytes: 1.5 * 1024 ** 4,
      availableBytes: 2.5 * 1024 ** 4,
      percent: 37.5,
      apfsContainer: true,
    },
    current: { at: 1, cpuPercent: 12.5, memoryPercent: 50 },
    cpuHistory: [{ at: 1, cpuPercent: 12.5, memoryPercent: 50 }],
    diskIoHistory: [{ at: 1, systemReadMibPerSec: 12.34, systemWriteMibPerSec: 4.5, externalReadMibPerSec: 34.5, externalWriteMibPerSec: 2.5 }],
    ...overrides,
  };
}

type Element = ReactElement<Record<string, unknown>>;
function elements(value: ReactNode): Element[] {
  if (Array.isArray(value)) return value.flatMap(elements);
  if (!isValidElement<Record<string, unknown>>(value)) return [];
  const element = value as Element;
  const children = typeof element.type === "function"
    ? (element.type as (props: Record<string, unknown>) => ReactNode)(element.props)
    : element.props.children;
  return [element, ...elements(children as ReactNode)];
}
function textOf(value: ReactNode): string {
  if (typeof value === "string" || typeof value === "number") return String(value);
  if (Array.isArray(value)) return value.map(textOf).join(" ");
  if (!isValidElement<Record<string, unknown>>(value)) return "";
  const element = value as Element;
  if (typeof element.type === "function") {
    return textOf((element.type as (props: Record<string, unknown>) => ReactNode)(element.props));
  }
  const children = element.props.children as ReactNode;
  return textOf(children);
}
function readable(value: ReactNode): string {
  return textOf(value).replace(/\s+/g, " ").trim();
}

describe("host monitor footer layout at 320 and 390 logical pixels", () => {
  const externalLabel = "External Drive";
  const statsWithLabel = stats({ externalDisk: { ...stats().externalDisk, label: externalLabel } });

  it("keeps every metric at 320 px, hiding the long label and meter bars before dropping anything", () => {
    const metrics = hostMonitorMetrics(statsWithLabel);
    const slotWidth = 32;
    const labelWidth = 96;
    const available = 320 - HOST_MONITOR_SIDEBAR_PADDING - 16;
    const layout = chooseHostMonitorLayout({ available, metrics, slotWidth, labelWidth });
    expect(layout.shown.map((metric) => metric.key)).toEqual(["cpu", "memory", "system", "external"]);
    expect(layout.shown.find((metric) => metric.key === "external")).toMatchObject({ label: externalLabel, texts: ["38%"] });
    expect(layout.labels).toBe(false);
    expect(layout.meters).toBe(false);
    expect(layout.compact).toBe(false);
    expect(hostMonitorLineWidth(layout.shown, slotWidth, labelWidth, layout)).toBeLessThanOrEqual(available);
  });

  it("keeps labels and meter bars at 390 px for a short label and fits the row", () => {
    const short = stats({ externalDisk: { ...stats().externalDisk, label: "Drive" } });
    const metrics = hostMonitorMetrics(short);
    const slotWidth = 32;
    const labelWidth = 36;
    const available = 390 - HOST_MONITOR_SIDEBAR_PADDING - 16;
    const layout = chooseHostMonitorLayout({ available, metrics, slotWidth, labelWidth });
    expect(layout.shown.map((metric) => metric.key)).toEqual(["cpu", "memory", "system", "external"]);
    expect(layout).toMatchObject({ labels: true, meters: true, compact: false });
    expect(layout.shown.find((metric) => metric.key === "external")?.texts).toEqual(["38%"]);
    expect(hostMonitorLineWidth(layout.shown, slotWidth, labelWidth, layout)).toBeLessThanOrEqual(available);
  });

  it.each([
    { width: 320, slotWidth: 32, expected: { labels: true, meters: false, compact: true } },
    { width: 320, slotWidth: 36, expected: { labels: true, meters: false, compact: true } },
    { width: 390, slotWidth: 32, expected: { labels: true, meters: true, compact: false } },
    { width: 390, slotWidth: 36, expected: { labels: true, meters: true, compact: true } },
  ])("retains all four metrics and a generic 3-char label at $width px with $slotWidth px value slots", ({ width, slotWidth, expected }) => {
    const label = "SSD";
    const labelWidth = 24;
    const metrics = hostMonitorMetrics(stats({ externalDisk: { ...stats().externalDisk, label } }));
    const available = width - HOST_MONITOR_SIDEBAR_PADDING - 16;
    const layout = chooseHostMonitorLayout({ available, metrics, slotWidth, labelWidth });
    expect(layout.shown.map((metric) => metric.key)).toEqual(["cpu", "memory", "system", "external"]);
    expect(layout.shown.find((metric) => metric.key === "external")).toMatchObject({ label, texts: ["38%"] });
    expect(layout).toMatchObject(expected);
    expect(hostMonitorLineWidth(layout.shown, slotWidth, labelWidth, layout)).toBeLessThanOrEqual(available);
    const wide = chooseHostMonitorLayout({ available: 1280 - HOST_MONITOR_SIDEBAR_PADDING - 16, metrics, slotWidth, labelWidth });
    expect(wide).toMatchObject({ labels: true, meters: true, compact: false });
    expect(wide.shown).toHaveLength(4);
  });

  it.each([
    { available: 288, slotWidth: 30 },
    { available: 308, slotWidth: 32 },
  ])("keeps a generic 3-char label without bars at the intermediate $available px boundary", ({ available, slotWidth }) => {
    const label = "SSD";
    const labelWidth = 24;
    const metrics = hostMonitorMetrics(stats({ externalDisk: { ...stats().externalDisk, label } }));
    const layout = chooseHostMonitorLayout({ available, metrics, slotWidth, labelWidth });
    expect(layout.shown.map((metric) => metric.key)).toEqual(["cpu", "memory", "system", "external"]);
    expect(layout.shown.find((metric) => metric.key === "external")).toMatchObject({ label, texts: ["38%"] });
    expect(layout).toMatchObject({ labels: true, meters: false, compact: true });
    expect(hostMonitorLineWidth(layout.shown, slotWidth, labelWidth, layout)).toBeLessThanOrEqual(available);
  });

  it("keeps compact meters for a long label at the same intermediate widths", () => {
    const metrics = hostMonitorMetrics(statsWithLabel);
    const available = 308;
    const slotWidth = 32;
    const labelWidth = 96;
    const layout = chooseHostMonitorLayout({ available, metrics, slotWidth, labelWidth });
    expect(layout.shown.map((metric) => metric.key)).toEqual(["cpu", "memory", "system", "external"]);
    expect(layout.shown.find((metric) => metric.key === "external")).toMatchObject({ label: externalLabel, texts: ["38%"] });
    expect(layout).toMatchObject({ labels: false, meters: true, compact: true });
    expect(hostMonitorLineWidth(layout.shown, slotWidth, labelWidth, layout)).toBeLessThanOrEqual(available);
  });

  it("shrinks gaps and drops other metrics before the external icon + percent", () => {
    const metrics = hostMonitorMetrics(statsWithLabel);
    const slotWidth = 32;
    const labelWidth = 96;
    const narrow = chooseHostMonitorLayout({ available: 150, metrics, slotWidth, labelWidth });
    expect(narrow).toMatchObject({ labels: false, meters: false, compact: true });
    expect(narrow.shown.map((metric) => metric.key)).toContain("external");
    expect(narrow.shown.find((metric) => metric.key === "external")?.texts).toEqual(["38%"]);
    expect(narrow.shown.map((metric) => metric.key)).not.toContain("system");
    expect(hostMonitorLineWidth(narrow.shown, slotWidth, labelWidth, narrow)).toBeLessThanOrEqual(150);

    const veryNarrow = chooseHostMonitorLayout({ available: 80, metrics, slotWidth, labelWidth });
    expect(veryNarrow.shown.map((metric) => metric.key)).toEqual(["external"]);
    expect(veryNarrow.shown[0]?.percent).toBe(37.5);
  });

  it("does not invent a percent or bar for an offline external drive", () => {
    const offline = stats({ externalDisk: { ...stats().externalDisk, state: "offline", totalBytes: 0 } });
    const metrics = hostMonitorMetrics(offline);
    expect(metrics.find((metric) => metric.key === "system")?.texts).toEqual([formatPercent(stats().systemDisk.percent)]);
    expect(metrics.find((metric) => metric.key === "external")).toMatchObject({ texts: ["Off"], percent: undefined });
  });

  it("reports the CPU metric as unavailable, without a meter, before the first sample", () => {
    const metrics = hostMonitorMetrics(stats({ current: null, cpuHistory: [] }));
    const cpu = metrics.find((metric) => metric.key === "cpu");
    expect(cpu?.texts).toEqual(["—"]);
    expect(cpu?.percent).toBeUndefined();
  });
});

describe("host monitor popover layout", () => {
  it("shows the host name and groups each disk's free space, percent, meter and paired graphs in sequence", () => {
    state.hostStatus = "online";
    state.settings = { status: "ready", values: { enabled: true } };
    state.data = stats();
    const tree = HostMonitorPopover({
      theme: THEME,
      host: HOST,
      layout: { compact: true, platform: "web" },
      close: vi.fn(),
      openScreen: vi.fn(),
    });
    const text = readable(tree);
    expect(text).toContain("studio-mac.local");
    expect(text).toContain("Internal SSD");
    expect(text).toContain("2.89 TiB free");
    expect(text).toContain("APFS container capacity");
    expect(text).not.toContain("0 B");
    expect(text).not.toContain("System throughput");
    expect(text).not.toContain("throughput");
    expect(text).toContain("Read 12.3 MiB/s");
    expect(text).toContain("Write 4.5 MiB/s");
    expect(text).toContain("Drive A");
    expect(text).toContain("Read 34.5 MiB/s");
    expect(text).toContain("Write 2.5 MiB/s");
    const sequence = [
      "Internal SSD",
      "2.89 TiB free",
      formatPercent(stats().systemDisk.percent),
      "Read 12.3 MiB/s",
      "Write 4.5 MiB/s",
      "Drive A",
      "Read 34.5 MiB/s",
      "Write 2.5 MiB/s",
    ];
    const positions = sequence.map((piece) => text.indexOf(piece));
    expect(positions.every((position) => position >= 0)).toBe(true);
    expect([...positions].sort((a, b) => a - b)).toEqual(positions);
    const nodes = elements(tree);
    const meters = nodes.filter((node) => node.type === "View" && Array.isArray(node.props.style)
      && (node.props.style[0] as Record<string, unknown>)?.borderRadius === 2);
    expect(meters.length).toBe(2);
    // Two paired graph sections: system then external, 28px high each pair.
    const graphs = nodes.filter((node) => {
      if (node.type !== "View") return false;
      const style = node.props.style as Record<string, unknown>;
      return style?.flexDirection === "row" && style?.height === 28;
    });
    expect(graphs.length).toBe(4);
  });

  it("shows Offline/Unavailable without inventing zero bytes or graphs", () => {
    state.data = stats({
      externalDisk: {
        label: "Drive A",
        state: "offline",
        totalBytes: 0,
        usedBytes: 0,
        availableBytes: 0,
        percent: 0,
        apfsContainer: false,
      },
    });
    const offline = readable(HostMonitorPopover({
      theme: THEME,
      host: HOST,
      layout: { compact: false, platform: "web" },
      close: vi.fn(),
      openScreen: vi.fn(),
    }));
    expect(offline).toContain("Drive A");
    expect(offline).toContain("Offline");
    expect(offline).not.toContain("0 B");
    expect(offline.match(/Read /g)?.length).toBe(1);
    expect(offline.match(/Write /g)?.length).toBe(1);

    state.data = stats({
      externalDisk: {
        label: "Drive A",
        state: "unavailable",
        totalBytes: 0,
        usedBytes: 0,
        availableBytes: 0,
        percent: 0,
        apfsContainer: false,
      },
    });
    const unavailable = readable(HostMonitorPopover({
      theme: THEME,
      host: HOST,
      layout: { compact: false, platform: "web" },
      close: vi.fn(),
      openScreen: vi.fn(),
    }));
    expect(unavailable).toContain("Unavailable");
    expect(unavailable).not.toContain("0 B");
  });

  it("shows no stale readings when the host is offline", () => {
    state.hostStatus = "offline";
    state.data = stats();
    const text = readable(HostMonitorPopover({
      theme: THEME,
      host: HOST,
      layout: { compact: false, platform: "web" },
      close: vi.fn(),
      openScreen: vi.fn(),
    }));
    expect(text).not.toContain("studio-mac.local");
    expect(text).toContain("Host offline.");
    state.hostStatus = "online";
  });

  it("shows an unavailable CPU reading rather than 0% before the first sample", () => {
    state.hostStatus = "online";
    state.settings = { status: "ready", values: { enabled: true } };
    state.data = stats({ current: null, cpuHistory: [] });
    const text = readable(HostMonitorPopover({
      theme: THEME,
      host: HOST,
      layout: { compact: false, platform: "web" },
      close: vi.fn(),
      openScreen: vi.fn(),
    }));
    expect(text).toContain("CPU · 10 cores —");
    expect(text).not.toContain("CPU · 10 cores 0%");
  });
});

describe("host monitor footer item", () => {
  it("renders nothing with disabled settings despite stale enabled stats, then renders once enabled", () => {
    state.hostStatus = "online";
    state.data = null;
    state.footerData = stats({ enabled: true });
    state.settings = { status: "ready", values: { enabled: false, externalVolumeUuid: null, externalLabel: null } };
    const props = {
      theme: THEME,
      host: HOST,
      layout: { compact: true, platform: "web" as const },
      currentScreen: null,
      openScreen: vi.fn(),
      openPopover: vi.fn(),
    };
    expect(HostMonitorFooterItem(props)).toBeNull();

    state.settings = { status: "ready", values: { enabled: true, externalVolumeUuid: null, externalLabel: null } };
    const rendered = HostMonitorFooterItem(props);
    expect(rendered).not.toBeNull();
    expect(readable(rendered)).toContain("Drive A");
    expect(readable(rendered)).toContain("38%");

    state.footerData = undefined;
  });

  it("gives the footer trigger a 44pt target on native and coarse pointers, and 28pt for a fine pointer", () => {
    state.hostStatus = "online";
    state.data = stats();
    state.footerData = undefined;
    state.settings = { status: "ready", values: { enabled: true, externalVolumeUuid: null, externalLabel: null } };
    const props = {
      theme: THEME,
      host: HOST,
      layout: { compact: true, platform: "web" as const },
      currentScreen: null,
      openScreen: vi.fn(),
      openPopover: vi.fn(),
    };
    const triggerHeight = () => {
      const rendered = HostMonitorFooterItem(props);
      expect(rendered).not.toBeNull();
      const pressable = elements(rendered).find((node) => node.type === "Pressable");
      const style = pressable!.props.style as (state: { pressed: boolean }) => Record<string, unknown>;
      return style({ pressed: false }).minHeight;
    };
    state.pointerCoarse = true;
    expect(triggerHeight()).toBe(44);
    state.pointerCoarse = false;
    expect(triggerHeight()).toBe(28);
    state.pointerCoarse = true;
  });
});

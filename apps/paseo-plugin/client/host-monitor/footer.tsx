// Portions adapted from the Apache-2.0 host-monitor plugin by paseo-kit (Copyright (c) 2026-present banbxio); see THIRD_PARTY_NOTICES.md.
import type { PluginTheme } from "@getpaseo/plugin";
import { useHosts, type PluginSidebarItemProps } from "@getpaseo/plugin/client";
import { Icon } from "@getpaseo/plugin/client/react-native";
import { useCallback, useState } from "react";
import {
  Pressable,
  Text,
  View,
  type LayoutChangeEvent,
  type PressableStateCallbackType,
} from "react-native";
import type { HostMonitorStats } from "../../shared/host-monitor";
import { COARSE_POINTER } from "../page-controls";
import { useHostMonitorSettings } from "../use-host-monitor-settings";
import { formatPercent } from "./format";
import { HostMonitorPopover } from "./popover";
import {
  memoryPercent,
  memorySeverity,
  Meter,
  percentSeverity,
  severityColor,
  useHostMonitorStats,
  type Severity,
} from "./stats-ui";

const ICON_SIZE = 14;
const FONT_SIZE = 12;
const LINE_HEIGHT = 16;
const ICON_GAP = 6;
const METRIC_GAP = 10;
const COMPACT_METRIC_GAP = 6;
const MIN_METER_WIDTH = 16;
const METER_GAP = 4;
const COMPACT_METER_GAP = 3;
const METER_HEIGHT = 6;
const SLOT_TEMPLATES = ["100%", "888K"];
const ESTIMATED_SLOT_WIDTH = FONT_SIZE * 2.6;
const TEXT_GAP = 4;
const COMPACT_TEXT_GAP = 2;
const SIDEBAR_HORIZONTAL_PADDING = 16;

type MetricKey = "cpu" | "memory" | "system" | "external";

export interface HostMonitorMetric {
  key: MetricKey;
  icon: string;
  label?: string;
  texts: readonly string[];
  percent?: number;
  severity?: Severity;
}

export interface HostMonitorLayout {
  shown: readonly HostMonitorMetric[];
  labels: boolean;
  meters: boolean;
  compact: boolean;
}

// The external drive is deliberately last to go: its icon + percent are the most specific signal.
const DROP_ORDER: readonly MetricKey[] = ["system", "memory", "cpu"];

export function hostMonitorMetrics(stats: HostMonitorStats): HostMonitorMetric[] {
  const { current, memory, systemDisk, externalDisk } = stats;
  const cpuPercent = current?.cpuPercent ?? null;
  const metrics: HostMonitorMetric[] = [
    {
      key: "cpu",
      icon: "Cpu",
      texts: [cpuPercent === null ? "—" : formatPercent(cpuPercent)],
      percent: cpuPercent ?? undefined,
      severity: cpuPercent === null ? "normal" : percentSeverity(cpuPercent),
    },
    {
      key: "memory",
      icon: "MemoryStick",
      texts: [formatPercent(memoryPercent(memory))],
      percent: memoryPercent(memory),
      severity: memorySeverity(memory),
    },
    {
      key: "system",
      icon: "HardDrive",
      texts: [systemDisk.totalBytes > 0 ? formatPercent(systemDisk.percent) : "—"],
      percent: systemDisk.totalBytes > 0 ? systemDisk.percent : undefined,
      severity: systemDisk.totalBytes > 0 ? percentSeverity(systemDisk.percent) : "normal",
    },
  ];
  if (externalDisk.state !== "unselected") {
    const value = externalDisk.state === "online"
      ? formatPercent(externalDisk.percent)
      : externalDisk.state === "offline"
        ? "Off"
        : "—";
    metrics.push({
      key: "external",
      icon: "Usb",
      label: externalDisk.label,
      texts: [value],
      percent: externalDisk.state === "online" ? externalDisk.percent : undefined,
      severity: externalDisk.state === "online" ? percentSeverity(externalDisk.percent) : "normal",
    });
  }
  return metrics;
}

export function hostMonitorLineWidth(
  metrics: readonly HostMonitorMetric[],
  slotWidth: number,
  labelWidth: number,
  layout: Pick<HostMonitorLayout, "labels" | "meters" | "compact">,
): number {
  const metricGap = layout.compact ? COMPACT_METRIC_GAP : METRIC_GAP;
  const textGap = layout.compact ? COMPACT_TEXT_GAP : TEXT_GAP;
  const iconGap = layout.compact ? 4 : ICON_GAP;
  const meterGap = layout.compact ? COMPACT_METER_GAP : METER_GAP;
  let width = Math.max(metrics.length - 1, 0) * metricGap;
  for (const metric of metrics) {
    width += ICON_SIZE + textGap + metric.texts.length * slotWidth;
    if (layout.labels && metric.label) width += textGap + labelWidth;
    if (layout.meters && metric.percent !== undefined) {
      width += iconGap + MIN_METER_WIDTH + meterGap - textGap;
    }
  }
  return width;
}

/**
 * Width fitting order: keep normal labels and meter bars, shrink gaps with them, then hide
 * the label before hiding bars, try a compact label-only fallback, and only then drop a
 * metric (preserving the external icon + percent last).
 */
export function chooseHostMonitorLayout({
  available,
  metrics,
  slotWidth,
  labelWidth,
}: {
  available: number | null;
  metrics: readonly HostMonitorMetric[];
  slotWidth: number;
  labelWidth: number;
}): HostMonitorLayout {
  if (available === null) {
    return { shown: metrics, labels: true, meters: false, compact: false };
  }
  const compactLabelOnly = { labels: true, meters: false, compact: true } as const;
  const unlabelledMeters = [
    { labels: false, meters: true, compact: false },
    { labels: false, meters: true, compact: true },
  ] as const;
  const labelOnlyIsNarrower = hostMonitorLineWidth(metrics, slotWidth, labelWidth, compactLabelOnly)
    <= hostMonitorLineWidth(metrics, slotWidth, labelWidth, unlabelledMeters[1]);
  const stages: Array<Pick<HostMonitorLayout, "labels" | "meters" | "compact">> = [
    { labels: true, meters: true, compact: false },
    { labels: true, meters: true, compact: true },
    ...(labelOnlyIsNarrower ? [compactLabelOnly, ...unlabelledMeters] : [...unlabelledMeters, compactLabelOnly]),
    { labels: false, meters: false, compact: false },
    { labels: false, meters: false, compact: true },
  ];
  for (const stage of stages) {
    if (hostMonitorLineWidth(metrics, slotWidth, labelWidth, stage) <= available) {
      return { shown: metrics, ...stage };
    }
  }
  const stage = { labels: false, meters: false, compact: true };
  let shown = metrics;
  for (const drop of DROP_ORDER) {
    if (shown.length <= 1) break;
    shown = shown.filter((metric) => metric.key !== drop);
    if (hostMonitorLineWidth(shown, slotWidth, labelWidth, stage) <= available) break;
  }
  return { shown, ...stage };
}

function MetricLine({
  theme,
  layout,
  slotWidth,
}: {
  theme: PluginTheme;
  layout: HostMonitorLayout;
  slotWidth: number;
}) {
  const metricGap = layout.compact ? COMPACT_METRIC_GAP : METRIC_GAP;
  const textGap = layout.compact ? COMPACT_TEXT_GAP : TEXT_GAP;
  const iconGap = layout.compact ? 4 : ICON_GAP;
  const meterGap = layout.compact ? COMPACT_METER_GAP : METER_GAP;
  return layout.shown.map((metric, index) => {
    const metered = layout.meters && metric.percent !== undefined;
    const valueColor = metric.severity !== undefined && metric.severity !== "normal"
      ? severityColor(theme, metric.severity)
      : theme.colors.foreground;
    const textStyle = { color: valueColor, fontSize: FONT_SIZE, lineHeight: LINE_HEIGHT, fontVariant: ["tabular-nums" as const] };
    const [first] = metric.texts;
    return (
      <View
        key={metric.key}
        style={{
          flexDirection: "row",
          alignItems: "center",
          marginLeft: index === 0 ? 0 : metricGap,
          flexGrow: metered ? 1 : 0,
          flexShrink: metered ? 1 : 0,
        }}
      >
        <Icon name={metric.icon} size={ICON_SIZE} color={theme.colors.foregroundMuted} />
        {layout.labels && metric.label ? (
          <Text
            numberOfLines={1}
            style={{ marginLeft: textGap, color: theme.colors.foregroundMuted, fontSize: FONT_SIZE, lineHeight: LINE_HEIGHT }}
          >
            {metric.label}
          </Text>
        ) : null}
        {metered ? (
          <Meter
            theme={theme}
            percent={metric.percent ?? 0}
            severity={metric.severity}
            height={METER_HEIGHT}
            style={{ flexGrow: 1, flexShrink: 1, flexBasis: 0, minWidth: MIN_METER_WIDTH, marginLeft: iconGap }}
          />
        ) : null}
        <Text
          numberOfLines={1}
          style={[textStyle, { width: slotWidth, marginLeft: metered ? meterGap : textGap, textAlign: "right" }]}
        >
          {first}
        </Text>
      </View>
    );
  });
}

function triggerStyle(theme: PluginTheme) {
  return ({ hovered }: PressableStateCallbackType & { hovered?: boolean }) => ({
    width: "100%" as const,
    flexDirection: "row" as const,
    alignItems: "center" as const,
    overflow: "hidden" as const,
    minHeight: COARSE_POINTER ? 44 : 28,
    paddingVertical: 4,
    paddingHorizontal: 8,
    borderRadius: 8,
    backgroundColor: hovered ? theme.colors.surface2 : undefined,
  });
}

export function HostMonitorFooterItem({ theme, host, openPopover }: PluginSidebarItemProps) {
  const settings = useHostMonitorSettings();
  const hostStatus = useHosts().find((candidate) => candidate.serverId === host.id)?.status ?? "offline";
  const enabled = settings.state.status === "ready" && settings.state.values.enabled;
  const { data } = useHostMonitorStats(host.id, hostStatus, enabled);
  const [available, setAvailable] = useState<number | null>(null);
  const [measuredSlot, setMeasuredSlot] = useState<number | null>(null);
  const [measuredLabel, setMeasuredLabel] = useState<{ text: string; width: number } | null>(null);
  const onAvailable = useCallback((event: LayoutChangeEvent) => setAvailable(event.nativeEvent.layout.width), []);
  const onTemplate = useCallback((event: LayoutChangeEvent) => {
    const width = Math.ceil(event.nativeEvent.layout.width);
    setMeasuredSlot((current) => Math.max(current ?? 0, width));
  }, []);
  const externalLabel = data && data.externalDisk.state !== "unselected" ? data.externalDisk.label : null;
  const onLabelTemplate = useCallback((event: LayoutChangeEvent) => {
    if (externalLabel) setMeasuredLabel({ text: externalLabel, width: Math.ceil(event.nativeEvent.layout.width) });
  }, [externalLabel]);

  if (!enabled || !data?.enabled) return null;
  const metrics = hostMonitorMetrics(data);
  const slotWidth = measuredSlot ?? ESTIMATED_SLOT_WIDTH;
  const labelWidth = externalLabel
    ? measuredLabel?.text === externalLabel
      ? measuredLabel.width
      : Math.max(1, externalLabel.length) * FONT_SIZE * 0.62
    : 0;
  const layout = chooseHostMonitorLayout({ available, metrics, slotWidth, labelWidth });

  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={`Host monitor · ${data.hostname}`}
      onPress={() => openPopover(HostMonitorPopover)}
      style={triggerStyle(theme)}
    >
      <View style={{ flex: 1, minWidth: 0, flexDirection: "row", alignItems: "center", overflow: "hidden" }} onLayout={onAvailable}>
        <MetricLine theme={theme} layout={layout} slotWidth={slotWidth} />
      </View>
      <View pointerEvents="none" accessibilityElementsHidden importantForAccessibility="no-hide-descendants"
        style={{ position: "absolute", top: 0, left: 0, width: 10_000, opacity: 0 }}>
        {SLOT_TEMPLATES.map((template) => (
          <Text key={template} onLayout={onTemplate} style={{ alignSelf: "flex-start", fontSize: FONT_SIZE, lineHeight: LINE_HEIGHT, fontVariant: ["tabular-nums"] }}>
            {template}
          </Text>
        ))}
        {externalLabel ? (
          <Text key={`label:${externalLabel}`} onLayout={onLabelTemplate} style={{ alignSelf: "flex-start", fontSize: FONT_SIZE, lineHeight: LINE_HEIGHT }}>
            {externalLabel}
          </Text>
        ) : null}
      </View>
    </Pressable>
  );
}

export const HOST_MONITOR_SIDEBAR_PADDING = SIDEBAR_HORIZONTAL_PADDING;

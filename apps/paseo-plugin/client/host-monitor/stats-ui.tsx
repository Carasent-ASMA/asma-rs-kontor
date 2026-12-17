// Portions adapted from the Apache-2.0 host-monitor plugin by paseo-kit (Copyright (c) 2026-present banbxio); see THIRD_PARTY_NOTICES.md.
import type { PluginTheme } from "@getpaseo/plugin";
import { useRpc, type PluginHostSummary } from "@getpaseo/plugin/client";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect } from "react";
import { View, type ViewStyle } from "react-native";
import { hostMonitorStatsRpc, type HostMonitorStats } from "../../shared/host-monitor";

const REFRESH_MS = 2000;

/**
 * Host-scoped readings. Offline, disabled or not-yet-read is no data rather than a
 * cached reading, and disconnection clears the cached query for that host.
 */
export function useHostMonitorStats(
  hostId: string,
  hostStatus: PluginHostSummary["status"],
  enabled: boolean,
) {
  const getStats = useRpc(hostMonitorStatsRpc);
  const queryClient = useQueryClient();
  const online = hostStatus === "online";
  const allowed = enabled && online;
  const queryKey = ["kontor-host-monitor-stats", hostId];
  useEffect(() => {
    if (!allowed) queryClient.removeQueries({ queryKey: ["kontor-host-monitor-stats", hostId] });
  }, [allowed, hostId, queryClient]);
  const query = useQuery({
    queryKey,
    queryFn: () => getStats({}),
    enabled: allowed,
    refetchInterval: allowed ? REFRESH_MS : false,
    retry: false,
    staleTime: 0,
  });
  return { ...query, data: allowed ? query.data : undefined };
}

export type Severity = "normal" | "warning" | "critical";

export function percentSeverity(percent: number): Severity {
  if (percent >= 90) return "critical";
  if (percent >= 70) return "warning";
  return "normal";
}

export function severityColor(theme: PluginTheme, severity: Severity): string {
  if (severity === "critical") return theme.colors.statusDanger;
  if (severity === "warning") return theme.colors.statusWarning;
  return theme.colors.foregroundMuted;
}

export function memoryPercent(memory: HostMonitorStats["memory"]): number {
  return memory.totalBytes > 0 ? (memory.usedBytes / memory.totalBytes) * 100 : 0;
}

export function memorySeverity(memory: HostMonitorStats["memory"]): Severity {
  return memory.pressure ?? percentSeverity(memoryPercent(memory));
}

const MIN_FILL_WIDTH = 2;

export function Meter({
  theme,
  percent,
  severity,
  height,
  style,
}: {
  theme: PluginTheme;
  percent: number;
  severity?: Severity;
  height: number;
  style?: ViewStyle;
}) {
  return (
    <View
      style={[
        {
          height,
          borderRadius: height / 2,
          borderWidth: 1,
          borderColor: theme.colors.border,
          overflow: "hidden",
          backgroundColor: theme.colors.surface2,
        },
        style,
      ]}
    >
      <View
        style={{
          height: "100%",
          width: `${Math.min(Math.max(percent, 0), 100)}%`,
          minWidth: percent > 0 ? MIN_FILL_WIDTH : 0,
          backgroundColor: severityColor(theme, severity ?? percentSeverity(percent)),
        }}
      />
    </View>
  );
}

export function Sparkline({
  values,
  color,
  height,
}: {
  values: readonly (number | null)[];
  color: string;
  height: number;
}) {
  return (
    <View style={{ flexDirection: "row", alignItems: "flex-end", height, gap: 1 }}>
      {values.map((value, index) => (
        <View
          key={index}
          style={{
            flex: 1,
            // A missing counter is a gap, not a zero-activity bar.
            height: value === null ? 1 : Math.max(1, (Math.min(value, 100) / 100) * height),
            backgroundColor: color,
            opacity: value === null ? 0 : 0.7,
          }}
        />
      ))}
    </View>
  );
}

/** Scales two paired series together so read and write bars are comparable. */
export function scalePairToPeak(
  reads: readonly (number | null)[],
  writes: readonly (number | null)[],
) {
  const readValues = reads.map((value) => value ?? 0);
  const writeValues = writes.map((value) => value ?? 0);
  const peak = Math.max(1, ...readValues, ...writeValues);
  const scale = (values: readonly (number | null)[]) =>
    values.map((value) => (value === null ? null : (value / peak) * 100));
  return { reads: scale(reads), writes: scale(writes) };
}

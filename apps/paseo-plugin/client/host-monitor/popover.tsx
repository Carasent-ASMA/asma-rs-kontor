// Portions adapted from the Apache-2.0 host-monitor plugin by paseo-kit (Copyright (c) 2026-present banbxio); see THIRD_PARTY_NOTICES.md.
import { useHosts, type PluginPopoverProps } from "@getpaseo/plugin/client";
import { Icon } from "@getpaseo/plugin/client/react-native";
import { Text, View } from "react-native";
import { formatBytes, formatFreeSpace, formatMibPerSec, formatPercent, formatUptime } from "./format";
import {
  memoryPercent,
  memorySeverity,
  Meter,
  percentSeverity,
  scalePairToPeak,
  severityColor,
  Sparkline,
  useHostMonitorStats,
  type Severity,
} from "./stats-ui";
import { useHostMonitorSettings } from "../use-host-monitor-settings";

const ICON_SIZE = 14;
const ICON_GAP = 6;
const FONT_SIZE = 12;
const LINE_HEIGHT = 16;
const METER_HEIGHT = 4;
const READ_COLOR = "#2ea043";
const WRITE_COLOR = "#1f6feb";

function PreviewRow({ theme, icon, label, value, color, values, detail }: {
  theme: PluginPopoverProps["theme"];
  icon: string;
  label: string;
  value: string;
  color: string;
  values: readonly number[];
  detail?: string;
}) {
  return (
    <View style={{ gap: 4 }}>
      <View style={{ flexDirection: "row", alignItems: "center", gap: ICON_GAP }}>
        <Icon name={icon} size={ICON_SIZE} color={theme.colors.foregroundMuted} />
        <Text style={{ flex: 1, color: theme.colors.foregroundMuted, fontSize: FONT_SIZE, lineHeight: LINE_HEIGHT }}>{label}</Text>
        <Text style={{ color: theme.colors.foreground, fontSize: FONT_SIZE, lineHeight: LINE_HEIGHT, fontVariant: ["tabular-nums"] }}>{value}</Text>
      </View>
      {detail ? <Text style={{ paddingLeft: ICON_SIZE + ICON_GAP, color: theme.colors.foregroundMuted, fontSize: FONT_SIZE, lineHeight: LINE_HEIGHT }}>{detail}</Text> : null}
      <Sparkline values={values} color={color} height={18} />
    </View>
  );
}

function IoPair({ reads, writes }: {
  theme: PluginPopoverProps["theme"];
  reads: readonly (number | null)[];
  writes: readonly (number | null)[];
}) {
  const latestRead = reads[reads.length - 1];
  const latestWrite = writes[writes.length - 1];
  const scaled = scalePairToPeak(reads, writes);
  const readValue = latestRead === null || latestRead === undefined ? "—" : formatMibPerSec(latestRead);
  const writeValue = latestWrite === null || latestWrite === undefined ? "—" : formatMibPerSec(latestWrite);
  return (
    <View style={{ flexDirection: "row", gap: 12 }}>
      <View style={{ flex: 1, gap: 3 }}>
        <Text numberOfLines={1} style={{ color: READ_COLOR, fontSize: FONT_SIZE, lineHeight: LINE_HEIGHT }}>
          Read {readValue}
        </Text>
        <Sparkline values={scaled.reads} color={READ_COLOR} height={28} />
      </View>
      <View style={{ flex: 1, gap: 3 }}>
        <Text numberOfLines={1} style={{ color: WRITE_COLOR, fontSize: FONT_SIZE, lineHeight: LINE_HEIGHT }}>
          Write {writeValue}
        </Text>
        <Sparkline values={scaled.writes} color={WRITE_COLOR} height={28} />
      </View>
    </View>
  );
}

function DiskGroup({
  theme,
  icon,
  label,
  percent,
  availableBytes,
  totalBytes,
  state,
  apfsContainer,
  reads,
  writes,
}: {
  theme: PluginPopoverProps["theme"];
  icon: string;
  label: string;
  percent: number;
  availableBytes: number;
  totalBytes: number;
  state: "online" | "offline" | "unavailable";
  apfsContainer: boolean;
  reads: readonly (number | null)[];
  writes: readonly (number | null)[];
}) {
  const stateText = state === "online" ? null : state === "offline" ? "Offline" : "Unavailable";
  return (
    <View style={{ gap: 5 }}>
      <View style={{ flexDirection: "row", alignItems: "center", gap: ICON_GAP }}>
        <Icon name={icon} size={ICON_SIZE} color={theme.colors.foregroundMuted} />
        <Text numberOfLines={1} style={{ flex: 1, color: theme.colors.foregroundMuted, fontSize: FONT_SIZE, lineHeight: LINE_HEIGHT }}>
          {label}
        </Text>
        {stateText ? (
          <Text style={{ color: theme.colors.foregroundMuted, fontSize: FONT_SIZE, lineHeight: LINE_HEIGHT }}>{stateText}</Text>
        ) : (
          <>
            <Text numberOfLines={1} style={{ color: theme.colors.foregroundMuted, fontSize: FONT_SIZE, lineHeight: LINE_HEIGHT, fontVariant: ["tabular-nums"] }}>
              {formatFreeSpace(availableBytes)}
            </Text>
            <Text style={{ color: theme.colors.foreground, fontSize: FONT_SIZE, lineHeight: LINE_HEIGHT, fontVariant: ["tabular-nums"] }}>
              {formatPercent(percent)}
            </Text>
          </>
        )}
      </View>
      {stateText === null && apfsContainer ? (
        <Text style={{ paddingLeft: ICON_SIZE + ICON_GAP, color: theme.colors.foregroundMuted, fontSize: FONT_SIZE, lineHeight: LINE_HEIGHT }}>
          APFS container capacity
        </Text>
      ) : null}
      {stateText === null ? (
        <>
          <Meter theme={theme} percent={percent} severity={percentSeverity(percent)} height={METER_HEIGHT} />
          <IoPair theme={theme} reads={reads} writes={writes} />
        </>
      ) : null}
      {stateText !== null && totalBytes > 0 ? (
        // Keep the call to action honest without inventing a zero when the drive was never measured.
        <Text style={{ paddingLeft: ICON_SIZE + ICON_GAP, color: theme.colors.foregroundMuted, fontSize: FONT_SIZE, lineHeight: LINE_HEIGHT }}>
          Last known capacity {formatBytes(totalBytes)}
        </Text>
      ) : null}
    </View>
  );
}

export function HostMonitorPopover({ theme, host, layout }: PluginPopoverProps) {
  const settings = useHostMonitorSettings();
  const hostStatus = useHosts().find((candidate) => candidate.serverId === host.id)?.status ?? "offline";
  const enabled = settings.state.status === "ready" && settings.state.values.enabled;
  const { data } = useHostMonitorStats(host.id, hostStatus, enabled);
  const rootStyle = { gap: 10, padding: layout.compact ? 16 : 12, minWidth: 260, backgroundColor: theme.colors.surface1 };
  if (!data) {
    const message = hostStatus !== "online"
      ? "Host offline."
      : !enabled
        ? "Host monitor is off."
        : "Reading host metrics…";
    return <View style={rootStyle}><Text style={{ color: theme.colors.foregroundMuted, fontSize: FONT_SIZE, lineHeight: LINE_HEIGHT }}>{message}</Text></View>;
  }
  const { current, cpuHistory, diskIoHistory, memory, systemDisk, externalDisk } = data;
  const memoryDetail = [
    memory.cachedBytes !== null ? `Cached files ${formatBytes(memory.cachedBytes)}` : null,
    memory.pressure !== null ? `pressure ${memory.pressure}` : null,
  ].filter(Boolean).join(" · ");
  const systemReads = diskIoHistory.map((sample) => sample.systemReadMibPerSec);
  const systemWrites = diskIoHistory.map((sample) => sample.systemWriteMibPerSec);
  const externalReads = diskIoHistory.map((sample) => sample.externalReadMibPerSec);
  const externalWrites = diskIoHistory.map((sample) => sample.externalWriteMibPerSec);
  const systemState: "online" | "unavailable" = systemDisk.totalBytes > 0 ? "online" : "unavailable";
  const systemLabel = systemDisk.label || (data.platformSupported ? "Internal SSD" : "Internal disk");
  const externalState = externalDisk.state === "online" ? "online" : externalDisk.state === "offline" ? "offline" : "unavailable";
  const cpuSeverity: Severity = current === null ? "normal" : percentSeverity(current.cpuPercent);

  return (
    <View style={rootStyle}>
      <View style={{ gap: 2 }}>
        <Text numberOfLines={1} style={{ color: theme.colors.foreground, fontSize: FONT_SIZE + 1 }}>{data.hostname}</Text>
        <Text style={{ color: theme.colors.foregroundMuted, fontSize: FONT_SIZE, lineHeight: LINE_HEIGHT }}>
          Up {formatUptime(data.uptimeSeconds)} · load {data.loadAverage.map((value) => value.toFixed(2)).join(" ")}
        </Text>
      </View>
      <PreviewRow
        theme={theme}
        icon="Cpu"
        label={`CPU · ${data.cpuCount} cores`}
        value={current === null ? "—" : formatPercent(current.cpuPercent)}
        color={severityColor(theme, cpuSeverity)}
        values={cpuHistory.map((sample) => sample.cpuPercent)}
      />
      <PreviewRow
        theme={theme}
        icon="MemoryStick"
        label={`RAM · ${formatBytes(memory.usedBytes)} / ${formatBytes(memory.totalBytes)}`}
        value={formatPercent(memoryPercent(memory))}
        color={severityColor(theme, memorySeverity(memory))}
        values={cpuHistory.map((sample) => sample.memoryPercent)}
        detail={memoryDetail || undefined}
      />
      <DiskGroup
        theme={theme}
        icon="HardDrive"
        label={systemLabel}
        percent={systemDisk.percent}
        availableBytes={systemDisk.availableBytes}
        totalBytes={systemDisk.totalBytes}
        state={systemState}
        apfsContainer={systemDisk.apfsContainer}
        reads={systemReads}
        writes={systemWrites}
      />
      {externalDisk.state !== "unselected" ? (
        <DiskGroup
          theme={theme}
          icon="Usb"
          label={externalDisk.label}
          percent={externalDisk.percent}
          availableBytes={externalDisk.availableBytes}
          totalBytes={externalDisk.totalBytes}
          state={externalState}
          apfsContainer={externalDisk.apfsContainer}
          reads={externalReads}
          writes={externalWrites}
        />
      ) : null}
    </View>
  );
}

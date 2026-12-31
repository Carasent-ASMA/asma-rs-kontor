import { useRef, useState, type Ref } from "react";
import { Pressable, Text, View } from "react-native";
import { CONTROL_HEIGHT, DisclosureChevron, type Colors } from "./page-controls";
import { chartColors } from "./tokenomics-charts";
import { focusControl } from "./mobile-filters";
import { textPrimary } from "./session-status-ink";
import {
  formatElapsedSeconds,
  formatRoleSeconds,
  formatRoleShare,
  formatStageMinutes,
  formatStageRange,
  formatStageShortTime,
  formatStageTime,
  LIVE_TIMELINE_DAYS,
  livePrOpenToMergeSeconds,
  roleSecondsOf,
  roleTimeLabel,
  roleTimeOrder,
  ROLE_TIME_DETAIL_LIMIT,
  STAGE_KEYS,
  STAGE_LABELS,
  type LiveTicketTimeline,
  type RoleTimeBreakdown,
  type RoleTimeSummary,
  type StageKey,
  type StageSummary,
  type StageTicketView,
} from "../shared/tokenomics-stages";
import { SPLIT_ORDER } from "../shared/usage-ledger";

export const roleTimeColor = (colors: Colors, role: string): string => {
  const palette = chartColors(colors);
  const index = (SPLIT_ORDER.role as readonly string[]).indexOf(role);
  return index >= 0 ? palette.series[index] ?? palette.other : palette.other;
};

/** Recorded role time needs positive seconds; absent time is a dash, never zero minutes. */
export const roleTimeDuration = (seconds: number | null | undefined): string =>
  seconds !== null && seconds !== undefined && Number.isFinite(seconds) && seconds > 0 ? formatRoleSeconds(seconds) : "—";

const stageColor = (colors: Colors, stage: StageKey): string => {
  const palette = chartColors(colors);
  return stage === "lsa" ? palette.series[6]! : stage === "implementation" ? palette.series[0]! : palette.series[2]!;
};
const prColor = (colors: Colors) => chartColors(colors).series[3]!;
const releaseColor = (colors: Colors) => chartColors(colors).series[5]!;
const waitColor = (colors: Colors) => chartColors(colors).muted;
const overlapColor = (colors: Colors) => chartColors(colors).series[4]!;

const quietButtonStyle = (colors: Colors, compact: boolean, pressed: boolean, focused?: boolean) => ({
  minHeight: CONTROL_HEIGHT + (compact ? 4 : 0),
  paddingHorizontal: 4,
  alignSelf: "flex-start" as const,
  justifyContent: "center" as const,
  borderRadius: 6,
  borderWidth: 1,
  borderColor: focused ? textPrimary(colors) : "transparent",
  backgroundColor: pressed ? colors.surface2 : "transparent",
});

function QuietButton({ testID, label, openLabel, open, onPress, accessibilityLabel, colors, compact, buttonRef }: {
  testID: string; label: string; openLabel: string; open: boolean; onPress: () => void; accessibilityLabel: string; colors: Colors; compact: boolean; buttonRef?: Ref<View>;
}) {
  return <Pressable ref={buttonRef} testID={testID} accessibilityRole="button" accessibilityLabel={accessibilityLabel} accessibilityState={{ expanded: open }} aria-expanded={open} onPress={onPress}
    style={({ pressed, focused }: { pressed: boolean; focused?: boolean }) => quietButtonStyle(colors, compact, pressed, focused)}>
    <View style={{ flexDirection: "row", alignItems: "center", gap: 2 }}>
      <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16, fontWeight: "500" }}>{open ? openLabel : label}</Text>
      <DisclosureChevron open={open} colors={colors} size={12} />
    </View>
  </Pressable>;
}

type EventRow = { key: string; sortMs: number; order: number; title: string; time: string; detail: string; color: string };
type Signal = { key: string; title: string; detail: string; color: string };

function buildEvents(ticket: StageTicketView, colors: Colors, asOfMs: number): EventRow[] {
  const rows: EventRow[] = [];
  let order = 0;
  const overlapById = new Map<string, string[]>();
  for (const overlap of ticket.overlaps) {
    overlapById.set(overlap.aId, [...(overlapById.get(overlap.aId) ?? []), `overlaps ${overlap.bLabel} for ${formatStageMinutes(overlap.minutes)} (not added)`]);
    overlapById.set(overlap.bId, [...(overlapById.get(overlap.bId) ?? []), `overlaps ${overlap.aLabel} for ${formatStageMinutes(overlap.minutes)} (not added)`]);
  }
  for (const span of ticket.stageSpans) {
    const overlap = overlapById.get(span.id);
    rows.push({
      key: `span:${span.id}`,
      sortMs: span.startMs,
      order: order++,
      title: span.label,
      time: formatStageRange(span.startMs, span.endMs),
      detail: `${formatStageMinutes(span.minutes)}${overlap?.length ? ` · ${overlap.join("; ")}` : ""}`,
      color: stageColor(colors, span.stage),
    });
  }
  for (const wait of ticket.waits) rows.push({
    key: `wait:${wait.startMs}`,
    sortMs: wait.startMs,
    order: order++,
    title: "Wait between QA rounds",
    time: formatStageRange(wait.startMs, wait.endMs),
    detail: `${formatStageMinutes(wait.minutes)} · ${wait.activeMinutes > 0 ? `includes ${formatStageMinutes(wait.activeMinutes)} of active work` : "no recorded active work"}`,
    color: waitColor(colors),
  });
  for (const pr of ticket.prs) {
    rows.push({
      key: `pr-open:${pr.ref}`,
      sortMs: pr.openedMs,
      order: order++,
      title: `PR ${pr.ref} opened · ${pr.title}`,
      time: formatStageTime(pr.openedMs),
      detail: "",
      color: prColor(colors),
    });
    if (pr.mergedMs !== null) rows.push({
      key: `pr-merge:${pr.ref}`,
      sortMs: pr.mergedMs,
      order: order++,
      title: `PR ${pr.ref} merged`,
      time: formatStageTime(pr.mergedMs),
      detail: `PR opened → merge ${formatStageMinutes(pr.openToMergeMinutes)}`,
      color: prColor(colors),
    });
    else rows.push({
      key: `pr-unmerged:${pr.ref}`,
      sortMs: Math.max(asOfMs, pr.openedMs) + 1,
      order: order++,
      title: `No merge or release evidence · ${pr.ref}`,
      time: `As of ${formatStageTime(asOfMs)}`,
      detail: "Not merged by report time; out of both PR clocks",
      color: colors.statusWarning,
    });
  }
  for (const release of ticket.releases) {
    const perPr = release.prRefs.map((ref) => {
      const pr = ticket.prs.find((candidate) => candidate.ref === ref);
      return `${ref} ${formatStageMinutes(pr?.mergeToReleaseMinutes ?? null)}`;
    }).join(" · ");
    rows.push({
      key: `release:${release.tag}:${release.verifiedAtMs}`,
      sortMs: release.verifiedAtMs,
      order: order++,
      title: `Release ${release.tag} verified`,
      time: formatStageTime(release.verifiedAtMs),
      detail: `Merge → release: ${perPr} · ${release.evidence}`,
      color: releaseColor(colors),
    });
  }
  for (const pr of ticket.missingReleases) rows.push({
    key: `missing-release:${pr.ref}`,
    sortMs: pr.mergedMs! + 1,
    order: order++,
    title: `No verified release evidence · ${pr.ref}`,
    time: `After ${formatStageTime(pr.mergedMs!)}`,
    detail: "Merged PR stays out of Merge → release",
    color: colors.statusWarning,
  });
  return rows.sort((a, b) => a.sortMs - b.sortMs || a.order - b.order);
}

type Lane = { key: string; label: string; color: string; segments: { startMs: number; endMs: number; color: string; dashed?: boolean }[]; emptyText?: string; text?: string; textColor?: string };

function TimelineChart({ ticket, colors, asOfMs }: { ticket: StageTicketView; colors: Colors; asOfMs: number }) {
  const { timelineMinMs: minMs, timelineMaxMs: maxMs } = ticket;
  const percent = (ms: number) => maxMs > minMs ? Math.max(0, Math.min(100, (100 * (ms - minMs)) / (maxMs - minMs))) : 0;
  const lanes: Lane[] = [];
  for (const stage of STAGE_KEYS) {
    const spans = ticket.stageSpans.filter((span) => span.stage === stage);
    lanes.push({
      key: `stage:${stage}`,
      label: STAGE_LABELS[stage],
      color: stageColor(colors, stage),
      segments: spans.map((span) => ({ startMs: span.startMs, endMs: span.endMs, color: stageColor(colors, stage) })),
      emptyText: `No recorded ${STAGE_LABELS[stage]}`,
    });
  }
  if (ticket.waits.length) lanes.push({
    key: "wait",
    label: "Wait",
    color: waitColor(colors),
    segments: ticket.waits.map((wait) => ({ startMs: wait.startMs, endMs: wait.endMs, color: waitColor(colors), dashed: true })),
  });
  for (const pr of ticket.prs) {
    const segments: Lane["segments"] = [];
    if (pr.mergedMs === null) segments.push({ startMs: pr.openedMs, endMs: Math.max(asOfMs, pr.openedMs), color: prColor(colors), dashed: true });
    else {
      segments.push({ startMs: pr.openedMs, endMs: pr.mergedMs, color: prColor(colors) });
      if (pr.release) segments.push({ startMs: pr.mergedMs, endMs: pr.release.verifiedAtMs, color: releaseColor(colors) });
    }
    lanes.push({ key: `pr:${pr.ref}`, label: `PR ${pr.refShort}`, color: prColor(colors), segments });
  }
  const releaseText = ticket.releases.length
    ? ticket.releases.map((release) => `✓ ${release.tag} verified · ${formatStageTime(release.verifiedAtMs)}`).join(" · ")
    : ticket.missingReleases.length
      ? "⚠ No verified release evidence"
      : ticket.unmergedPrs.length
        ? "No merge or release evidence yet"
        : "No release recorded";
  lanes.push({
    key: "release",
    label: "Release",
    color: ticket.releases.length ? releaseColor(colors) : colors.statusWarning,
    segments: [],
    text: releaseText,
    textColor: ticket.releases.length ? colors.foreground : colors.foregroundMuted,
  });
  return <View testID="stage-timeline-chart" style={{ gap: 4 }}>
    {lanes.map((lane) => <View key={lane.key} style={{ flexDirection: "row", alignItems: "center", gap: 8, minHeight: 18 }}>
      <View style={{ width: 108, flexShrink: 0, flexDirection: "row", alignItems: "center", gap: 4 }}>
        <View style={{ width: 8, height: 8, borderRadius: 2, backgroundColor: lane.color, flexShrink: 0 }} />
        <Text numberOfLines={1} style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16, flexShrink: 1 }}>{lane.label}</Text>
      </View>
      <View style={{ flex: 1, minWidth: 0, height: 18, borderRadius: 4, backgroundColor: colors.surface2, overflow: "hidden", justifyContent: "center" }}>
        {lane.text ? <Text numberOfLines={2} style={{ color: lane.textColor ?? colors.foregroundMuted, fontSize: 12, lineHeight: 16, paddingHorizontal: 6 }}>{lane.text}</Text>
          : lane.segments.length ? lane.segments.map((segment, index) => {
            const left = percent(segment.startMs), width = Math.max(0.8, percent(segment.endMs) - left);
            return <View key={index} style={{ position: "absolute", left: `${left}%`, width: `${Math.min(width, 100 - left)}%`, top: 3, bottom: 3, borderRadius: 3, backgroundColor: segment.dashed ? "transparent" : segment.color, borderWidth: segment.dashed ? 1 : 0, borderStyle: segment.dashed ? "dashed" : undefined, borderColor: segment.color }} />;
          }) : <Text numberOfLines={1} style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16, paddingHorizontal: 6 }}>{lane.emptyText ?? "None recorded"}</Text>}
      </View>
    </View>)}
    <View style={{ flexDirection: "row", gap: 8, marginTop: 1 }}>
      <View style={{ width: 108, flexShrink: 0 }} />
      <View style={{ flex: 1, minWidth: 0, flexDirection: "row", justifyContent: "space-between", gap: 8 }}>
        <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16, fontVariant: ["tabular-nums"] }}>{formatStageShortTime(minMs)}</Text>
        <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16, fontVariant: ["tabular-nums"] }}>{formatStageShortTime(maxMs)}</Text>
      </View>
    </View>
  </View>;
}

function TicketTimeline({ ticket, colors, compact, asOfMs, onClose }: { ticket: StageTicketView; colors: Colors; compact: boolean; asOfMs: number; onClose: () => void }) {
  const events = buildEvents(ticket, colors, asOfMs);
  const signals: Signal[] = [];
  for (const overlap of ticket.overlaps) signals.push({
    key: `overlap:${overlap.aId}:${overlap.bId}`,
    title: `Overlap ${formatStageMinutes(overlap.minutes)} · ${overlap.aLabel} ↔ ${overlap.bLabel}`,
    detail: `${formatStageRange(overlap.startMs, overlap.endMs)} · shown, not added`,
    color: overlapColor(colors),
  });
  for (const wait of ticket.waits) signals.push({
    key: `wait:${wait.startMs}`,
    title: `Wait ${formatStageMinutes(wait.minutes)} · between QA rounds`,
    detail: `${formatStageRange(wait.startMs, wait.endMs)} · ${wait.activeMinutes > 0 ? `includes ${formatStageMinutes(wait.activeMinutes)} of active work` : "no recorded active work"}`,
    color: waitColor(colors),
  });
  for (const pr of ticket.missingReleases) signals.push({
    key: `missing-release:${pr.ref}`,
    title: `No verified release evidence · ${pr.ref}`,
    detail: `Merged ${formatStageTime(pr.mergedMs!)} · out of Merge → release`,
    color: colors.statusWarning,
  });
  for (const pr of ticket.unmergedPrs) signals.push({
    key: `unmerged:${pr.ref}`,
    title: `No merge or release evidence yet · ${pr.ref}`,
    detail: `Opened ${formatStageTime(pr.openedMs)} · as of ${formatStageTime(asOfMs)}`,
    color: colors.statusWarning,
  });
  for (const release of ticket.releases) signals.push({
    key: `release:${release.tag}:${release.verifiedAtMs}`,
    title: `Verified release ${release.tag}`,
    detail: `${formatStageTime(release.verifiedAtMs)} · ${release.prRefs.join(", ")} · ${release.evidence}`,
    color: releaseColor(colors),
  });
  return <View testID={`stage-timeline-${ticket.key}`} style={{ marginTop: 6, marginBottom: 6, padding: compact ? 10 : 12, borderWidth: 1, borderColor: colors.border, borderRadius: 10, backgroundColor: colors.surface0, gap: 8 }}>
    <View style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
      <View style={{ flex: 1, minWidth: 140, gap: 1 }}>
        <Text accessibilityRole="header" style={{ color: colors.foreground, fontSize: 13, lineHeight: 18, fontWeight: "700" }}>{`${ticket.key} · ${ticket.summary}`}</Text>
        <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{`${ticket.wsLabel}${ticket.epic ? ` · ${ticket.epic}` : " · No epic"} · UTC`}</Text>
        {ticket.chips.length ? <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{ticket.chips.join(" · ")}</Text> : null}
      </View>
      <Pressable testID={`timeline-close-${ticket.key}`} accessibilityRole="button" accessibilityLabel={`Close timeline for ${ticket.key}`} onPress={onClose} style={({ pressed }: { pressed: boolean }) => ({ minHeight: CONTROL_HEIGHT, minWidth: CONTROL_HEIGHT, paddingHorizontal: 10, justifyContent: "center", borderRadius: 6, borderWidth: 1, borderColor: colors.border, backgroundColor: pressed ? colors.surface2 : colors.surface1 })}><Text style={{ color: colors.foreground, fontSize: 12, lineHeight: 16 }}>Close</Text></Pressable>
    </View>

    {!compact ? <TimelineChart ticket={ticket} colors={colors} asOfMs={asOfMs} /> : null}

    {signals.length ? <View testID="stage-signals" style={{ gap: 4 }}>
      {signals.map((signal) => <View key={signal.key} style={{ flexDirection: "row", gap: 6 }}>
        <View style={{ width: 3, borderRadius: 2, backgroundColor: signal.color, marginTop: 2 }} />
        <View style={{ flex: 1, minWidth: 0, gap: 1 }}>
          <Text selectable style={{ color: colors.foreground, fontSize: 12, lineHeight: 16, fontWeight: "600" }}>{signal.title}</Text>
          <Text selectable style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16, fontVariant: ["tabular-nums"] }}>{signal.detail}</Text>
        </View>
      </View>)}
    </View> : null}

    <View testID="stage-event-list" style={{ gap: 0 }}>
      <View style={{ flexDirection: "row", justifyContent: "space-between", alignItems: "baseline", gap: 8, marginBottom: 2 }}>
        <Text accessibilityRole="header" style={{ color: colors.foreground, fontSize: 12, lineHeight: 16, fontWeight: "700" }}>Timeline</Text>
        <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>UTC</Text>
      </View>
      {events.map((event) => <View key={event.key} style={{ flexDirection: "row", gap: 8, paddingVertical: 5, borderTopWidth: 1, borderColor: colors.border }}>
        <View style={{ width: 3, borderRadius: 2, backgroundColor: event.color, marginTop: 2 }} />
        <View style={{ flex: 1, minWidth: 0, gap: 1 }}>
          <Text selectable style={{ color: colors.foreground, fontSize: 12, lineHeight: 16, fontWeight: "600" }}>{event.title}</Text>
          <Text selectable style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16, fontVariant: ["tabular-nums"] }}>{event.detail ? `${event.time} · ${event.detail}` : event.time}</Text>
        </View>
      </View>)}
    </View>
  </View>;
}

export function TicketTimelineDisclosure({ ticket, colors, compact, asOfMs, testID }: {
  ticket: StageTicketView; colors: Colors; compact: boolean; asOfMs: number; testID?: string;
}) {
  const [open, setOpen] = useState(false), toggle = useRef<View | null>(null);
  const close = () => { setOpen(false); focusControl(toggle.current); };
  return <View style={{ marginTop: 2 }}>
    <QuietButton buttonRef={toggle} testID={testID ?? `ticket-timeline-toggle-${ticket.key}`} label="Ticket timeline" openLabel="Hide ticket timeline" open={open} onPress={() => setOpen(!open)}
      accessibilityLabel={`${open ? "Hide" : "Show"} ticket timeline for ${ticket.key}: QA, PRs, release and missing records`} colors={colors} compact={compact} />
    {open ? <TicketTimeline ticket={ticket} colors={colors} compact={compact} asOfMs={asOfMs} onClose={close} /> : null}
  </View>;
}

type RoleTimeLineProps = {
  testID: string;
  label: string;
  breakdown: RoleTimeBreakdown;
  roleOrder: readonly string[];
  roleLabels?: Readonly<Record<string, string>>;
  scaleMaxSeconds: number;
  colors: Colors;
  compact: boolean;
};

export function RoleTimeLine({ testID, label, breakdown, roleOrder, roleLabels, scaleMaxSeconds, colors, compact }: RoleTimeLineProps) {
  const [open, setOpen] = useState(false);
  const labels = roleLabels ?? {};
  const roles = roleTimeOrder([...roleOrder, ...Object.keys(breakdown.roleSeconds)]);
  const present = roles.filter((role) => (roleSecondsOf(breakdown.roleSeconds, role) ?? 0) > 0);
  const total = breakdown.totalSeconds;
  const fillPercent = scaleMaxSeconds > 0 ? Math.max(0, Math.min(100, (100 * total) / scaleMaxSeconds)) : 0;
  const roleText = present.length ? present.map((role) => `${roleTimeLabel(role, labels)} ${formatRoleSeconds(roleSecondsOf(breakdown.roleSeconds, role))}`).join(", ") : "No recorded role time in this period";
  const missingInRow = roles.some((role) => roleSecondsOf(breakdown.roleSeconds, role) === undefined) && total > 0;
  return <View style={{ gap: 4 }}>
    <Pressable testID={testID} accessibilityRole="button" accessibilityLabel={`${label} role time ${roleTimeDuration(total)}. ${roleText}. ${open ? "Hide" : "Show"} role detail`} accessibilityHint="Shows this row's role durations and share" accessibilityState={{ expanded: open }} aria-expanded={open} onPress={() => setOpen((value) => !value)}
      style={({ pressed, focused }: { pressed: boolean; focused?: boolean }) => ({
        minHeight: compact ? CONTROL_HEIGHT + 4 : CONTROL_HEIGHT,
        gap: 4,
        paddingVertical: 3,
        paddingHorizontal: 2,
        justifyContent: "center",
        borderRadius: 6,
        borderWidth: 1,
        borderColor: focused ? textPrimary(colors) : "transparent",
        backgroundColor: pressed ? colors.surface2 : "transparent",
      })}>
      <View style={{ height: 6, borderRadius: 3, backgroundColor: colors.surface2, overflow: "hidden" }}>
        {total > 0 && fillPercent > 0 ? <View style={{ width: `${fillPercent}%`, minWidth: 3, height: "100%", flexDirection: "row", borderRadius: 3, overflow: "hidden" }}>
          {present.map((role) => {
            const seconds = roleSecondsOf(breakdown.roleSeconds, role) ?? 0;
            return <View key={role} style={{ width: `${(100 * seconds) / total}%`, minWidth: 2, height: "100%", backgroundColor: roleTimeColor(colors, role) }} />;
          })}
        </View> : null}
      </View>
      <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "flex-end", gap: 2 }}>
        <Text style={{ color: textPrimary(colors), fontSize: 12, lineHeight: 16, fontWeight: "500" }}>{open ? "Hide role detail" : "Role detail"}</Text>
        <DisclosureChevron open={open} colors={colors} size={12} />
      </View>
    </Pressable>
    {open ? <View testID={`${testID}-detail`} style={{ padding: 10, borderRadius: 8, backgroundColor: colors.surface2, gap: 4 }}>
      <View style={{ flexDirection: "row", justifyContent: "space-between", alignItems: "baseline", gap: 8 }}>
        <Text style={{ color: colors.foreground, fontSize: 12, lineHeight: 16, fontWeight: "600" }}>{total > 0 ? "Named durations and share" : "Role detail"}</Text>
        <Text selectable style={{ color: total > 0 ? colors.foreground : colors.foregroundMuted, fontSize: 12, lineHeight: 16, fontWeight: "600", fontVariant: ["tabular-nums"] }}>{roleTimeDuration(total)}</Text>
      </View>
      {total > 0 ? <>
        <View style={{ flexDirection: compact ? "column" : "row", flexWrap: compact ? "nowrap" : "wrap", rowGap: 4, columnGap: compact ? 0 : 16 }}>
          {roles.map((role) => {
            const seconds = roleSecondsOf(breakdown.roleSeconds, role);
            const hasTime = seconds !== undefined && seconds > 0;
            return <View key={role} testID={`${testID}-detail-${role}`} style={{ flexDirection: "row", alignItems: "center", gap: 6, width: compact ? "100%" : "48%" }}>
              <View style={{ width: 8, height: 8, borderRadius: 2, backgroundColor: hasTime ? roleTimeColor(colors, role) : "transparent", borderWidth: hasTime ? 0 : 1, borderColor: colors.border, flexShrink: 0 }} />
              <Text style={{ color: hasTime ? colors.foreground : colors.foregroundMuted, fontSize: 12, lineHeight: 16, flex: 1, minWidth: 0 }}>{roleTimeLabel(role, labels)}</Text>
              <Text selectable style={{ color: hasTime ? colors.foreground : colors.foregroundMuted, fontSize: 12, lineHeight: 16, fontWeight: hasTime ? "600" : "400", textAlign: "right", minWidth: 62, fontVariant: ["tabular-nums"] }}>{hasTime ? formatRoleSeconds(seconds) : "—"}</Text>
              <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16, textAlign: "right", minWidth: 36, fontVariant: ["tabular-nums"] }}>{hasTime ? formatRoleShare(seconds, total) : "—"}</Text>
            </View>;
          })}
        </View>
        {missingInRow ? <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>— means no recorded role time in this period.</Text> : null}
      </> : <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>No recorded role time in this period.</Text>}
      {breakdown.epicOnlySeconds > 0 ? <Text selectable style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{`Epic-only ${Object.keys(breakdown.epicOnlyRoles).length ? Object.entries(breakdown.epicOnlyRoles).map(([role, seconds]) => `${roleTimeLabel(role, labels)} ${formatRoleSeconds(seconds)}`).join(" · ") : formatRoleSeconds(breakdown.epicOnlySeconds)} stays at epic level.`}</Text> : null}
      {breakdown.unattributedSeconds > 0 ? <Text selectable style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{`Unattributed: ${Object.entries(breakdown.unattributedRoles).map(([role, seconds]) => `${roleTimeLabel(role, labels)} ${formatRoleSeconds(seconds)}`).join(" · ")}.`}</Text> : null}
    </View> : null}
  </View>;
}

export function RoleTimeLegend({ breakdown, roleOrder, roleLabels, colors }: { breakdown: RoleTimeBreakdown; roleOrder: readonly string[]; roleLabels?: Readonly<Record<string, string>>; colors: Colors }) {
  const labels = roleLabels ?? {};
  const roles = roleTimeOrder([...roleOrder, ...Object.keys(breakdown.roleSeconds)]).filter((role) => (roleSecondsOf(breakdown.roleSeconds, role) ?? 0) > 0);
  if (!roles.length) return null;
  return <View testID="role-time-legend" style={{ flexDirection: "row", flexWrap: "wrap", columnGap: 12, rowGap: 4 }}>
    {roles.map((role) => <View key={role} testID={`role-time-legend-${role}`} style={{ flexDirection: "row", alignItems: "center", gap: 4, maxWidth: "100%" }}>
      <View style={{ width: 8, height: 8, borderRadius: 2, backgroundColor: roleTimeColor(colors, role), flexShrink: 0 }} />
      <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{roleTimeLabel(role, labels)}</Text>
      <Text selectable style={{ color: colors.foreground, fontSize: 12, lineHeight: 16, fontWeight: "600", fontVariant: ["tabular-nums"] }}>{formatRoleSeconds(roleSecondsOf(breakdown.roleSeconds, role))}</Text>
    </View>)}
  </View>;
}

const liveDayLabel = (day: string): string => new Date(`${day}T12:00:00Z`).toLocaleDateString("en-GB", { day: "numeric", month: "short", year: "numeric", timeZone: "UTC" });
const liveRoleText = (roleSeconds: Record<string, number>, roleLabels?: Readonly<Record<string, string>>): string =>
  roleTimeOrder(Object.keys(roleSeconds)).filter((role) => (roleSecondsOf(roleSeconds, role) ?? 0) > 0).map((role) => `${roleTimeLabel(role, roleLabels)} ${formatRoleSeconds(roleSecondsOf(roleSeconds, role))}`).join(" · ");

/** Live ticket evidence: recorded daily role totals and verified PR timestamps, never inferred spans or releases. */
export function LiveTicketTimeline({ timeline, colors, compact, onClose, roleLabels }: { timeline: LiveTicketTimeline; colors: Colors; compact: boolean; onClose: () => void; roleLabels?: Readonly<Record<string, string>> }) {
  const roles = liveRoleText(timeline.roleSeconds, roleLabels);
  const missing: string[] = [];
  const addMissing = (text: string): void => { if (!missing.includes(text)) missing.push(text); };
  if (timeline.delivery.status === "unavailable") addMissing("Issue coverage is unknown; issue evidence is missing.");
  else {
    if (timeline.delivery.incomplete) addMissing("Delivery collection is incomplete or its observation time is unknown; PR evidence may be missing.");
    if (!timeline.delivery.issueFound) addMissing(`No delivery issue record found for ${timeline.key}; PRs match its exact issue key only.`);
    if (timeline.delivery.prsTruncated) addMissing(`Only the first ${timeline.delivery.prs.length} PRs for ${timeline.key} are shown; more exist in the delivery snapshot.`);
    if (timeline.delivery.prs.some((pr) => pr.openedAt === null || (pr.state === "merged" && pr.mergedAt === null))) addMissing("Some shown PRs lack a verified opened or merged timestamp; missing times are marked not verified.");
  }
  addMissing("No verified release timestamp is collected for live timelines; release time is not inferred.");
  addMissing("The ledger stores request times by the hour; these are daily activity totals, not exact spans or QA waits.");
  return <View testID={`live-ticket-timeline-${timeline.key}`} style={{ marginTop: 6, marginBottom: 6, padding: compact ? 10 : 12, borderWidth: 1, borderColor: colors.border, borderRadius: 10, backgroundColor: colors.surface0, gap: 8 }}>
    <View style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
      <View style={{ flex: 1, minWidth: 140, gap: 1 }}>
        <Text accessibilityRole="header" style={{ color: colors.foreground, fontSize: 13, lineHeight: 18, fontWeight: "700" }}>{`${timeline.key}${timeline.summary ? ` · ${timeline.summary}` : ""}`}</Text>
        <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{`${timeline.wsLabel || "No workstream"}${timeline.epic ? ` · ${timeline.epic}` : " · No epic"} · Oslo days · UTC PR times`}</Text>
      </View>
      <Pressable testID={`live-timeline-close-${timeline.key}`} accessibilityRole="button" accessibilityLabel={`Close timeline for ${timeline.key}`} onPress={onClose} style={({ pressed }: { pressed: boolean }) => ({ minHeight: CONTROL_HEIGHT, minWidth: CONTROL_HEIGHT, paddingHorizontal: 10, justifyContent: "center", borderRadius: 6, borderWidth: 1, borderColor: colors.border, backgroundColor: pressed ? colors.surface2 : colors.surface1 })}><Text style={{ color: colors.foreground, fontSize: 12, lineHeight: 16 }}>Close</Text></Pressable>
    </View>
    <View testID={`live-timeline-roles-${timeline.key}`} style={{ gap: 2 }}>
      <Text accessibilityRole="header" style={{ color: colors.foreground, fontSize: 12, lineHeight: 16, fontWeight: "700" }}>Recorded role time</Text>
      <Text selectable testID={`live-timeline-total-${timeline.key}`} style={{ color: timeline.totalSeconds > 0 ? colors.foreground : colors.foregroundMuted, fontSize: 12, lineHeight: 16, fontVariant: ["tabular-nums"] }}>{roles || "No recorded role time in this period."}</Text>
    </View>
    <View testID={`live-timeline-days-${timeline.key}`} style={{ gap: 2 }}>
      <Text accessibilityRole="header" style={{ color: colors.foreground, fontSize: 12, lineHeight: 16, fontWeight: "700" }}>Recorded activity by day</Text>
      {timeline.days.length ? timeline.days.map((day) => <View key={day.day} testID={`live-timeline-day-${day.day}`} style={{ paddingVertical: 4, borderTopWidth: 1, borderColor: colors.border, gap: 1 }}>
        <View style={{ flexDirection: "row", justifyContent: "space-between", alignItems: "baseline", gap: 8 }}>
          <Text style={{ color: colors.foreground, fontSize: 12, lineHeight: 16, fontWeight: "600" }}>{liveDayLabel(day.day)}</Text>
          <Text selectable style={{ color: colors.foreground, fontSize: 12, lineHeight: 16, fontWeight: "600", fontVariant: ["tabular-nums"] }}>{roleTimeDuration(day.totalSeconds)}</Text>
        </View>
        <Text selectable style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16, fontVariant: ["tabular-nums"] }}>{liveRoleText(day.roleSeconds, roleLabels) || "No recorded role time in this period."}</Text>
      </View>) : <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>No recorded daily activity in this period.</Text>}
      {timeline.daysTruncated ? <Text selectable style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{`Showing the latest ${LIVE_TIMELINE_DAYS} active days; earlier days are omitted.`}</Text> : null}
    </View>
    <View testID={`live-timeline-prs-${timeline.key}`} style={{ gap: 2 }}>
      <Text accessibilityRole="header" style={{ color: colors.foreground, fontSize: 12, lineHeight: 16, fontWeight: "700" }}>Pull requests</Text>
      {timeline.delivery.status === "available" && timeline.delivery.prs.length ? <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>Opened to merge is elapsed clock time between verified PR timestamps, not recorded active role time.</Text> : null}
      {timeline.delivery.status === "available" && timeline.delivery.asOf ? <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{`Delivery snapshot as of ${formatStageTime(Date.parse(timeline.delivery.asOf))}.`}</Text> : null}
      {timeline.delivery.prs.map((pr) => {
        const opened = pr.openedAt ? formatStageTime(Date.parse(pr.openedAt)) : "time missing (not verified)";
        const merge = pr.state === "merged"
          ? pr.mergedAt ? `Merged ${formatStageTime(Date.parse(pr.mergedAt))}` : "Merged state, merge time missing (not verified)"
          : `State ${pr.state || "unknown"} (merge not verified)`;
        const durationSeconds = livePrOpenToMergeSeconds(pr);
        const duration = durationSeconds === null ? "" : ` · Opened to merge · ${formatElapsedSeconds(durationSeconds)}`;
        return <View key={pr.ref} testID={`live-timeline-pr-${pr.ref}`} style={{ paddingVertical: 4, borderTopWidth: 1, borderColor: colors.border, gap: 1 }}>
          <Text selectable style={{ color: colors.foreground, fontSize: 12, lineHeight: 16, fontWeight: "600" }}>{`PR ${pr.ref}${pr.title ? ` · ${pr.title}` : ""}`}</Text>
          <Text selectable style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16, fontVariant: ["tabular-nums"] }}>{`Opened ${opened} · ${merge}${duration}`}</Text>
        </View>;
      })}
      {timeline.delivery.status === "available" && !timeline.delivery.prs.length ? <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{`No PR evidence for ${timeline.key} in the delivery snapshot.`}</Text> : null}
      {timeline.delivery.status === "unavailable" ? <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>Delivery metadata unavailable; PR timestamps are missing.</Text> : null}
    </View>
    <View testID={`live-timeline-missing-${timeline.key}`} style={{ gap: 2 }}>
      <Text accessibilityRole="header" style={{ color: colors.foreground, fontSize: 12, lineHeight: 16, fontWeight: "700" }}>Missing evidence</Text>
      {missing.map((text) => <Text key={text} selectable style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{`• ${text}`}</Text>)}
    </View>
  </View>;
}

export function LiveTicketTimelineDisclosure({ timeline, colors, compact, testID, roleLabels }: {
  timeline: LiveTicketTimeline; colors: Colors; compact: boolean; testID?: string; roleLabels?: Readonly<Record<string, string>>;
}) {
  const [open, setOpen] = useState(false), toggle = useRef<View | null>(null);
  const close = () => { setOpen(false); focusControl(toggle.current); };
  return <View style={{ marginTop: 2 }}>
    <QuietButton buttonRef={toggle} testID={testID ?? `ticket-timeline-toggle-${timeline.key}`} label="Ticket timeline" openLabel="Hide ticket timeline" open={open} onPress={() => setOpen(!open)}
      accessibilityLabel={`${open ? "Hide" : "Show"} ticket timeline for ${timeline.key}: recorded daily activity, PR timestamps and missing evidence`} colors={colors} compact={compact} />
    {open ? <LiveTicketTimeline timeline={timeline} colors={colors} compact={compact} onClose={close} roleLabels={roleLabels} /> : null}
  </View>;
}

function missingRecordLines(summary: StageSummary): string[] {
  return summary.tickets.flatMap((ticket) => {
    const items: string[] = [];
    for (const stage of STAGE_KEYS) if (ticket.stageMinutes[stage] === null) items.push(`no ${STAGE_LABELS[stage]}`);
    for (const pr of ticket.missingReleases) items.push(`${pr.ref} merged without release record`);
    for (const pr of ticket.unmergedPrs) items.push(`${pr.ref} not merged`);
    return items.length ? [`${ticket.key} ${items.join(", ")}`] : [];
  });
}

export function RoleTimeScope({ summary, stageSummary, liveTimeline, scopeName, ticketKey, colors, compact }: {
  summary: RoleTimeSummary;
  stageSummary?: StageSummary | null;
  liveTimeline?: LiveTicketTimeline | null;
  scopeName: string;
  ticketKey: string | null;
  colors: Colors;
  compact: boolean;
}) {
  const [coverageOpen, setCoverageOpen] = useState(false);
  const [openTicketKey, setOpenTicketKey] = useState<string | null>(null);
  const selectedTimelineToggle = useRef<View | null>(null);
  const selectedTicket = stageSummary && ticketKey ? stageSummary.tickets.find((ticket) => ticket.key === ticketKey) : undefined;
  const liveSelected = !stageSummary && liveTimeline && ticketKey && liveTimeline.key === ticketKey ? liveTimeline : undefined;
  const selectedKey = selectedTicket?.key ?? liveSelected?.key ?? null;
  const ticketOpen = Boolean(selectedKey && openTicketKey === selectedKey);
  const closeSelectedTimeline = () => { setOpenTicketKey(null); focusControl(selectedTimelineToggle.current); };
  const coverage = stageSummary?.coverage;
  const missingRecords = stageSummary ? missingRecordLines(stageSummary) : [];
  const ticketCounts = coverage ? `${coverage.lsa}/${coverage.tickets}, Implementation ${coverage.implementation}/${coverage.tickets}, QA ${coverage.qa}/${coverage.tickets}` : "";
  const prCounts = coverage ? `${coverage.mergedPrs} merged, ${coverage.verifiedReleasePrs} verified release${coverage.mergedWithoutRelease ? `, ${coverage.mergedWithoutRelease} merged without release record` : ""}${coverage.unmergedPrs ? `, ${coverage.unmergedPrs} not merged` : ""}` : "";
  return <View testID="role-time-scope" style={{ gap: 4, paddingBottom: 10, borderBottomWidth: 1, borderColor: colors.border }}>
    <View style={{ flexDirection: "row", alignItems: "baseline", justifyContent: "space-between", gap: 8 }}>
      <View style={{ flex: 1, minWidth: 0 }}>
        <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16, fontWeight: "600", letterSpacing: 0.3, textTransform: "uppercase" }}>Role time</Text>
        <Text accessibilityRole="header" style={{ color: colors.foreground, fontSize: 14, lineHeight: 20, fontWeight: "600" }}>{scopeName}</Text>
      </View>
      <Text selectable testID="role-time-scope-duration" style={{ color: summary.scope.totalSeconds > 0 ? colors.foreground : colors.foregroundMuted, fontSize: 16, lineHeight: 22, fontWeight: "600", textAlign: "right", fontVariant: ["tabular-nums"] }}>{roleTimeDuration(summary.scope.totalSeconds)}</Text>
    </View>
    <RoleTimeLine testID="role-time-scope-line" label={scopeName} breakdown={summary.scope} roleOrder={summary.roleOrder} roleLabels={summary.roleLabels} scaleMaxSeconds={summary.scaleMaxSeconds} colors={colors} compact={compact} />
    <RoleTimeLegend breakdown={summary.scope} roleOrder={summary.roleOrder} roleLabels={summary.roleLabels} colors={colors} />
    {(summary.roleOverflow ?? 0) > 0 ? <Text testID="role-time-overflow" style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{`Per-role detail is unavailable for ${summary.roleOverflow} more ${summary.roleOverflow === 1 ? "role" : "roles"} beyond the ${ROLE_TIME_DETAIL_LIMIT - 1} shown; ${summary.roleOverflow === 1 ? "it is" : "they are"} grouped under "Other roles (${summary.roleOverflow})" with exact totals.`}</Text> : null}
    <View style={{ flexDirection: "row", flexWrap: "wrap", columnGap: 10, rowGap: 0, alignItems: "center" }}>
      <QuietButton testID="stage-coverage-toggle" label="Coverage & method" openLabel="Hide coverage & method" open={coverageOpen} onPress={() => setCoverageOpen(!coverageOpen)} accessibilityLabel="Coverage, method and missing records" colors={colors} compact={compact} />
      {selectedKey ? <QuietButton buttonRef={selectedTimelineToggle} testID={`ticket-scope-timeline-toggle-${selectedKey}`} label="Ticket timeline" openLabel="Hide ticket timeline" open={ticketOpen} onPress={() => setOpenTicketKey((current) => current === selectedKey ? null : selectedKey)} accessibilityLabel={stageSummary ? `${ticketOpen ? "Hide" : "Show"} ticket timeline for ${selectedKey}: QA, PRs, release and missing records` : `${ticketOpen ? "Hide" : "Show"} ticket timeline for ${selectedKey}: recorded daily activity, PR timestamps and missing evidence`} colors={colors} compact={compact} /> : null}
    </View>
    {!stageSummary && ticketKey && !liveSelected ? <Text testID={`ticket-timeline-missing-${ticketKey}`} style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{`Ticket timeline evidence is unavailable for ${ticketKey}; role time above remains the recorded ledger total.`}</Text> : null}
    {liveSelected && liveSelected.delivery.status === "unavailable" ? <Text testID={`ticket-timeline-missing-evidence-${liveSelected.key}`} style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>Delivery metadata is unavailable; PR timestamps and release evidence are missing.</Text> : null}
    {liveSelected && liveSelected.delivery.status === "available" && liveSelected.delivery.incomplete ? <Text testID={`ticket-timeline-partial-evidence-${liveSelected.key}`} style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>Delivery collection is incomplete or its observation time is unknown; PR evidence may be missing.</Text> : null}
    {coverageOpen ? <View testID="stage-coverage-panel" style={{ padding: 10, borderRadius: 8, backgroundColor: colors.surface2, gap: 4 }}>
      {stageSummary && coverage ? <>
        <Text selectable style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{`Role time uses the recorded active seconds of each role, the same seconds as Agent hours. Bars share one scale: 0–${formatRoleSeconds(summary.scaleMaxSeconds)}. PR review is recorded review effort, separate from PR opened → merge and merge → release elapsed time; no release labour is invented.`}</Text>
        <Text selectable style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>Epic-only LSA stays at epic level and is never added to ticket rows. Time with no workstream or ticket stays in its own row. — marks a role with no recorded time in this period.</Text>
        {coverage.tickets ? <Text selectable style={{ color: colors.foreground, fontSize: 12, lineHeight: 16 }}>{`Coverage · ${coverage.tickets} ${coverage.tickets === 1 ? "ticket" : "tickets"} (${ticketCounts}) · ${coverage.prs} ${coverage.prs === 1 ? "PR" : "PRs"} (${prCounts}).`}</Text> : null}
        {missingRecords.length ? <Text selectable style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{`Missing records: ${missingRecords.join(" · ")}.`}</Text> : null}
        {stageSummary.epicOnlyLsa.length ? <Text selectable style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{`Epic-only LSA stays separate and never enters ticket stages: ${stageSummary.epicOnlyLsa.map((row) => `${row.epic} ${formatStageMinutes(row.minutes)}`).join(", ")}.`}</Text> : null}
      </> : <>
        <Text selectable style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{`Role time uses recorded active seconds from the usage ledger, the same seconds as Agent hours. Bars share one scale: 0–${formatRoleSeconds(summary.scaleMaxSeconds)}. The ledger stores request times by the hour; daily activity totals are shown without inferring exact work spans, QA waits or release timestamps.`}</Text>
        <Text selectable style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>Epic-only LSA stays at epic level and is never added to ticket rows. Time with no workstream or ticket stays in its own row. — marks a role with no recorded time in this period.</Text>
        <Text selectable style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>No verified release timestamp is collected for live timelines; release time is not inferred.</Text>
      </>}
    </View> : null}
    {selectedTicket && ticketOpen && stageSummary ? <TicketTimeline ticket={selectedTicket} colors={colors} compact={compact} asOfMs={stageSummary.asOfMs} onClose={closeSelectedTimeline} /> : null}
    {liveSelected && ticketOpen ? <LiveTicketTimeline timeline={liveSelected} colors={colors} compact={compact} onClose={closeSelectedTimeline} roleLabels={summary.roleLabels} /> : null}
  </View>;
}

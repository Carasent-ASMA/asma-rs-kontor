import { useMemo, type ReactNode } from "react";
import { PanResponder, Pressable, Text, View } from "react-native";
import { Icon } from "@getpaseo/plugin/client/react-native";
import { aggregateState, leadingStates, ROLE_ROOT_KEY, STATE_LABELS, type OrganizationAggregate, type OrganizationGroup, type OrganizationGroupKind, type OrganizationRow, type OrganizationState } from "./session-organization";
import { SessionStateMarker } from "./session-state-marker";
import { CONTROL_HEIGHT, type Colors } from "./page-controls";
import { organizationIcon } from "./desk-icon";
import { useControlHelp } from "./control-help";
export { KIND_ICONS } from "./desk-icon";

/** Display glossary for repeated workspace-name prefixes; grouping by prefix establishes no authority. */
export const WORKSPACE_KINDS: Readonly<Record<string, string>> = {
  RSW: "Review workspace", TSW: "Task workspace", ASW: "Advisory workspace", CSW: "Committee workspace",
  ESW: "Epic workspace", ECP: "Legacy epic coordination", DESK: "Durable desk",
};
export const KIND_NAMES: Readonly<Record<OrganizationGroupKind, string>> = {
  workstream: "Workstream", epic: "Epic", "workspace-kind": "Workspace kind", workspace: "Workspace", project: "Native project", role: "Role", flat: "Sessions",
};

import { selectedBorder } from "./session-status-ink";
export { stateColor } from "./session-status-ink";

/** Ratios count displayed states; native lifecycle and attention can overlap those states. */
export function groupStateSummary(aggregate: OrganizationAggregate): string {
  const unit = aggregate.total === 1 ? "session" : "sessions";
  return leadingStates(aggregate, Infinity).map(({ state, count }) => `${STATE_LABELS[state]}: ${count} of ${aggregate.total} ${unit}`).join(". ") || "No sessions";
}

export function groupStateScopeHelp(contextual: boolean): string {
  if (contextual) return "The denominator counts every descendant session in the retained surrounding context, including collapsed branches. Show in tree can include sessions outside the results' search, task or explicit state filter. Project, desk, workstream, epic and assignment scopes still apply; Current still applies when selected. Back to results returns to matching sessions.";
  return "The denominator counts descendant sessions matching the current search and filters, including collapsed branches.";
}

/** How a group's state counts are taken: the row's accessible hint and the Sessions Legend both read it. */
export const DISPLAYED_STATE_HELP = "Each session has one displayed state, in priority order: Needs input, Error, Running, Attention, Starting, Idle, Closed. Native lifecycle and attention signals can overlap; for example a running session that needs input is counted as Needs input here. These are displayed-state counts, not counts of every attention signal.";

export function groupStateHelp(aggregate: OrganizationAggregate, contextual = false): string {
  return `${groupStateSummary(aggregate)}. ${groupStateScopeHelp(contextual)} ${DISPLAYED_STATE_HELP} ${nativeCounts(aggregate)}`;
}

/** One primary state and its share, at every depth and width; the row owns focus and full help. */
export function StateBadge({ state, aggregate, colors, compact, stale, showLastKnown = true }: { state: OrganizationState | null; aggregate: OrganizationAggregate; colors: Colors; compact: boolean; stale?: boolean; showLastKnown?: boolean }) {
  // R1: the caller passes the same not-live condition its session rows gate on, so on the sessions
  // screen this label matches the muting; the start-switch tree passes nothing and mutes through
  // the surrounding context instead (drawing no label of its own).
  if (state === null) return <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16, opacity: 0.75 }}>No sessions</Text>;
  const count = leadingStates(aggregate, 1)[0]!.count;
  return <View testID="organization-state-counts" style={{ alignItems: "flex-end", flexShrink: 0 }}>
    {stale && showLastKnown ? <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>Last known</Text> : null}
    <Text style={{ color: colors.foreground, fontSize: 12, lineHeight: 16, fontWeight: "600", fontVariant: ["tabular-nums"] }}>{`${aggregate.total} session${aggregate.total === 1 ? "" : "s"}`}</Text>
    <View style={{ flexDirection: "row", alignItems: "center", gap: 4 }}>
      <SessionStateMarker state={state} colors={colors} stale={stale} />
      <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16, fontVariant: ["tabular-nums"] }}>{`${STATE_LABELS[state]} ${count}`}</Text>
    </View>
  </View>;
}

export function indentOf(depth: number, compact: boolean): number { return depth * (compact ? 14 : 18); }

/** One guide per ancestor level; adjacent rows join them into continuous lines. */
function Guides({ depth, compact, colors }: { depth: number; compact: boolean; colors: Colors }) {
  const step = compact ? 14 : 18;
  return <>{Array.from({ length: depth }, (_, level) => <View key={level} pointerEvents="none" style={{ position: "absolute", top: 0, bottom: 0, left: level * step + step / 2, width: 1, backgroundColor: colors.border }} />)}</>;
}

export function groupCount(group: OrganizationGroup): string {
  return group.unitVisible === group.unitTotal ? `${group.unitTotal}` : `${group.unitVisible} of ${group.unitTotal}`;
}

function nativeCounts(aggregate: OrganizationAggregate): string {
  const native = aggregate.native;
  return `Native counts: ${native.initializing} initializing, ${native.idle} idle, ${native.running} running, ${native.error} error${native.error === 1 ? "" : "s"}, ${native.closed} closed.`;
}

export function groupDisplayLabel(group: OrganizationGroup): string {
  return group.kind === "workspace" && group.parentKey?.includes("/kind:") ? group.label.slice(group.label.indexOf("•") + 1).trim() : group.label;
}

export function OrganizationRowView({ row, colors, compact, children, details, lifecycleAction, disabled, arranging, selected, favorite, stale, showLastKnown = true, contextual = false, actions, onFavorite, onOpenReference, onToggle, onMove, onSelect }: {
  row: OrganizationRow; colors: Colors; compact: boolean; children?: ReactNode;
  /** A session's own control beside its row button, never inside it. */
  details?: ReactNode;
  lifecycleAction?: ReactNode;
  /** Saved-preference writes are unavailable; disclosure still works. */
  disabled: boolean;
  arranging: boolean; selected: boolean; favorite: boolean;
  /** The sessions were not read live; a Role header calls its states last known. Callers pass their
   * not-live condition — on the sessions screen the same state.live its session rows gate on (R1);
   * undefined defers to the surrounding SessionPulseContext liveness (start-switch mutes there). */
  stale?: boolean;
  /** Whether a stale group repeats "Last known"; common freshness may be stated once by the surface. */
  showLastKnown?: boolean;
  /** Show in tree retains surrounding sessions outside the result filters. */
  contextual?: boolean;
  /** Contextual destinations shown under an expanded group. */
  actions?: ReactNode;
  /** Absent hides the star, for a surface whose row menu owns favorites. */
  onFavorite?: () => void;
  /** Opens the session a Kontor-only lead reference points at; listing only when absent. */
  onOpenReference?: () => void;
  onToggle: () => void; onMove: (distance: number) => void; onSelect: () => void;
}) {
  // R1: callers pass their not-live condition — on the sessions screen the same state.live its rows
  // gate on; undefined defers to the surrounding SessionPulseContext liveness.
  // ASMA-8851-D1: hover shows the state counts only; the full explanation stays in the accessible hint and the Legend.
  const stalePrefix = stale && showLastKnown ? "Last known: " : "";
  const help = useControlHelp(row.kind === "group" ? `${stalePrefix}${groupStateSummary(row.group.aggregate)}` : "", undefined, { row: true });
  if (row.kind === "empty") {
    return <View style={{ minHeight: compact ? 36 : 30, justifyContent: "center", paddingLeft: indentOf(row.depth, compact) + 8 }}>
      <Guides depth={row.depth} compact={compact} colors={colors} />
      <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{row.note ?? (row.entity === "project" ? "No native workspaces in this desk" : "No non-archived sessions in this workspace")}</Text>
    </View>;
  }
  const label = row.kind === "group" ? groupDisplayLabel(row.group) : row.entry.title;
  const responder = useMemo(() => PanResponder.create({
    onStartShouldSetPanResponder: () => false,
    onMoveShouldSetPanResponder: (_, gesture) => arranging && !disabled && Math.abs(gesture.dy) > 8,
    onPanResponderRelease: (_, gesture) => { if (Math.abs(gesture.dy) >= CONTROL_HEIGHT / 2) onMove(Math.round(gesture.dy / CONTROL_HEIGHT)); },
    onPanResponderTerminationRequest: () => false,
  }), [arranging, disabled, onMove]);
  const indent = indentOf(row.depth, compact);
  const handle = arranging ? <View {...responder.panHandlers}>
    <Pressable accessibilityRole="adjustable" accessibilityLabel={`Reorder ${label}`} accessibilityHint="Select, then use Move up or Move down; drag vertically among siblings"
      accessibilityState={{ selected, disabled }} accessibilityActions={[{ name: "increment", label: "Move down" }, { name: "decrement", label: "Move up" }]}
      onAccessibilityAction={(event) => { if (disabled) return; if (event.nativeEvent.actionName === "increment") onMove(1); else if (event.nativeEvent.actionName === "decrement") onMove(-1); }}
      disabled={disabled} onPress={onSelect}
      style={{ width: CONTROL_HEIGHT, minHeight: CONTROL_HEIGHT, alignItems: "center", justifyContent: "center", borderRadius: 4, borderWidth: selected ? selectedBorder(colors) : 0, borderColor: colors.accent, backgroundColor: selected ? colors.surface2 : undefined, opacity: disabled ? 0.4 : 1 }}>
      <Text style={{ color: colors.foregroundMuted, fontSize: 17 }}>⠿</Text>
    </Pressable>
  </View> : null;
  if (row.kind === "session") {
    return <View style={{ flexDirection: "row", alignItems: "center", paddingLeft: indent }}>
      <Guides depth={row.depth} compact={compact} colors={colors} />
      {handle}
      <View style={{ flex: 1, minWidth: 0 }}>{children}</View>
      {details}
      {lifecycleAction}
      {onFavorite ? <Pressable accessibilityRole="button" accessibilityLabel={`${favorite ? "Unfavorite" : "Favorite"} ${label}`} accessibilityState={{ selected: favorite, disabled }} aria-pressed={favorite} disabled={disabled} onPress={onFavorite}
        style={{ width: CONTROL_HEIGHT, height: CONTROL_HEIGHT, alignItems: "center", justifyContent: "center", opacity: disabled ? 0.4 : 1 }}>
        <Text style={{ color: favorite ? colors.statusWarning : colors.foregroundMuted, fontSize: compact ? 18 : 16 }}>{favorite ? "★" : "☆"}</Text>
      </Pressable> : null}
    </View>;
  }
  if (row.kind === "reference") {
    const open = onOpenReference ?? onSelect;
    return <View style={{ flexDirection: "row", alignItems: "center", paddingLeft: indent }}>
      <Guides depth={row.depth} compact={compact} colors={colors} />
      <Pressable accessibilityRole="button" accessibilityLabel={`Reference to ${row.entry.title}, ${row.association}`}
        accessibilityHint="Opens the session whose one row sits under its own home"
        onPress={open}
        style={({ pressed, focused }: { pressed: boolean; focused?: boolean }) => ({ flex: 1, minWidth: 0, minHeight: CONTROL_HEIGHT, flexDirection: "row", alignItems: "center", gap: 6, paddingHorizontal: 8, borderRadius: 6,
          borderWidth: 1, borderColor: focused ? colors.foreground : "transparent", backgroundColor: pressed || focused ? colors.surface2 : undefined })}>
        <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>↗</Text>
        <Text numberOfLines={1} style={{ flex: 1, minWidth: 0, color: colors.foreground, fontSize: 12, lineHeight: 16 }}>{row.entry.title}</Text>
      </Pressable>
    </View>;
  }
  const group = row.group;
  const state = aggregateState(group.aggregate);
  const icon = organizationIcon(group);
  const meaning = group.kind === "workspace-kind" ? WORKSPACE_KINDS[group.label] : undefined;
  const top = row.depth === 0;
  const height = 44;
  const roleView = group.kind === "role" && group.parentKey === ROLE_ROOT_KEY;
  // A row without a known epic is not an epic, so its label alone names it.
  const name = (roleView && group.shortCode === null) || (group.kind === "epic" && group.epic === null) ? label : `${KIND_NAMES[group.kind]} ${label}`;
  const summary = `${stalePrefix}${groupStateSummary(group.aggregate)}`;
  // Session visibility is already the badge's primary count. Workspaces and the prefilter total are different facts.
  const secondaryCount = group.unit === "workspaces" ? `${groupCount(group)} workspace${group.unitTotal === 1 ? "" : "s"}`
    : group.unitVisible !== group.unitTotal ? `${group.unitTotal} sessions before filters` : null;
  const title = <Text numberOfLines={1} style={{ flexShrink: 1, color: colors.foreground, fontSize: top ? 13 : 12.5, fontWeight: "600", fontFamily: group.kind === "workspace-kind" || (group.kind === "role" && group.shortCode !== null) ? "monospace" : undefined }}>{label}</Text>;
  return <View style={{ paddingLeft: indent, borderTopWidth: top ? 1 : 0, borderColor: colors.border }}>
    <Guides depth={row.depth} compact={compact} colors={colors} />
    <View style={{ flexDirection: "row", alignItems: "center" }}>
      {handle}
      <Pressable {...help.bindings} accessibilityRole="button" accessibilityState={{ expanded: row.expanded }} aria-expanded={row.expanded}
        accessibilityLabel={`${name}${meaning ? ` (${meaning})` : ""}${group.detail ? `, ${group.detail}` : ""}, ${groupCount(group)} ${group.unitTotal === 1 ? group.unit.slice(0, -1) : group.unit}. ${summary}. ${nativeCounts(group.aggregate)}`}
        accessibilityHint={groupStateHelp(group.aggregate, contextual)}
        onPress={() => { help.dismiss(); onToggle(); }}
        style={({ pressed, hovered, focused }: { pressed: boolean; hovered?: boolean; focused?: boolean }) => ({ flex: 1, minWidth: 0, minHeight: height, flexDirection: "row", alignItems: "center", gap: compact ? 5 : 8, paddingHorizontal: 8, borderRadius: 6, borderWidth: 1, borderColor: focused ? colors.foreground : "transparent", backgroundColor: pressed || hovered || focused ? colors.surface2 : undefined })}>
        <Text style={{ width: 10, color: colors.foregroundMuted, fontSize: 13 }}>{row.expanded ? "⌄" : "›"}</Text>
        {icon ? <Icon name={icon} size={compact ? 14 : 16} color={colors.foregroundMuted} /> : null}
        <View style={{ flexShrink: 1, minWidth: 0, paddingVertical: 4 }}>
          {title}
          {/* A phone has no room beside the label, so the detail takes up to two lines under it. */}
          {group.detail ? <Text numberOfLines={compact ? 2 : 1} style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{group.detail}</Text> : null}
          {secondaryCount ? <Text testID="organization-unit-count" style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{secondaryCount}</Text> : null}
        </View>
        <View style={{ flex: 1 }} />
        <StateBadge state={state} aggregate={group.aggregate} colors={colors} compact={compact} stale={stale} showLastKnown={showLastKnown} />
      </Pressable>
    </View>
    {row.expanded && actions ? <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 6, paddingLeft: compact ? 22 : 34, paddingBottom: 6 }}>{actions}</View> : null}
  </View>;
}

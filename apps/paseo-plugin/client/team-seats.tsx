import { useState } from "react";
import { Pressable, Text, View, useWindowDimensions } from "react-native";
import { Icon } from "@getpaseo/plugin/client/react-native";
import { modelVendor, routeModel } from "../shared/model-vendor";
import type { Specialist, TeamRun } from "../shared/team-runs";
import { CONTROL_HEIGHT, type Colors } from "./page-controls";
import { SessionStatusIcon } from "./session-state-marker";
import { readableInk, sessionStatusInk, surfaceIsDark, textPrimary } from "./session-status-ink";
import { VendorMark, vendorName } from "./vendor-mark";

export const states = {
  needs: "Needs you", working: "Working", done: "Done", closed: "Closed", blocked: "Blocked",
  unknown: "Unknown", idle: "Idle", permission: "Permission",
};
type State = keyof typeof states;
const sidebar = { needs: "needs_input", permission: "needs_input", working: "running",
  closed: "closed", blocked: "error", idle: "idle" } as const;
const row = { flexDirection: "row", alignItems: "center", gap: 6 } as const;
const hit = { minHeight: Math.max(44, CONTROL_HEIGHT), minWidth: 44, justifyContent: "center" } as const;

export function tint(color: string, c: Colors) {
  return /^#[\da-f]{6}$/i.test(color) ? color + (surfaceIsDark(c) ? "19" : "12") : c.surface2;
}

function ink(state: State, c: Colors) {
  if (state === "done") return readableInk(c.statusSuccess, c);
  if (state === "unknown") return readableInk(c.foregroundMuted, c);
  return sessionStatusInk(sidebar[state], c);
}

function marker(state: State, c: Colors, size: number) {
  if (state === "done" || state === "unknown")
    return <Icon name={state === "done" ? "CircleCheck" : "CircleHelp"} color={ink(state, c)} size={size} />;
  return <SessionStatusIcon status={sidebar[state]} colors={c} size={size} />;
}

export function StateBadge({ state, colors: c }: { state: State; colors: Colors }) {
  const color = ink(state, c);
  // Reserve contrast for the translucent fill on top of the host surface.
  return <View style={{ ...row, gap: 5, borderRadius: 14, paddingHorizontal: 9, paddingVertical: 5, backgroundColor: tint(color, c) }}>
    {marker(state, c, 14)}
    <Text style={{ color: readableInk(color, c, 5.5), fontSize: 13, fontWeight: "600" }}>{states[state]}</Text>
  </View>;
}

const roles = new Map<string, [string, string, string, string]>([
  ["SWE", ["Software engineer", "CodeXml", "#9bbfff", "#235ab6"]],
  ["QA", ["Quality assurance", "FlaskConical", "#67d8d1", "#086c6b"]],
  ["AUD", ["Auditor", "Shield", "#c9b4ff", "#683bb3"]],
  ["SA", ["Architect", "Blocks", "#9bbfff", "#235ab6"]],
  ["LSA", ["LSA", "Compass", "#ffd18a", "#864900"]],
  ["UX", ["Designer", "PenTool", "#f5aad5", "#973669"]],
]);

type Props = {
  run: TeamRun; colors: Colors; pane: "list" | "roster"; busy: boolean; focused?: string;
  onFocusSeat(key?: string): void; onOpen(id: string): void;
};

function seatNames(run: TeamRun, slot: Specialist) {
  const peers = run.slots.filter(s => s.role === slot.role);
  const suffix = peers.length > 1 ? " " + (peers.indexOf(slot) + 1) : "";
  const title = (roles.get(slot.role)?.[0] ?? slot.role) + suffix;
  const label = slot.role + suffix;
  const placement = !slot.id.startsWith("native-") && slot.id.toLowerCase() !== slot.role.toLowerCase()
    ? slot.id.replace(/[-_]/g, " ") : null;
  const caption = slot.caption?.trim() || placement;
  return { title, label, caption: caption && ![title, label, slot.role, "Specialist"].includes(caption) ? caption : null };
}

const seatState = (run: TeamRun, slot: Specialist) => run.decision?.slot === slot.id ? "needs" : slot.state;

function SeatDetails({ slot, run, colors: c, onOpen, busy }: Props & { slot: Specialist }) {
  const { title, label, caption } = seatNames(run, slot);
  const state = seatState(run, slot);
  const role = roles.get(slot.role);
  const accent = textPrimary(c);
  const color = role ? role[surfaceIsDark(c) ? 2 : 3] : accent;
  // Older snapshots can still carry a routed selection and omit effort.
  const raw = slot.model?.trim();
  const model = raw?.startsWith("[") ? routeModel(raw)?.model : raw;
  const vendor = modelVendor(model || null);
  const detail = ["No active turn", "In progress", "Session closed", states[state]].includes(slot.detail) ? null : slot.detail;
  const text = (value: string, bold = false, color = c.foreground, size = 14) =>
    <Text style={{ color: readableInk(color, c, 4.5), fontSize: size, fontWeight: bold ? "600" : "400", flexShrink: 1 }}>{value}</Text>;
  const agentId = slot.agentId;
  return <View testID="seat-details" style={{ borderWidth: 1, borderRadius: 13, padding: 12, borderColor: c.border,
    backgroundColor: c.surface2, gap: 9, marginBottom: 6 }}>
    <View style={{ ...row, flexWrap: "wrap", gap: 10 }}>
      <View style={{ ...row, flexGrow: 1, flexBasis: 132, gap: 10 }}>
        <View style={{ width: 34, height: 34, borderRadius: 10, justifyContent: "center", alignItems: "center", backgroundColor: tint(color, c) }}>
          <Icon name={role?.[1] ?? "UserRound"} color={color} size={19} />
        </View>
        {text(title, true, c.foreground, 15)}
      </View>
      <StateBadge colors={c} state={state} />
    </View>
    <View testID="seat-config" style={{ ...row, flexWrap: "wrap" }}>
      <View style={row}>
        <VendorMark vendor={vendor} colors={c} size={16} />
        {text(vendorName(vendor))}
      </View>
      <View style={{ ...row, maxWidth: "100%" }}>{text("/", false, c.foregroundMuted)}{text(model || "Model unknown", true)}</View>
      <View style={{ ...row, maxWidth: "100%" }}>
        {text("@", false, c.foregroundMuted)}{text(slot.effort?.trim() || "Effort unknown", true)}
      </View>
    </View>
    {!!caption && text(caption, false, c.foregroundMuted)}
    {!!detail && text(detail, false, ink(state, c))}
    {agentId && <Pressable accessibilityRole="button" testID={"member-" + slot.id} disabled={busy}
      accessibilityLabel={"Open " + label + " chat"} onPress={() => onOpen(agentId)}
      style={({ pressed }) => ({ ...hit, ...row, borderRadius: 9, backgroundColor: pressed ? c.surface1 : tint(accent, c) })}>
      <Icon name="MessageSquare" color={accent} size={16} />
      {text("Open " + label + " chat", true, surfaceIsDark(c) ? "#74dfb0" : "#136443")}
    </Pressable>}
  </View>;
}

export function TeamSeats(props: Props) {
  const { run, colors: c, pane, busy, focused, onFocusSeat } = props;
  const { width, fontScale } = useWindowDimensions();
  const [available, resize] = useState(width - 32);
  if (!run.slots.length) return null;
  // Balance the last two rows, e.g. nine seats at phone width become five plus four.
  const capacity = Math.max(1, Math.floor((available + 4) / (56 * fontScale + 4)));
  const columns = Math.ceil(run.slots.length / Math.ceil(run.slots.length / capacity));
  const dense = (available + 4) / columns < 73 * fontScale;
  const cell = Math.floor((available + 4) / columns) - 5;
  const selection = textPrimary(c);
  // A replacement assignment in the same seat must never inherit focus.
  const key = (slot: Specialist) => JSON.stringify([pane, run.id, slot.id, slot.agentId]);
  const current = run.slots.find(slot => focused === key(slot) && slot.agentId);
  return <View onLayout={e => resize(e.nativeEvent.layout.width)}>
    <View style={{ flexDirection: "row", flexWrap: "wrap", columnGap: 4 }}>
      {run.slots.map(slot => {
        const state = seatState(run, slot), active = slot === current;
        const { title, label, caption } = seatNames(run, slot);
        const disabled = !slot.agentId || busy;
        return <Pressable key={slot.id} testID={(pane === "list" ? "" : "roster-") + "role-" + run.id + "-" + slot.id}
          accessibilityRole="button" aria-expanded={active} accessibilityState={{ expanded: active, disabled }} disabled={disabled}
          accessibilityLabel={[run.ticket, label, title !== label && title, caption, states[state]].filter(Boolean).join(", ")}
          onPress={() => onFocusSeat(active ? undefined : key(slot))}
          style={{ ...hit, flexBasis: cell, flexGrow: 1 }}>
          {({ pressed }) => <View style={{ ...row, justifyContent: "center", minHeight: 30, gap: dense ? 2 : 5,
            paddingHorizontal: dense ? 0 : 2, paddingVertical: 4, borderWidth: 1, borderRadius: 8,
            borderColor: active ? selection : "transparent", backgroundColor: pressed ? c.surface2 : tint(active ? selection : ink(state, c), c) }}>
            {marker(state, c, dense ? 12 : 15)}
            <Text style={{ color: active && surfaceIsDark(c) ? selection : c.foreground, fontSize: dense ? 12 : 13,
              lineHeight: dense ? 16 : 18, fontWeight: "600", flexShrink: 1 }}>{label}</Text>
            {run.slots.length < 4 && <Icon name={active ? "ChevronUp" : "ChevronDown"} color={ink(state, c)} size={13} />}
          </View>}
        </Pressable>;
      })}
    </View>
    {current && <SeatDetails {...props} slot={current} />}
  </View>;
}

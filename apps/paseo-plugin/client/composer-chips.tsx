import { useRef, useState } from "react";
import { Pressable, Text, View } from "react-native";
import { useSettings, type SettingsState } from "@getpaseo/plugin/client";
import { Icon } from "@getpaseo/plugin/client/react-native";
import { Action, Card, Copy, spaceActivates, type Colors } from "./page-controls";
import { textPrimary } from "./session-status-ink";
import { defaultOrder, type Chip } from "./chip-order";
import { chipOrder, planDisplay } from "./chip-settings";
import { teamsDisplay } from "./show-teams";
import { goalDisplay } from "./goal-chip";
import { kontorDisplay } from "./kontor-chip";

const target = { width: 44, minHeight: 44, alignItems: "center", justifyContent: "center" } as const;
type Display = SettingsState<typeof teamsDisplay.schema>;
type Order = SettingsState<typeof chipOrder.schema>;

function Notice({ state, label, colors }: { state: Display | Order; label: string; colors: Colors }) {
  if (state.status === "loading") return <Copy colors={colors}>Reading {label}…</Copy>;
  if (state.status === "ready" && !state.saveError) return null;
  return <View>
    <Copy colors={colors}>{label} — {state.status === "ready" ? state.saveError : state.error}</Copy>
    {state.status === "invalid" ? <Action colors={colors} label={`Reset ${label}`} disabled={state.saving} onPress={() => void state.reset()} />
      : <Action colors={colors} label={`Reload ${label}`} disabled={state.saving} onPress={() => void state.reload()} />}
  </View>;
}

export function ChipSwitch({ name, state, colors }: { name: Chip; state: Display; colors: Colors }) {
  const checked = state.status === "ready" && state.values.show;
  const disabled = state.status !== "ready" || state.saving;
  const toggle = () => { if (!disabled) void state.save({ show: !checked }, state.revision); };
  return <Pressable testID={`chip-toggle-${name}`} role="switch" aria-checked={checked} accessibilityRole="switch" accessibilityLabel={`Show ${name} chip`}
    accessibilityState={{ checked, disabled }} disabled={disabled}
    onPress={toggle} {...spaceActivates(toggle, disabled)}
    style={{ ...target, opacity: disabled ? 0.5 : 1 }}>
    <View style={{ width: 38, height: 24, padding: 3, borderRadius: 12, alignItems: checked ? "flex-end" : "flex-start",
      backgroundColor: checked ? textPrimary(colors) : colors.surface2 }}>
      <View style={{ width: 18, height: 18, borderRadius: 9, backgroundColor: checked ? colors.surface1 : colors.foregroundMuted }} />
    </View>
  </Pressable>;
}

function ChipRows({ colors }: { colors: Colors }) {
  const order = useSettings(chipOrder);
  const states = { Teams: useSettings(teamsDisplay), Goal: useSettings(goalDisplay),
    Plan: useSettings(planDisplay), Kontor: useSettings(kontorDisplay) };
  const names = order.status === "ready" ? order.values.order : defaultOrder;
  const disabled = order.status !== "ready" || order.saving;
  const heights = useRef<Partial<Record<Chip, number>>>({});
  const start = useRef<{ y: number; revision: string } | null>(null);
  const [drag, setDrag] = useState<{ name: Chip; to: number } | null>(null);
  function move(from: number, to: number) {
    if (disabled || from === to || !names[from] || !names[to]) return;
    const next = [...names];
    next.splice(from, 1);
    next.splice(to, 0, names[from]);
    void order.save({ order: next }, order.revision);
  }
  function destination(from: number, y: number) {
    if (!start.current || disabled || order.revision !== start.current.revision) return from;
    const height = (i: number) => heights.current[names[i]!] ?? 44;
    const offset = y - start.current.y;
    const step = offset > 0 ? 1 : -1;
    let distance = Math.abs(offset) + height(from) / 2;
    let i = from;
    while (names[i + step] && distance >= height(i)) { distance -= height(i); i += step; }
    return i;
  }
  function cancel() { start.current = null; setDrag(null); }
  return <>
    <Copy colors={colors}>Drag or use the arrows to change the order on this device. Hidden chips keep their place.</Copy>
    <View>
      {names.map((name, index) => <View key={name} testID={`chip-row-${name}`}
        onLayout={event => { heights.current[name] = event.nativeEvent.layout.height; }}
        style={{ flexDirection: "row", alignItems: "center", borderRadius: 7,
          backgroundColor: drag?.to === index ? colors.surface2 : undefined }}>
        <View testID={`chip-drag-${name}`} accessible={false}
          style={{ ...target, ...(!disabled && { touchAction: "none", cursor: "pointer" }) }}
          onStartShouldSetResponder={() => !disabled}
          onResponderGrant={event => {
            if (disabled) return;
            start.current = { y: event.nativeEvent.pageY, revision: order.revision };
            setDrag({ name, to: index });
          }}
          onResponderMove={event => {
            const to = destination(index, event.nativeEvent.pageY);
            if (start.current && drag?.to !== to) setDrag({ name, to });
          }}
          onResponderTerminationRequest={() => false} onResponderTerminate={cancel}
          onResponderRelease={event => { move(index, destination(index, event.nativeEvent.pageY)); cancel(); }}>
          <Text accessibilityElementsHidden importantForAccessibility="no" style={{ color: colors.foregroundMuted, fontSize: 19, userSelect: "none" }}>⠿</Text>
        </View>
        <Text style={{ flex: 1, color: drag?.name === name ? textPrimary(colors) : colors.foreground, fontSize: 14, fontWeight: "600" }}>{name}</Text>
        {([-1, 1] as const).map(step => {
          const blocked = disabled || !names[index + step];
          const direction = step < 0 ? "up" : "down";
          return <Pressable key={step} accessibilityRole="button" testID={`chip-${direction}-${name}`}
            accessibilityLabel={`Move ${name} ${direction}`} accessibilityState={{ disabled: blocked }}
            disabled={blocked} onPress={() => move(index, index + step)} style={{ ...target, opacity: blocked ? 0.3 : 1 }}>
            <Icon name={step < 0 ? "ChevronUp" : "ChevronDown"} size={18} color={colors.foreground} />
          </Pressable>;
        })}
        <ChipSwitch name={name} state={states[name]} colors={colors} />
      </View>)}
    </View>
    <Notice state={order} label="chip order" colors={colors} />
    {names.map(name => <Notice key={name} state={states[name]} label={name} colors={colors} />)}
    <Copy colors={colors} muted>Plan appears in chats with linked plans. Turning off Teams keeps Paseo’s Subagents chip visible.</Copy>
    {order.status === "ready" ? <View style={{ alignItems: "flex-start" }}>
      <Action colors={colors} label="Reset order" disabled={disabled || names.every((name, i) => defaultOrder[i] === name)}
        onPress={() => void order.save({ order: [...defaultOrder] }, order.revision)} />
    </View> : null}
  </>;
}

export function ComposerChipsCard({ colors, supported }: { colors: Colors; supported: boolean }) {
  return <Card title="Composer chips" colors={colors}>
    {supported ? <ChipRows colors={colors} /> : <Copy colors={colors}>Update Paseo to customize chips on this device.</Copy>}
  </Card>;
}

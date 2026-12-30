import { useEffect, useRef, useState } from "react";
import { Platform, Pressable, Text, View, useWindowDimensions, type GestureResponderEvent } from "react-native";
import { Icon } from "@getpaseo/plugin/client/react-native";
import { useActionHelp } from "./control-help";
import { CONTROL_HEIGHT, type Colors } from "./page-controls";
import { nativeFocus, outlineFrame, textPrimary } from "./session-status-ink";
import type { SessionLayout } from "./session-view-store";

const HELP = {
  flat: "Grouped view. Show sessions in groups, such as desks and workstreams, instead of one plain list.",
  grouped: "Grouped view is on. Press to show sessions in one plain list again.",
};

/** The native note's width, and how long it stays unless a second tap closes it. */
const NOTE_WIDTH = 240, NOTE_MS = 4000;

/**
 * The one Grouped view toggle beside Search: off is the plain list, on is the groups. `disabled` says why it cannot be
 * changed: the button keeps its help, which gives that reason, but changes nothing. The group carries the web's disabled state,
 * since React Native Web's Pressable drops it unless pressing is off, and that would also end hover and hold help.
 * A press on the disabled toggle shows the reason: in the shared help on the web, in the toggle's own note on native.
 */
export function SessionLayoutControl({ value, colors, onChange, disabled }: {
  value: SessionLayout; colors: Colors; onChange(value: SessionLayout): void; disabled?: string;
}) {
  const button = useRef<View | null>(null);
  const native = Platform.OS !== "web", on = value === "grouped";
  // Native taps on an unavailable toggle must not enter tooltip measurement: the note is placed from the tap itself.
  const window = useWindowDimensions();
  const [note, setNote] = useState<"left" | "right" | null>(null);
  useEffect(() => { if (!note) return undefined; const timer = setTimeout(() => setNote(null), NOTE_MS); return () => clearTimeout(timer); }, [note]);
  const explain = (event: GestureResponderEvent) => {
    if (!native) { help.hold(); return; }
    const left = event.nativeEvent.pageX - event.nativeEvent.locationX;
    setNote(note ? null : left + NOTE_WIDTH + 8 > window.width ? "right" : "left");
  };
  const help = useActionHelp(native && disabled ? "" : disabled ?? HELP[value], button);
  return <View testID="sessions-layout" role="group" accessibilityLabel="Session layout" aria-disabled={disabled ? true : undefined} style={{ flexShrink: 0 }}>
    <Pressable {...help.bindings} testID="sessions-tree-view" accessibilityRole="button" accessibilityLabel="Grouped view"
      accessibilityHint={disabled ?? HELP[value]} accessibilityState={{ selected: on, ...(disabled ? { disabled: true } : {}) }} aria-pressed={on}
      onPress={(event) => { if (disabled) { explain(event); return; } help.dismiss(); onChange(on ? "flat" : "grouped"); }}
      style={({ pressed, focused }: { pressed: boolean; focused?: boolean }) => ({ minHeight: CONTROL_HEIGHT, minWidth: CONTROL_HEIGHT, ...outlineFrame(colors, on, 8, 6),
        alignItems: "center", justifyContent: "center", borderRadius: 6, backgroundColor: on || pressed ? colors.surface2 : undefined, opacity: disabled ? 0.5 : 1,
        ...(nativeFocus(focused) ? { borderColor: colors.foreground } : {}) })}>
      <View accessibilityElementsHidden importantForAccessibility="no-hide-descendants"><Icon name="ListTree" size={18} color={on ? textPrimary(colors) : colors.foregroundMuted} /></View>
    </Pressable>
    {native && disabled && note ? <View testID="sessions-tree-view-note" pointerEvents="none" style={{ position: "absolute", bottom: CONTROL_HEIGHT + 4, [note]: 0, width: NOTE_WIDTH, padding: 10,
      borderWidth: 1, borderColor: colors.border, borderRadius: 7, backgroundColor: colors.surface2, elevation: 12, zIndex: 100 }}>
      <Text accessibilityLiveRegion="polite" style={{ color: colors.foreground, fontSize: 12, lineHeight: 16 }}>{disabled}</Text>
    </View> : null}
  </View>;
}

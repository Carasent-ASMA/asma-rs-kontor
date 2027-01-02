import { useRef, useState, type ReactNode, type Ref } from "react";
import { ActivityIndicator, Pressable, Text, View } from "react-native";
import type { PluginTheme } from "@getpaseo/plugin";
import { useActionHelp, useControlHelp } from "./control-help";
import { Icon } from "@getpaseo/plugin/client/react-native";
import { outlineFrame, textPrimary } from "./session-status-ink";
export type Colors = PluginTheme["colors"];
/**
 * The one height of every button, select and single-line field, for a mouse and a finger. Used as a minimum, so larger text
 * still grows the control. List and menu rows, text areas and the phone's bottom tabs keep their own heights.
 */
export const CONTROL_HEIGHT = 40;

/**
 * ASMA-8851-D4: the one disclosure chevron. A font arrow ("⌄") sits at a font-dependent offset
 * inside its line box, so the drawn glyph leaves the label's vertical centre; an icon glyph in its
 * own fixed, centre-aligned box is metrically centred on the label at any text size.
 */
export function DisclosureChevron({ open, colors, size = 14 }: { open: boolean; colors: Colors; size?: number }) {
  return <View pointerEvents="none" importantForAccessibility="no" accessibilityElementsHidden
    style={{ height: 18, flexShrink: 0, alignItems: "center", justifyContent: "center" }}>
    <Icon name={open ? "ChevronUp" : "ChevronDown"} size={size} color={colors.foregroundMuted} />
  </View>;
}

/** ASMA-8851-D5: the one "Choose plan" action, drawn with the same component and variant by Board and the Plan tab. */
export function ChoosePlanButton({ colors, compact, onPress }: { colors: Colors; compact: boolean; onPress: () => unknown }) {
  return <Action colors={colors} small={!compact} label="Choose plan" onPress={onPress} />;
}
/** The desktop tabs of the header: a tab's box, whose line shows only when selected, and its label. The header measures its views with the same two, the label in its selected weight. The browser rings keyboard focus itself, kept inside the tab so the line of tabs cannot clip it. */
export const STRIP_FRAME = { minHeight: CONTROL_HEIGHT, paddingHorizontal: 10, paddingVertical: 7, borderBottomWidth: 3, justifyContent: "center", flexDirection: "row", alignItems: "center", gap: 4, outlineOffset: -2 } as const;
export const STRIP_TEXT = { fontSize: 14, lineHeight: 20 } as const;
/** Desktop tabs are plain labels, the selected one underlined; stacked tabs are the compact bottom bar. Every other style keeps the control height. */
export function Action({ label, accessibilityLabel, onPress, colors, icon, stacked = false, tab = false, selected: selectedProp, disabled = false, expanded, trailing, small = false, iconOnly = false, help, width, ref }: {
  label: string; colors: Colors; selected?: boolean; disabled?: boolean;
  /** A returned promise shows pending and ignores presses until it settles. Its owner reports the result or error. */
  onPress: () => unknown;
  icon?: string;
  /** Only familiar secondary actions opt in. Touch keeps the visible label. */
  iconOnly?: boolean; help?: string;
  stacked?: boolean; tab?: boolean;
  accessibilityLabel?: string;
  /** Menu or disclosure trigger state. */
  expanded?: boolean; trailing?: ReactNode; small?: boolean;
  /** A desktop tab's least width: the one its bold, selected label takes, so choosing a tab moves none of them. */
  width?: number;
  ref?: Ref<View>;
}) {
  const selected = selectedProp ?? false;
  const hideLabel = iconOnly && !!icon && !COARSE_POINTER && !tab && !stacked;
  const hint = useControlHelp(hideLabel || help ? (help ?? accessibilityLabel ?? label) : "", ref);
  // Web reads state from ARIA: a tab is selected, and a button given `selected` is a toggle. A menu
  // button already says it is expanded, and its label names the current view.
  const aria = tab ? { "aria-selected": selected } : selectedProp === undefined || expanded !== undefined ? {} : { "aria-pressed": selectedProp };
  const strip = !stacked && (tab || trailing !== undefined);
  const compactButton = small && !stacked && !strip;
  // The outlined styles say selected with the shared frame and ink; an open menu button keeps its normal look.
  const outlined = (hideLabel || compactButton), on = outlined && selected, ink = on ? textPrimary(colors) : undefined;
  const [pending, setPending] = useState(false);
  // A ref, not state: a second tap can arrive before the pending render commits.
  const inFlight = useRef(false);
  const press = () => {
    hint.dismiss();
    if (inFlight.current) return;
    const result = onPress() as PromiseLike<unknown> | undefined;
    if (typeof result?.then !== "function") return;
    inFlight.current = true; setPending(true);
    const settle = () => { inFlight.current = false; setPending(false); };
    result.then(settle, settle);
  };
  return <Pressable {...hint.bindings} accessibilityRole={tab ? "tab" : "button"} accessibilityLabel={accessibilityLabel ?? label} accessibilityState={{ ...(tab || selectedProp !== undefined ? { selected } : {}), disabled, ...(pending ? { busy: true } : {}), ...(expanded === undefined ? {} : { expanded }) }} aria-expanded={expanded} aria-busy={pending || undefined} {...aria}
    // The web selects a tab on Enter alone; Space must do it too.
    {...(tab && "document" in globalThis ? spaceActivates(press, disabled) : {})}
    disabled={disabled} {...NO_PRESS_DELAY} onPress={press} style={({ pressed }: { pressed: boolean }) => ({ ...pressFeedback(colors, pressed, (selected && !strip) || on, disabled), ...(hideLabel ? { minWidth: CONTROL_HEIGHT, minHeight: CONTROL_HEIGHT, ...outlineFrame(colors, on, 7), alignItems: "center", justifyContent: "center", borderRadius: 6 } : strip ? { ...STRIP_FRAME, minWidth: width, borderBottomColor: selected ? textPrimary(colors) : "transparent" }
      : compactButton ? { minHeight: CONTROL_HEIGHT, minWidth: CONTROL_HEIGHT, ...outlineFrame(colors, on, 9), justifyContent: "center", flexDirection: "row", alignItems: "center", gap: 5, borderRadius: 6 }
      : { minHeight: stacked ? 48 : CONTROL_HEIGHT, minWidth: CONTROL_HEIGHT, flex: stacked ? 1 : undefined, paddingHorizontal: stacked ? 2 : 10, justifyContent: "center", borderRadius: stacked ? 6 : 8, flexDirection: stacked ? "column" : "row", alignItems: "center", gap: stacked ? 3 : 5 }) })}>
    {pending ? <ActivityIndicator size="small" color={colors.foregroundMuted} /> : icon && (!strip || hideLabel) ? <Icon name={icon} size={stacked ? 19 : 16} color={ink ?? (selected ? textPrimary(colors) : colors.foregroundMuted)} /> : null}
    {hideLabel ? null : <Text numberOfLines={stacked ? undefined : 1} ellipsizeMode="tail" style={{ textAlign: stacked ? "center" : undefined, flexShrink: 1, color: ink ?? (selected ? textPrimary(colors) : strip ? colors.foregroundMuted : colors.foreground), ...(strip ? STRIP_TEXT : { fontSize: stacked || compactButton ? 12 : 13, lineHeight: stacked || compactButton ? 16 : undefined }), fontWeight: compactButton || (strip && selected) ? "600" : "400" }}>{label}</Text>}
    {trailing ? <View importantForAccessibility="no" accessibilityElementsHidden style={{ flexShrink: 0, alignItems: "center", justifyContent: "center" }}>
      {typeof trailing === "string" ? <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{trailing}</Text> : trailing}
    </View> : null}
  </Pressable>;
}
/**
 * Spread on a Pressable with `pressFeedback`. React Native Web delays press-in 50 ms (native: none), which pushed the
 * pressed frame past a 100 ms acknowledgement. RN's types omit this web-only prop. Long press stays 500 ms.
 */
export const NO_PRESS_DELAY = { delayPressIn: 0, delayLongPress: 500 } as {};
/** React Native Web activates only a button on Space; spread on web, a checkbox, radio or switch toggles on it once too. */
export const spaceActivates = (onPress: () => void, blocked = false) => ({ onKeyDown: (event: { key: string; repeat?: boolean; preventDefault(): void; stopPropagation(): void }) => {
  if (event.key !== " " && event.key !== "Spacebar") return;
  event.preventDefault(); event.stopPropagation();
  if (!event.repeat && !blocked) onPress();
} });
/** Touch-down feedback painted on the next frame, also on a selected control. */
export function pressFeedback(colors: Colors, pressed: boolean, selected = false, disabled = false) {
  return { backgroundColor: pressed || selected ? colors.surface2 : undefined, opacity: disabled ? 0.5 : pressed ? 0.7 : 1 };
}
export function Copy({ children, colors, muted = false, small = false }: { children: ReactNode; colors: Colors; muted?: boolean; small?: boolean }) {
  return <Text selectable style={{ color: muted ? colors.foregroundMuted : colors.foreground, fontSize: small ? 12 : 13, lineHeight: small ? 16 : 20 }}>{children}</Text>;
}
export function Card({ title, children, colors }: { title: string; children: ReactNode; colors: Colors }) {
  return <View style={{ padding: 12, gap: 6, borderWidth: 1, borderColor: colors.border, borderRadius: 10, backgroundColor: colors.surface1 }}>
    <Text accessibilityRole="header" style={{ color: colors.foreground, fontSize: 15, fontWeight: "600" }}>{title}</Text>{children}
  </View>;
}
/** Square icon button. A disabled button keeps its place. `expanded` makes it a menu trigger. */
export function IconButton({ label, icon, colors, onPress, disabled = false, expanded, ref, testID }: { label: string; icon: string; colors: Colors; onPress: () => void; disabled?: boolean; expanded?: boolean; ref?: Ref<View>; testID?: string }) {
  // A long hold shows the label instead of activating on release.
  const hint = useActionHelp(label, ref);
  return <Pressable {...hint.bindings} testID={testID} accessibilityRole="button" accessibilityLabel={label} accessibilityState={{ disabled, ...(expanded === undefined ? {} : { expanded }) }} aria-expanded={expanded} aria-disabled={disabled} disabled={disabled} {...NO_PRESS_DELAY} onPress={() => { hint.dismiss(); onPress(); }} style={({ pressed }: { pressed: boolean }) => ({ width: CONTROL_HEIGHT, height: CONTROL_HEIGHT, borderRadius: 7, ...outlineFrame(colors, false), alignItems: "center", justifyContent: "center", ...pressFeedback(colors, pressed), opacity: disabled ? 0.45 : pressed ? 0.7 : 1 })}>
    <Icon name={icon} size={16} color={disabled ? colors.foregroundMuted : colors.foreground} />
  </Pressable>;
}
/** True where a finger is the primary pointer: native apps, and web on phones and tablets. A mouse keeps the denser rows. */
export const COARSE_POINTER = (() => {
  const matchMedia = (globalThis as { matchMedia?: (query: string) => { matches: boolean } }).matchMedia;
  return typeof matchMedia !== "function" || matchMedia("(pointer: coarse)").matches;
})();
/** Disclosure with expanded semantics; pass open/onToggle to keep its state in a view store. */
export function Disclosure({ label, accessibilityLabel, colors, children, open, onToggle, small = false }: { label: string; accessibilityLabel?: string; colors: Colors; children: ReactNode; open?: boolean; onToggle?: (open: boolean) => void; small?: boolean }) {
  const [local, setLocal] = useState(false);
  const expanded = open ?? local;
  return <View>
    <Pressable accessibilityRole="button" accessibilityState={{ expanded }} aria-expanded={expanded} accessibilityLabel={accessibilityLabel ?? label} {...NO_PRESS_DELAY} onPress={() => { setLocal(!expanded); onToggle?.(!expanded); }} style={({ pressed }: { pressed: boolean }) => ({ minHeight: CONTROL_HEIGHT, minWidth: CONTROL_HEIGHT, justifyContent: "center", alignSelf: "flex-start", ...pressFeedback(colors, pressed) })}>
      <Text style={{ color: small ? colors.foregroundMuted : textPrimary(colors), fontSize: small ? 12 : 13, lineHeight: small ? 16 : undefined }}>{expanded ? "▾" : "▸"} {label}</Text>
    </Pressable>
    {expanded ? children : null}
  </View>;
}

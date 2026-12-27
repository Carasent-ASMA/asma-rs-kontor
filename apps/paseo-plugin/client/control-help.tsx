import { createContext, useContext, useEffect, useId, useMemo, useRef, useState, type ReactNode, type Ref, type RefObject } from "react";
import { BackHandler, Platform, ScrollView, Text, View, type GestureResponderEvent } from "react-native";
import type { PluginTheme } from "@getpaseo/plugin";
import { anchoredPanelOpen, menuFrame, type MenuFrame, type MenuSize } from "./anchored-menu";

/** Pointer hover opens any help only after this delay, so sweeping controls or a list opens nothing. Keyboard focus and holds open at once. */
export const HELP_HOVER_DELAY_MS = 1000;

type Anchor = RefObject<View | null>;
/** `row`: list-row help, at most two lines, clear of the row and its neighbours, never under the pointer. */
type Help = { anchor: Anchor; text: string; focused: boolean; held?: boolean; row?: boolean };
type Controller = { id: string; /** The last input was the keyboard. */ keyboard(): boolean; show(anchor: Anchor, text: string, focused?: boolean, held?: boolean, row?: boolean): void; refresh(anchor: Anchor, text: string): void; fit(help: Help, size: MenuSize): void; press(touch: boolean, target?: unknown): void; leave(anchor: Anchor, blur?: boolean): void; forget(anchor: Anchor): void; enter(help: Help): void; exit(help: Help): void; dismiss(): void; subscribe(anchor: Anchor, listener: (open: boolean, held: boolean) => void): () => void };
const HelpContext = createContext<Controller | null>(null);
type KeyEvent = { key?: string; pointerType?: string; clientX?: number; clientY?: number; target?: unknown; preventDefault(): void; stopPropagation(): void; stopImmediatePropagation?(): void };
type EventTarget = { addEventListener(type: string, listener: (event: KeyEvent) => void, capture?: boolean): void; removeEventListener(type: string, listener: (event: KeyEvent) => void, capture?: boolean): void };
type Contains = { contains?(target: unknown): boolean };

/** One screen-level, noninteractive overlay using the existing menu's bounds calculation.
 * Paseo 0.12 supplies no tooltip primitive. Icon actions opt in to Pressable's long
 * press; metadata remains in Details. No gesture timer, polling, portal or dependency.
 */
export function ControlHelpProvider({ children, colors }: { children: ReactNode; colors: PluginTheme["colors"] }) {
  const helpId = `kontor-help-${useId()}`;
  const root = useRef<View | null>(null), panel = useRef<View | null>(null);
  const current = useRef<Help | null>(null);
  const overPanel = useRef<Help | null>(null);
  const input = useRef<"keyboard" | "pointer" | "touch">("keyboard");
  const pressedAt = useRef<{ x?: number; y?: number } | null>(null);
  const fitted = useRef<{ text: string; size: MenuSize } | null>(null);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const pending = useRef<{ help: Help; timer: ReturnType<typeof setTimeout> } | null>(null);
  const revision = useRef(0);
  // Controls that mirror this popover's open state (a held Limits control's expanded flag) subscribe per
  // anchor; a control re-renders only when its own anchor's open state flips, never on another's.
  const openListeners = useRef(new Map<Anchor, Set<(open: boolean, held: boolean) => void>>());
  const [help, setHelp] = useState<Help | null>(null);
  const [frame, setFrame] = useState<MenuFrame | null>(null);
  // The rendered panel is the truth: what the screen reader is told must match what is showing.
  useEffect(() => {
    for (const [anchor, listeners] of openListeners.current) { const open = help?.anchor === anchor; for (const listener of listeners) listener(open, open && help.held === true); }
  }, [help]);
  const controller = useMemo<Controller>(() => {
    const cancel = () => { if (timer.current !== null) clearTimeout(timer.current); timer.current = null; };
    const cancelOpen = () => { if (pending.current) clearTimeout(pending.current.timer); pending.current = null; };
    const dismiss = () => { cancel(); cancelOpen(); revision.current++; current.current = null; overPanel.current = null; fitted.current = null; setHelp(null); setFrame(null); };
    // Source hover-out can arrive after panel pointer-enter on React Native Web.
    const leave = (anchor: Anchor, blur = false) => {
      if (pending.current?.help.anchor === anchor) { cancelOpen(); return; }
      if (current.current?.anchor !== anchor) return;
      if (blur) current.current.focused = false;
      if (current.current.focused || current.current.held || overPanel.current?.anchor === anchor) return;
      cancel(); timer.current = setTimeout(dismiss, 160);
    };
    const place = (next: Help) => {
      const token = ++revision.current;
      // Hover belongs to this panel, not to the next control that reuses the overlay.
      if (current.current?.anchor !== next.anchor || current.current.text !== next.text) overPanel.current = null;
      current.current = next;
      root.current?.measureInWindow((rootX, rootY, width, height) => next.anchor.current?.measureInWindow((x, y, w, h) => {
        if (token !== revision.current || !w || !h || !width || !height) return;
        if (x + w < rootX || x > rootX + width || y + h < rootY || y > rootY + height) { setHelp(null); setFrame(null); return; }
        const size = fitted.current?.text === next.text ? fitted.current.size : null;
        // Row help keeps one row height clear on each side, so it never covers the row or a neighbour.
        const band = next.row ? { x: x - rootX, y: y - rootY - h, width: w, height: 3 * h } : { x: x - rootX, y: y - rootY, width: w, height: h };
        // Native/web layout measurements can round down a fractional text width.
        setFrame(menuFrame(band, { width, height }, { align: "start", width: Math.min(size ? size.width + 1 : 360, 360), gap: 0, margin: 6, maxHeight: Math.min(size?.height ?? 220, 220, height - 12) }));
        setHelp(next);
      }));
    };
    return {
      id: helpId, dismiss, leave,
      keyboard: () => input.current === "keyboard",
      enter(help) {
        if (current.current?.anchor !== help.anchor || current.current.text !== help.text) return;
        overPanel.current = help; cancel();
      },
      exit(help) {
        if (overPanel.current?.anchor !== help.anchor || overPanel.current.text !== help.text) return;
        overPanel.current = null; leave(help.anchor);
      },
      show(anchor, text, focused = false, held = false, row = false) {
        // Native keyboard/accessibility focus has no document keydown to reset touch mode.
        if (focused && Platform.OS !== "web") input.current = "keyboard";
        if (!text || (!held && (input.current === "touch" || (focused && input.current === "pointer") || (!focused && pressedAt.current) || (current.current?.focused && !focused)))) return;
        cancel(); cancelOpen();
        const next = { anchor, text, focused, held, row };
        if (focused || held || current.current?.anchor === anchor) { place(next); return; }
        if (current.current) dismiss();
        pending.current = { help: next, timer: setTimeout(() => { const value = pending.current?.help; pending.current = null; if (value) place(value); }, HELP_HOVER_DELAY_MS) };
      },
      refresh(anchor, text) {
        // A commit during the hover delay opens the latest text, or nothing.
        if (pending.current?.help.anchor === anchor) { if (text) pending.current.help = { ...pending.current.help, text }; else cancelOpen(); }
        const value = current.current;
        if (!value || value.anchor !== anchor || value.text === text) return;
        if (!text) { dismiss(); return; }
        // Preserve focus ownership and any pending pointer-leave dismissal.
        place({ ...value, text });
      },
      fit(help, size) {
        const value = current.current;
        // Focus scrolling can replace the help object before its first panel layout arrives.
        if (!value || value.anchor !== help.anchor || value.text !== help.text || !size.width || !size.height) return;
        const previous = fitted.current;
        if (previous?.text === help.text && Math.abs(previous.size.width - size.width) < 0.5 && Math.abs(previous.size.height - size.height) < 0.5) return;
        fitted.current = { text: help.text, size };
        place(value);
      },
      press(touch, target) {
        input.current = touch ? "touch" : "pointer";
        cancelOpen();
        // R9 AUD-F3: the control that HOLDS this popover toggles with one decision per press — a
        // pointerdown on its own trigger must not dismiss here, so the trigger's activation reads the
        // true press-start state. A press on any other control, or outside, dismisses as before.
        const value = current.current;
        if (value?.held && (value.anchor.current as Contains | null)?.contains?.(target)) return;
        if (!(panel.current as Contains | null)?.contains?.(target)) dismiss();
      },
      forget(anchor) { if (pending.current?.help.anchor === anchor) cancelOpen(); if (current.current?.anchor === anchor) dismiss(); },
      subscribe(anchor, listener) {
        let listeners = openListeners.current.get(anchor);
        if (!listeners) { listeners = new Set(); openListeners.current.set(anchor, listeners); }
        listeners.add(listener);
        return () => { listeners!.delete(listener); if (!listeners!.size) openListeners.current.delete(anchor); };
      },
    };
  }, [helpId]);
  useEffect(() => {
    const document = Platform.OS === "web" ? (globalThis as { document?: EventTarget }).document : undefined;
    const window = Platform.OS === "web" ? (globalThis as { window?: EventTarget }).window : undefined;
    const key = (event: KeyEvent) => {
      if (event.key && !["Shift", "Control", "Alt", "Meta"].includes(event.key)) input.current = "keyboard";
      if (event.key !== "Escape") return;
      // Escape also drops a hover still waiting to open.
      if (!current.current) { controller.dismiss(); return; }
      controller.dismiss();
      // A menu/dialog keeps its existing one-press Escape and focus return.
      if (anchoredPanelOpen()) return;
      event.preventDefault(); event.stopPropagation(); event.stopImmediatePropagation?.();
    };
    const press = (event: KeyEvent) => {
      pressedAt.current = { x: event.clientX, y: event.clientY };
      controller.press(event.pointerType === "touch", event.target);
    };
    const pointer = (event: KeyEvent) => {
      if (event.pointerType === "touch") input.current = "touch";
      else if (event.pointerType && input.current === "touch") input.current = "pointer";
      // A closing panel can reveal another control under a stationary pointer.
      // Resume hover help only after the pointer actually moves.
      const point = pressedAt.current;
      if (point && (point.x !== event.clientX || point.y !== event.clientY)) pressedAt.current = null;
    };
    // Focus can scroll a row into view after its focus event. Re-measure its help;
    // hover-only help closes when its source moves. Scrolling help itself stays usable.
    const scroll = (event: KeyEvent) => {
      if ((panel.current as Contains | null)?.contains?.(event.target)) return;
      const value = current.current;
      if (value?.focused) controller.show(value.anchor, value.text, true, value.held, value.row);
      else controller.dismiss();
    };
    const moved = () => controller.dismiss();
    document?.addEventListener("keydown", key, true); document?.addEventListener("scroll", scroll, true);
    document?.addEventListener("pointerdown", press, true); document?.addEventListener("pointerover", pointer, true);
    document?.addEventListener("pointermove", pointer, true);
    document?.addEventListener("pointercancel", moved, true);
    window?.addEventListener("resize", moved);
    const back = BackHandler.addEventListener("hardwareBackPress", () => { if (!current.current) return false; controller.dismiss(); return true; });
    return () => { controller.dismiss(); document?.removeEventListener("keydown", key, true); document?.removeEventListener("scroll", scroll, true); document?.removeEventListener("pointerdown", press, true); document?.removeEventListener("pointerover", pointer, true); document?.removeEventListener("pointermove", pointer, true); document?.removeEventListener("pointercancel", moved, true); window?.removeEventListener("resize", moved); back.remove(); };
  }, [controller]);
  return <HelpContext.Provider value={controller}>
    <View ref={root} style={{ flex: 1, minWidth: 0, minHeight: 0 }} onLayout={controller.dismiss}
      onTouchStart={(event) => controller.press(true, event && (event as { target?: unknown }).target)} onTouchCancel={controller.dismiss}>
      {children}
      {help && frame ? <View testID="control-help-layer" pointerEvents={help.row ? "none" : "box-none"} style={{ position: "absolute", inset: 0, zIndex: 100 }}>
        <View key={help.text} ref={panel} testID="control-help" nativeID={helpId} role="tooltip" onPointerEnter={() => controller.enter(help)} onPointerLeave={() => controller.exit(help)}
          onLayout={({ nativeEvent }) => controller.fit(help, nativeEvent.layout)}
          style={{ position: "absolute", left: frame.left, maxWidth: frame.width, opacity: fitted.current?.text === help.text ? 1 : 0, ...(frame.bottom === null ? { top: frame.top ?? 0 } : { bottom: frame.bottom }), maxHeight: frame.maxHeight,
            padding: 10, borderWidth: 1, borderColor: colors.border, borderRadius: 7, backgroundColor: colors.surface2, elevation: 12, shadowColor: "#000", shadowOpacity: 0.25, shadowRadius: 8 }}>
          <ScrollView style={{ flexShrink: 1 }}><Text selectable numberOfLines={help.row ? 2 : undefined} style={{ color: colors.foreground, fontSize: 12, lineHeight: 16 }}>{help.text}</Text></ScrollView>
        </View>
      </View> : null}
    </View>
  </HelpContext.Provider>;
}

/** Attach to the existing control; never nest an extra control inside a session row. A list row passes `row`. */
export function useControlHelp(text: string, forwarded?: Ref<View>, { row = false }: { row?: boolean } = {}) {
  const controller = useContext(HelpContext);
  const anchor = useRef<View | null>(null);
  const focused = useRef(false);
  // True if and only if the popover is showing this control's text: the provider notifies on every
  // open/close, including its own dismissals (Escape, an outside press, scroll, resize, back).
  const [open, setOpen] = useState(false);
  // Whether the open help for THIS anchor is held (R38-D1-r2): the Limits control uses it to stop
  // its own touch-start from reaching the provider root's dismissal while it holds the help.
  const [heldOpen, setHeldOpen] = useState(false);
  useEffect(() => {
    if (!controller) return undefined;
    const unsubscribe = controller.subscribe(anchor, (open, held) => { setOpen(open); setHeldOpen(held); });
    // R12 (RA-F2/B-F2): an unmounting control forgets its anchor. forget() dismisses only when the
    // open help belongs to THIS anchor, so a keyboard Done/Take over or a host refresh that
    // unmounts the bar cannot leave its held popover over the list, and another control's help is
    // untouched.
    return () => { unsubscribe(); controller.forget(anchor); };
  }, [controller]);
  return {
    heldOpen,
    bindings: {
      "aria-describedby": text ? controller?.id : undefined,
      ref: (node: View | null) => {
        anchor.current = node;
        if (typeof forwarded === "function") forwarded(node); else if (forwarded) forwarded.current = node;
        // The existing ref is committed with the latest text. Only the active
        // anchor refreshes; no row effects, polling, or dismissed-help reopening.
        if (node) controller?.refresh(anchor, text);
      },
      // A click leaves focus on its control; hovering that control again is still a hover, not keyboard focus.
      onHoverIn: () => controller?.show(anchor, text, focused.current && controller.keyboard(), false, row),
      onHoverOut: () => controller?.leave(anchor),
      onFocus: () => { focused.current = true; controller?.show(anchor, text, true, false, row); },
      onBlur: () => { focused.current = false; controller?.leave(anchor, true); },
    },
    dismiss: () => controller?.dismiss(),
    hold: () => controller?.show(anchor, text, false, true, row),
    forget: () => controller?.forget(anchor),
    open,
  };
}

/** Long-press discovery is opt-in for icon actions; row help inherits useControlHelp's unmount forget. */
export function useActionHelp(text: string, forwarded?: Ref<View>) {
  const help = useControlHelp(text, forwarded);
  const gesture = useRef<{ x: number; y: number } | null>(null);
  const latestForget = useRef(help.forget); latestForget.current = help.forget;
  const cancelHold = () => { gesture.current = null; help.forget(); };
  useEffect(() => () => { gesture.current = null; latestForget.current(); }, []);
  return { ...help, bindings: {
    ...help.bindings,
    // Pressable owns the 500ms recognizer, movement cancellation and suppression of release activation.
    onPressIn: (event: GestureResponderEvent) => { gesture.current = { x: event.nativeEvent.pageX, y: event.nativeEvent.pageY }; },
    onPressOut: () => { gesture.current = null; },
    onLongPress: () => { if (gesture.current) help.hold(); },
    onTouchMove: (event: GestureResponderEvent) => {
      const start = gesture.current;
      if (!start || Math.hypot(event.nativeEvent.pageX - start.x, event.nativeEvent.pageY - start.y) > 10) cancelHold();
    },
    onTouchCancel: cancelHold,
    onPointerCancel: cancelHold,
  } };
}

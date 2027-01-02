import { useEffect, useLayoutEffect, useRef, useState, type ReactNode, type RefObject } from "react";
import { BackHandler, Platform, Pressable, Text, View } from "react-native";
import { focusControl } from "./mobile-filters";
import { COARSE_POINTER, type Colors } from "./page-controls";

export type MenuRect = { x: number; y: number; width: number; height: number };
export type MenuSize = { width: number; height: number };
export type MenuFrame = { left: number; width: number; top: number | null; bottom: number | null; maxHeight: number };
/** `cover` opens at the root's top margin and may use all of its height inside the margins, instead of opening beside the trigger, so a short screen can show all it fits. */
export type MenuPlacement = { align: "start" | "end" | "stretch"; width: number; gap?: number; margin?: number; maxHeight?: number; cover?: boolean };

/** Places a menu against its trigger inside the screen root, clamped to the visible bounds; opens upward only when below is the smaller space. */
export function menuFrame(anchor: MenuRect, root: MenuSize, placement: MenuPlacement): MenuFrame {
  const gap = placement.gap ?? 4, margin = placement.margin ?? 6, cap = placement.maxHeight ?? Number.POSITIVE_INFINITY;
  const width = Math.max(0, placement.align === "stretch" ? root.width - 2 * margin : Math.min(placement.width, root.width - 2 * margin));
  const preferred = placement.align === "end" ? anchor.x + anchor.width - width : placement.align === "stretch" ? margin : anchor.x;
  const left = Math.max(margin, Math.min(preferred, root.width - margin - width));
  if (placement.cover) return { left, width, top: margin, bottom: null, maxHeight: Math.max(0, Math.min(cap, root.height - 2 * margin)) };
  const below = root.height - (anchor.y + anchor.height + gap) - margin, above = anchor.y - gap - margin;
  if (below >= Math.min(cap, 240) || below >= above) return { left, width, top: anchor.y + anchor.height + gap, bottom: null, maxHeight: Math.max(0, Math.min(cap, below)) };
  return { left, width, top: null, bottom: root.height - anchor.y + gap, maxHeight: Math.max(0, Math.min(cap, above)) };
}

type Measurable = { measureInWindow(callback: (x: number, y: number, width: number, height: number) => void): void };
export type FocusTarget = { focus?: () => void; querySelectorAll?: (selector: string) => ArrayLike<FocusTarget>; contains?: (node: unknown) => boolean; getClientRects?: () => ArrayLike<unknown> };
type KeyEvent = { key: string; shiftKey?: boolean; altKey?: boolean; ctrlKey?: boolean; metaKey?: boolean; defaultPrevented?: boolean; preventDefault(): void; stopPropagation(): void };
type Editable = { tagName?: string; getAttribute?(name: string): string | null; isContentEditable?: boolean };
const LIST_NAV = new Set(["ArrowDown", "ArrowUp", "Home", "End"]);

/** True when Escape should stay with a nested combobox/popup instead of closing the anchored panel. */
export function panelNestedComboboxTarget(panel: FocusTarget | null, active: unknown): boolean {
  if (!panel?.contains?.(active)) return false;
  return (active as Editable).getAttribute?.("role") === "combobox";
}
/** True when focus is in a nested field that owns typing and combobox list keys inside a panel. */
export function panelEditingTarget(panel: FocusTarget | null, active: unknown): boolean {
  if (!panel?.contains?.(active)) return false;
  const node = active as Editable;
  if (node.isContentEditable) return true;
  const tag = node.tagName?.toLowerCase();
  if (tag === "input" || tag === "textarea") return true;
  return node.getAttribute?.("role") === "combobox";
}
type KeyTarget = { activeElement?: unknown; body?: unknown; addEventListener(type: "keydown" | "keyup", listener: (event: KeyEvent) => void, capture: boolean): void; removeEventListener(type: "keydown" | "keyup", listener: (event: KeyEvent) => void, capture: boolean): void };
/** A nested popup consumes both halves of Escape; some host sheets dismiss on keyup. */
export function consumeEscapeRelease(target: Pick<KeyTarget, "addEventListener" | "removeEventListener"> | undefined): void {
  const release = (event: KeyEvent) => { target?.removeEventListener("keyup", release, true); if (event.key === "Escape") { event.preventDefault(); event.stopPropagation(); } };
  target?.addEventListener("keyup", release, true);
}
const ITEMS = '[role="menuitem"]';
/** What Tab can reach; React Native Web gives each pressable and focusable view a tabindex. */
const TABBABLE = ':is(a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]):not([tabindex="-1"])';
const drawn = (node: FocusTarget) => !node.getClientRects || node.getClientRects().length > 0;
/** Open dialogs, newest last: only the top one keeps Tab inside it. */
const dialogs: object[] = [];
/** Mounted menus and dialogs, so a page shortcut leaves its key to an open one. */
let openPanels = 0;
export const anchoredPanelOpen = () => openPanels > 0;
/** A number for each trigger ref, so a swap to another trigger reads as another opening. */
const triggers = new WeakMap<object, number>();
let triggerCount = 0;
const triggerKey = (anchor: object) => { let key = triggers.get(anchor); if (key === undefined) triggers.set(anchor, key = ++triggerCount); return key; };

/**
 * Where Tab (Shift+Tab when `back`) must move focus to stay in a modal panel, or null where the browser's own
 * move already stays inside. Focus behind the panel in its screen, or lost to the page body, comes back in at the
 * first or last stop; focus in the host app outside the screen, or a panel that is not drawn, is left alone.
 */
export function containedTab(panel: FocusTarget | null, screen: FocusTarget | null, active: unknown, body: unknown, back: boolean): FocusTarget | null {
  if (!panel || !drawn(panel)) return null;
  if (active != null && active !== body && !panel.contains?.(active) && !screen?.contains?.(active)) return null;
  const stops = Array.from(panel.querySelectorAll?.(TABBABLE) ?? []).filter(drawn);
  if (!stops.length) return panel;
  const index = stops.findIndex((stop) => stop === active);
  if (index >= 0 && index !== (back ? 0 : stops.length - 1)) return null;
  return back ? stops[stops.length - 1]! : stops[0]!;
}

/** Measures the trigger against the screen root; a later open, close or resize discards an earlier answer. */
export function measureMenu(root: Measurable | null, anchor: Measurable | null, placement: MenuPlacement, isCurrent: () => boolean, apply: (frame: MenuFrame) => void): void {
  root?.measureInWindow((rootX, rootY, rootWidth, rootHeight) => anchor?.measureInWindow((x, y, width, height) => {
    if (!isCurrent() || !width || !height || !rootWidth || !rootHeight) return;
    apply(menuFrame({ x: x - rootX, y: y - rootY, width, height }, { width: rootWidth, height: rootHeight }, placement));
  }));
}

type AnchoredMenuProps = {
  anchor: RefObject<View | null>; root: RefObject<View | null>; rootSize: MenuSize; placement: MenuPlacement;
  onClose: () => void; colors: Colors; label: string; dialog?: boolean; selection?: "single" | "multiple"; contentRole?: "note"; trapFocus?: boolean; focusSearch?: boolean; initialFocus?: RefObject<View | null>; returnFocus?: boolean; testID?: string; header?: ReactNode; children: ReactNode;
  /** Escape or hardware Back asks this first; true keeps the panel open (a nested sort mode consumed it). */
  beforeDismiss?: () => boolean;
  /** A drag preview may float above the panel; normal menus clip their content to the rounded frame. */
  overflowVisible?: boolean;
};

/**
 * Plugin-owned popover in the screen root: the SDK offers no anchored screen menu,
 * so this draws its own backdrop for outside presses and handles Escape/arrow keys on web
 * and the Android back button. Mounted only while open. A `dialog` is modal: on web, Tab and
 * Shift+Tab cycle inside the top open one, and with nothing to reach the panel itself holds focus.
 */
export function AnchoredMenu(props: AnchoredMenuProps) {
  // A slot that swaps one opening for another without closing (More, then the context picker; Group by, then the
  // workspace scope) mounts the new one afresh: it joins or leaves the dialogs, measures against its own trigger,
  // focuses its first item and returns focus to that trigger.
  return <AnchoredPanel key={`${props.dialog ? "dialog" : "menu"}:${triggerKey(props.anchor)}`} {...props} />;
}

function AnchoredPanel({ anchor, root, rootSize, placement, onClose, colors, label, dialog = false, selection, contentRole, trapFocus = false, focusSearch = false, initialFocus, returnFocus = true, testID, header, children, beforeDismiss, overflowVisible = false }: AnchoredMenuProps) {
  const itemsSelector = selection ? '[role="radio"], [role="checkbox"]' : ITEMS;
  const [frame, setFrame] = useState<MenuFrame | null>(null);
  const token = useRef(0);
  const panel = useRef<View | null>(null);
  const close = useRef(onClose); close.current = onClose;
  const intercept = useRef(beforeDismiss); intercept.current = beforeDismiss;
  // Closing must restore focus even when a background client has paused paint frames.
  const restoreFocus = () => { if (returnFocus) queueMicrotask(() => focusControl(anchor.current)); };
  useEffect(() => {
    const current = ++token.current;
    measureMenu(root.current, anchor.current, placement, () => token.current === current, setFrame);
    return () => { token.current++; };
  }, [rootSize.width, rootSize.height, placement.align, placement.width, placement.maxHeight]);
  useLayoutEffect(() => {
    if (!frame || header) return;
    if (selection && Platform.OS !== "web") { focusControl(initialFocus?.current ?? panel.current); return; }
    const items = (panel.current as unknown as FocusTarget | null)?.querySelectorAll?.(itemsSelector);
    // A touch opening focuses a choice, without opening the software keyboard.
    const search = focusSearch && !COARSE_POINTER ? (panel.current as unknown as FocusTarget | null)?.querySelectorAll?.("input")?.[0] : null;
    const first = search ?? initialFocus?.current ?? (selection ? (panel.current as unknown as FocusTarget | null)?.querySelectorAll?.('[aria-checked="true"]')?.[0] : null) ?? items?.[0]; if (first) first.focus?.();
  }, [frame !== null]);
  useEffect(() => {
    const back = BackHandler.addEventListener("hardwareBackPress", () => {
      if (intercept.current?.()) return true;
      close.current(); if (selection || contentRole) restoreFocus(); return true;
    });
    const document = (globalThis as { document?: KeyTarget }).document;
    const self = {};
    openPanels++;
    if (dialog || trapFocus) dialogs.push(self);
    const onKey = (event: KeyEvent) => {
      if (event.defaultPrevented) return;
      const node = panel.current as unknown as FocusTarget | null;
      const editing = panelEditingTarget(node, document?.activeElement);
      if (event.key === "Escape") {
        if (panelNestedComboboxTarget(node, document?.activeElement)) return;
        if (intercept.current?.()) { event.preventDefault(); event.stopPropagation(); consumeEscapeRelease(document); return; }
        event.preventDefault(); event.stopPropagation(); consumeEscapeRelease(document); close.current(); restoreFocus(); return;
      }
      if (event.key === "Tab") {
        // Non-trapping choices let the browser advance from the trigger; Escape and selection keep it there.
        if (selection && !trapFocus) { close.current(); restoreFocus(); return; }
        // Only dialogs join the stack, so a menu is never on top of it.
        if (dialogs[dialogs.length - 1] !== self || event.altKey || event.ctrlKey || event.metaKey) return;
        const target = containedTab(node, root.current as unknown as FocusTarget | null, document?.activeElement, document?.body, !!event.shiftKey);
        if (target) { event.preventDefault(); target.focus?.(); }
        return;
      }
      if (selection && editing && event.key === "ArrowDown") { event.preventDefault(); node?.querySelectorAll?.(itemsSelector)?.[0]?.focus?.(); return; }
      if (selection && event.key === "ArrowUp" && document?.activeElement === node?.querySelectorAll?.(itemsSelector)?.[0]) { const input = node?.querySelectorAll?.("input")?.[0]; if (input) { event.preventDefault(); input.focus?.(); return; } }
      if (editing && (LIST_NAV.has(event.key) || event.key.length === 1 || event.key === "Backspace" || event.key === "Delete")) return;
      if (!LIST_NAV.has(event.key)) return;
      const items = node?.querySelectorAll ? Array.from(node.querySelectorAll(itemsSelector)) : [];
      if (!items.length) return;
      event.preventDefault();
      const index = items.findIndex((item) => item === document?.activeElement);
      const next = event.key === "Home" ? 0 : event.key === "End" ? items.length - 1 : event.key === "ArrowDown" ? (index + 1) % items.length : (index <= 0 ? items.length : index) - 1;
      items[next]?.focus?.();
    };
    document?.addEventListener("keydown", onKey, true);
    return () => {
      back.remove(); document?.removeEventListener("keydown", onKey, true);
      openPanels--;
      const index = dialogs.indexOf(self); if (index >= 0) dialogs.splice(index, 1);
    };
  }, []);
  return <View testID={testID ? `${testID}-layer` : undefined} pointerEvents="box-none" style={{ position: "absolute", top: 0, left: 0, right: 0, bottom: 0, zIndex: 50 }}>
    <Pressable testID={testID ? `${testID}-backdrop` : undefined} accessibilityLabel={`Close ${label}`} importantForAccessibility="no" accessibilityElementsHidden
      onPress={() => { close.current(); restoreFocus(); }} style={{ position: "absolute", top: 0, left: 0, right: 0, bottom: 0 }} />
    {frame ? <View ref={panel} testID={testID} role={contentRole ?? (dialog ? "dialog" : selection ? selection === "multiple" ? "group" : "radiogroup" : "menu")} accessibilityLabel={label} accessibilityViewIsModal={Platform.OS !== "web" && Boolean(dialog || selection)} aria-modal={dialog || undefined} tabIndex={dialog ? -1 : undefined}
      style={{ position: "absolute", left: frame.left, width: frame.width, ...(frame.bottom != null ? { bottom: frame.bottom } : { top: frame.top }), maxHeight: frame.maxHeight,
        borderWidth: 1, borderColor: colors.border, borderRadius: 8, padding: 5, backgroundColor: colors.surface1, overflow: overflowVisible ? "visible" : "hidden",
        shadowColor: "#000", shadowOpacity: 0.25, shadowRadius: 14, shadowOffset: { width: 0, height: 8 }, elevation: 8 }}>
      {header}
      {children}
    </View> : null}
  </View>;
}

export function MenuItem({ label, detail, accessibilityLabel, selected = false, onPress, colors, tall = false, indent = 0 }: {
  label: string; detail?: string | null; accessibilityLabel?: string; selected?: boolean; onPress: () => void; colors: Colors; tall?: boolean; indent?: number;
}) {
  return <Pressable role="menuitem" accessibilityLabel={accessibilityLabel ?? (detail ? `${label}, ${detail}` : label)} accessibilityState={{ selected }} aria-current={selected || undefined} onPress={onPress}
    style={({ pressed, hovered, focused }: { pressed: boolean; hovered?: boolean; focused?: boolean }) => ({ minHeight: tall || COARSE_POINTER ? 44 : 32, paddingLeft: 10 + 12 * indent, paddingRight: 10, paddingVertical: 6, borderRadius: 5, justifyContent: "center",
      backgroundColor: pressed || hovered || focused ? colors.surface2 : selected ? colors.surface2 : undefined })}>
    <MenuItemText label={label} detail={detail} selected={selected} colors={colors} tall={tall} />
  </Pressable>;
}
function MenuItemText({ label, detail, selected, colors, tall }: { label: string; detail?: string | null; selected: boolean; colors: Colors; tall: boolean }) {
  return <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
    <Text numberOfLines={1} style={{ flexShrink: 1, color: colors.foreground, fontSize: tall ? 13 : 12, lineHeight: tall ? undefined : 16, fontWeight: selected ? "600" : "400" }}>{label}</Text>
    {detail ? <Text numberOfLines={1} style={{ flexShrink: 0, maxWidth: "45%", color: colors.foregroundMuted, fontSize: 12, lineHeight: 16, fontFamily: "monospace", marginLeft: "auto" }}>{detail}</Text> : null}
  </View>;
}

import { isValidElement, type ReactElement, type ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { SourceRead } from "../shared/read-sources";
import type { Colors } from "../client/page-controls";
vi.mock("react", async (original) => ({ ...await original<typeof import("react")>(), useContext: (context: { _currentValue: unknown }) => context._currentValue, useRef: (current: unknown) => ({ current }), useState: (initial: unknown) => [initial, () => {}], useMemo: (factory: () => unknown) => factory(), useEffect: () => undefined }));
vi.mock("react-native", () => ({ Easing: { linear: (t: number) => t }, Platform: { OS: "web" }, PanResponder: { create: () => ({ panHandlers: {} }) }, Pressable: "Pressable", Text: "Text", View: "View", Image: "Image" }));
vi.mock("@getpaseo/plugin/client/react-native", () => ({ Icon: "Icon" }));
vi.mock("@getpaseo/plugin/client", () => ({ useHosts: () => [] }));
type Element = ReactElement<Record<string, unknown>>;
function elements(node: ReactNode): Element[] {
  if (Array.isArray(node)) return node.flatMap(elements);
  if (!isValidElement<Record<string, unknown>>(node)) return [];
  if (typeof node.type === "function") return elements((node.type as (props: Record<string, unknown>) => ReactNode)(node.props));
  return [node, ...elements(node.props.children as ReactNode)];
}
const colors: Colors = {
  surface0: "#ffffff", surface1: "#fafafa", surface2: "#f4f4f5", border: "#e4e4e7",
  foreground: "#1a1a1e", foregroundMuted: "#71717a", accent: "#20744A", accentForeground: "#ffffff",
  statusSuccess: "#3e704a", statusWarning: "#7b5d39", statusDanger: "#9d433b",
};
const read: SourceRead = { source: { id: "plan", title: "Plan", kind: "plan", path: "/configured/plan.md", projectId: null, epic: null, workstream: null, revisionKind: "working copy" }, status: "ready", revision: "a".repeat(64), readAt: "2026-10-19T10:00:00Z", modifiedAt: null, content: "# Plan", graph: null, records: null, diagnostics: [] };
/** Loads the controls fresh, so the pointer probe runs against the stubbed environment. */
async function heights(pointer: "none" | "coarse" | "fine") {
  vi.resetModules();
  if (pointer !== "none") vi.stubGlobal("matchMedia", (query: string) => ({ matches: query === "(pointer: coarse)" && pointer === "coarse" }));
  const { Disclosure } = await import("../client/page-controls");
  const { SourceDetails } = await import("../client/source-details");
  const height = (tree: ReactNode, label: string) => {
    const found = elements(tree).find((node) => node.type === "Pressable" && String(node.props.accessibilityLabel).startsWith(label))!.props.style;
    return ((typeof found === "function" ? found({ pressed: false }) : found) as { minHeight: number }).minHeight;
  };
  return {
    disclosure: height(Disclosure({ label: "Configured chains", colors, children: null }), "Configured chains"),
    small: height(Disclosure({ label: "Legend", colors, children: null, small: true }), "Legend"),
    details: height(SourceDetails({ read, colors }), "Source details"),
  };
}
/** Every Sessions toolbar and Kontor navigation target, under the same pointer probe. */
async function controls(pointer: "none" | "coarse" | "fine") {
  vi.resetModules();
  if (pointer !== "none") vi.stubGlobal("matchMedia", (query: string) => ({ matches: query === "(pointer: coarse)" && pointer === "coarse" }));
  const { Action, IconButton } = await import("../client/page-controls");
  const { MenuItem } = await import("../client/anchored-menu");
  const { ClearFiltersButton, FilterChip, FiltersButton, OptionSelect } = await import("../client/sessions-screen");
  const style = (tree: ReactNode, label: string) => {
    const found = elements(tree).find((node) => node.type === "Pressable" && String(node.props.accessibilityLabel ?? node.props.label).startsWith(label))!.props.style;
    return (typeof found === "function" ? found({ pressed: false }) : found) as { minHeight?: number; minWidth?: number; width?: number; height?: number };
  };
  const onPress = () => {};
  const small = style(Action({ label: "Plan", small: true, colors, onPress }), "Plan");
  const back = style(IconButton({ label: "Back", icon: "ChevronLeft", colors, onPress }), "Back");
  return {
    chip: style(FilterChip({ label: "Running", active: false, colors, onPress }), "Running").minHeight,
    compactChip: style(FilterChip({ label: "Running", active: false, colors, compact: true, onPress }), "Running").minHeight,
    select: style(OptionSelect({ label: "Workspace scope", value: "Durable desks", expanded: false, colors, compact: false, anchor: { current: null }, testID: "sessions-scope", onPress }), "Workspace scope").minHeight,
    filters: style(FiltersButton({ activeCount: 0, expanded: false, colors, compact: false, onPress }), "Filters").minHeight,
    clear: style(ClearFiltersButton({ colors, compact: false, onPress }), "Clear filters").minHeight,
    tab: style(Action({ label: "Overview", tab: true, colors, onPress }), "Overview").minHeight,
    more: style(Action({ label: "More", trailing: "⌄", colors, onPress }), "More").minHeight,
    small: [small.minWidth, small.minHeight],
    menuItem: style(MenuItem({ label: "Durable desks", colors, onPress }), "Durable desks").minHeight,
    back: [back.width, back.height],
  };
}
/** A wide tree session's own targets: the dense row's body, its actions menu and the Arrange handle, under the same pointer probe. */
async function rowTargets(pointer: "none" | "coarse" | "fine") {
  vi.resetModules();
  if (pointer !== "none") vi.stubGlobal("matchMedia", (query: string) => ({ matches: query === "(pointer: coarse)" && pointer === "coarse" }));
  const { OrganizationRowView } = await import("../client/organization-row");
  const { DenseSessionRow } = await import("../client/dense-session-row");
  const { SessionActionsMenu } = await import("../client/session-actions-menu");
  const { sessionEntry } = await import("./session-fixtures");
  const entry = sessionEntry("qa", { title: "QA • review" });
  const onPress = () => {};
  const style = (tree: ReactNode, match: (node: Element) => boolean) => {
    const found = elements(tree).find((node) => node.type === "Pressable" && match(node))!.props.style;
    return (typeof found === "function" ? found({ pressed: false }) : found) as { minHeight?: number; width?: number };
  };
  const row = OrganizationRowView({ row: { kind: "session", key: "session:qa", parentKey: "root", depth: 1, entry } as never, colors, compact: false, disabled: false, arranging: true, selected: false, favorite: false,
    onToggle: onPress, onMove: onPress, onSelect: onPress,
    children: <DenseSessionRow entry={entry} colors={colors} clock={{ now: Date.parse("2026-10-22T12:00:00Z"), zone: "UTC" }} opened={null} onPress={onPress}
      mode={{ kind: "open", actions: <SessionActionsMenu entry={entry} colors={colors} actions={[]} /> }} /> });
  const testID = (id: string) => (node: Element) => node.props.testID === id;
  const menu = style(row, testID("session-actions-qa")), arrange = style(row, (node) => String(node.props.accessibilityLabel) === "Reorder QA • review");
  return { body: style(row, testID("session-row-body")).minHeight, menu: [menu.width, menu.minHeight], arrange: [arrange.width, arrange.minHeight] };
}
afterEach(() => { vi.unstubAllGlobals(); vi.resetModules(); });
describe("wide session row touch targets", () => {
  // The row stays 44pt high; every button in it keeps the one control height, for a finger and a mouse.
  it.each([["none", "a native app"], ["coarse", "a tablet or touch-screen browser"], ["fine", "a mouse or trackpad"]] as const)("gives the row's buttons the control height at any width (%s: %s)", async (pointer, _where) => {
    expect(await rowTargets(pointer)).toEqual({ body: 44, menu: [40, 40], arrange: [40, 40] });
  });
});
describe("disclosure touch targets", () => {
  it.each([["none", "a native app"], ["coarse", "a phone or tablet browser"], ["fine", "a mouse or trackpad"]] as const)("gives every disclosure the control height (%s: %s)", async (pointer, _where) => {
    expect(await heights(pointer)).toEqual({ disclosure: 40, small: 40, details: 40 });
  });
});
describe("chip, select, tab, menu and Back touch targets", () => {
  // Real heights, not a hit slop: React Native Web ignores hitSlop.
  it.each([["none", "a native app", 44], ["coarse", "a phone or tablet browser", 44], ["fine", "a mouse or trackpad", 32]] as const)("gives every one the control height in both layouts; only menu rows follow the pointer (%s: %s)", async (pointer, _where, menuItem) => {
    expect(await controls(pointer)).toEqual({ chip: 40, compactChip: 40, select: 40, filters: 40, clear: 40, tab: 40, more: 40, small: [40, 40], menuItem, back: [40, 40] });
  });
});

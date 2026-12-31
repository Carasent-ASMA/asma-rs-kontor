import { isValidElement, type ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { PluginTheme } from "@getpaseo/plugin";

const fixture = vi.hoisted(() => ({ native: false, helpTexts: [] as string[], note: null as "left" | "right" | null, cleanup: undefined as void | (() => void), dismiss: vi.fn(), hold: vi.fn() }));
vi.mock("react", async (original) => ({ ...await original<typeof import("react")>(), useRef: (current: unknown) => ({ current }), useEffect: (run: () => void | (() => void)) => { fixture.cleanup = run(); },
  useState: () => [fixture.note, (value: "left" | "right" | null) => { fixture.note = value; }] }));
vi.mock("react-native", () => ({ Platform: { get OS() { return fixture.native ? "ios" : "web"; } }, Pressable: "Pressable", Text: "Text", View: "View", useWindowDimensions: () => ({ width: 390, height: 844 }) }));
vi.mock("../client/control-help", () => ({ useActionHelp: (text: string) => { fixture.helpTexts.push(text); return { bindings: {}, dismiss: fixture.dismiss, hold: fixture.hold }; } }));
vi.mock("@getpaseo/plugin/client/react-native", () => ({ Icon: "Icon" }));
import { SessionLayoutControl } from "../client/session-layout-control";
import { textPrimary } from "../client/session-status-ink";

type Element = { type: unknown; props: Record<string, unknown> };
const walk = (node: ReactNode): Element[] => Array.isArray(node) ? node.flatMap(walk)
  : isValidElement<{ children?: ReactNode }>(node) ? [node as Element, ...walk(node.props.children)] : [];
const colors = { foreground: "#fafafa", foregroundMuted: "#a1a5a4", surface0: "#181b1a", surface1: "#181b1a", surface2: "#272a29", accent: "#20744a", border: "#252b2a" } as PluginTheme["colors"];
afterEach(() => { fixture.cleanup?.(); fixture.cleanup = undefined; fixture.native = false; fixture.note = null; fixture.helpTexts = []; vi.clearAllMocks(); });

function mount(value: "grouped" | "flat", disabled?: string) {
  const onChange = vi.fn();
  const tree = SessionLayoutControl({ value, colors, onChange, disabled });
  const buttons = walk(tree).filter((node) => node.type === "Pressable");
  expect(buttons).toHaveLength(1);
  const button = buttons[0]!;
  return { tree, button, onChange, press: (left = 0) => (button.props.onPress as (event: object) => void)({ nativeEvent: { pageX: left + 20, locationX: 20 } }),
    look: (state = {}) => (button.props.style as (state: object) => Record<string, unknown>)(state),
    icon: walk(tree).find((node) => node.type === "Icon")! };
}

describe("Grouped view toggle", () => {
  it("is one unpressed button over the plain list, whose help says what the tree does", () => {
    const { button, icon, look, press, onChange } = mount("flat");
    expect(button.props).toMatchObject({ testID: "sessions-tree-view", accessibilityRole: "button", accessibilityLabel: "Grouped view", "aria-pressed": false, accessibilityState: { selected: false } });
    expect(fixture.helpTexts).toEqual(["Grouped view. Show sessions in groups, such as desks and workstreams, instead of one plain list."]);
    expect(button.props.accessibilityHint).toBe(fixture.helpTexts[0]);
    expect(look()).toMatchObject({ borderWidth: 1, borderColor: colors.border, minWidth: 40, minHeight: 40 });
    expect(icon.props).toMatchObject({ name: "ListTree", color: colors.foregroundMuted });
    press();
    expect(onChange).toHaveBeenCalledExactlyOnceWith("grouped"); expect(fixture.dismiss).toHaveBeenCalledOnce();
  });

  it("shows the tree as pressed with a primary border and icon, and returns to the plain list", () => {
    const { button, icon, look, press, onChange } = mount("grouped");
    expect(button.props).toMatchObject({ accessibilityLabel: "Grouped view", "aria-pressed": true, accessibilityState: { selected: true } });
    expect(fixture.helpTexts).toEqual(["Grouped view is on. Press to show sessions in one plain list again."]);
    expect(look()).toMatchObject({ borderWidth: 1, borderColor: textPrimary(colors), minWidth: 40, minHeight: 40 });
    // A click also focuses on the web: it adds nothing, and the browser rings keyboard focus itself. Native focus is keyboard-only.
    vi.stubGlobal("document", {});
    expect(look({ focused: true })).toEqual(look()); expect(look()).not.toHaveProperty("outlineWidth");
    vi.unstubAllGlobals();
    expect(look({ focused: true })).toMatchObject({ borderColor: colors.foreground });
    expect(icon.props.color).toBe(textPrimary(colors));
    press();
    expect(onChange).toHaveBeenCalledExactlyOnceWith("flat");
  });

  it.each([false, true])("says why it cannot be changed and changes nothing (native: %s)", (native) => {
    fixture.native = native;
    const why = "Grouped view can only be changed on the original server.";
    const { tree, button, look, press, onChange } = mount("flat", why);
    expect((tree as Element).props["aria-disabled"]).toBe(true);
    expect(button.props).toMatchObject({ accessibilityHint: why, accessibilityState: { selected: false, disabled: true } });
    expect(look().opacity).toBe(0.5);
    // A native tap must not enter tooltip measurement; on the web a press shows the reason in the shared help.
    expect(fixture.helpTexts).toEqual([native ? "" : why]);
    press();
    expect(onChange).not.toHaveBeenCalled(); expect(fixture.hold).toHaveBeenCalledTimes(native ? 0 : 1);
    expect(fixture.note).toBe(native ? "left" : null);
  });

  it("shows the reason in its own note on a native tap, on the side with room, until a second tap or a short time", () => {
    vi.useFakeTimers(); fixture.native = true;
    const why = "Grouped view is not ready: the saved view is not readable yet.";
    const note = (tree: ReactNode) => walk(tree).find((node) => node.props.testID === "sessions-tree-view-note");
    const first = mount("flat", why);
    expect(note(first.tree)).toBeUndefined();
    first.press(340);
    const shown = mount("flat", why);
    expect(note(shown.tree)!.props).toMatchObject({ pointerEvents: "none", style: { position: "absolute", right: 0 } });
    expect(walk(note(shown.tree) as unknown as ReactNode).find((node) => node.type === "Text")!.props.children).toBe(why);
    // Once the tree is available again there is nothing to explain.
    expect(note(mount("flat").tree)).toBeUndefined();
    shown.press(340); expect(fixture.note).toBeNull();
    fixture.note = "left"; mount("flat", why); vi.advanceTimersByTime(4000);
    expect(fixture.note).toBeNull();
    vi.useRealTimers();
  });
});

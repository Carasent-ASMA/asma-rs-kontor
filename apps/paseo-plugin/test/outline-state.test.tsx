import { beforeEach, describe, expect, it, vi } from "vitest";

const harness = await vi.hoisted(async () => { const { deferredReact } = await import("./hermes-scoping"); const box = { current: deferredReact(), fresh: () => { box.current = deferredReact(); } }; return box; });
vi.mock("react", async (original) => ({ ...(await original<typeof import("react")>()), ...Object.fromEntries((["useState", "useRef", "useMemo", "useCallback", "useEffect"] as const).map((name) => [name, (...args: unknown[]) => (harness.current.react[name] as (...args: unknown[]) => unknown)(...args)])) }));
vi.mock("react-native", () => ({ ActivityIndicator: "ActivityIndicator", Easing: { linear: (t: number) => t }, Pressable: "Pressable", ScrollView: "ScrollView", Text: "Text", View: "View", useWindowDimensions: () => ({ fontScale: 1 }) }));
vi.mock("@getpaseo/plugin/client/react-native", () => ({ Icon: "Icon", TextInput: "TextInput" }));
vi.mock("../client/composer-pulse", () => ({ ComposerPulse: "ComposerPulse" }));
vi.mock("../client/control-help", () => { const help = () => ({ bindings: {}, dismiss: () => {}, hold: () => {}, forget: () => {} }); return { useControlHelp: help, useActionHelp: help }; });

import { CountFilter } from "../client/count-filter";
import { QuickToolbarButton } from "../client/mobile-quick-toolbar";
import { NoticeAction } from "../client/notice-tray";
import { Action, IconButton, type Colors } from "../client/page-controls";
import { outlineFrame, readableInk, TEXT_PRIMARY, textPrimary } from "../client/session-status-ink";

type Element = { type?: unknown; props: Record<string, unknown> };
const walk = (node: unknown): Element[] => !node || typeof node !== "object" ? [] : Array.isArray(node) ? node.flatMap(walk) : [node as Element, ...walk((node as Element).props.children)];
const LIGHT = { foreground: "#1a1a1e", foregroundMuted: "#71717a", surface0: "#ffffff", surface1: "#fafafa", surface2: "#f4f4f5", border: "#e4e4e7", accent: "#20744A", statusDanger: "#b00020" } as Colors;
const DARK = { foreground: "#fafafa", foregroundMuted: "#A1A5A4", surface0: "#181B1A", surface1: "#1E2120", surface2: "#272A29", border: "#252B2A", accent: "#20744A", statusDanger: "#ff8080" } as Colors;

beforeEach(() => harness.fresh());

describe("desktop tabs", () => {
  const blue = { ...DARK, accent: "#9cbfff" };
  it.each([["dark", DARK, TEXT_PRIMARY.dark], ["light", LIGHT, TEXT_PRIMARY.light], ["Kontor blue", blue, textPrimary(blue)]] as const)("%s: the selected tab and More take one color for label and line, without fill or rounded corners", (_theme, colors, ink) => {
    expect(textPrimary(colors)).toBe(ink);
    for (const kind of [{ tab: true }, { trailing: "▾", expanded: false }]) {
      const look = (selected: boolean, pressed = false) => {
        harness.fresh();
        const tree = harness.current.render(() => { let node = <Action label="Plan" colors={colors} onPress={() => {}} selected={selected} {...kind} /> as unknown as Element; while (typeof node.type === "function") node = (node.type as (props: unknown) => Element)(node.props); return node; });
        const nodes = walk(tree), button = nodes.find((node) => node.type === "Pressable")!;
        return { box: (button.props.style as (state: object) => Record<string, unknown>)({ pressed }), label: nodes.find((node) => node.type === "Text" && node.props.children === "Plan")!.props.style as Record<string, unknown> };
      };
      const on = look(true), off = look(false);
      expect(on.box).toMatchObject({ borderBottomColor: ink, borderBottomWidth: 3, minHeight: 40, backgroundColor: undefined });
      expect(on.label).toMatchObject({ color: ink, fontWeight: "600" });
      expect(off.box).toEqual({ ...on.box, borderBottomColor: "transparent" });
      expect(off.label).toMatchObject({ color: colors.foregroundMuted, fontWeight: "400" });
      expect(on.box).not.toHaveProperty("borderRadius");
      expect(look(true, true).box.backgroundColor).toBe(colors.surface2);
    }
  });
});

describe("desktop tab labels and keys", () => {
  const draw = (props: object, onPress = () => {}) => {
    harness.fresh();
    let node = harness.current.render(() => { let next = <Action label="Plan" colors={DARK} onPress={onPress} {...props} /> as unknown as Element; while (typeof next.type === "function") next = (next.type as (props: unknown) => Element)(next.props); return next; });
    const nodes = walk(node), button = nodes.find((next) => next.type === "Pressable")!;
    return { button, box: (button.props.style as (state: object) => Record<string, unknown>)({}), label: nodes.find((next) => next.type === "Text" && next.props.children === "Plan")!.props.style as Record<string, unknown> };
  };
  it("are 14/20 on the strip only, and keep the width of the bold label", () => {
    for (const kind of [{ tab: true }, { trailing: "▾", expanded: false }]) for (const selected of [true, false]) {
      const { box, label } = draw({ ...kind, selected, width: 80 });
      expect(label).toMatchObject({ fontSize: 14, lineHeight: 20 });
      expect(box.minWidth).toBe(80);
    }
    expect(draw({ tab: true, stacked: true, selected: true }).label).toMatchObject({ fontSize: 12, lineHeight: 16 });
    expect(draw({}).label).toMatchObject({ fontSize: 13 });
  });
  it("select on Space once, as on Enter", () => {
    vi.stubGlobal("document", {});
    const press = vi.fn(), key = { key: " ", preventDefault: vi.fn(), stopPropagation: vi.fn() };
    const down = draw({ tab: true }, press).button.props.onKeyDown as (event: object) => void;
    down(key); down({ ...key, repeat: true }); down({ ...key, key: "Enter" });
    expect(press).toHaveBeenCalledOnce();
    // A plain button already gets Space from the web.
    expect(draw({}).button.props).not.toHaveProperty("onKeyDown");
    vi.unstubAllGlobals();
  });
});

describe("secondary outline buttons", () => {
  it("take the chosen green of each green theme, and a readable primary as it is", () => {
    // The one place that repeats the two values.
    expect(TEXT_PRIMARY).toEqual({ dark: "#37C87F", light: "#00803F" });
    for (const [colors, ink] of [[DARK, TEXT_PRIMARY.dark], [LIGHT, TEXT_PRIMARY.light]] as const) {
      expect(textPrimary(colors)).toBe(ink);
      expect(readableInk(ink, colors, 4.5)).toBe(ink);
    }
    expect(textPrimary({ ...DARK, accent: "#9cbfff" })).toBe("#9cbfff");
    expect(textPrimary({ ...LIGHT, accent: "" })).toBe(LIGHT.foreground);
  });

  it("lighten any other too-dark primary only until it reads as text", () => {
    const dark = { ...DARK, accent: "#24478f" }, ink = textPrimary(dark);
    expect([dark.accent, dark.foreground]).not.toContain(ink);
    expect(readableInk(ink, dark, 4.5)).toBe(ink);
  });

  it.each([["light", LIGHT, 2], ["dark", DARK, 1]] as const)("turn on with the %s theme's border, taking any extra width from the padding, so nothing moves", (_theme, colors, width) => {
    for (const on of [false, true]) {
      const frame = outlineFrame(colors, on, 9, 5);
      expect([frame.borderWidth, frame.borderWidth + frame.paddingHorizontal, frame.borderWidth + frame.paddingVertical]).toEqual([on ? width : 1, 10, 6]);
    }
  });

  const shared = { colors: DARK, onPress: () => {} };
  it.each([
    ["a state tile", (on: boolean) => <QuickToolbarButton {...shared} label="Errors" icon="CircleAlert" iconColor="#ff8080" selected={on} count={{ text: "3", label: "3 sessions" } as never} />],
    ["the Running tile", (on: boolean) => <QuickToolbarButton {...shared} label="Running" icon="Play" iconNode={<></>} selected={on} count={{ text: "9", label: "9 sessions" } as never} />],
    ["a small toggle", (on: boolean) => <Action {...shared} small icon="List" label="Weeks" selected={on} />],
    ["a count filter", (on: boolean) => <CountFilter {...shared} label="Open" value={3} total={9} tone="#ff8080" selected={on} />],
  ])("%s: primary border, primary label and icon, no check mark", (_name, draw) => {
    for (const on of [true, false]) {
      harness.fresh();
      const tree = harness.current.render(() => { let node = draw(on) as unknown as Element; while (typeof node.type === "function") node = (node.type as (props: unknown) => Element)(node.props); return node; });
      const nodes = walk(tree), button = nodes.find((node) => node.type === "Pressable")!;
      const style = (button.props.style as (state: object) => Record<string, unknown>)({ pressed: false });
      expect(style).toMatchObject(on ? { borderWidth: 1, borderColor: textPrimary(DARK) } : { borderWidth: 1, borderColor: DARK.border });
      expect(nodes.some((node) => node.props.name === "Check")).toBe(false);
      const inks = nodes.filter((node) => node.type === "Icon" || node.type === "Text").map((node) => node.type === "Icon" ? node.props.color : (node.props.style as { color: string }).color);
      expect(inks.length).toBeGreaterThan(0);
      if (on) expect(new Set(inks)).toEqual(new Set([textPrimary(DARK)])); else expect(inks).not.toContain(textPrimary(DARK));
    }
  });

  it.each([
    ["Filter", (open: boolean) => <QuickToolbarButton {...shared} label="Filter" icon="ListFilter" caption="Filter" expanded={open} />],
    ["Kontor", () => <QuickToolbarButton {...shared} label="Kontor" icon="Building2" caption="Kontor" />],
    ["a small menu button", (open: boolean) => <Action {...shared} small icon="History" label="Start or switch" expanded={open} />],
    ["an icon menu button", (open: boolean) => <IconButton {...shared} icon="History" label="Start or switch" expanded={open} />],
    ["a notice action", (open: boolean) => <NoticeAction {...shared} icon="Info" accessibilityLabel="Details" help="Details" expanded={open} />],
  ])("%s keeps its normal look while open, and after a click on the web", (_name, draw) => {
    const look = (open: boolean, focused: boolean) => {
      harness.fresh();
      const tree = harness.current.render(() => { let node = draw(open) as unknown as Element; while (typeof node.type === "function") node = (node.type as (props: unknown) => Element)(node.props); return node; });
      const nodes = walk(tree), button = nodes.find((node) => node.type === "Pressable")!;
      return [(button.props.style as (state: object) => unknown)({ pressed: false, focused }), nodes.filter((node) => node.type === "Icon" || node.type === "Text").map((node) => node.props.color ?? node.props.style)];
    };
    vi.stubGlobal("document", {});
    try { for (const open of [false, true]) for (const focused of [false, true]) expect(look(open, focused)).toEqual(look(false, false)); }
    finally { vi.unstubAllGlobals(); }
  });
});

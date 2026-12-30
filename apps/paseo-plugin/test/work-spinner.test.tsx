import { createRef, isValidElement, type ReactElement } from "react";
import type { Animated } from "react-native";
import { afterEach, describe, expect, it, vi } from "vitest";
import { findSvgIconProblem } from "@getpaseo/plugin";

const harness = await vi.hoisted(async () => { const { deferredReact } = await import("./hermes-scoping"); const box = { current: deferredReact(), fresh: () => { box.current = deferredReact(); } }; return box; });
const clock = vi.hoisted(() => ({ retained: 0 }));
vi.mock("react", async (original) => ({ ...await original<typeof import("react")>(),
  ...Object.fromEntries((["useRef", "useMemo", "useEffect"] as const).map((name) => [name, (...args: unknown[]) => (harness.current.react[name] as (...values: unknown[]) => unknown)(...args)])),
  useId: () => ":r1:",
  useSyncExternalStore: (_subscribe: unknown, get: () => unknown) => get() }));
vi.mock("react-native", () => ({ Easing: { linear: (t: number) => t }, View: "View", Animated: { View: "Animated.View" }, AppState: { currentState: "active", addEventListener: () => ({ remove() {} }) } }));
vi.mock("@getpaseo/plugin/client/react-native", () => ({ Icon: "Icon" }));
vi.mock("../client/composer-pulse", async (original) => ({ ...await original<object>(), retainClock: () => { clock.retained++; return () => { clock.retained--; }; } }));

import { joinInstallations } from "../client/installations";
import type { Colors } from "../client/page-controls";
import { SubagentScope } from "../client/session-subagents";
import { SPINNER_RING, TEXT_PRIMARY } from "../client/session-status-ink";
import { WorkSpinnerMark, workSpinnerSvg } from "../client/work-spinner";
import { sessionEntry } from "./session-fixtures";

const dark = { surface0: "#181B1A" } as Colors, light = { surface0: "#ffffff" } as Colors;
type Element = ReactElement<Record<string, unknown>>;
/** The mark with a clock that only names its interpolation. */
function mark(motion: string, colors = dark) {
  const pulse = { clock: { interpolate: (ranges: object) => ranges } as unknown as Animated.Value, carrier: createRef<never>(), onLayout() {}, motion };
  return harness.current.render(() => WorkSpinnerMark({ colors, pulse })) as Element;
}
const rotation = (node: Element) => (node.props.style as { transform: { rotate: unknown }[] }).transform[0]!.rotate;
afterEach(() => { harness.current.unmount(); harness.fresh(); vi.useRealTimers(); });

describe("the work spinner", () => {
  it("draws Figma's three parts, only their two colors following the theme, each with a clip of its own", () => {
    for (const [colors, theme] of [[dark, "dark"], [light, "light"]] as const) {
      const svg = workSpinnerSvg(colors, ":r1:");
      expect(findSvgIconProblem(svg)).toBeNull();
      expect(svg).toContain(`<g clip-path="url(#kontor-spinner-r1)"><circle cx="6" cy="6" r="3"/>`);
      expect(svg.match(/fill="#[0-9A-F]{6}"/gi)).toEqual([`fill="${TEXT_PRIMARY[theme]}"`, `fill="${SPINNER_RING[theme]}"`]);
      expect(svg.match(/ id="[^"]*"/g)).toEqual([` id="kontor-spinner-r1"`]);
      expect(workSpinnerSvg(colors, ":r2:")).toContain(`<clipPath id="kontor-spinner-r2">`);
    }
    const shape = (colors: Colors) => workSpinnerSvg(colors, "").replace(/#[0-9A-F]{6}/gi, "");
    expect(shape(dark)).toBe(shape(light));
  });

  it("is a 12px mark that is not spoken and takes no press", () => {
    const node = mark("10");
    expect(node.props).toMatchObject({ "aria-hidden": true, accessible: false, accessibilityElementsHidden: true, importantForAccessibility: "no-hide-descendants", pointerEvents: "none", style: { width: 12, height: 12, flexShrink: 0 } });
    const icon = node.props.children as Element;
    expect(isValidElement(icon) && icon.type).toBe("Icon");
    expect(icon.props).toMatchObject({ size: 12, icon: { svg: workSpinnerSvg(dark, ":r1:") } });
  });

  it("turns three times clockwise in one loop of the shared clock", () => {
    expect(rotation(mark("10"))).toEqual({ inputRange: [0, 1], outputRange: ["0deg", "1080deg"] });
    expect(clock.retained).toBe(1);
  });

  it("stands still and keeps no clock with Reduce Motion, off the screen and in the background", () => {
    mark("10");
    // "11" is the foreground with Reduce Motion, "01" and "00" are the background or off the screen.
    for (const motion of ["11", "01", "00"]) {
      const still = mark(motion);
      expect(rotation(still)).toBe("0deg");
      expect(still.props.children).toBeTruthy();
      expect(clock.retained).toBe(0);
    }
  });
});

describe("a surface that counts its sessions' subagents", () => {
  const entries = [sessionEntry("p", { status: "running" }), { ...sessionEntry("c", { status: "running" }), parentAgentId: "p" }, sessionEntry("closed", { status: "closed" })];
  const draw = (props: Partial<Parameters<typeof SubagentScope>[0]> = {}) => (harness.current.render(() => SubagentScope({ hostId: "host-a", entries, live: true, ...props })) as Element).props.value;

  it("reads while it is mounted and open, once its server's Kontor is known, and keeps one map until a count changes", async () => {
    vi.useFakeTimers();
    const read = vi.fn(async ({ sessionIds }: { sessionIds: string[] }) => ({ sessions: sessionIds.map((id) => ({ id, working: 1 })) }));
    const before = draw();
    expect(before).toEqual(new Map([["p", 1]]));
    const leave = joinInstallations("host-a", { show() {}, hide() {}, open() {}, readSubagents: read });
    draw(); await vi.advanceTimersByTimeAsync(0);
    expect(read).toHaveBeenCalledExactlyOnceWith({ hostId: "host-a", sessionIds: ["c", "p"] });
    const counted = draw();
    expect(counted).toEqual(new Map([["p", 2], ["c", 1]]));
    expect(draw({ entries: [...entries] })).toBe(counted);
    draw({ enabled: false }); await vi.advanceTimersByTimeAsync(20_000);
    expect(read).toHaveBeenCalledTimes(1);
    draw(); await vi.advanceTimersByTimeAsync(0);
    expect(read).toHaveBeenCalledTimes(2);
    harness.current.unmount(); await vi.advanceTimersByTimeAsync(20_000);
    expect(read).toHaveBeenCalledTimes(2);
    leave();
  });
});

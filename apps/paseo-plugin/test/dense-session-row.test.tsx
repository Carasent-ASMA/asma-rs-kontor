import { isValidElement, type ReactElement, type ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

// Refs, state and effects persist across renders of one row.
const harness = await vi.hoisted(async () => { const { deferredReact } = await import("./hermes-scoping"); const box = { current: deferredReact(), fresh: () => { box.current = deferredReact(); } }; return box; });
vi.mock("react", async (original) => ({ ...await original<typeof import("react")>(),
  ...Object.fromEntries((["useState", "useRef", "useMemo", "useCallback", "useEffect"] as const).map((name) => [name, (...args: unknown[]) => (harness.current.react[name] as (...values: unknown[]) => unknown)(...args)])),
  useContext: () => undefined,
  useId: () => "help" }));
vi.mock("react-native", () => ({ Easing: { linear: (t: number) => t }, Platform: { OS: "web" }, View: "View", Text: "Text", Pressable: "Pressable", Image: "Image", ScrollView: "ScrollView",
  BackHandler: { addEventListener: () => ({ remove() {} }) } }));
vi.mock("@getpaseo/plugin/client/react-native", () => ({ Icon: "Icon", copyText: async () => {},
  Modal: Object.assign(function Modal() { return null; }, { Content: function ModalContent() { return null; } }) }));

const subagents = vi.hoisted(() => ({ working: undefined as number | undefined }));
vi.mock("../client/session-subagents", () => ({ useWorkingSubagents: () => subagents.working }));

import { DenseSessionRow, type DenseRowMode } from "../client/dense-session-row";
import type { SessionTotals } from "../client/session-row-format";
import { TEXT_PRIMARY } from "../client/session-status-ink";
import { WorkSpinner } from "../client/work-spinner";
import { sessionEntry } from "./session-fixtures";

type Element = ReactElement<Record<string, unknown>>;
function elements(value: ReactNode): Element[] {
  if (Array.isArray(value)) return value.flatMap(elements);
  if (!isValidElement<Record<string, unknown>>(value)) return [];
  return [value, ...elements(value.props.children as ReactNode)];
}
const byTestId = (tree: Element[], id: string) => tree.find((node) => node.props.testID === id)!;
const text = (node: Element) => elements(node).filter((child) => child.type === "Text").map((child) => [child.props.children].flat(Infinity).join("")).join("\n");

const NOW = Date.parse("2026-10-22T12:00:00.000Z");
const COLORS = { surface2: "#ddd", foreground: "#111", foregroundMuted: "#555", accent: "#00f", statusSuccess: "#080", statusWarning: "#850", statusDanger: "#b00" } as never;

function row(mode?: DenseRowMode, totals?: SessionTotals | null, note?: string, overrides: Parameters<typeof sessionEntry>[1] = {}) {
  harness.fresh();
  const onPress = vi.fn(), onSelectStart = vi.fn();
  const draw = (next = mode) => {
    const tree = elements(harness.current.render(() => DenseSessionRow({ entry: sessionEntry("agent-a", { title: "Route review", ...overrides }), colors: COLORS, clock: { now: NOW, zone: "UTC" },
      opened: null, totals, note, spokenDetail: "Native ID agent-a", mode: next, onPress, onSelectStart })));
    return { tree, body: byTestId(tree, "session-row-body"), state: byTestId(tree, "session-row-state") };
  };
  return { ...draw(), draw, onPress, onSelectStart };
}
const tap = (node: Element) => (node.props.onPress as () => void)();

afterEach(() => { vi.useRealTimers(); subagents.working = undefined; });

describe("DenseSessionRow", () => {
  it("marks the open session with a 2px bar over its square edge, moving nothing and leaving no outline after a click", () => {
    const draw = (current: boolean) => { harness.fresh(); return elements(harness.current.render(() => DenseSessionRow({ entry: sessionEntry("agent-a"), colors: COLORS, clock: { now: NOW, zone: "UTC" }, opened: null, current, onPress() {} }))); };
    const plain = draw(false), marked = draw(true);
    expect(byTestId(plain, "session-row-marker")).toBeUndefined();
    expect(byTestId(marked, "session-row-marker").props).toMatchObject({ pointerEvents: "none", style: { position: "absolute", left: 0, top: 0, bottom: 0, width: 2 } });
    // Only the fill differs between the two rows, so their content stands in the same place.
    expect(marked[0]!.props.style).toEqual({ ...(plain[0]!.props.style as object), backgroundColor: "#ddd" });
    expect(marked[0]!.props.style).toMatchObject({ borderRadius: 0 }); expect(marked[0]!.props.style).not.toHaveProperty("borderLeftWidth");
    const look = byTestId(marked, "session-row-body").props.style as (state: object) => Record<string, unknown>;
    vi.stubGlobal("document", {});
    expect(look({ focused: true })).toEqual(look({})); expect(look({})).toMatchObject({ borderRadius: 0, borderColor: "transparent" });
    vi.unstubAllGlobals();
    expect(look({ focused: true })).toMatchObject({ borderColor: "#111" });
  });

  it("keeps 4px above and below its content, and draws the groups' separator only when another session follows", () => {
    const style = (separated?: boolean) => { harness.fresh(); return elements(harness.current.render(() => DenseSessionRow({ entry: sessionEntry("agent-a"), colors: { ...(COLORS as object), border: "#ccc" } as never, clock: { now: NOW, zone: "UTC" }, opened: null, separated, onPress() {} })))[0]!.props.style; };
    expect(style()).toMatchObject({ paddingVertical: 4 }); expect(style()).not.toHaveProperty("borderBottomWidth");
    expect(style(true)).toMatchObject({ paddingVertical: 4, borderBottomWidth: 1, borderColor: "#ccc" });
  });

  it.each([["select", "checkbox"], ["pick", "radio"]] as const)("toggles once from the body in %s mode, with its %s inside the body", (kind, role) => {
    const { tree, body, onPress } = row({ kind, selected: false });
    expect(body.props.role).toBe(role);
    expect(body.props.accessibilityState).toEqual({ checked: false, disabled: false, busy: false });
    tap(body);
    expect(onPress).toHaveBeenCalledTimes(1);
    const inside = elements(body);
    expect(inside).toContain(byTestId(tree, "session-row-choice"));
    expect(inside.filter((node) => node.props.onPress)).toEqual([body]);
  });

  it("leads with a plain state icon inside the row, which takes no press or focus and explains itself to the mouse", () => {
    const { body, state, tree } = row();
    expect(state.type).toBe("View"); expect(elements(body)).toContain(state);
    expect(tree.filter((node) => node.props.onPress)).toEqual([body]);
    expect(state.props).toMatchObject({ accessibilityElementsHidden: true, importantForAccessibility: "no-hide-descendants", style: { width: 32, height: 32 } });
    expect(state.props).not.toHaveProperty("accessibilityRole"); expect(state.props).not.toHaveProperty("onFocus");
    // The mark never takes the press itself: redrawn mid-press, it would lose the click.
    expect(elements(state)[1]!.props.pointerEvents).toBe("none");
    expect(state.props.onPointerEnter).toBeTypeOf("function"); expect(state.props.onPointerLeave).toBeTypeOf("function");
  });

  it.each(["idle", "closed"] as const)("distinguishes an unread finished turn from a question on %s sessions", status => {
    const { body, tree } = row(undefined, undefined, undefined, { status, requiresAttention: true, attentionReason: "finished" });
    expect(body.props.accessibilityLabel).toContain("Turn finished");
    expect(text(byTestId(tree, "session-row-origin"))).toContain("Turn finished");
  });

  it("never announces a finished turn over a live state, a permission request or a cleared notice", () => {
    const finished = { requiresAttention: true, attentionReason: "finished" as const };
    for (const patch of [{ status: "running" as const }, { status: "error" as const }, { needsInput: true }, { requiresAttention: false }]) {
      const { body } = row(undefined, undefined, undefined, { ...finished, ...patch });
      expect(body.props.accessibilityLabel).not.toContain("Turn finished");
    }
  });

  it("shows reported background work on the row note and keeps it spoken", () => {
    const running = row(undefined, undefined, undefined, { backgroundWork: { count: 2, runningCount: 1 } });
    expect(text(byTestId(running.tree, "session-row-note"))).toBe("2 background tasks · 1 running");
    expect(running.body.props.accessibilityLabel).toContain("2 background tasks · 1 running");

    // Reported work with nothing running is "waiting", so a heartbeat cannot read as work in progress.
    const waiting = row(undefined, undefined, undefined, { backgroundWork: { count: 1, runningCount: 0 } });
    expect(text(byTestId(waiting.tree, "session-row-note"))).toBe("1 background task · waiting");

    // A reported zero and a host that reports no field both show nothing.
    expect(byTestId(row(undefined, undefined, undefined, { backgroundWork: { count: 0 } }).tree, "session-row-note")).toBeUndefined();
    expect(byTestId(row().tree, "session-row-note")).toBeUndefined();
  });

  it("starts the note with the working subagents, speaks that they work, and turns a spinner only while something runs", () => {
    const look = (working: number | undefined, backgroundWork?: { count: number; runningCount?: number }, note?: string) => {
      subagents.working = working;
      const { tree, body } = row(undefined, undefined, note, { backgroundWork });
      const line = byTestId(tree, "session-row-note");
      return { note: line && text(line), spoken: body.props.accessibilityLabel, spinners: tree.filter((node) => node.type === WorkSpinner).length };
    };
    expect(look(2, { count: 1 }, "Earlier error")).toEqual({ note: "2 subagents · 1 background task · Earlier error", spoken: expect.stringContaining("2 subagents working · 1 background task · Earlier error"), spinners: 1 });
    expect(look(1)).toEqual({ note: "1 subagent", spoken: expect.stringContaining("1 subagent working"), spinners: 1 });
    expect(look(undefined, { count: 1 })).toMatchObject({ note: "1 background task", spinners: 1 });
    expect(look(0, { count: 1, runningCount: 0 }, "Earlier error")).toMatchObject({ note: "1 background task · waiting · Earlier error", spinners: 0 });
    expect(look(0, undefined, "Earlier error")).toMatchObject({ note: "Earlier error", spinners: 0 });
    for (const nothing of [0, undefined]) expect(look(nothing)).toMatchObject({ note: undefined, spinners: 0 });
  });

  it("toggles a selectable row once on Space, ignoring a held key and other keys", () => {
    const { body, onPress } = row({ kind: "select", selected: false });
    const key = (name: string, repeat = false) => (body.props.onKeyDown as (event: object) => void)({ key: name, repeat, preventDefault: () => {}, stopPropagation: () => {} });
    key(" "); key(" ", true); key("a");
    expect(onPress).toHaveBeenCalledTimes(1);
    expect(row().body.props.onKeyDown).toBeUndefined();
  });

  it("keeps a row that cannot be chosen in Tab with its reason spoken, and Space leaves it alone", () => {
    const { body, onPress } = row({ kind: "select", selected: false, unavailable: "Archived sessions are not selected." });
    expect(body.props).toMatchObject({ disabled: true, tabIndex: 0, "aria-disabled": true });
    expect(body.props.accessibilityLabel).toContain("Archived sessions are not selected.");
    (body.props.onKeyDown as (event: object) => void)({ key: " ", preventDefault: () => {}, stopPropagation: () => {} });
    expect(onPress).not.toHaveBeenCalled();
  });

  it("draws a checked mark in the green of primary text, light and dark", () => {
    const mark = (colors: object) => {
      harness.fresh();
      const tree = elements(harness.current.render(() => DenseSessionRow({ entry: sessionEntry("agent-a", { title: "Route review" }), colors: colors as never, clock: { now: NOW, zone: "UTC" },
        opened: null, mode: { kind: "select", selected: true }, onPress: vi.fn() })));
      return elements(byTestId(tree, "session-row-choice")!).find((node) => node.props.name === "CircleCheck")!.props.color;
    };
    // The prototype host's two palettes; the forest green itself is 2.5:1 on the dark row surface.
    const light = { surface0: "#ffffff", surface1: "#fafafa", surface2: "#f4f4f5", foreground: "#1a1a1e", foregroundMuted: "#71717a", accent: "#20744A" };
    const dark = { surface0: "#181B1A", surface1: "#1E2120", surface2: "#272A29", foreground: "#fafafa", foregroundMuted: "#A1A5A4", accent: "#20744A" };
    expect(mark(light)).toBe(TEXT_PRIMARY.light);
    expect(mark(dark)).toBe(TEXT_PRIMARY.dark);
  });

  it("keeps an unavailable choice listed but not pressable, and says why", () => {
    const { tree, body } = row({ kind: "select", selected: false, unavailable: "Archived sessions are not selected for archive." });
    expect(body.props).toMatchObject({ disabled: true, "aria-disabled": true, accessibilityState: { checked: false, disabled: true } });
    expect(body.props.accessibilityLabel).toContain("Archived sessions are not selected for archive.");
    expect(byTestId(tree, "session-row-choice").props.style).toMatchObject({ opacity: 0.4 });
  });

  it("shows and speaks the note, and speaks the detail without showing it", () => {
    const { tree, body } = row(undefined, undefined, "Earlier error · now closed");
    expect(text(byTestId(tree, "session-row-note"))).toBe("Earlier error · now closed");
    expect(body.props.accessibilityLabel).toContain("Earlier error · now closed");
    expect(body.props.accessibilityLabel).toContain("Native ID agent-a");
    expect(text(tree[0]!)).not.toContain("Native ID agent-a");
  });

  it("fills the whole row under the mouse, icon and menu included, as the open session does but without its bar", () => {
    harness.fresh();
    const listeners = new Map<string, (event: { pointerType?: string }) => void>();
    const element = { addEventListener: (type: string, listener: (event: { pointerType?: string }) => void) => { listeners.set(type, listener); }, removeEventListener() {} };
    const draw = () => elements(harness.current.render(() => {
      const node = DenseSessionRow({ entry: sessionEntry("agent-a"), colors: COLORS, clock: { now: NOW, zone: "UTC" }, opened: null, onPress() {} }) as Element;
      (node.props.ref as { current: unknown }).current = element; // As React does, before the effects run.
      return node;
    }));
    const fill = (tree: Element[]) => (tree[0]!.props.style as { backgroundColor?: string }).backgroundColor;
    expect(fill(draw())).toBeUndefined();
    listeners.get("pointerenter")!({ pointerType: "mouse" });
    const over = draw();
    expect(fill(over)).toBe("#ddd");
    expect(byTestId(over, "session-row-marker")).toBeUndefined();
    // The body draws no hover of its own, so the row reads as one.
    expect((byTestId(over, "session-row-body").props.style as (state: object) => { backgroundColor?: string })({ pressed: false, hovered: true }).backgroundColor).toBeUndefined();
    listeners.get("pointerleave")!({});
    expect(fill(draw())).toBeUndefined();
    listeners.get("pointerenter")!({ pointerType: "touch" });
    expect(fill(draw())).toBeUndefined();
  });

  it("fills a chosen row whole, and not one that cannot be chosen", () => {
    const fill = (mode: DenseRowMode) => (row(mode).tree[0]!.props.style as { backgroundColor?: string }).backgroundColor;
    expect(fill({ kind: "select", selected: true })).toBe("#ddd");
    expect(fill({ kind: "select", selected: false })).toBeUndefined();
  });

  it("enters selection on a long press of the body", () => {
    const { body, onPress, onSelectStart } = row();
    (body.props.onLongPress as () => void)();
    expect(onSelectStart).toHaveBeenCalledTimes(1);
    expect(onPress).not.toHaveBeenCalled();
  });

  it("labels provider cumulative values in visible and spoken row content", () => {
    const { tree, body } = row(undefined, { input: 1200, output: 8, scope: "provider-cumulative", source: "Fixture cumulative; history unverified" });
    expect(text(byTestId(tree, "session-row-tokens"))).toBe("reported ↓ 1.2k   ↑ 8");
    expect(body.props.accessibilityLabel).toContain("Provider-reported cumulative: 1.2k input, 8 output tokens");
    expect(body.props.accessibilityLabel).not.toContain("Session totals:");
  });

  it.each([["absent", undefined], ["null", null], ["both unknown", { input: null, output: null }]] as const)("reads unknown totals as dashes, never zero, when %s", (_, totals) => {
    const { tree, body } = row(undefined, totals);
    expect(text(byTestId(tree, "session-row-tokens"))).toBe("↓ —   ↑ —");
    expect(body.props.accessibilityLabel).toContain("Session token totals unknown");
  });
});

it("keeps recorded partial usage on one compact line with exact values left to Details", () => {
 const { tree, body } = row(undefined, { input: null, output: null, scope: "provider-cumulative", source: "Fork cumulative unqualified",
  recordedChildUsage: { scope: "recorded-child-responses", label: "Recorded child response usage", qualification: "Excludes parent history; completeness and billing unverified.", input: 451_900_000, output: 1_700_000, total: 453_600_000, responses: 2048 } });
 const counts = byTestId(tree, "session-row-tokens");
 expect(text(counts)).toBe("Recorded ↓451.9m · ↑1.7m");
 expect(counts.props.numberOfLines).toBe(1);
 expect(tree.some(node => node.props.testID === "session-row-recorded-child-usage")).toBe(false);
 expect(text(body)).not.toContain("completeness"); expect(text(body)).not.toContain("451,900,000");
 expect(body.props.accessibilityLabel).toContain("Partial child response usage");
 expect(body.props.accessibilityLabel).toContain("Details");
});

it("keeps the asked age in the row's right column and shortens the origin before it", () => {
  type Overrides = NonNullable<Parameters<typeof sessionEntry>[1]> & { lastUserMessageAt?: string | null };
  const draw = (overrides: Overrides) => {
    harness.fresh();
    const tree = elements(harness.current.render(() => DenseSessionRow({
      entry: { ...sessionEntry("agent-a", overrides), lastUserMessageAt: overrides.lastUserMessageAt ?? null },
      colors: COLORS, clock: { now: NOW, zone: "UTC" }, opened: null, originTime: "asked", onPress: vi.fn(),
    })));
    return [byTestId(tree, "session-row-origin").props.children].flat(Infinity) as Element[];
  };
  // The place takes the line that is left and truncates there; the age is its own element, aligned on the row's right edge.
  const [lead, age] = draw({ title: "LSA • ADHOC • align the asked age", workspaceName: "TSW • ASMA-9760 a long workspace name", lastUserMessageAt: "2026-10-22T11:55:00.000Z" });
  expect(text(lead!)).toContain("LSA · ADHOC"); expect(text(lead!)).toContain("a long workspace name");
  expect(lead!.props).toMatchObject({ numberOfLines: 1, style: { flex: 1, minWidth: 0 } });
  expect(age!.props).toMatchObject({ testID: "session-row-origin-age", numberOfLines: 1, style: { flexShrink: 0, textAlign: "right", fontVariant: ["tabular-nums"] } });
  expect(text(age!)).toBe("asked 5m");
  // An origin that is only the age still holds the right column, behind the spacer that takes the line.
  const [spacer, onlyAge] = draw({ title: "loose", workspaceName: null, workspaceId: null, projectName: null, cwd: "", lastUserMessageAt: "2026-10-22T11:55:00.000Z" });
  expect(spacer!.type).toBe("View"); expect(spacer!.props.style).toEqual({ flex: 1 });
  expect(onlyAge!.props.testID).toBe("session-row-origin-age"); expect(text(onlyAge!)).toBe("asked 5m");
});

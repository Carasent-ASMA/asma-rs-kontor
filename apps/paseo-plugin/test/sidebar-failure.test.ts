import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const native = vi.hoisted(() => ({ os: "android", announce: vi.fn() }));
vi.mock("react-native", () => ({ Text: "Text", View: "View", Pressable: "Pressable",
  Platform: { get OS() { return native.os; } }, AccessibilityInfo: { announceForAccessibility: native.announce } }));
vi.mock("../client/page-controls", () => ({ CONTROL_HEIGHT: 40 }));

import { SidebarFailureBoundary, failureMessage, failurePlace } from "../client/sidebar-failure";

type Instance = { state: { failure: { message: string; at: string } | null }; setState: (next: unknown) => void; render: () => unknown;
  componentDidCatch: (error: unknown, info: { componentStack: string }) => void; componentDidUpdate: (previous: unknown, before: unknown) => void };
const Boundary = SidebarFailureBoundary as unknown as { new (props: unknown): Instance; getDerivedStateFromError: (error: unknown) => Instance["state"] };
const mount = (resetKey = "a") => {
  const instance = new Boundary({ colors: {}, resetKey, children: "sidebar" });
  instance.setState = (next) => { const value = typeof next === "function" ? next(instance.state) : next; if (value) instance.state = { ...instance.state, ...value }; };
  return instance;
};
const fail = (error: unknown, componentStack = "") => {
  const view = mount();
  view.state = Boundary.getDerivedStateFromError(error);
  view.componentDidCatch(error, { componentStack });
  return view;
};
const withStack = (stack: string) => Object.assign(new Error("boom"), { stack });

beforeEach(() => { native.os = "android"; native.announce.mockReset(); vi.spyOn(console, "warn").mockImplementation(() => {}); });
afterEach(() => { vi.restoreAllMocks(); });

describe("Kontor sidebar failure", () => {
  it("draws the sidebar until it fails, then the reason, the place and a way back", () => {
    expect(mount().render()).toBe("sidebar");
    const drawn = JSON.stringify(fail(new TypeError("undefined is not a function"), "\n    at DenseSessionRow (x:1:2)\n    at HostSidebar (x:3:4)").render());
    expect(drawn).toContain("undefined is not a function");
    expect(drawn).toContain("DenseSessionRow < HostSidebar");
    expect(drawn).toContain("Try again");
  });

  it("draws the sidebar again when another session opens, and not before", () => {
    const view = mount("b");
    view.state = Boundary.getDerivedStateFromError("plain text");
    view.componentDidUpdate({ resetKey: "b" }, view.state);
    // A failure that opening this session caused was not there before: it stays.
    view.componentDidUpdate({ resetKey: "a" }, { failure: null });
    expect(view.state.failure?.message).toBe("plain text");
    view.componentDidUpdate({ resetKey: "a" }, view.state);
    expect(view.render()).toBe("sidebar");
  });

  it("tells a screen reader what happened and why; the web's alert role already does", () => {
    fail(new Error("boom"));
    expect(native.announce).toHaveBeenCalledExactlyOnceWith("Kontor’s sidebar stopped working. boom");
    native.os = "web";
    fail(new Error("boom"));
    expect(native.announce).toHaveBeenCalledOnce();
  });

  it("survives thrown values that cannot be read, and a console or screen reader that fails", () => {
    const silent = Object.create(null) as unknown, guarded = Object.defineProperty(new Error("readable"), "stack", { get() { throw new Error("no stack"); } });
    const mute = Object.defineProperty(new Error(), "message", { get() { throw new Error("no message"); } });
    expect([silent, mute, new Error(""), undefined].map(failureMessage)).toEqual(["Unknown error", "Unknown error", "Unknown error", "undefined"]);
    expect([failureMessage(guarded), failurePlace(guarded, "\n    at HostSidebar (x:3:4)")]).toEqual(["readable", "HostSidebar"]);
    vi.mocked(console.warn).mockImplementation(() => { throw new Error("no console"); });
    native.announce.mockImplementation(() => { throw new Error("no reader"); });
    for (const error of [silent, mute, guarded]) expect(JSON.stringify(fail(error).render())).toContain("Try again");
  });

  it.each([
    ["Hermes", "TypeError: boom\n    at primaryInk (address at eval:1:9001)\n    at anonymous (address at eval:1:42)\n    at map (native)\n    at HostSidebar (address at eval:1:7)", "primaryInk:1:9001 < anonymous:1:42 < map"],
    ["V8", "TypeError: boom at start (of:1:1)\n    at C:\\app\\bundle.js:11:245\n    at react-stack-bottom-frame (C:\\app\\dom.js:23:20)\n    at async Object.run [as go] (http://host/b.js:5:6)", "anonymous:11:245 < react-stack-bottom-frame:23:20 < Object.run:5:6"],
    ["JavaScriptCore", "runRow@http://host/@scope/b.js:1:82\nhttp://host/b.js:4:5\nmap@[native code]\nHostSidebar@http://host/b.js:2:1", "runRow:1:82 < anonymous:4:5 < map"],
  ])("reads %s stacks", (_engine, stack, expected) => {
    expect(failurePlace(withStack(stack), null)).toBe(expected);
  });

  it("reads past a message whose own lines look like frames, and past none in JavaScriptCore", () => {
    const message = "bad row\n    at fakeOne (x:1:1)\n    at fakeTwo (x:2:2)\n    at fakeThree (x:3:3)";
    const real = (function throwing() { return new Error(message); })();
    expect(failurePlace(real, null)).toMatch(/^throwing:\d+:\d+/);
    expect(failurePlace(Object.assign(new Error("run"), { stack: "runRow@http://host/b.js:1:82" }), null)).toBe("runRow:1:82");
    expect(failurePlace(Object.assign(new Error("42"), { stack: "runRow@http://host/b.js:1:42\nHostSidebar@http://host/b.js:2:9" }), null)).toBe("runRow:1:42 < HostSidebar:2:9");
    expect(failurePlace(Object.assign(new Error("42"), { stack: "http://host/b.js:1:42\nHostSidebar@http://host/b.js:2:9" }), null)).toBe("anonymous:1:42 < HostSidebar:2:9");
    expect(failurePlace(Object.assign(new Error("a\n    at fake (x:1:1)"), { stack: "Error [CODE]: a\n    at fake (x:1:1)\n    at run (address at eval:1:5)" }), null)).toBe("run:1:5");
  });

  it("keeps Kontor's own components from both stack shapes and names nothing it cannot read", () => {
    expect(failurePlace(null, "\n    at RCTView (<anonymous>)\n    at anonymous (address at eval:1:3)\n    at View (address at eval:1:5)\n    at DenseSessionRow (address at eval:1:6)\n    at HostSidebar (address at eval:1:7)")).toBe("DenseSessionRow < HostSidebar");
    expect(failurePlace(null, "\ndiv@unknown:0:0\nDenseSessionRow@http://host/b.js:1:9\nHostSidebar@http://host/b.js:2:1")).toBe("DenseSessionRow < HostSidebar");
    expect([failurePlace("text", null), failurePlace(withStack("TypeError: a@b"), undefined)]).toEqual(["", ""]);
  });

  it("stays free of class syntax for native", () => {
    expect(readFileSync(fileURLToPath(import.meta.resolve("../client/sidebar-failure.tsx")), "utf8")).not.toMatch(/^\s*(export )?class /m);
  });
});

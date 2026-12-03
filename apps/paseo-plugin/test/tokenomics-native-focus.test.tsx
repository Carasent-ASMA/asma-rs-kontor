import { afterEach, describe, expect, it, vi } from "vitest";
import type { ReactNode } from "react";

type NativeProps = { children?: ReactNode; onPress?(): void; onLayout?(event: { nativeEvent: { layout: { width: number; height: number } } }): void;
  onFocus?(): void; onBlur?(): void; accessibilityRole?: string; accessibilityLabel?: string; accessibilityState?: { expanded?: boolean; checked?: boolean };
  accessibilityElementsHidden?: boolean; importantForAccessibility?: string; accessibilityViewIsModal?: boolean; testID?: string; role?: string; tabIndex?: number };
type NativeNode = { measureInWindow?(callback: (...values: number[]) => void): void };

// Real React scheduling/effect cleanup and the actual popup host; native props/focus are observable DOM stand-ins.
// This proves JS ordering, not VoiceOver/TalkBack or a native rendering result.
const runtime = await vi.hoisted(async () => {
  const { createRequire } = await import("node:module"), { resolve } = await import("node:path");
  const renderer = createRequire(resolve(process.env.RENDERER_PACKAGE_JSON ?? "../kontor-prototype/package.json"));
  const tools = createRequire(resolve(process.env.JSDOM_PACKAGE_JSON ?? "../console/package.json"));
  const React = renderer("react"), dom = new (tools("jsdom").JSDOM)("<!doctype html><body></body>");
  for (const name of ["window", "document", "Node", "HTMLElement"]) vi.stubGlobal(name, name === "window" ? dom.window : dom.window[name]);
  const platform = { OS: "ios" }, back = new Set<() => boolean>();
  const focus: { label: string | null; popupMounted: boolean; modalMounted: boolean; triggerHidden: boolean }[] = [];
  const frames = new Map<number, () => void>(), canceled = new Set<number>(); let nextFrame = 0;
  vi.stubGlobal("requestAnimationFrame", (callback: () => void) => { frames.set(++nextFrame, callback); return nextFrame; });
  vi.stubGlobal("cancelAnimationFrame", (id: number) => { canceled.add(id); });
  const element = (tag: string) => React.forwardRef((props: NativeProps, ref: ((node: NativeNode | null) => void) | { current: NativeNode | null } | null) => {
    const { children, onPress, onLayout, onFocus, onBlur, accessibilityRole, accessibilityLabel, accessibilityState, accessibilityElementsHidden, importantForAccessibility, accessibilityViewIsModal, testID, role, tabIndex } = props;
    React.useLayoutEffect(() => { onLayout?.({ nativeEvent: { layout: { width: 400, height: 700 } } }); }, []);
    return React.createElement(tag, { ref: (node: NativeNode | null) => {
      if (node) node.measureInWindow = (callback: (...values: number[]) => void) => callback(0, 0, tag === "button" ? 120 : 400, tag === "button" ? 44 : 700);
      if (typeof ref === "function") ref(node); else if (ref) ref.current = node;
    }, onClick: onPress, onFocus, onBlur, role: role ?? accessibilityRole, "aria-label": accessibilityLabel,
    "aria-expanded": accessibilityState?.expanded, "aria-checked": accessibilityState?.checked,
    "data-testid": testID, "data-native-hidden": accessibilityElementsHidden ? "yes" : "no", "data-native-important": importantForAccessibility, "data-native-modal": accessibilityViewIsModal ? "yes" : "no", tabIndex }, children);
  });
  const native = { Platform: platform, View: element("div"), Text: element("span"), Pressable: element("button"),
    useWindowDimensions: () => ({ width: 400, height: 700, fontScale: 1 }), findNodeHandle: (node: unknown) => node,
    BackHandler: { addEventListener: (_: string, callback: () => boolean) => { back.add(callback); return { remove: () => back.delete(callback) }; } },
    AccessibilityInfo: { setAccessibilityFocus: (node: { getAttribute(name: string): string | null; closest(selector: string): unknown }) => focus.push({ label: node.getAttribute("aria-label"), popupMounted: !!dom.window.document.querySelector('[data-testid="tokenomics-choice-popup"]'), modalMounted: !!dom.window.document.querySelector('[data-native-modal="yes"]'), triggerHidden: !!node.closest('[data-native-hidden="yes"], [data-native-important="no-hide-descendants"]') }) } };
  return { React, dom, createRoot: renderer("react-dom/client").createRoot, native, platform, back, focus, frames, canceled };
});
vi.mock("react", () => ({ ...runtime.React, default: runtime.React }));
vi.mock("react-native", () => runtime.native);
vi.mock("@getpaseo/plugin/client/ui", () => ({ ScrollView: runtime.native.View, TextInput: runtime.native.View, Icon: () => null }));
vi.mock("@getpaseo/plugin/client/react-native", () => ({ ScrollView: runtime.native.View, Icon: () => null }));

import { TokenomicsChoice, TokenomicsChoices } from "../client/tokenomics-choice";

const options = [{ value: "a", label: "Person A" }, { value: "b", label: "Person B" }];
const document = runtime.dom.window.document;
const roots: { unmount(): void }[] = [];
const tick = () => new Promise((resolve) => setTimeout(resolve, 0));
async function until(check: () => unknown) { for (let n = 0; n < 100; n++) { if (check()) return; await tick(); } throw new Error("host did not settle"); }
const popup = () => document.querySelector('[data-testid="tokenomics-choice-popup"]');
const button = (label: string) => [...document.querySelectorAll("button")].find((node) => node.getAttribute("aria-label")?.startsWith(label))!;
const click = (node: { dispatchEvent(event: unknown): boolean }) => node.dispatchEvent(new runtime.dom.window.MouseEvent("click", { bubbles: true }));
function Fixture({ multiple }: { multiple: boolean }) {
  const [value, setValue] = runtime.React.useState(["a"]);
  return <TokenomicsChoices><TokenomicsChoice colors={{} as never} label={multiple ? "Workstreams" : "User"} options={options} value={value} onChange={setValue} multiple={multiple} /></TokenomicsChoices>;
}
async function mount(multiple = false) {
  const container = document.createElement("div"); document.body.append(container);
  const root = runtime.createRoot(container); roots.push(root); root.render(<Fixture multiple={multiple} />);
  await until(() => button(multiple ? "Workstreams:" : "User:"));
  const trigger = button(multiple ? "Workstreams:" : "User:"); click(trigger); await until(popup);
  expect(trigger.closest('[data-native-hidden="yes"]')).not.toBeNull();
  expect(trigger.closest('[data-native-important="no-hide-descendants"]')).not.toBeNull();
  return trigger;
}
const returned = () => runtime.focus.filter((event) => /^(User|Workstreams):/.test(event.label ?? ""));
function flushFrames() { for (const [id, callback] of runtime.frames) { runtime.frames.delete(id); if (!runtime.canceled.has(id)) callback(); } }
afterEach(async () => { roots.splice(0).forEach((root) => root.unmount()); await tick(); document.body.replaceChildren(); runtime.focus.length = 0; runtime.frames.clear(); runtime.canceled.clear(); expect(runtime.back.size).toBe(0); });

describe("native choice focus after the actual effect-driven host removal", () => {
  it.each(["ios", "android"])("restores only after modal removal and accessibility reveal on %s", async (platform) => {
    runtime.platform.OS = platform; const trigger = await mount();
    // A real discrete DOM event: no hook mocks or manually invoked effect cleanups.
    click(button("Person B")); await until(() => !popup());
    expect(trigger.closest('[data-native-hidden="yes"]')).toBeNull();
    expect(trigger.closest('[data-native-important="no-hide-descendants"]')).toBeNull();
    expect(returned()).toEqual([]); flushFrames();
    expect(returned()).toEqual([{ label: "User: Person B", popupMounted: false, modalMounted: false, triggerHidden: false }]);
  });
  it.each(["Done", "backdrop", "Android Back"])("reveals the host before returning focus through %s", async (path) => {
    runtime.platform.OS = "android"; const trigger = await mount(true);
    if (path === "Done") click(button("Done choosing Workstreams"));
    else if (path === "backdrop") click(document.querySelector('[data-testid="tokenomics-choice-popup-backdrop"]')!);
    else expect([...runtime.back].at(-1)!()).toBe(true); // Native non-event callback, outside React's event dispatch.
    await until(() => !popup()); expect(trigger.closest('[data-native-hidden="yes"]')).toBeNull();
    expect(returned()).toEqual([]); flushFrames();
    expect(returned()).toEqual([{ label: "Workstreams: 1/2", popupMounted: false, modalMounted: false, triggerHidden: false }]);
  });
  it("discards a close callback that arrives after a quick reopen", async () => {
    runtime.platform.OS = "ios"; const trigger = await mount(); click(document.querySelector('[data-testid="tokenomics-choice-popup-backdrop"]')!);
    await until(() => !popup()); const stale = [...runtime.frames.values()]; expect(stale.length).toBeGreaterThan(0);
    click(trigger); await until(popup); stale.forEach((callback) => callback()); flushFrames();
    expect(returned()).toEqual([]); expect(trigger.closest('[data-native-hidden="yes"]')).not.toBeNull();
  });
  it("does not restore a trigger after its host has unmounted", async () => {
    const trigger = await mount(); click(document.querySelector('[data-testid="tokenomics-choice-popup-backdrop"]')!);
    await until(() => !popup()); const stale = [...runtime.frames.values()]; roots.pop()!.unmount(); stale.forEach((callback) => callback());
    expect(returned()).toEqual([]); expect(trigger.isConnected).toBe(false);
  });
});

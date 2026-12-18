import { expect, it, vi } from "vitest";
import type { CreateProvider } from "../shared/session-create";

// ASMA-9127: the info control on react-native-web in a DOM, React 19.1 as pinned. react-native-web draws a button-role
// Pressable as a native <button>, which the browser itself activates on Enter and Space by dispatching a click; jsdom
// does not, so Chromium proves the keys (takeover-note-details.browser.cjs). Here: it is that focusable <button>, a
// click toggles it once, and no key handler of the picker's own adds a second toggle on top of the browser's.
const runtime = await vi.hoisted(async () => {
  const { createRequire } = await import("node:module"),
    { resolve } = await import("node:path");
  const renderer = createRequire(resolve(process.env.RENDERER_PACKAGE_JSON ?? "../kontor-prototype/package.json"));
  const tools = createRequire(resolve(process.env.JSDOM_PACKAGE_JSON ?? "../console/package.json"));
  const React = renderer("react");
  if (React.version !== "19.1.0" || renderer("react-dom/package.json").version !== "19.1.0")
    throw new Error("Use the pinned React19.1 renderer");
  // react-native-web decides when it loads whether it has a DOM, so the window is in place before it loads.
  const dom = new (tools("jsdom").JSDOM)("<!doctype html><div id='root'></div>", { pretendToBeVisual: true });
  for (const name of ["window", "document", "Node", "ShadowRoot", "requestAnimationFrame", "cancelAnimationFrame"])
    vi.stubGlobal(name, name === "window" ? dom.window : dom.window[name]);
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  return { React, dom, createRoot: renderer("react-dom/client").createRoot, native: renderer("react-native-web") };
});
vi.mock("react", () => ({ ...runtime.React, default: runtime.React }));
vi.mock("react-native", () => runtime.native);
vi.mock("@getpaseo/plugin/client", () => ({ useRpc: () => async () => ({ features: [], problem: null }) }));
vi.mock("@getpaseo/plugin/client/react-native", () => ({ Icon: () => null, TextInput: runtime.native.TextInput, ScrollView: runtime.native.ScrollView, Modal: () => null }));

import { ModelPicker } from "../client/model-picker";

const COLORS = { surface0: "#fff", surface1: "#eee", surface2: "#ddd", foreground: "#111", foregroundMuted: "#555", border: "#aaa", accent: "#00f", accentForeground: "#fff", statusSuccess: "#080", statusWarning: "#850", statusDanger: "#b00" } as never;
const CODEX: CreateProvider = { id: "codex", label: "Codex", status: "ready", available: true, note: null, persona: "supported", defaultModel: "gpt-6-sol", defaultMode: "auto",
  models: [{ id: "gpt-6-sol", label: "GPT-6 Sol", efforts: [{ id: "high", label: "High" }], defaultEffort: "high" }], modes: [{ id: "auto", label: "Default permissions", dangerous: false }] };
const LINES = ["Saves a compact handoff, archives this session, then starts a new one that continues the task.", "SIMULATED: nothing leaves this page."];

it("draws the info control as a native button that a click toggles once and the keys never toggle twice", async () => {
  const { React, dom, createRoot } = runtime;
  const doc = dom.window.document;
  const onAuto = vi.fn(), onUse = vi.fn(), onCancel = vi.fn();
  const root = createRoot(doc.getElementById("root"));
  const toggle = () => doc.querySelector('[data-testid="kontor-model-note-details-toggle"]');
  const shown = () => doc.querySelector('[data-testid="kontor-model-note-details"]');
  const click = () => React.act(async () => { toggle().dispatchEvent(new dom.window.MouseEvent("click", { bubbles: true, cancelable: true })); });
  const key = (name: string) => React.act(async () => {
    toggle().focus();
    toggle().dispatchEvent(new dom.window.KeyboardEvent("keydown", { key: name, bubbles: true, cancelable: true }));
    toggle().dispatchEvent(new dom.window.KeyboardEvent("keyup", { key: name, bubbles: true, cancelable: true }));
  });
  try {
    await React.act(async () => root.render(<ModelPicker colors={COLORS} compact providers={[CODEX]} projectId="prj-fixture" value={null} codex={null} onUse={onUse} onCancel={onCancel} onAuto={onAuto}
      note="Only this takeover · Defaults stay unchanged." noteDetails={LINES} action={(alias) => `Take over${alias ? ` with ${alias}` : ""}`} />));
    expect(toggle().tagName).toBe("BUTTON");
    expect(toggle().disabled).toBe(false);
    expect(toggle().getAttribute("tabindex")).toBe("0");
    expect(toggle().getAttribute("aria-label")).toBe("What a takeover does");
    expect(toggle().getAttribute("aria-expanded")).toBe("false");
    expect(shown()).toBeNull();
    toggle().focus();
    expect(doc.activeElement).toBe(toggle());
    // What Enter or Space on a focused button becomes in a browser: one click, one toggle.
    await click();
    expect(toggle().getAttribute("aria-expanded")).toBe("true");
    expect([...shown().children].map((line: { textContent: string }) => line.textContent)).toEqual(LINES);
    // The key events themselves toggle nothing, so the browser's click stays the only activation.
    await key("Enter");
    await key(" ");
    expect(toggle().getAttribute("aria-expanded")).toBe("true");
    await click();
    expect(toggle().getAttribute("aria-expanded")).toBe("false");
    expect(shown()).toBeNull();
    expect(onAuto).not.toHaveBeenCalled();
    expect(onUse).not.toHaveBeenCalled();
    expect(onCancel).not.toHaveBeenCalled();
  } finally {
    await React.act(async () => root.unmount());
    dom.window.close();
    vi.unstubAllGlobals();
  }
});

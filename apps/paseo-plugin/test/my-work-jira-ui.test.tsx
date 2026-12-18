import { describe, expect, it, vi } from "vitest";
import type { MyWorkJiraEvent } from "../shared/my-work-jira";
const runtime = await vi.hoisted(async () => {
  const { createRequire } = await import("node:module"),
    { resolve } = await import("node:path");
  const renderer = createRequire(resolve(process.env.RENDERER_PACKAGE_JSON ?? "../kontor-prototype/package.json"));
  const tools = createRequire(resolve(process.env.JSDOM_PACKAGE_JSON ?? "../console/package.json"));
  const React = renderer("react");
  if (React.version !== "19.1.0" || renderer("react-dom/package.json").version !== "19.1.0") throw new Error("Use the pinned React19.1 renderer");
  /** The one subscription the panel holds: its status, its event callback, and how often it was opened and released. */
  const hub = {
    opened: 0,
    released: 0,
    onEvent: null as ((event: unknown) => void) | null,
    setStatus: null as ((status: string) => void) | null,
    filter: null as ((text: string) => void) | null,
  };
  return { React, createRoot: renderer("react-dom/client").createRoot, JSDOM: tools("jsdom").JSDOM, act: React.act, hub };
});
vi.mock("react", () => ({ ...runtime.React, default: runtime.React }));
vi.mock("@getpaseo/plugin/client", () => ({
  useSubscription: (_contract: unknown, _input: unknown, onEvent: (event: unknown) => void) => {
    const [status, setStatus] = runtime.React.useState("connecting");
    runtime.hub.onEvent = onEvent;
    runtime.React.useEffect(() => {
      runtime.hub.opened += 1;
      runtime.hub.setStatus = setStatus;
      return () => { runtime.hub.released += 1; runtime.hub.onEvent = null; runtime.hub.setStatus = null; };
    }, []);
    return { status };
  },
}));
vi.mock("@getpaseo/plugin/client/react-native", () => ({
  TextInput: ({ testID, value, onChangeText }: { testID?: string; value?: string; onChangeText?: (text: string) => void }) => {
    runtime.hub.filter = onChangeText ?? null;
    return runtime.React.createElement("input", { "data-testid": testID, value, readOnly: true });
  },
}));
vi.mock("react-native", () => ({
  Text: ({ children, testID }: { children?: unknown; testID?: string }) => runtime.React.createElement("span", { "data-testid": testID }, children),
  View: ({ children, testID }: { children?: unknown; testID?: string }) => runtime.React.createElement("div", { "data-testid": testID }, children),
  Pressable: ({ children, testID, onPress, disabled, accessibilityState }: { children?: unknown; testID?: string; onPress?: () => void; disabled?: boolean; accessibilityState?: { checked?: boolean } }) =>
    runtime.React.createElement("button", { "data-testid": testID, onClick: onPress, disabled, "aria-checked": accessibilityState?.checked }, children),
}));
import React from "react";
import { EMPTY_PANEL, MAX_LISTED, MAX_VIEW_MS, MyWorkJira, READ_AGAIN, listedKeys, myWorkJiraText, panelReducer, visibleView, type PanelState } from "../client/my-work-jira";

const IDENTITY = { site: "site.example", cloudId: "0b6f9c1e-0000-4000-8000-000000000001", accountId: "557058:synthetic-account", displayName: "Synthetic Person", project: { id: "10001", key: "SYN", name: "Synthetic" } };
const OTHER_PROJECT = { ...IDENTITY, project: { id: "10002", key: "ALT", name: "Alternate" } };
const NOW = Date.parse("2026-10-25T10:00:00Z");
const ready = (identity: typeof IDENTITY, workstreams: string[], expiresAt: number): MyWorkJiraEvent =>
  ({ state: "connected", identity, status: "ready", view: { workstreams, unlabelled: 1, conflicting: 0, invalid: 0, expiresAt: new Date(expiresAt).toISOString() } });
const apply = (state: PanelState, ...events: MyWorkJiraEvent[]) => events.reduce((current, event) => panelReducer(current, { type: "event", event, now: NOW }), state);

describe("My work Jira panel model", () => {
  it("holds only a current ready read, bound to its scope, and drops it on anything else", () => {
    const held = apply(EMPTY_PANEL, ready(IDENTITY, ["alpha", "beta"], NOW + 60_000));
    expect(visibleView(held, "live", NOW)?.view.workstreams).toEqual(["alpha", "beta"]);
    for (const event of [
      { state: "connected", identity: IDENTITY, status: "refreshing", view: null },
      { state: "connected", identity: IDENTITY, status: "unavailable", view: null },
      { state: "connected", identity: IDENTITY, status: "expired", view: null },
      { state: "pairing", code: "AB3D-EFGH-JK7M", expiresAt: new Date(NOW).toISOString() },
      { state: "ended", reason: "disconnected" },
      { state: "ended", reason: "revoked" },
    ] as MyWorkJiraEvent[]) expect(apply(held, event).held).toBeNull();
    // An already expired read is never held; a claim past the stale window is cut to it.
    expect(apply(EMPTY_PANEL, ready(IDENTITY, ["alpha"], NOW)).held).toBeNull();
    expect(apply(EMPTY_PANEL, ready(IDENTITY, ["alpha"], NOW + 10 * MAX_VIEW_MS)).held?.expiresAtMs).toBe(NOW + MAX_VIEW_MS);
  });

  it("shows nothing once the read expires, or while the subscription is not live, without any message", () => {
    const held = apply(EMPTY_PANEL, ready(IDENTITY, ["alpha"], NOW + 60_000));
    expect(visibleView(held, "live", NOW + 59_999)).not.toBeNull();
    expect(visibleView(held, "live", NOW + 60_000)).toBeNull();
    for (const status of ["connecting", "closed", "error"] as const) expect(visibleView(held, status, NOW)).toBeNull();
    expect(panelReducer(held, { type: "offline" })).toEqual(EMPTY_PANEL);
  });

  it("drops the ready payload itself on expiry, and never keeps one it does not hold", () => {
    const held = panelReducer(apply(EMPTY_PANEL, ready(IDENTITY, ["alpha"], NOW + 60_000)), { type: "choose", key: "alpha" });
    const expired = panelReducer(held, { type: "expire", held: held.held! });
    expect(expired).toEqual({ event: { state: "connected", identity: IDENTITY, status: "expired", view: null }, held: null, chosen: null, filter: "", page: 0 });
    expect(JSON.stringify(expired)).not.toContain("alpha");
    // An event that arrives already expired leaves no payload behind either.
    expect(JSON.stringify(apply(EMPTY_PANEL, ready(IDENTITY, ["alpha"], NOW - 1)))).not.toContain("alpha");
  });

  it("keeps the chosen key and the filter only within one scope, never across colliding keys of another project", () => {
    let state = apply(EMPTY_PANEL, ready(IDENTITY, ["alpha", "beta"], NOW + 60_000));
    state = panelReducer(state, { type: "choose", key: "gamma" }); // not offered: ignored
    expect(state.chosen).toBeNull();
    state = panelReducer(panelReducer(state, { type: "choose", key: "alpha" }), { type: "filter", text: "al" });
    expect([state.chosen, state.filter]).toEqual(["alpha", "al"]);
    // The same scope, re-read: both stay while the key is still offered.
    state = apply(state, ready(IDENTITY, ["alpha"], NOW + 60_000));
    expect([state.chosen, state.filter]).toEqual(["alpha", "al"]);
    state = apply(state, ready(IDENTITY, ["beta"], NOW + 60_000));
    expect([state.chosen, state.filter]).toEqual([null, "al"]);
    // Another project with a colliding key: a new scope with nothing carried over.
    state = panelReducer(apply(state, ready(IDENTITY, ["alpha"], NOW + 60_000)), { type: "choose", key: "alpha" });
    state = apply(state, ready(OTHER_PROJECT, ["alpha"], NOW + 60_000));
    expect(state.held?.identity.project.key).toBe("ALT");
    expect([state.chosen, state.filter]).toEqual([null, ""]);
    // Choosing again clears; without a held read there is nothing to filter or choose.
    expect(panelReducer(panelReducer(state, { type: "choose", key: "alpha" }), { type: "choose", key: "alpha" }).chosen).toBeNull();
    expect(panelReducer(EMPTY_PANEL, { type: "filter", text: "a" })).toBe(EMPTY_PANEL);
  });

  it("lists a bounded number of matching keys", () => {
    const many = Array.from({ length: 30 }, (_, index) => `stream-${index}`);
    expect(listedKeys(many, "")).toEqual({ keys: many.slice(0, MAX_LISTED), page: 0, pages: 2, first: 0, total: 30 });
    expect(listedKeys(many, " STREAM-2 ")).toEqual({ keys: ["stream-2", "stream-20", "stream-21", "stream-22", "stream-23", "stream-24", "stream-25", "stream-26", "stream-27", "stream-28", "stream-29"], page: 0, pages: 1, first: 0, total: 11 });
    expect(listedKeys(many, "nothing")).toEqual({ keys: [], page: 0, pages: 1, first: 0, total: 0 });
  });

  it("keeps the reader's own deadline through a slow link and a clock that differs or steps", () => {
    const at = (now: number, expiresAt: number) => panelReducer(EMPTY_PANEL, { type: "event", event: ready(IDENTITY, ["alpha"], expiresAt), now });
    // Delivered 50 s late: still the reader's deadline, never 60 s from arrival.
    const late = at(NOW + 50_000, NOW + 60_000);
    expect(late.held?.expiresAtMs).toBe(NOW + 60_000);
    expect(visibleView(late, "live", NOW + 59_999)).not.toBeNull();
    expect(visibleView(late, "live", NOW + 60_000)).toBeNull();
    // Buffered past its deadline: refused on arrival, payload and all.
    for (const delay of [60_000, 600_000]) {
      const stale = at(NOW + delay, NOW + 60_000);
      expect(stale.held).toBeNull();
      expect(JSON.stringify(stale)).not.toContain("alpha");
    }
    // This device's clock an hour behind the host's: believed for at most the stale window from now.
    expect(at(NOW - 3_600_000, NOW + 60_000).held?.expiresAtMs).toBe(NOW - 3_600_000 + MAX_VIEW_MS);
    // An hour ahead: already past here, so refused.
    expect(at(NOW + 3_600_000, NOW + 60_000).held).toBeNull();
    // A time that does not parse is never held.
    const malformed = { ...ready(IDENTITY, ["alpha"], NOW), view: { workstreams: ["alpha"], unlabelled: 0, conflicting: 0, invalid: 0, expiresAt: "soon" } } as MyWorkJiraEvent;
    expect(panelReducer(EMPTY_PANEL, { type: "event", event: malformed, now: NOW }).held).toBeNull();
  });

  it("ends for good when Jira refuses access: a late event restores nothing until a new subscription", () => {
    const held = panelReducer(apply(EMPTY_PANEL, ready(IDENTITY, ["alpha"], NOW + 60_000)), { type: "choose", key: "alpha" });
    const revoked = apply(held, { state: "ended", reason: "revoked" });
    expect(revoked).toEqual({ event: { state: "ended", reason: "revoked" }, held: null, chosen: null, filter: "", page: 0 });
    for (const late of [ready(IDENTITY, ["alpha"], NOW + 60_000), { state: "connected", identity: IDENTITY, status: "refreshing", view: null },
      { state: "pairing", code: "AB3D-EFGH-JK7M", expiresAt: new Date(NOW + 120_000).toISOString() }] as MyWorkJiraEvent[]) {
      expect(apply(revoked, late)).toBe(revoked);
    }
    expect(apply({ ...EMPTY_PANEL, event: { state: "unavailable" } }, ready(IDENTITY, ["alpha"], NOW + 60_000)).held).toBeNull();
    // Offline drops it; the re-subscribe pairs from scratch.
    const fresh = apply(panelReducer(revoked, { type: "offline" }), { state: "pairing", code: "AB3D-EFGH-JK7M", expiresAt: new Date(NOW + 120_000).toISOString() });
    expect(fresh.event?.state).toBe("pairing");
  });

  it("fences a late expiry timer to the read it was set for", () => {
    const first = apply(EMPTY_PANEL, ready(IDENTITY, ["alpha"], NOW + 1_000));
    const second = apply(first, ready(IDENTITY, ["alpha"], NOW + 60_000));
    expect(panelReducer(second, { type: "expire", held: first.held! })).toBe(second);
    expect(panelReducer(second, { type: "expire", held: second.held! }).held).toBeNull();
  });

  it("says no access, no workstreams, refreshing and unavailable differently, and pairs only on this machine", () => {
    const say = (event: MyWorkJiraEvent) => { const state = apply(EMPTY_PANEL, event); return myWorkJiraText(state, visibleView(state, "live", NOW), "live"); };
    const revoked = say({ state: "ended", reason: "revoked" });
    expect(revoked).toEqual({ line: "Jira: not connected", detail: expect.stringMatching(/^Jira refused this account or project.*connect again once access is back\.$/) });
    expect(JSON.stringify(revoked)).not.toMatch(/Synthetic|site\.example|SYN/);
    const lines = [
      say(ready(IDENTITY, [], NOW + 60_000)).line,
      say({ state: "connected", identity: IDENTITY, status: "refreshing", view: null }).line,
      say({ state: "connected", identity: IDENTITY, status: "unavailable", view: null }).line,
    ];
    expect(lines).toEqual([
      "Jira: no workstreams in your epics (Synthetic Person · SYN on site.example)",
      "Jira: reading your epics (Synthetic Person · SYN on site.example)",
      "Jira: unavailable (Synthetic Person · SYN on site.example)",
    ]);
    // A miss, an outage and an expired read all point at the one refresh: Enter in the connected terminal.
    const held = apply(EMPTY_PANEL, ready(IDENTITY, ["alpha"], NOW + 60_000));
    for (const text of [
      myWorkJiraText(held, visibleView(held, "live", NOW), "live"),
      say({ state: "connected", identity: IDENTITY, status: "unavailable", view: null }),
      myWorkJiraText(held, null, "live"),
    ]) expect(text.detail).toContain(READ_AGAIN);
    expect(READ_AGAIN).toBe("Press Enter in the connected terminal to read again; it waits if Jira asked to.");
    expect(say({ state: "connected", identity: IDENTITY, status: "refreshing", view: null }).detail).toBeNull();
    const pairing = say({ state: "pairing", code: "AB3D-EFGH-JK7M", expiresAt: new Date(NOW + 120_000).toISOString() });
    expect(pairing.line).toBe("Jira: your code is AB3D-EFGH-JK7M");
    expect(pairing.detail).toMatch(/same computer/);
    expect(pairing.detail).toMatch(/connect-my-work\.py/);
    expect(pairing.detail).toMatch(/works once, only for your own user on this machine/);
    // Before both sides confirm, nothing about the account is said.
    expect(JSON.stringify(say({ state: "confirming", words: "123 456" }))).not.toMatch(/Synthetic|site\.example|SYN/);
  });
});

describe("My work Jira panel, rendered", () => {
  async function mount() {
    const dom = new runtime.JSDOM("<!doctype html><div id='root'></div>");
    vi.stubGlobal("window", dom.window);
    vi.stubGlobal("document", dom.window.document);
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    const root = runtime.createRoot(dom.window.document.getElementById("root"));
    const colors = { foreground: "#000", foregroundMuted: "#555", border: "#ccc" } as never;
    const render = (host: string) => runtime.act(() => root.render(React.createElement(MyWorkJira, { key: host, colors })));
    await render("host-a");
    const body = () => dom.window.document.body.textContent ?? "";
    const press = (testID: string) => runtime.act(() => (dom.window.document.querySelector(`[data-testid="${testID}"]`) as { click(): void }).click());
    const has = (testID: string) => dom.window.document.querySelector(`[data-testid="${testID}"]`) !== null;
    const text = (testID: string) => dom.window.document.querySelector(`[data-testid="${testID}"]`)?.textContent ?? null;
    const emit = (event: MyWorkJiraEvent) => runtime.act(() => runtime.hub.onEvent?.(event));
    const status = (value: string) => runtime.act(() => runtime.hub.setStatus?.(value));
    return { body, press, has, text, emit, status, render, unmount: () => runtime.act(() => root.unmount()) };
  }

  it("subscribes only on Connect, shows only the current scope, expires on its own and reopens cold", async () => {
    runtime.hub.opened = 0;
    runtime.hub.released = 0;
    const ui = await mount();
    expect(ui.body()).toContain("Jira: not connected");
    expect(runtime.hub.opened).toBe(0);

    await ui.press("my-work-jira-connect");
    expect(runtime.hub.opened).toBe(1);
    await ui.status("live");
    await ui.emit({ state: "pairing", code: "AB3D-EFGH-JK7M", expiresAt: new Date(Date.now() + 120_000).toISOString() });
    expect(ui.body()).toContain("AB3D-EFGH-JK7M");
    expect(ui.body()).toContain("On this same computer");
    await ui.emit(ready(IDENTITY, ["alpha", "beta"], Date.now() + 60_000));
    expect(ui.has("my-work-jira-key-alpha") && ui.has("my-work-jira-key-beta")).toBe(true);
    expect(ui.has("my-work-jira-filter")).toBe(false);
    await ui.press("my-work-jira-key-alpha");
    expect(ui.text("my-work-jira-chosen")).toBe("ws:alpha");

    // A colliding key from another project replaces the view and the chosen key.
    await ui.emit(ready(OTHER_PROJECT, ["alpha"], Date.now() + 60_000));
    expect(ui.body()).toContain("ALT on site.example");
    expect(ui.has("my-work-jira-chosen")).toBe(false);
    expect(ui.has("my-work-jira-key-beta")).toBe(false);

    // Many keys: a bounded list and a local filter, which a new scope clears.
    const many = Array.from({ length: 30 }, (_, index) => `stream-${index}`);
    await ui.emit(ready(IDENTITY, many, Date.now() + 60_000));
    expect(ui.text("my-work-jira-count")).toBe(`1–${MAX_LISTED} of 30 shown.`);
    expect(ui.has("my-work-jira-key-stream-29")).toBe(false);
    await runtime.act(() => runtime.hub.filter?.("stream-29"));
    expect(ui.has("my-work-jira-key-stream-29") && !ui.has("my-work-jira-key-stream-1")).toBe(true);
    expect(ui.text("my-work-jira-count")).toBe("1 shown.");
    await ui.emit(ready(OTHER_PROJECT, many, Date.now() + 60_000));
    expect(ui.has("my-work-jira-key-stream-1")).toBe(true);

    // Offline: nothing held survives a reconnect, even with no new event.
    await ui.status("connecting");
    expect(ui.has("my-work-jira-private")).toBe(false);
    await ui.status("live");
    expect(ui.has("my-work-jira-private")).toBe(false);

    // The client's own expiry, with no message from the server.
    await ui.emit(ready(IDENTITY, ["alpha"], Date.now() + 40));
    expect(ui.has("my-work-jira-private")).toBe(true);
    await runtime.act(() => new Promise((resolve) => setTimeout(resolve, 80)));
    expect(ui.has("my-work-jira-private")).toBe(false);
    expect(ui.body()).toContain("too old to show");
    expect(ui.body()).not.toContain("ws:alpha");

    // Disconnect releases the subscription; a warm reopen starts empty and unbound.
    await ui.emit(ready(IDENTITY, ["alpha"], Date.now() + 60_000));
    await ui.press("my-work-jira-disconnect");
    expect(runtime.hub.released).toBe(1);
    expect(ui.body()).toContain("Jira: not connected");
    await ui.press("my-work-jira-connect");
    await ui.status("live");
    expect(runtime.hub.opened).toBe(2);
    expect(ui.has("my-work-jira-private")).toBe(false);
    expect(ui.body()).not.toContain("ws:alpha");

    // Switching host remounts the panel: the subscription is released and nothing carries over.
    await ui.emit(ready(IDENTITY, ["alpha"], Date.now() + 60_000));
    await ui.render("host-b");
    expect(runtime.hub.released).toBe(2);
    expect(ui.body()).toContain("Jira: not connected");
    expect(ui.body()).not.toContain("ws:alpha");

    // Jira refuses access: the pairing ends for good, and a late read restores nothing.
    await ui.press("my-work-jira-connect");
    await ui.status("live");
    await ui.emit(ready(IDENTITY, ["alpha"], Date.now() + 60_000));
    expect(ui.has("my-work-jira-private")).toBe(true);
    await ui.emit({ state: "ended", reason: "revoked" });
    expect(ui.has("my-work-jira-private")).toBe(false);
    expect(ui.body()).toContain("connect again once access is back");
    await ui.emit(ready(IDENTITY, ["alpha"], Date.now() + 60_000));
    expect(ui.has("my-work-jira-private")).toBe(false);
    expect(ui.body()).not.toContain("ws:alpha");
    expect(ui.text("my-work-jira-disconnect")).toBe("Close");
    // A reconnect re-subscribes from scratch: a new code, which needs the terminal again.
    await ui.status("connecting");
    await ui.status("live");
    await ui.emit({ state: "pairing", code: "QR5T-VWXY-Z234", expiresAt: new Date(Date.now() + 120_000).toISOString() });
    expect(ui.body()).toContain("QR5T-VWXY-Z234");
    expect(ui.has("my-work-jira-private")).toBe(false);
    await ui.unmount();
  });

  it("paginates beyond 24, handles ws: prefix, and resets on filter/expiry/scope change", async () => {
    runtime.hub.opened = 0;
    runtime.hub.released = 0;
    const many = Array.from({ length: 30 }, (_, index) => `stream-${index}`);
    const ui = await mount();
    await ui.press("my-work-jira-connect");
    await ui.status("live");
    await ui.emit({ state: "pairing", code: "AB3D-EFGH-JK7M", expiresAt: new Date(Date.now() + 120_000).toISOString() });
    await ui.emit(ready(IDENTITY, many, Date.now() + 60_000));

    // Page 1 shows first 24
    expect(ui.text("my-work-jira-count")).toBe(`1–${MAX_LISTED} of 30 shown.`);
    expect(ui.has("my-work-jira-key-stream-0")).toBe(true);
    expect(ui.has("my-work-jira-key-stream-23")).toBe(true);
    expect(ui.has("my-work-jira-key-stream-24")).toBe(false);

    // Next reaches page 2
    await ui.press("my-work-jira-next");
    expect(ui.text("my-work-jira-count")).toBe(`${MAX_LISTED + 1}–30 of 30 shown.`);
    expect(ui.has("my-work-jira-key-stream-24")).toBe(true);
    expect(ui.has("my-work-jira-key-stream-29")).toBe(true);
    expect(ui.has("my-work-jira-key-stream-0")).toBe(false);

    // Previous goes back
    await ui.press("my-work-jira-previous");
    expect(ui.text("my-work-jira-count")).toBe(`1–${MAX_LISTED} of 30 shown.`);
    expect(ui.has("my-work-jira-key-stream-0")).toBe(true);

    // ws: prefix in filter is ignored
    await runtime.act(() => runtime.hub.filter?.("ws:stream-2"));
    expect(ui.has("my-work-jira-key-stream-2")).toBe(true);
    expect(ui.has("my-work-jira-key-stream-20")).toBe(true);
    expect(ui.text("my-work-jira-count")).toBe("11 shown.");

    // Filter reset goes back to page 1 with all keys
    await runtime.act(() => runtime.hub.filter?.(""));
    expect(ui.text("my-work-jira-count")).toBe(`1–${MAX_LISTED} of 30 shown.`);
    expect(ui.has("my-work-jira-key-stream-0")).toBe(true);

    // 128-character keys: page through all
    const longKeys = Array.from({ length: 26 }, (_, index) => `k${String(index).padStart(4, "0")}${"a".repeat(123)}`);
    await ui.emit(ready(IDENTITY, longKeys, Date.now() + 60_000));
    expect(ui.has("my-work-jira-key-k0000" + "a".repeat(123))).toBe(true);
    await ui.press("my-work-jira-next");
    expect(ui.has("my-work-jira-key-k0024" + "a".repeat(123))).toBe(true);
    expect(ui.has("my-work-jira-key-k0025" + "a".repeat(123))).toBe(true);

    // Filter reset on new scope (OTHER_PROJECT)
    await runtime.act(() => runtime.hub.filter?.("stream-0"));
    await ui.emit(ready(OTHER_PROJECT, many, Date.now() + 60_000));
    expect(ui.has("my-work-jira-filter")).toBe(true);
    expect(ui.text("my-work-jira-count")).toBe(`1–${MAX_LISTED} of 30 shown.`); // filter cleared
    expect(ui.text("my-work-jira-filter")).toBe(""); // input cleared

    // Expiry clears the filter and page
    await ui.emit(ready(IDENTITY, ["alpha"], Date.now() + 40));
    await runtime.act(() => new Promise((resolve) => setTimeout(resolve, 80)));
    expect(ui.has("my-work-jira-private")).toBe(false);
    expect(ui.body()).toContain("too old to show");

    await ui.unmount();
  });

  it("filters 128-char keys that differ only beyond char 64, verifying filter input value via key visibility", async () => {
    runtime.hub.opened = 0;
    runtime.hub.released = 0;
    const ui = await mount();
    await ui.press("my-work-jira-connect");
    await ui.status("live");
    await ui.emit({ state: "pairing", code: "AB3D-EFGH-JK7M", expiresAt: new Date(Date.now() + 120_000).toISOString() });
    // Need at least FILTER_FROM (9) keys to render the filter input; add filler keys
    const filler = Array.from({ length: 9 }, (_, i) => `filler-${i}`);
    // Two 128-char keys that are identical for the first 64 chars, differ at position 65
    // Filter is case-insensitive, so use lowercase in keys
    const commonPrefix = "k".repeat(64); // 64 chars
    const keySame = commonPrefix + "x" + "a".repeat(63); // 64 + 1 + 63 = 128
    const keyDiff = commonPrefix + "y" + "a".repeat(63); // 64 + 1 + 63 = 128
    await ui.emit(ready(IDENTITY, [...filler, keySame, keyDiff], Date.now() + 60_000));

    // Filter with first 64 chars - both should show
    await runtime.act(() => runtime.hub.filter?.(commonPrefix));
    expect(ui.has("my-work-jira-key-" + keySame)).toBe(true);
    expect(ui.has("my-work-jira-key-" + keyDiff)).toBe(true);

    // Filter with 65 chars including 'x' - only keySame should show
    await runtime.act(() => runtime.hub.filter?.(commonPrefix + "x"));
    expect(ui.has("my-work-jira-key-" + keySame)).toBe(true);
    expect(ui.has("my-work-jira-key-" + keyDiff)).toBe(false);

    // Filter with 65 chars including 'y' - only keyDiff should show
    await runtime.act(() => runtime.hub.filter?.(commonPrefix + "y"));
    expect(ui.has("my-work-jira-key-" + keySame)).toBe(false);
    expect(ui.has("my-work-jira-key-" + keyDiff)).toBe(true);

    // Clear filter - both show again
    await runtime.act(() => runtime.hub.filter?.(""));
    expect(ui.has("my-work-jira-key-" + keySame)).toBe(true);
    expect(ui.has("my-work-jira-key-" + keyDiff)).toBe(true);

    await ui.unmount();
  });
});

import type { ComponentType, ReactNode } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

/**
 * Two real Kontor client bundles, each evaluated on its own as Paseo does, in a stand-in for Paseo's plugin registry:
 * the sidebar shows the view of the first installation by server id that offers it, and offers may change at any time.
 */
const runtime = await vi.hoisted(async () => {
  const { createRequire } = await import("node:module"), { resolve } = await import("node:path");
  const renderer = createRequire(resolve(process.env.RENDERER_PACKAGE_JSON ?? "../kontor-prototype/package.json"));
  const tools = createRequire(resolve(process.env.JSDOM_PACKAGE_JSON ?? "../console/package.json"));
  return { React: renderer("react"), createRoot: renderer("react-dom/client").createRoot, JSDOM: tools("jsdom").JSDOM,
    hosts: [] as { serverId: string; label: string; status: string }[], listed: (_hostId: string) => {}, left: (_hostId: string) => {}, started: [] as string[] };
});
vi.mock("react", () => ({ ...runtime.React, default: runtime.React }));
vi.mock("react/jsx-runtime", async () => ({ jsx: (type: never, { key, ...props }: Record<string, unknown>, id?: string) => runtime.React.createElement(type, { ...props, key: id ?? key }),
  jsxs: (type: never, { children, ...props }: { children: ReactNode[] }, id?: string) => runtime.React.createElement(type, { ...props, key: id }, ...children), Fragment: runtime.React.Fragment }));
vi.mock("react-native", () => {
  const Plain = ({ children }: { children?: ReactNode }) => runtime.React.createElement("div", null, typeof children === "function" ? null : children);
  return { Easing: { linear: (v: number) => v }, View: Plain, Text: Plain, Pressable: Plain, ScrollView: Plain, Platform: { OS: "web" } };
});
vi.mock("@getpaseo/plugin/client", () => ({ useHosts: () => runtime.hosts, useAgents: () => [], useWorkspaces: () => [], useRpc: () => async () => null, useSettings: () => ({ status: "loading" }) }));
vi.mock("@getpaseo/plugin/client/ui", () => ({ SidebarRow: ({ onPress }: { onPress(): void }) => runtime.React.createElement("button", { id: "row", onClick: onPress }) }));
vi.mock("@getpaseo/plugin/client/react-native", () => ({ Icon: () => null, useToast: () => ({ error() {}, show() {} }) }));
vi.mock("../client/anchored-menu", () => ({ AnchoredMenu: () => null, MenuItem: () => null }));
vi.mock("../client/control-help", () => ({ ControlHelpProvider: ({ children }: { children: ReactNode }) => children }));
vi.mock("../client/use-session-directory", () => ({ useSessionDirectory: () => ({ state: { entries: [] } }), startHostDirectory(hostId: string) { runtime.started.push(hostId); }, bindHostDirectory: () => () => {}, disposeRetainedDirectories() {} }));
vi.mock("../client/use-workspace-directory", () => ({ forgetWorkspaceDirectories() {}, useWorkspaceDirectory: () => ({ entries: [], projects: [], error: null, readAt: null, projectError: null, projectsReadAt: null }) }));
vi.mock("../client/start-switch-sheet", () => ({ SWITCH_SHEET: "switch",
  useStartSwitch: ({ hostId, onOverview }: { hostId: string; onOverview(): void }) => {
    runtime.listed(hostId);
    runtime.React.useEffect(() => () => runtime.left(hostId), [hostId]);
    return { header: null, footer: null, body: runtime.React.createElement("button", { id: "tile", onClick: onOverview }, `sessions of ${hostId}`) };
  } }));
vi.mock("../client/kontor-screen", () => ({ KontorScreen: () => null }));
vi.mock("../client/kontor-chip", () => ({ contributeKontorChip: () => () => undefined }));
vi.mock("../client/plan-control", () => ({ contributePlanControl: () => () => undefined }));
vi.mock("../client/promotion-command", () => ({ contributePromotionCommand() {} }));
vi.mock("../client/topic-offer", () => ({ registerTopicOffer: () => () => undefined }));
vi.mock("../client/summary-attachments", () => ({ registerSummaryAttachments: () => ({ available: false, remove() {} }), SummaryAttachmentAvailability: { Provider: () => null } }));
vi.mock("../client/host-monitor/footer", () => ({ HostMonitorFooterItem: () => null }));

type View = { id: string; Component: ComponentType<object> };
type Header = { Component: ComponentType<object> };
type Command = { id: string; onSelect(context: { openScreen: Kontor["openScreen"] }): void };
type Kontor = { serverId: string; views: View[]; commands: Command[]; header: Header | null; openScreen: ReturnType<typeof vi.fn>; selectSidebarView: ReturnType<typeof vi.fn>; stop(): void; select(id: string | undefined): void };
let paseo: Kontor[], redraw: () => void, sidebarChoice: string | null, sidebarListeners: Set<() => void>, dom: { window: { document: { getElementById(id: string): { textContent: string; click(): void } | null }; close(): void } }, root: { render(node: ReactNode): void; unmount(): void };
const act = (run: () => unknown) => runtime.React.act(async () => { await run(); });
/** What Paseo draws under the chosen view id, and from whose Kontor; null is Paseo's own sidebar. */
const drawn = (id = sidebarChoice) => [...paseo].sort((a, b) => a.serverId.localeCompare(b.serverId)).flatMap(({ serverId, views }) => views.filter(view => view.id === id).map(view => ({ serverId, view })))[0] ?? null;
/** Every frame Paseo rendered, where an empty one would be its own sidebar flashing up, and whose sessions each Kontor listed. */
let frames: string[], listed: string[];
const chooseSidebar = (id: string) => { sidebarChoice = id; for (const listener of [...sidebarListeners]) listener(); redraw(); };
function Paseo() {
  const [, set] = runtime.React.useState(0);
  redraw = () => { set((n: number) => n + 1); };
  const shown = drawn(), first = paseo[0], h = runtime.React.createElement;
  frames.push(shown?.serverId ?? "none");
  return h(runtime.React.Fragment, null, first?.header ? h(first.header.Component, { key: "row", host: { id: first.serverId }, openScreen: first.openScreen }) : null,
    shown ? h(shown.view.Component, { key: shown.serverId, theme: { colors: {} }, layout: { compact: false }, active: { agent: null, workspace: null }, navigation: {}, dismiss() {} }) : null);
}
const page = () => dom.window.document.getElementById("root")!.textContent;
const settle = () => act(() => new Promise(resolve => setTimeout(resolve, 0)));

/** Loads one server's Kontor. `answer` is its reply to "which server are you?"; an old build never joins. */
async function install(serverId: string, answer: () => Promise<string> = async () => serverId, withController = true): Promise<Kontor> {
  vi.resetModules();
  const contribute = (await import("../index.client")).default, { selectSessionServer } = await import("../client/session-server");
  const kontor: Kontor = { serverId, views: [], commands: [], header: null, openScreen: vi.fn(), selectSidebarView: vi.fn(), stop() {}, select: selectSessionServer };
  const selectSidebarView = vi.fn(async (id: string) => {
    if (!kontor.views.some(view => view.id === id)) throw new Error(`Sidebar view is not registered: ${id}`);
    chooseSidebar(id);
  });
  kontor.selectSidebarView = selectSidebarView;
  const sidebarView = {
    isActive: (id: string) => sidebarChoice === id && kontor.views.some(view => view.id === id),
    select: selectSidebarView,
    subscribe: (listener: () => void) => { sidebarListeners.add(listener); return () => { sidebarListeners.delete(listener); }; },
  };
  const none = () => () => undefined;
  const client = { rpc: answer, openScreen: kontor.openScreen, addScreen: none, addCommandCenterItem: (item: Command) => { kontor.commands.push(item); return () => undefined; }, addSidebarFooterItem: none, addSlashCommand: none,
    addSidebarHeaderItem: (item: Header) => { kontor.header = item; return () => undefined; },
    addSidebarView(view: View) {
      if (kontor.views.some(other => other.id === view.id)) throw new Error(`Duplicate sidebar view: ${view.id}`);
      kontor.views.push(view); redraw();
      return () => { kontor.views = kontor.views.filter(other => other !== view); redraw(); };
    }, ...(withController ? { sidebarView } : {}) };
  await act(() => {
    paseo.push(kontor);
    const cleanup = contribute(client as never);
    kontor.stop = () => { cleanup(); paseo = paseo.filter(other => other !== kontor); redraw(); };
  });
  return kontor;
}

beforeEach(async () => {
  paseo = []; frames = []; listed = []; runtime.started = []; runtime.left = () => undefined; runtime.listed = hostId => { listed.push(`${drawn()?.serverId}:${hostId}`); }; redraw = () => undefined;
  sidebarChoice = "kontor-sidebar"; sidebarListeners = new Set();
  runtime.hosts = [{ serverId: "srv_a", label: "Mac", status: "online" }, { serverId: "srv_b", label: "Desktop", status: "online" }];
  dom = new runtime.JSDOM("<!doctype html><div id='root'></div>");
  vi.stubGlobal("window", dom.window); vi.stubGlobal("document", dom.window.document); vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  root = runtime.createRoot(dom.window.document.getElementById("root"));
  await act(() => root.render(runtime.React.createElement(Paseo)));
});
afterEach(async () => {
  paseo[0]?.select(undefined);
  for (const kontor of [...paseo]) await act(() => kontor.stop());
  await act(() => root.unmount());
  dom.window.close(); vi.useRealTimers(); vi.unstubAllGlobals();
});

it("lets each chosen server's own Kontor draw the sidebar under one view id, without a gap", async () => {
  const a = await install("srv_a"), b = await install("srv_b");
  await settle();
  expect([drawn()?.serverId, page()]).toEqual(["srv_a", expect.stringContaining("sessions of srv_a")]);
  frames = [];
  await act(() => a.select("srv_b"));
  expect([drawn()?.serverId, drawn("kontor-servers")?.serverId, drawn("kontor")?.serverId, page()]).toEqual(["srv_b", undefined, undefined, expect.stringContaining("sessions of srv_b")]);
  expect(a.views).toEqual([]);
  expect(b.views.map(view => view.id)).toEqual(["kontor-sidebar"]);
  // The tile opens the shown server's own Kontor, and so does Paseo's Kontor row, which still comes from the first one.
  for (const id of ["tile", "row"]) await act(() => dom.window.document.getElementById(id)!.click());
  expect(b.openScreen.mock.calls.map(([input]) => input.params)).toEqual([expect.objectContaining({ handoffHost: "srv_b" }), expect.objectContaining({ tab: "Overview" })]);
  // Open Kontor and Back to Kontor too, from whichever installation Paseo runs them.
  for (const id of ["sessions", "back-to-kontor"]) await act(() => a.commands.find(command => command.id === id)!.onSelect(a));
  expect(b.openScreen).toHaveBeenCalledTimes(4);
  expect(a.openScreen).not.toHaveBeenCalled();
  await act(() => b.select("srv_a"));
  expect([drawn()?.serverId, drawn("kontor-servers")?.serverId, drawn("kontor")?.serverId, page()]).toEqual(["srv_a", undefined, undefined, expect.stringContaining("sessions of srv_a")]);
  expect(frames).not.toContain("none");
  // Neither ever lists the other's sessions on the way, which would ask its own server about them.
  expect([...new Set(listed)].sort()).toEqual(["srv_a:srv_a", "srv_b:srv_b"]);
});

it("hands over when the shown server's Kontor loads later, whichever id sorts first", async () => {
  for (const [first, late] of [["srv_a", "srv_b"], ["srv_b", "srv_a"]] as const) {
    const early = await install(first);
    await act(() => early.select(late));
    // Until then the first one goes on listing that server's sessions.
    expect([drawn()?.serverId, page()]).toEqual([first, expect.stringContaining(`sessions of ${late}`)]);
    const other = await install(late);
    await settle();
    expect(drawn()?.serverId).toBe(late);
    // A second server's Kontor arriving never takes the sidebar from the shown one.
    await act(() => other.select(first));
    await act(() => early.stop()); await install(first); await settle();
    expect(drawn()?.serverId).toBe(first);
    paseo[0]!.select(undefined);
    for (const kontor of [...paseo]) await act(() => kontor.stop());
  }
});

it("hands a failed sidebar over to another server's own Kontor without Try again", async () => {
  vi.spyOn(console, "warn").mockImplementation(() => undefined); vi.spyOn(console, "error").mockImplementation(() => undefined);
  const a = await install("srv_a"); await install("srv_b"); await settle();
  runtime.listed = hostId => { if (hostId === "srv_a") throw new Error("list of srv_a broke"); };
  await act(() => redraw());
  expect([drawn()?.serverId, page()]).toEqual(["srv_a", expect.stringContaining("list of srv_a broke")]);
  await act(() => a.select("srv_b"));
  expect([drawn()?.serverId, page()]).toEqual(["srv_b", expect.stringContaining("sessions of srv_b")]);
  expect(page()).not.toContain("stopped working");
  vi.restoreAllMocks();
});

it("shows a list that fails as its server opens, or as it leaves, once and in Kontor's own words", async () => {
  const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined); vi.spyOn(console, "error").mockImplementation(() => undefined);
  const a = await install("srv_a"); await settle();
  runtime.listed = hostId => { if (hostId === "srv_b") throw new Error("list of srv_b broke"); };
  await act(() => a.select("srv_b"));
  expect([page(), warn.mock.calls.length]).toEqual([expect.stringContaining("list of srv_b broke"), 1]);
  // The next server clears a failure that was already there.
  await act(() => a.select("srv_a"));
  expect(page()).toContain("sessions of srv_a");
  runtime.listed = () => undefined; runtime.left = hostId => { if (hostId === "srv_a") throw new Error("srv_a left badly"); };
  await act(() => a.select("srv_b"));
  expect([page(), warn.mock.calls.length]).toEqual([expect.stringContaining("srv_a left badly"), 2]);
  runtime.left = () => undefined;
  await act(() => a.select("srv_a"));
  expect(page()).toContain("sessions of srv_a");
  vi.restoreAllMocks();
});

it("gives the sidebar back when the shown server's Kontor stops, and takes it over again after a reload", async () => {
  const a = await install("srv_a"), b = await install("srv_b");
  await act(() => a.select("srv_b"));
  frames = [];
  await act(() => b.stop());
  expect([drawn()?.serverId, page()]).toEqual(["srv_a", expect.stringContaining("sessions of srv_b")]);
  const again = await install("srv_b"); await settle();
  expect(drawn()?.serverId).toBe("srv_b");
  // A reload may start the new copy before the old one stops; the old one leaving must not take the new one along.
  const newer = await install("srv_b"); await settle();
  await act(() => again.stop());
  await act(() => newer.select("srv_a")); await act(() => newer.select("srv_b"));
  expect(drawn()?.serverId).toBe("srv_b");
  expect(frames).not.toContain("none");
});

it("is never displaced by an older Kontor that keeps its view and sorts first", async () => {
  const older = { serverId: "srv_0", commands: [], header: null, openScreen: vi.fn(), selectSidebarView: vi.fn(), stop() { paseo = paseo.filter(other => other !== older); }, select() {},
    views: ["kontor-servers", "kontor"].map(id => ({ id, Component: () => runtime.React.createElement("p", null, "drawn by the older build") })) };
  paseo.push(older);
  await install("srv_a"); const b = await install("srv_b");
  await settle();
  expect([drawn("kontor-servers")?.serverId, drawn()?.serverId, page()]).toEqual(["srv_0", "srv_a", expect.stringContaining("sessions of srv_a")]);
  // The saved choice of an older id moves to the new one, while the older build keeps its own view.
  await act(() => chooseSidebar("kontor-servers"));
  await settle();
  expect([sidebarChoice, drawn("kontor-servers")?.serverId, drawn()?.serverId]).toEqual(["kontor-sidebar", "srv_0", "srv_a"]);
  await act(() => b.select("srv_b"));
  expect(page()).toContain("sessions of srv_b");
  // A server whose build is older has no Kontor to hand over to, so its sessions stay listed.
  await act(() => b.select("srv_0"));
  expect([drawn()?.serverId, page()]).toEqual(["srv_b", expect.stringContaining("sessions of srv_0")]);
});

it("offers nothing and moves nothing once it has stepped aside for another server", async () => {
  const a = await install("srv_a"), b = await install("srv_b");
  await settle();
  await act(() => a.select("srv_b"));
  await settle();
  expect([a.views, b.views.map(view => view.id)]).toEqual([[], ["kontor-sidebar"]]);
  await act(() => chooseSidebar("kontor"));
  await settle();
  expect([sidebarChoice, a.views, a.selectSidebarView.mock.calls.length, b.selectSidebarView.mock.calls.length, b.views.map(view => view.id)])
    .toEqual(["kontor-sidebar", [], 0, 1, ["kontor-sidebar"]]);
});

it("moves a saved older sidebar choice on start and reload without a gap", async () => {
  sidebarChoice = "kontor";
  frames = [];
  const a = await install("srv_a");
  await settle();
  expect([sidebarChoice, a.views.map(view => view.id), drawn()?.serverId, page()])
    .toEqual(["kontor-sidebar", ["kontor-sidebar"], "srv_a", expect.stringContaining("sessions of srv_a")]);
  expect(frames).not.toContain("none");
  await act(() => a.stop());
  sidebarChoice = "kontor-servers";
  frames = [];
  const reloaded = await install("srv_a");
  await settle();
  expect([sidebarChoice, reloaded.views.map(view => view.id), drawn()?.serverId])
    .toEqual(["kontor-sidebar", ["kontor-sidebar"], "srv_a"]);
  expect(frames).not.toContain("none");
});

it("keeps Kontor under the old choice when storing fails, and still hands over and removes the plugin", async () => {
  const error = vi.spyOn(console, "error").mockImplementation(() => undefined);
  const a = await install("srv_a"), b = await install("srv_b");
  await settle();
  a.selectSidebarView.mockImplementation(async () => { await Promise.resolve(); chooseSidebar("kontor"); throw new Error("refused"); });
  await act(() => chooseSidebar("kontor"));
  await settle();
  expect([sidebarChoice, error.mock.calls.length, a.selectSidebarView.mock.calls.length]).toEqual(["kontor", 1, 1]);
  expect([drawn()?.serverId, a.views.some(view => view.id === "kontor")]).toEqual(["srv_a", true]);
  // The installation already stepped aside stays out of it.
  expect([b.views, b.selectSidebarView.mock.calls.length]).toEqual([[], 0]);
  await act(() => a.select("srv_b"));
  await settle();
  expect([drawn()?.serverId, a.views, b.views.map(view => view.id), page()])
    .toEqual(["srv_b", [], ["kontor-sidebar"], expect.stringContaining("sessions of srv_b")]);
  expect(error).toHaveBeenCalledTimes(1);
  await act(() => a.stop());
  expect([sidebarListeners.size, drawn()?.serverId]).toEqual([1, "srv_b"]);
  vi.restoreAllMocks();
});

it("keeps offering all three views to hand over on an older Paseo without a sidebar view controller", async () => {
  const a = await install("srv_a", undefined, false), b = await install("srv_b", undefined, false);
  await settle();
  expect(a.views.map(view => view.id)).toEqual(["kontor-sidebar", "kontor-servers", "kontor"]);
  await act(() => a.select("srv_b"));
  expect([drawn()?.serverId, drawn("kontor-servers")?.serverId, drawn("kontor")?.serverId])
    .toEqual(["srv_b", "srv_b", "srv_b"]);
});

it("keeps listing from the first installation while a server has no Kontor or an older one that never joins", async () => {
  const a = await install("srv_a");
  await install("srv_b", () => new Promise(() => undefined));
  await act(() => a.select("srv_b"));
  expect([drawn()?.serverId, page()]).toEqual(["srv_a", expect.stringContaining("sessions of srv_b")]);
});

it("starts every server's own session list, though Paseo draws only one Kontor row", async () => {
  await install("srv_a"); await install("srv_b"); await settle();
  // Kontor's composer pills wait for this list; srv_b's row is never drawn here.
  expect([...new Set(runtime.started)].sort()).toEqual(["srv_a", "srv_b"]);
});

it("never leaves the sidebar empty while the drawing installation has not learned its server, and asks again after a failure", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  const answer = vi.fn<() => Promise<string>>().mockRejectedValueOnce(new Error("offline")).mockResolvedValue("srv_a");
  const a = await install("srv_a", answer);
  await install("srv_b");
  await act(() => a.select("srv_b"));
  expect([drawn()?.serverId, page()]).toEqual(["srv_a", expect.stringContaining("sessions of srv_b")]);
  await act(() => vi.advanceTimersByTimeAsync(5_000));
  expect([answer.mock.calls.length, drawn()?.serverId]).toEqual([2, "srv_b"]);
});

it("a stopped Kontor neither asks again nor joins on a late answer", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  let reply!: (serverId: string) => void, refuse!: (error: Error) => void;
  const failing = vi.fn(() => Promise.reject(new Error("offline"))), pending = vi.fn(() => new Promise<string>((_, reject) => { refuse = reject; }));
  const a = await install("srv_a"), b = await install("srv_b", () => new Promise(resolve => { reply = resolve; })), c = await install("srv_c", failing), d = await install("srv_d", pending);
  await act(() => { b.stop(); c.stop(); d.stop(); reply("srv_b"); refuse(new Error("offline")); });
  await act(() => vi.advanceTimersByTimeAsync(60_000));
  expect(runtime.started).not.toContain("srv_b");
  await act(() => a.select("srv_b"));
  expect([failing.mock.calls.length, pending.mock.calls.length, drawn()?.serverId]).toEqual([1, 1, "srv_a"]);
});

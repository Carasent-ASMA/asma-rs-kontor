import { it, expect, vi, beforeEach, afterEach } from "vitest";
import type { PluginClientContext } from "@getpaseo/plugin/client";
import { contributeTeams, destination } from "../client/team-control";
import { sessionEntry } from "./session-fixtures";
import { emptyDirectoryState, type DirectoryState } from "../client/session-directory";
import type { TeamSnapshot } from "../shared/team-runs";
import { teamIndex } from "../shared/team-runs";

import type { Tab } from "../client/hide-subagents";
import { teamsDisplay } from "../client/show-teams";

const ui = await vi.hoisted(async () => {
  const { deferredReact } = await import("./hermes-scoping");
  return { hooks: deferredReact(), fresh: deferredReact, state: {} as Record<string, unknown> };
});
vi.mock("react", async original => ({ ...await original<typeof import("react")>(),
  useSyncExternalStore: (_subscribe: unknown, read: () => unknown) => read(),
  useEffect: (effect: () => void, deps: unknown[]) => ui.hooks.react.useEffect(effect, deps) }));
vi.mock("@getpaseo/plugin/client", () => ({ useSettings: (setting: unknown) => {
  expect(setting).toBe(teamsDisplay);
  return ui.state;
} }));
const preference = (show: boolean) => ({ status: "ready", values: { show } });
let display: (tab: Tab) => unknown;
const addComposerPillItem = (item: { Component: typeof display }) => { display = item.Component; return () => {}; };
const draw = (hostId: string) => ui.hooks.render(() => display({ host: { id: hostId }, agentId: "lead", workspaceId: "desk" }));
beforeEach(() => { ui.state = preference(true); ui.hooks = ui.fresh(); });
afterEach(() => { ui.hooks.unmount(); vi.useRealTimers(); vi.unstubAllGlobals(); });

vi.mock("react-native", () => ({ Easing: { linear: (v: number) => v }, Text: () => null }));
vi.mock("@getpaseo/plugin/client/react-native", () => ({}));
vi.mock("../client/session-actions", () => ({ openSessionById: vi.fn() }));
let notify: (state: DirectoryState) => void;
vi.mock("../client/use-session-directory", () => ({ bindHostDirectory(fn: typeof notify) { notify = fn; return () => {}; } }));

it("keeps per-lead targets separate, drops stale/foreign reads and recovers after a disconnect", async () => {
  const serverId = "one";
  const entries = ["a", "b"].map(id => sessionEntry(id, { workspaceId: id + "-desk", labels: { role: "LSA" } }));
  const state = { ...emptyDirectoryState(false), entries, status: "ready" as const };
  const buttons = new Map<string, () => void>();
  let revision = 2, host = serverId, project = "first";
  const openScreen = vi.fn(), stopScreen = vi.fn();
  const client = {
    addComposerPillItem,
    addScreen: () => stopScreen, openScreen,
    addComposerPill(pill: { agentId: string; button: { behavior: { onPress: () => void } } }) {
      buttons.set(pill.agentId, pill.button.behavior.onPress);
      return { remove: () => buttons.delete(pill.agentId), update: vi.fn() };
    },
    async rpc(contract: { name: string }, data: object) {
      if (contract.name === teamIndex.name) return ["a", "b"];
      return { ...data, serverId: host, revision, project, runs: [{ id: "run", slots: [{ state: "working" }] }] };
    },
  };
  vi.useFakeTimers();
  const stop = contributeTeams(client as unknown as PluginClientContext, serverId);
  try {
    draw(serverId);
    notify(state);
    await vi.advanceTimersByTimeAsync(1);
    expect([...buttons.keys()]).toEqual(["a", "b"]);
    for (const lead of ["b", "a"]) {
      buttons.get(lead)!();
      expect(openScreen).toHaveBeenLastCalledWith({ screenId: "kontor-teams", params: { serverId, lead, workspaceId: lead + "-desk" } });
    }
    revision = 1;
    await vi.advanceTimersByTimeAsync(6000);
    expect(buttons.size).toBe(0);
    host = "other"; revision = 3;
    await vi.advanceTimersByTimeAsync(6000);
    expect(buttons.size).toBe(0);
    host = serverId;
    await vi.advanceTimersByTimeAsync(6000);
    expect(buttons.size).toBe(2);
    notify({ ...state, status: "stale" });
    expect(buttons.size).toBe(0);
    project = "new";
    revision = 1;
    notify(state);
    await vi.advanceTimersByTimeAsync(1);
    expect(buttons.size).toBe(2);
  } finally { stop(); vi.useRealTimers(); }
  expect(stopScreen).toHaveBeenCalledOnce();
  expect(buttons.size).toBe(0);
});

it("invalidates a tapped destination after a move or replacement", () => {
  const data = (run: string, agentId: string) => ({ ungrouped: [], runs: [{ id: run, revision: 1, slots: [{ id: "role", agentId }] }] } as unknown as TeamSnapshot);
  expect(destination(data("old", "x"), "x")).not.toEqual(destination(data("new", "x"), "x"));
  expect(destination(data("old", "y"), "x")).toBeNull();
});

it("discovers a lead through label-only children without registration and clears a stale or detached lead", async () => {
  const lead = sessionEntry("lead", { workspaceId: "desk", labels: { role: "LSA" } });
  const child = sessionEntry("child", { status: "closed", labels: { "paseo.parent-agent-id": lead.id, task: "DEMO-1", role: "QA" } });
  const state = { ...emptyDirectoryState(false), status: "ready" as const, entries: [lead, child] };
  const remove = vi.fn(), openScreen = vi.fn();
  const addComposerPill = vi.fn(() => ({ remove, update: vi.fn() }));
  const rpc = vi.fn(async (contract: { name: string }, data: object) => contract.name === teamIndex.name ? [] :
    { ...data, revision: 0, runs: [{ id: "ticket", slots: [{ state: "idle" }] }] });
  vi.useFakeTimers();
  const stop = contributeTeams({ addComposerPillItem, addScreen: () => vi.fn(), addComposerPill, openScreen, rpc } as unknown as PluginClientContext, "host");
  try {
    draw("host");
    notify(state);
    await vi.advanceTimersByTimeAsync(1);
    expect(addComposerPill).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
      agentId: "lead", workspaceId: "desk", button: expect.objectContaining({ title: "Teams 1", label: "Teams 1" }),
    }));
    expect(rpc).toHaveBeenLastCalledWith(expect.objectContaining({ name: "teams.runs" }),
      { lead: "lead", serverId: "host", workspaceId: "desk", candidates: ["child"], discover: true, titles: false });
    notify({ ...state, entries: [child] });
    await vi.advanceTimersByTimeAsync(6000);
    expect(remove).toHaveBeenCalledOnce();
    notify(state);
    await vi.advanceTimersByTimeAsync(6000);
    expect(addComposerPill).toHaveBeenCalledTimes(2);
    notify({ ...state, entries: [lead] });
    await vi.advanceTimersByTimeAsync(6000);
    expect(remove).toHaveBeenCalledTimes(2);
  } finally { stop(); vi.useRealTimers(); }
});

function controller(navigation?: { openAgent: (input: object) => void }) {
  let screen!: (props: object) => { props: { children?: string; snapshot?: TeamSnapshot; actions: import("../client/team-archive").TeamActions; onOpen(id: string): Promise<unknown> } };
  const addScreen = (entry: { Component: typeof screen }) => { screen = entry.Component; return () => {}; };
  const lead = sessionEntry("lead", { workspaceId: "desk", labels: { role: "LSA" } });
  const update = vi.fn(), remove = vi.fn(), openScreen = vi.fn();
  const addComposerPill = vi.fn((_pill: { button: { behavior: { onPress: () => void } } }) => ({ remove, update }));
  const answer = { ungrouped: [], serverId: "host", workspaceId: "desk", lead: "lead", revision: 1, runs: [{ slots: [{ state: "idle" }] }] };
  const rpc = vi.fn(async (contract: { name: string }): Promise<unknown> => contract.name === teamIndex.name ? ["lead"] : answer);
  const stop = contributeTeams({ addComposerPillItem, addScreen, addComposerPill, openScreen, rpc } as unknown as PluginClientContext, "host");
  notify({ ...emptyDirectoryState(false), status: "ready", entries: [lead] });
  const showScreen = () => ui.hooks.render(() => screen({ navigation, host: { id: "host" }, theme: { colors: {} },
    params: { serverId: "host", lead: "lead", workspaceId: "desk" } }).props);
  return { remove, update, addComposerPill, openScreen, showScreen, stop, rpc, answer };
}

it("starts off even on upgrade, then enables and disables without a new directory event on native", async () => {
  vi.useFakeTimers();
  vi.stubGlobal("document", undefined);
  const c = controller();
  try {
    for (const state of [{ status: "loading" }, { status: "invalid" }, { status: "error" },
      { status: "ready", values: teamsDisplay.schema.parse({}) }, { status: "ready", values: { hide: true } }]) {
      ui.state = state;
      expect(draw("host")).toBeNull();
      await vi.advanceTimersByTimeAsync(7000);
    }
    ui.state = preference(true);
    draw("foreign");
    expect(c.rpc).not.toHaveBeenCalled();
    draw("host");
    await vi.advanceTimersByTimeAsync(1);
    expect(c.addComposerPill).toHaveBeenCalledOnce();
    expect(draw("host")).toBeNull(); // no CSS on native
    const press = c.addComposerPill.mock.calls[0]![0].button.behavior.onPress;
    press();
    expect(c.openScreen).toHaveBeenCalledOnce();
    ui.state = preference(false);
    draw("host");
    expect(c.remove).toHaveBeenCalledOnce();
    press();
    expect(c.openScreen).toHaveBeenCalledOnce();
    await vi.advanceTimersByTimeAsync(18000);
    expect(c.rpc).toHaveBeenCalledTimes(2);
    ui.state = preference(true);
    draw("host");
    await vi.advanceTimersByTimeAsync(1);
    expect(c.addComposerPill).toHaveBeenCalledTimes(2);
    ui.state = { status: "error", values: { show: true } };
    draw("host");
    expect(c.remove).toHaveBeenCalledTimes(2);
  } finally { c.stop(); }
});

it.each(["index", "roster"])("discards an in-flight %s read when switched off", async stage => {
  vi.useFakeTimers();
  const c = controller();
  try {
    let resolve!: (result: unknown) => void;
    if (stage === "roster") c.rpc.mockResolvedValueOnce(["lead"]);
    c.rpc.mockImplementationOnce(() => new Promise(done => { resolve = done; }));
    draw("host");
    await vi.advanceTimersByTimeAsync(1);
    ui.state = preference(false);
    draw("host");
    resolve(stage === "roster" ? c.answer : ["lead"]);
    await vi.advanceTimersByTimeAsync(12000);
    expect(c.rpc).toHaveBeenCalledTimes(stage === "roster" ? 2 : 1);
    expect(c.addComposerPill).not.toHaveBeenCalled();
    expect(vi.getTimerCount()).toBe(0);
  } finally { c.stop(); }
});

it("shares one poll between panes, stopping only when the last one closes", async () => {
  vi.useFakeTimers();
  const c = controller();
  try {
    draw("host");
    const first = ui.hooks;
    ui.hooks = ui.fresh();
    draw("host");
    await vi.advanceTimersByTimeAsync(1);
    first.unmount();
    expect(c.remove).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(6000);
    expect(c.rpc).toHaveBeenCalledTimes(4);
    expect(c.addComposerPill).toHaveBeenCalledOnce();
    ui.hooks.unmount();
    expect(c.remove).toHaveBeenCalledOnce();
    expect(vi.getTimerCount()).toBe(0);
  } finally { c.stop(); }
});

it.each(["index", "roster"])("keeps the new poll after Off then On while the old %s is in flight", async stage => {
  vi.useFakeTimers();
  const c = controller();
  try {
    let resolve!: (result: unknown) => void;
    if (stage === "roster") c.rpc.mockResolvedValueOnce(["lead"]);
    c.rpc.mockImplementationOnce(() => new Promise(done => { resolve = done; }));
    draw("host");
    await vi.advanceTimersByTimeAsync(1);
    ui.state = preference(false);
    draw("host");
    ui.state = preference(true);
    draw("host");
    await vi.advanceTimersByTimeAsync(1);
    expect(c.addComposerPill).toHaveBeenCalledOnce();
    resolve(stage === "index" ? [] : { ...c.answer, revision: 2, runs: [...c.answer.runs, ...c.answer.runs] });
    await vi.advanceTimersByTimeAsync(1);
    expect(c.remove).not.toHaveBeenCalled();
    expect(c.update).not.toHaveBeenCalled();
    expect(vi.getTimerCount()).toBe(1);
  } finally { c.stop(); }
});

it("never starts another index batch after Off", async () => {
  vi.useFakeTimers();
  const c = controller();
  try {
    const entries = Array.from({ length: 501 }, (_, k) => sessionEntry(String(k), { workspaceId: "desk", labels: { role: "LSA" } }));
    notify({ ...emptyDirectoryState(false), entries, status: "ready" });
    draw("host");
    ui.state = preference(false);
    draw("host");
    await vi.advanceTimersByTimeAsync(1);
    expect(c.rpc).toHaveBeenCalledOnce();
  } finally { c.stop(); }
});

it("keeps an open Teams screen live without its composer and revokes it on Off", async () => {
  vi.useFakeTimers();
  const c = controller();
  try {
    ui.state = preference(false);
    expect(c.showScreen().children).toMatch(/Turn on Show Teams/);
    expect(c.rpc).not.toHaveBeenCalled();
    ui.state = preference(true);
    c.showScreen();
    await vi.advanceTimersByTimeAsync(1);
    c.showScreen();
    await vi.advanceTimersByTimeAsync(1);
    const visible = c.showScreen();
    expect(visible.snapshot?.lead).toBe("lead");
    ui.state = preference(false);
    expect(c.showScreen().children).toMatch(/Turn on Show Teams/);
    expect(c.remove).toHaveBeenCalledOnce();
    const calls = c.rpc.mock.calls.length;
    await visible.onOpen("gone");
    await vi.advanceTimersByTimeAsync(7000);
    expect(c.rpc).toHaveBeenCalledTimes(calls);
    ui.state = preference(true);
    c.showScreen();
    await vi.advanceTimersByTimeAsync(1);
    expect(c.showScreen().snapshot?.lead).toBe("lead");
  } finally { c.stop(); }
});

it("keeps permission and failure counts visible while another specialist works", async () => {
  const { teamChip } = await import("../client/teams-view");
  const snapshot = { runs: [{ slots: [{state:"working"}, {state:"permission"}, {state:"blocked"}] }],
    ungrouped: [{agentId: "other", title: "Notes"}], backgroundSessions: [{agentId:"bg", title:"Monitor", state:"permission"}] } as unknown as TeamSnapshot;
  expect(teamChip(snapshot)).toBe("Teams 1 · 2 permissions · 1 blocked · 1 working · 2 other");
  expect(destination(snapshot, "bg")).not.toBeNull();
  expect(destination(snapshot, "bg")).not.toEqual(destination({ ...snapshot, backgroundSessions: [], ungrouped: snapshot.backgroundSessions! }, "bg"));
  expect(destination(snapshot, "bg")).not.toEqual(destination({ ...snapshot, backgroundSessions: [{agentId:"bg", title:"Monitor", workspaceId:"moved"}] }, "bg"));
});

it("opens only the same background child on the refreshed host and workspace", async () => {
  vi.useFakeTimers();
  const openAgent = vi.fn();
  const c = controller({ openAgent });
  try {
    const monitor = { agentId: "monitor", workspaceId: "desk", title: "Build monitor", state: "working" };
    Object.assign(c.answer, { backgroundSessions: [monitor] });
    draw("host");
    await vi.advanceTimersByTimeAsync(1);
    const view = c.showScreen();
    await vi.advanceTimersByTimeAsync(1);
    expect(await view.onOpen("monitor")).toBeNull();
    expect(openAgent).toHaveBeenCalledExactlyOnceWith({ serverId: "host", agentId: "monitor" });
    c.rpc.mockResolvedValueOnce({ ...c.answer, backgroundSessions: [{ ...monitor, workspaceId: "other" }] });
    expect(await view.onOpen("monitor")).toMatch(/Placement changed/);
    expect(await view.onOpen("foreign")).toMatch(/Placement changed/);
    expect(openAgent).toHaveBeenCalledOnce();
  } finally { c.stop(); }
});

it("discovers a viewed closed lead and its nine closed specialists without polling other closed leads", async () => {
  vi.useFakeTimers();
  const lead = sessionEntry("lead", { workspaceId: "desk", status: "closed", labels: { role: "LSA" } });
  const other = { ...lead, id: "other" };
  const children = Array.from({ length: 9 }, (_, k) => sessionEntry("child-" + k, {
    status: "closed", workspaceId: "ticket", labels: { "paseo.parent-agent-id": lead.id, task: "DEMO-2", role: "QA" },
  }));
  const slots = children.map(c => ({ agentId: c.id, state: "closed" }));
  const state = { ...emptyDirectoryState(false), status: "ready" as const, entries: [lead, other, ...children] };
  const remove = vi.fn(), addComposerPill = vi.fn(() => ({ remove, update: vi.fn() }));
  const rpc = vi.fn(async (contract: { name: string }, data: object) => contract.name === teamIndex.name ? [] :
    { ...data, revision: 0, mobileCoverage: true, ungrouped: [], runs: [{ id: "ticket", slots }] });
  const stop = contributeTeams({ addComposerPillItem, addScreen: () => vi.fn(), addComposerPill, rpc } as unknown as PluginClientContext, "host");
  try {
    notify(state);
    draw("host");
    await vi.advanceTimersByTimeAsync(1);
    expect(rpc).toHaveBeenCalledWith(teamIndex, { serverId: "host", leads: [{ lead: "lead", workspaceId: "desk" }] });
    expect(addComposerPill).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
      agentId: "lead", workspaceId: "desk", button: expect.objectContaining({ title: "Teams 1" }),
    }));
    expect(draw("host")).toMatchObject({ props: { snapshot: { mobileCoverage: true, runs: [{ slots }] } } });
    notify({ ...state, entries: [{ ...lead, archivedAt: "2026-10-01T00:00:00Z" }, ...children] });
    await vi.advanceTimersByTimeAsync(6000);
    expect(remove).toHaveBeenCalledOnce();
    expect(draw("host")).toBeNull();
    notify(state);
    ui.hooks.render(() => display({ host: { id: "host" }, agentId: lead.id, workspaceId: "foreign" }));
    await vi.advanceTimersByTimeAsync(6000);
    expect(addComposerPill).toHaveBeenCalledTimes(1);
    draw("host");
    await vi.advanceTimersByTimeAsync(6000);
    expect(addComposerPill).toHaveBeenCalledTimes(2);
  } finally { stop(); }
});

it("keeps results open after the last member is archived and drops the empty composer pill", async () => {
  vi.useFakeTimers();
  const c = controller();
  try {
    draw("host");
    await vi.advanceTimersByTimeAsync(1);
    c.showScreen();
    await vi.advanceTimersByTimeAsync(1);
    const { actions } = c.showScreen();
    const seat = { run: "run", ticket: "DEMO-1", slot: "qa", role: "QA", state: "closed" as const, agentId: "child", stamp: "before" };
    c.rpc.mockResolvedValueOnce({ outcome: "archived", message: "Archived" });
    expect(await actions.archive(seat)).toMatchObject({ outcome: "archived" });
    expect(c.rpc).toHaveBeenLastCalledWith(expect.objectContaining({ name: "teams.archive" }),
      { serverId: "host", workspaceId: "desk", lead: "lead", seat, confirmed: true });
    const second = { ...seat, agentId: "second" };
    c.rpc.mockResolvedValueOnce([seat, second].map(({ agentId }) => ({ agentId, outcome: "archived", message: "Archived" })));
    expect(await actions.archiveBatch([seat, second])).toHaveLength(2);
    expect(c.rpc).toHaveBeenLastCalledWith(expect.objectContaining({ name: "teams.archive-batch" }),
      { serverId: "host", workspaceId: "desk", lead: "lead", seats: [seat, second], confirmed: true });
    c.answer.runs = [];
    await actions.refresh();
    c.rpc.mockResolvedValueOnce([]);
    await vi.advanceTimersByTimeAsync(6000);
    expect(c.showScreen().snapshot?.runs).toEqual([]);
    expect(c.remove).toHaveBeenCalledOnce();
    ui.state = preference(false);
    c.showScreen();
    expect(await actions.archive(seat)).toMatchObject({ outcome: "skipped" });
    expect((await actions.archiveBatch([seat, second])).map(r => r.outcome)).toEqual(["skipped", "skipped"]);
  } finally { c.stop(); }
});

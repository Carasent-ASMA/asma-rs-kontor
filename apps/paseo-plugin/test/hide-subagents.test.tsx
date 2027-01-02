import { ChipSwitch } from "../client/composer-chips";
import { planDisplay, chipOrder, contributeChipOrder } from "../client/chip-settings";
import { isValidElement, type ReactNode } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { PluginClientContext } from "@getpaseo/plugin/client";
import type { TeamSnapshot } from "../shared/team-runs";
import { MobileSubagentDisplay, MobileHideCard, HideSubagentsCard, SubagentDisplay, covered, subagentDisplay, webPills, hideRule, type Tab } from "../client/hide-subagents";
import { goalDisplay } from "../client/goal-chip";
import { kontorDisplay } from "../client/kontor-chip";
import { teamsDisplay } from "../client/show-teams";
import { Action } from "../client/page-controls";
import { readSessionSubagents } from "../shared/session-subagents";

const mock = await vi.hoisted(async () => {
  const { deferredReact } = await import("./hermes-scoping");
  return { readSetting: vi.fn(), harness: deferredReact(), fresh: deferredReact, attention: {} as Record<string, unknown>, settings: {} as Record<string, unknown> };
});
vi.mock("react", async original => ({ ...await original<typeof import("react")>(),
  useSyncExternalStore: (_subscribe: unknown, read: () => unknown) => read(),
  useRef: (x: unknown) => mock.harness.react.useRef(x),
  useState: (x: unknown) => mock.harness.react.useState(x),
  useEffect: (fn: () => void, deps: unknown[]) => mock.harness.react.useEffect(fn, deps) }));
vi.mock("../client/return-control", () => ({ contributeReturnControl: vi.fn() }));
vi.mock("react-native", () => ({ Easing: { linear: (v: number) => v }, View: "View", Pressable: "Pressable" }));
vi.mock("../client/page-controls", () => ({ CONTROL_HEIGHT: 40, spaceActivates: () => ({}), Action: "Action", Card: "Card", Copy: "Copy" }));
vi.mock("@getpaseo/plugin/client", () => ({
  useSettings: (setting: unknown) => { mock.readSetting(setting); return mock.settings; },
  useAgents: ({ where }: { where: (a: unknown) => boolean }) => [
    { ...mock.attention, hostId: "host", id: "a", parentAgent: { id: "lead", hostId: "host" } },
    { hostId: "host", id: "b", parentAgent: { id: "lead", hostId: "elsewhere" } },
    { hostId: "host", id: "c", parentAgent: { id: "other", hostId: "host" } },
    { hostId: "host", id: "d", parentAgent: { id: "lead", hostId: "host" }, background: true },
  ].filter(where),
}));
const snapshot = (state = "idle", agentId: string | null = "a") => ({
  lead: "lead", serverId: "host", workspaceId: "desk", ungrouped: [], allChildrenListed: true, runs: [{ slots: [{ state, agentId }] }],
} as unknown as TeamSnapshot);
const ready = (hide: boolean) => ({ status: "ready", values: { hide }, revision: "rev", save: vi.fn(), saving: false });
const empty = { sessions: [{ id: "lead", empty: true, working: 0 }] };
const rpc = vi.fn<(contract: unknown, input: { action?: string }) => Promise<unknown>>();
const client = { rpc, addComposerPillItem: vi.fn() } as unknown as PluginClientContext;
const render = (s: TeamSnapshot) => mock.harness.render(() => SubagentDisplay({ snapshot: s, client }));
function actions(node: ReactNode): Record<string, unknown>[] {
  if (Array.isArray(node)) return node.flatMap(actions);
  if (!isValidElement<Record<string, unknown>>(node)) return [];
  return node.type === Action ? [node.props] : actions(node.props.children as ReactNode);
}
const card = (supported = true) => actions(HideSubagentsCard({ colors: {} as never, supported }));

beforeEach(() => {
  mock.harness = mock.fresh();
  mock.attention = {};
  mock.settings = ready(true);
  rpc.mockReset().mockResolvedValue(empty);
  vi.useFakeTimers();
});
afterEach(() => { mock.harness.unmount(); vi.useRealTimers(); vi.unstubAllGlobals(); });

it("defaults off on this device and requires a compatible web renderer", () => {
  expect(subagentDisplay.scope).toBe("device");
  expect(subagentDisplay.schema.parse({})).toEqual({ hide: false });
  vi.stubGlobal("CSS", { supports: () => true });
  vi.stubGlobal("document", undefined);
  expect(webPills(client)).toBe(false);
  expect(card(false)).toEqual([]);
  vi.stubGlobal("document", {});
  expect(webPills(client)).toBe(true);
  expect(webPills({} as never)).toBe(false);
  vi.stubGlobal("CSS", { supports: () => false });
  expect(webPills(client)).toBe(false);
});

it("saves both choices at the displayed revision and respects errors and pending saves", () => {
  for (const hide of [false, true]) {
    const state = ready(hide);
    mock.settings = state;
    const options = card();
    expect(options[Number(hide)]?.selected).toBe(true);
    const toggle = options[Number(!hide)]!;
    expect(toggle.accessibilityLabel).toBe("Hide Subagents chip: " + (hide ? "Off" : "On"));
    (toggle.onPress as () => void)();
    expect(state.save).toHaveBeenCalledExactlyOnceWith({ hide: !hide }, "rev");
  }
  for (const state of [{ status: "loading" }, { status: "error" }, { ...ready(true), saving: true }]) {
    mock.settings = state;
    expect(card().map(a => a.disabled)).toEqual([true, true]);
  }
  const reset = vi.fn();
  mock.settings = { status: "invalid", reset };
  (card()[2]!.onPress as () => void)();
  expect(reset).toHaveBeenCalledOnce();
});

it("requires one exact same-host slot for every visible child and keeps permission controls", () => {
  const a = { hostId: "host", id: "a" }, b = { ...a, id: "b" };
  expect(covered(snapshot(), [a])).toBe(true);
  expect(covered({ ...snapshot(), allChildrenListed: false }, [a])).toBe(false);
  expect(covered({ ...snapshot(), allChildrenListed: undefined }, [a])).toBe(false);
  for (const children of [[], [b], [a,b], [{ ...a, hostId: "foreign" }]]) expect(covered(snapshot(), children)).toBe(false);
  for (const s of [snapshot("unknown"), snapshot("idle", null), snapshot("permission"),
    { ...snapshot(), ungrouped: [{ agentId: "b", title: "Advisor" }] }]) expect(covered(s, [a])).toBe(false);
  const duplicate = snapshot();
  duplicate.runs.push(...duplicate.runs);
  expect(covered(duplicate, [a,b])).toBe(false);
  duplicate.runs[1] = snapshot("idle", "b").runs[0]!;
  expect(covered(duplicate, [a,a])).toBe(false);
  expect(covered(duplicate, [a])).toBe(false);
  expect(covered(duplicate, [b,a])).toBe(true);
});

it("only emits a scoped marker after a positive provider read and restores on Off", async () => {
  const data = snapshot();
  mock.settings = ready(false);
  expect(render(data)).toBeNull();
  expect(rpc).not.toHaveBeenCalled();
  mock.settings = ready(true);
  expect(render(data)).toBeNull();
  await vi.advanceTimersByTimeAsync(1);
  expect(rpc).toHaveBeenCalledExactlyOnceWith(readSessionSubagents, { hostId: "host", sessionIds: ["lead"] });
  expect(render(data)).toMatchObject({ type: "style", props: { "data-kontor-teams": "", children: hideRule } });
  mock.settings = ready(false);
  expect(render(data)).toBeNull();
  expect(render(data)).toBeNull(); // Flush the state update queued by the effect.
  expect(vi.getTimerCount()).toBe(0);
});

it("restores on a provider helper, missing or incompatible observations, and read failures", async () => {
  for (const result of [null, { sessions: [] }, { sessions: [{ id: "lead", working: 0 }] },
    { sessions: [{ id: "lead", working: 0, empty: false }] }, { sessions: [{ id: "other", working: 0, empty: true }] }, "error"]) {
    const first = snapshot(), next = snapshot();
    render(first);
    await vi.advanceTimersByTimeAsync(1);
    expect(render(first)).not.toBeNull();
    if (result === "error") rpc.mockRejectedValueOnce(new Error("offline"));
    else rpc.mockResolvedValueOnce(result);
    render(next);
    await vi.advanceTimersByTimeAsync(1);
    expect(render(next)).toBeNull();
  }
});

it("never extends old evidence on repeated hung reads or accepts a late answer", async () => {
  const first = snapshot();
  render(first);
  await vi.advanceTimersByTimeAsync(1);
  expect(render(first)).not.toBeNull();
  let late!: (result: unknown) => void;
  rpc.mockImplementation(() => new Promise(resolve => { late = resolve; }));
  render(snapshot());
  const old = late;
  await vi.advanceTimersByTimeAsync(6000);
  const next = snapshot();
  render(next);
  await vi.advanceTimersByTimeAsync(6000);
  expect(render(next)).toBeNull();
  old(empty);
  await vi.advanceTimersByTimeAsync(1);
  expect(render(next)).toBeNull();
});

let notify: (state: import("../client/session-directory").DirectoryState) => void;
vi.mock("../client/use-session-directory", () => ({ bindHostDirectory(fn: typeof notify) { notify = fn; return () => {}; } }));
vi.mock("@getpaseo/plugin/client/react-native", () => ({}));
vi.mock("../client/session-actions", () => ({ openSessionById: vi.fn() }));
import { contributeTeams } from "../client/team-control";
import { sessionEntry } from "./session-fixtures";
import { emptyDirectoryState } from "../client/session-directory";
import { mobileMembers, teamDisplay, teamIndex } from "../shared/team-runs";

it("scopes the marker to the matched tab and removes it with the Teams controller or a stale directory", async () => {
  vi.stubGlobal("CSS", { supports: () => true });
  vi.stubGlobal("document", {});
  const stopItem = vi.fn(), addComposerPillItem = vi.fn((_item: { Component: (tab: Tab) => ReactNode }) => stopItem);
  const host = {
    addScreen: () => vi.fn(), addComposerPillItem, addComposerPill: () => ({ remove: vi.fn() }),
    rpc: async (contract: { name: string }) => contract.name === teamIndex.name ? ["lead"] : snapshot(),
  };
  const stop = contributeTeams(host as unknown as PluginClientContext, "host");
  try {
    const display = addComposerPillItem.mock.calls[0]![0].Component;
    mock.settings = { status: "ready", values: { show: true } };
    const tab = { host: { id: "host" }, agentId: "lead", workspaceId: "desk" };
    const draw = (current = tab) => mock.harness.render(() => display(current));
    expect(draw()).toBeNull();
    const state = { ...emptyDirectoryState(false), status: "ready" as const,
      entries: [sessionEntry("lead", { workspaceId: "desk", labels: { role: "LSA" } })] };
    notify(state);
    await vi.advanceTimersByTimeAsync(1);
    expect(draw()).toMatchObject({ type: SubagentDisplay });
    mock.settings = { status: "ready", values: { show: false, hide: true } };
    expect(draw()).toBeNull();
    mock.settings = { status: "ready", values: { show: true } };
    draw();
    await vi.advanceTimersByTimeAsync(1);
    expect(draw()).toMatchObject({ type: SubagentDisplay });
    expect(draw({ ...tab, workspaceId: "other" })).toBeNull();
    expect(draw({ ...tab, agentId: "other" })).toBeNull();
    expect(draw({ ...tab, host: { id: "other" } })).toBeNull();
    draw();
    await vi.advanceTimersByTimeAsync(1);
    notify({ ...state, status: "stale" });
    expect(draw()).toBeNull();
  } finally { stop(); }
  expect(stopItem).toHaveBeenCalledOnce();
});

it("leaves the native control alone when the settings contribution cannot mount", async () => {
  vi.stubGlobal("CSS", { supports: () => true });
  vi.stubGlobal("document", {});
  const addComposerPill = vi.fn(() => ({ remove: vi.fn() }));
  const stop = contributeTeams({
    addScreen: () => vi.fn(), addComposerPill, addComposerPillItem() { throw Error("unsupported"); },
    rpc: async (contract: { name: string }) => contract.name === teamIndex.name ? ["lead"] : snapshot(),
  } as unknown as PluginClientContext, "host");
  try {
    notify({ ...emptyDirectoryState(false), status: "ready",
      entries: [sessionEntry("lead", { workspaceId: "desk", labels: { role: "LSA" } })] });
    await vi.advanceTimersByTimeAsync(1);
    expect(addComposerPill).not.toHaveBeenCalled();
  } finally { stop(); }
});

it("restores the native chip immediately for a permission before the Teams poll", async () => {
  const data = snapshot();
  for (const attention of [{ attentionReason: "permission" }, { pendingPermissions: [{ id: "request" }] }]) {
    mock.attention = {};
    render(data);
    await vi.advanceTimersByTimeAsync(1);
    expect(render(data)).not.toBeNull();
    mock.attention = attention;
    expect(render(data)).toBeNull();
  }
});

it("rejects even an otherwise valid provider answer arriving past the deadline", async () => {
  let late!: (value: unknown) => void;
  rpc.mockImplementationOnce(() => new Promise(resolve => { late = resolve; }));
  const data = snapshot();
  render(data);
  await vi.advanceTimersByTimeAsync(12_001);
  late(empty);
  await vi.advanceTimersByTimeAsync(1);
  expect(render(data)).toBeNull();
});

it.each([
  { name: "Goal", setting: goalDisplay },
  { name: "Teams", setting: teamsDisplay },
  { name: "Kontor", setting: kontorDisplay },
  { name: "Plan", setting: planDisplay },
] as const)("saves Show $name independently on this device, including without a browser", ({ name, setting }) => {
  vi.stubGlobal("document", undefined);
  expect(setting).toMatchObject({ scope: "device", id: `show-${name.toLowerCase()}-chip` });
  expect(setting.schema.parse({})).toEqual({ show: name === "Plan" });
  const toggle = (state: unknown) => ChipSwitch({ colors: {} as never, name, state: state as never }).props;
  for (const show of [false, true]) {
    const state = { ...ready(false), values: { show } };
    const button = toggle(state);
    expect(button.accessibilityLabel).toBe(`Show ${name} chip`);
    expect(button.accessibilityState.checked).toBe(show);
    button.onPress();
    expect(state.save).toHaveBeenCalledExactlyOnceWith({ show: !show }, "rev");
  }
  for (const state of [{ status: "loading" }, { status: "error" }, { status: "invalid" }, { ...ready(false), saving: true }]) {
    expect(toggle(state).disabled).toBe(true);
  }
});

const mobile = () => ({ ...snapshot(), mobileCoverage: true });
const renderMobile = (s = mobile()) => mock.harness.render(() => MobileSubagentDisplay({ client, snapshot: s }));
const supported = { version: 1, lead: null, ids: [] };

it("shows the native switch only after a positive daemon probe", async () => {
  rpc.mockResolvedValue(supported);
  const display = () => mock.harness.render(() => MobileHideCard({ client, colors: {} as never }));
  expect(display().props.supported).toBe(false);
  await vi.advanceTimersByTimeAsync(1);
  expect(display().props.supported).toBe(true);
  expect(rpc).toHaveBeenCalledWith(teamDisplay, { action: "probe" });
});

it("includes covered manual sessions, rejects unknowns, duplicates and permissions and excludes real background work", () => {
  const other = { agentId: "b", title: "Research", state: "idle" as const };
  const data = { ...mobile(), ungrouped: [other], backgroundSessions: [{ ...other, agentId: "c" }] };
  expect(mobileMembers(data)).toEqual(["a", "b"]);
  expect(mobileMembers({ ...data, mobileCoverage: false })).toEqual([]);
  expect(mobileMembers({ ...data, ungrouped: [other, other] })).toEqual([]);
  expect(mobileMembers({ ...data, ungrouped: [{ ...other, state: "permission" }] })).toEqual([]);
  expect(mobileMembers({ ...data, ungrouped: [{ ...other, state: undefined }] })).toEqual([]);
});

it("renews projected children and releases on provider helpers, permission or unmount", async () => {
  const renew = { action: "renew", lead: "lead", serverId: "host", workspaceId: "desk", ids: ["a"] };
  const clear = { action: "clear", lead: "lead" };
  const show = async () => {
    rpc.mockResolvedValueOnce(supported).mockResolvedValueOnce(empty);
    renderMobile();
    await vi.advanceTimersByTimeAsync(1);
  };
  await show();
  expect(rpc).toHaveBeenLastCalledWith(teamDisplay, renew);
  mock.attention = { background: true };
  renderMobile();
  await vi.advanceTimersByTimeAsync(5000);
  expect(rpc).toHaveBeenLastCalledWith(teamDisplay, renew);
  rpc.mockResolvedValueOnce({ sessions: [{ id: "lead", empty: false, working: 0 }] });
  await vi.advanceTimersByTimeAsync(5000);
  expect(rpc).toHaveBeenLastCalledWith(teamDisplay, clear);
  await vi.advanceTimersByTimeAsync(5000);
  mock.attention = { attentionReason: "permission" };
  renderMobile();
  expect(rpc).toHaveBeenLastCalledWith(teamDisplay, clear);
  mock.attention = {};
  await show();
  mock.harness.unmount();
  expect(rpc).toHaveBeenLastCalledWith(teamDisplay, clear);
});

it("leaves unsupported devices alone and ignores a late probe after switching off", async () => {
  renderMobile();
  await vi.advanceTimersByTimeAsync(1);
  expect(rpc).toHaveBeenCalledTimes(1);
  let finish!: (v: unknown) => void;
  rpc.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
  await vi.advanceTimersByTimeAsync(5000);
  mock.settings = ready(false);
  renderMobile();
  finish(supported);
  await vi.advanceTimersByTimeAsync(1);
  expect(rpc).toHaveBeenCalledTimes(2);
});

it("keeps a covered chat hidden through a slow directory poll and repeated activity updates", async () => {
  rpc.mockImplementation(async (_, { action }) => {
    if (action === "probe") return supported;
    if (action === "renew") return { version: 0, lead: "lead", ids: ["a"] };
    return empty;
  });
  renderMobile();
  const count = (action: string) => rpc.mock.calls.filter(([, input]) => input.action === action).length;
  await vi.advanceTimersByTimeAsync(16_000);
  expect(count("renew")).toBe(4);
  mock.attention = { background: true };
  for (let i = 0; i < 10; i++) {
    renderMobile();
    await vi.advanceTimersByTimeAsync(500);
  }
  expect(count("renew")).toBe(5);
  expect(count("clear")).toBe(0);
  mock.settings = ready(false);
  renderMobile();
  await vi.advanceTimersByTimeAsync(15_000);
  expect(count("clear")).toBe(1);
  expect(count("renew")).toBe(5);
});

it("does not cancel an in-flight provider check on a fresh snapshot of the same roster", async () => {
  let finish!: (v: unknown) => void;
  rpc.mockResolvedValueOnce(supported).mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
  renderMobile();
  await vi.advanceTimersByTimeAsync(1000);
  renderMobile();
  await vi.advanceTimersByTimeAsync(1000);
  finish(empty);
  await vi.advanceTimersByTimeAsync(1);
  expect(rpc).toHaveBeenCalledTimes(3);
  expect(rpc).toHaveBeenLastCalledWith(teamDisplay, expect.objectContaining({ action: "renew" }));
});

it("validates device permutations and applies the saved order to mounted composers", () => {
  expect(chipOrder).toMatchObject({ scope: "device", id: "composer-chip-order" });
  expect(chipOrder.schema.parse({}).order).toEqual(["Teams", "Goal", "Plan", "Kontor"]);
  for (const order of [["Goal"], ["Plan", "Goal", "Teams", "Teams"], ["Foreign", "Teams", "Plan", "Goal"]]) {
    expect(chipOrder.schema.safeParse({ order }).success).toBe(false);
  }
  const remove = vi.fn();
  let display!: () => null;
  const names: string[] = [];
  const ordered = contributeChipOrder({
    addComposerPillItem(item: { Component: () => null }) { display = item.Component; return remove; },
    addComposerPill({ id }: { id: string }) {
      names.push(id);
      return { remove: () => names.splice(names.indexOf(id), 1), update: vi.fn() };
    },
  } as unknown as PluginClientContext);
  for (const name of ["Teams", "Plan", "Goal"] as const)
    ordered.forChip(name).addComposerPill({ id: name, workspaceId: "w", agentId: "a",
      button: { title: name, icon: "Home", behavior: { kind: "action", onPress: vi.fn() } } });
  mock.settings = { status: "ready", values: { order: ["Goal", "Plan", "Teams", "Kontor"], show: false } };
  mock.harness.render(display);
  expect(mock.readSetting).toHaveBeenCalledWith(chipOrder);
  expect(mock.readSetting).toHaveBeenCalledWith(planDisplay);
  expect(names).toEqual(["Goal", "Teams"]);
  ordered.stop();
  expect(remove).toHaveBeenCalledOnce();
});

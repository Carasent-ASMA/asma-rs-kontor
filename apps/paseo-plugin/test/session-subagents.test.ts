import type { PluginServerContext } from "@getpaseo/plugin/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { contributeSessionSubagents } from "../server/session-subagents";
import { openLocal } from "../server/capacity-host";
import { readSessionSubagents, type SessionSubagents, type SessionSubagentsInput } from "../shared/session-subagents";
import { joinInstallations, type Installation } from "../client/installations";
import { SUBAGENT_POLL_MS, SubagentReader } from "../client/session-subagents";
import { rowWork, subagentCandidates, subagentsDetail, workingSubagents } from "../client/session-work";
import type { DirectoryEntry } from "../client/session-directory";
import { sessionEntry } from "./session-fixtures";

vi.mock("../server/capacity-host", async (importOriginal) => ({ ...(await importOriginal<object>()), openLocal: vi.fn(() => null) }));
const app = vi.hoisted(() => ({ currentState: "active", listeners: new Set<(state: string) => void>() }));
vi.mock("react-native", () => ({ AppState: {
  get currentState() { return app.currentState; },
  addEventListener: (_event: string, listener: (state: string) => void) => { app.listeners.add(listener); return { remove: () => app.listeners.delete(listener) }; },
} }));

type Handler = (input: SessionSubagentsInput, context: unknown) => Promise<SessionSubagents>;
type Open = NonNullable<Parameters<typeof contributeSessionSubagents>[1]>;
function serve(open?: Open) {
  let handler!: Handler;
  contributeSessionSubagents({ handle: (contract: unknown, handle: Handler) => { expect(contract).toBe(readSessionSubagents); handler = handle; } } as unknown as PluginServerContext, open);
  return (input: SessionSubagentsInput) => handler(input, { paseo: { hosts: { list: async () => ({ self: { serverId: "host-a" } }) } } });
}
type List = (id: string, options?: { timeout?: number }) => Promise<{ subagents: { status: string; title?: string }[]; error: string | null }>;
const local = (listProviderSubagents: List, { serverId = "host-a", connect = async () => {} } = {}) =>
  ({ connect, getLastServerInfoMessage: () => ({ serverId }), listProviderSubagents, close: vi.fn(async () => {}) });
const statuses = (...values: string[]) => ({ subagents: values.map((status) => ({ status, title: "Private title" })), error: null });

describe("the subagent counts this server's own Kontor sends", () => {
  it("counts only the running ones, once per session, over one connection that it closes", async () => {
    const list = vi.fn<List>(async (id) => id === "s-1" ? statuses("running", "completed", "running", "failed", "canceled") : statuses("completed"));
    const client = local(list), open = vi.fn(() => client as never);
    const answer = await serve(open)({ hostId: "host-a", sessionIds: ["s-1", "s-2", "s-1"] });
    expect(answer).toEqual({ sessions: [{ id: "s-1", empty: false, working: 2 }, { id: "s-2", empty: false, working: 0 }] });
    expect(readSessionSubagents.output.parse(answer)).toEqual(answer);
    expect(JSON.stringify(answer)).not.toContain("Private title");
    expect(list).toHaveBeenCalledTimes(2);
    expect(open).toHaveBeenCalledTimes(1);
    expect(client.close).toHaveBeenCalledTimes(1);
  });

  it("distinguishes an empty provider list from finished helpers and old readers", async () => {
    const none = await serve(() => local(async () => statuses()) as never)({ hostId: "host-a", sessionIds: ["s"] });
    expect(none).toEqual({ sessions: [{ id: "s", working: 0, empty: true }] });
    expect(readSessionSubagents.output.parse({ sessions: [{ id: "s", working: 0 }] })!.sessions[0]!.empty).toBeUndefined();
  });

  it("leaves out a session whose read fails or reports an error, never 0", async () => {
    const list: List = async (id) => { if (id === "gone") throw new Error("Agent not found"); return id === "error" ? { subagents: [], error: "No history" } : statuses("running"); };
    expect(await serve(() => local(list) as never)({ hostId: "host-a", sessionIds: ["gone", "error", "ok"] })).toEqual({ sessions: [{ id: "ok", empty: false, working: 1 }] });
  });

  it("answers null for another server and without a connection of its own", async () => {
    const list = vi.fn<List>(async () => statuses("running")), input = { hostId: "host-a", sessionIds: ["s-1"] };
    const open = vi.fn(() => local(list) as never);
    expect(await serve(open)({ ...input, hostId: "host-b" })).toBeNull();
    expect(open).not.toHaveBeenCalled();
    expect(await serve(() => null)(input)).toBeNull();
    expect(await serve(() => local(list, { connect: async () => { throw new Error("refused"); } }) as never)(input)).toBeNull();
    expect(await serve(() => local(list, { serverId: "host-b" }) as never)(input)).toBeNull();
    vi.mocked(openLocal).mockImplementationOnce(() => { throw new Error("Cannot find module"); });
    expect(await serve()(input)).toBeNull();
    expect(list).not.toHaveBeenCalled();
  });

  it("reads at most 8 sessions at a time and gives each a limit, so 50 slow ones still end before the call's own limit", async () => {
    let now = 0, most = 0;
    const waits: number[] = [];
    const list: List = async (_id, options) => { waits.push(options!.timeout!); most = Math.max(most, ++now); await new Promise((resolve) => setImmediate(resolve)); now--; return statuses("running"); };
    const answer = await serve(() => local(list) as never)({ hostId: "host-a", sessionIds: Array.from({ length: 50 }, (_, index) => `s-${index}`) });
    expect(answer!.sessions).toHaveLength(50);
    expect(most).toBe(8);
    expect(Math.ceil(50 / most) * Math.max(...waits)).toBeLessThan(25_000);
  });

  it("reports a read that did not finish", async () => {
    vi.useFakeTimers();
    try {
      const late = expect(serve(() => local(() => new Promise(() => {})) as never)({ hostId: "host-a", sessionIds: ["s-1"] })).rejects.toThrow("did not report these sessions' subagents in time");
      await vi.advanceTimersByTimeAsync(25_000);
      await late;
    } finally { vi.useRealTimers(); }
  });

  it("takes 1 to 50 sessions a call", () => {
    const ask = (count: number) => readSessionSubagents.input.safeParse({ hostId: "host-a", sessionIds: Array.from({ length: count }, (_, index) => `s-${index}`) }).success;
    expect([0, 1, 50, 51].map(ask)).toEqual([false, true, true, false]);
  });
});

describe("the reader the surfaces of one server share", () => {
  const leave: (() => void)[] = [];
  type Read = (input: SessionSubagentsInput) => Promise<SessionSubagents>;
  const join = (hostId: string, readSubagents?: Read) => { leave.push(joinInstallations(hostId, { show() {}, hide() {}, open() {}, ...(readSubagents ? { readSubagents } : {}) } as Installation)); };
  const every = (working: number): Read => async ({ sessionIds }) => ({ sessions: sessionIds.map((id) => ({ id, working })) });
  const flush = () => vi.advanceTimersByTimeAsync(0);
  const appState = (state: string) => { app.currentState = state; [...app.listeners].forEach((listener) => listener(state)); };
  beforeEach(() => { vi.useFakeTimers(); app.currentState = "active"; });
  afterEach(() => { vi.useRealTimers(); app.listeners.clear(); leave.splice(0).forEach((stop) => stop()); });

  it("reads once for two surfaces, then again 5 s after each answer, and tells them only when a count changes", async () => {
    let working = 1;
    const read = vi.fn<Read>((input) => every(working)(input)), reader = new SubagentReader("host-a"), told = vi.fn();
    join("host-a", read); reader.subscribe(told);
    reader.watch("screen" as never, { ids: ["b", "a"], live: true });
    reader.watch("sidebar" as never, { ids: ["a", "b"], live: true });
    await flush();
    expect(read).toHaveBeenCalledExactlyOnceWith({ hostId: "host-a", sessionIds: ["a", "b"] });
    expect(reader.get()).toEqual(new Map([["a", 1], ["b", 1]]));
    expect(told).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(SUBAGENT_POLL_MS - 1);
    expect(read).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(read).toHaveBeenCalledTimes(2);
    expect(told).toHaveBeenCalledTimes(1);
    working = 0;
    await vi.advanceTimersByTimeAsync(SUBAGENT_POLL_MS);
    expect(told).toHaveBeenCalledTimes(2);
    expect(reader.get().get("a")).toBe(0);
  });

  it("reads a changed set at once but never beside a read under way", async () => {
    const answers: (() => void)[] = [];
    const read = vi.fn<Read>((input) => new Promise((resolve) => { answers.push(() => void every(1)(input).then(resolve)); }));
    const reader = new SubagentReader("host-a"), surface = {};
    join("host-a", read);
    reader.watch(surface, { ids: ["a"], live: true });
    reader.watch(surface, { ids: ["a", "b"], live: true });
    await vi.advanceTimersByTimeAsync(3 * SUBAGENT_POLL_MS);
    expect(read).toHaveBeenCalledTimes(1);
    answers[0]!(); await flush();
    expect(read).toHaveBeenCalledTimes(2);
    expect(read.mock.lastCall![0].sessionIds).toEqual(["a", "b"]);
    // A surface that leaves and comes back meanwhile starts no second read either.
    reader.watch(surface, null); reader.watch(surface, { ids: ["a"], live: true });
    await vi.advanceTimersByTimeAsync(SUBAGENT_POLL_MS);
    expect(read).toHaveBeenCalledTimes(2);
  });

  it("reads nothing without a session to ask about, without a live list, after the last surface is gone and in the background", async () => {
    const read = vi.fn<Read>(every(1)), reader = new SubagentReader("host-a"), surface = {};
    join("host-a", read);
    const quiet = async () => { read.mockClear(); await vi.advanceTimersByTimeAsync(3 * SUBAGENT_POLL_MS); expect(read).not.toHaveBeenCalled(); };
    reader.watch(surface, { ids: [], live: true }); await quiet();
    reader.watch(surface, { ids: ["a"], live: true }); await flush();
    expect(read).toHaveBeenCalledTimes(1);
    // A list that is no longer live keeps the last count, as it keeps its rows.
    reader.watch(surface, { ids: ["a"], live: false }); await quiet();
    expect(reader.get().get("a")).toBe(1);
    reader.watch(surface, { ids: ["a"], live: true }); await flush();
    expect(read).toHaveBeenCalledTimes(1);
    appState("background"); await quiet();
    appState("active"); await flush();
    expect(read).toHaveBeenCalledTimes(1);
    reader.watch(surface, null); await quiet();
    expect(reader.get().size).toBe(0);
    expect(app.listeners.size).toBe(0);
  });

  it("asks that server's own Kontor only, and shows no count for one from before the call", async () => {
    const other = vi.fn<Read>(every(1)), reader = new SubagentReader("host-old"), surface = {};
    join("host-a", other); join("host-old");
    reader.watch(surface, { ids: ["a"], live: true });
    await vi.advanceTimersByTimeAsync(3 * SUBAGENT_POLL_MS);
    expect(other).not.toHaveBeenCalled();
    expect(reader.get().size).toBe(0);
  });

  it("makes a count unknown when a read fails or leaves the session out, and tries again", async () => {
    const read = vi.fn<Read>(every(2)), reader = new SubagentReader("host-a");
    join("host-a", read);
    reader.watch({}, { ids: ["a"], live: true }); await flush();
    for (const failure of [async () => { throw new Error("lost"); }, async () => null, async () => ({ sessions: [] })] as Read[]) {
      read.mockImplementationOnce(failure);
      await vi.advanceTimersByTimeAsync(SUBAGENT_POLL_MS);
      expect(reader.get().has("a")).toBe(false);
      await vi.advanceTimersByTimeAsync(SUBAGENT_POLL_MS);
      expect(reader.get().get("a")).toBe(2);
    }
  });

  it("asks about more than 50 sessions in calls that follow each other", async () => {
    let now = 0, most = 0;
    const read = vi.fn<Read>(async (input) => { most = Math.max(most, ++now); await Promise.resolve(); now--; return every(1)(input); });
    const reader = new SubagentReader("host-a");
    join("host-a", read);
    reader.watch({}, { ids: Array.from({ length: 120 }, (_, index) => `s-${index}`), live: true }); await flush();
    expect(read.mock.calls.map(([input]) => input.sessionIds.length)).toEqual([50, 50, 20]);
    expect(most).toBe(1);
    expect(reader.get().size).toBe(120);
  });
});

describe("the words for a session's working subagents", () => {
  const child = (id: string, parentAgentId: string, overrides: Parameters<typeof sessionEntry>[1] = {}): DirectoryEntry => ({ ...sessionEntry(id, overrides), parentAgentId });

  it("asks about running and idle sessions only, never a closed or archived one", () => {
    expect(subagentCandidates([...(["running", "idle", "closed", "error", "initializing"] as const).map((status) => sessionEntry(status, { status })),
      sessionEntry("archived", { status: "running", archivedAt: "2026-10-18T10:00:00.000Z" })])).toEqual(["running", "idle"]);
  });

  it("adds the child sessions that run now to what the provider reports", () => {
    const entries = [sessionEntry("p"), child("c-1", "p", { status: "running" }), child("c-2", "p", { backgroundWork: { count: 1 } }), child("c-3", "p"),
      child("c-4", "p", { status: "running", archivedAt: "2026-10-18T10:00:00.000Z" }), child("c-5", "closed", { status: "running" })];
    expect(workingSubagents(entries, new Map([["p", 1], ["c-3", 0]]))).toEqual(new Map([["p", 3], ["c-3", 0], ["closed", 1]]));
  });

  it("gives an archived session none, though a child of it still runs or an older answer counted it", () => {
    const archivedAt = "2026-10-18T10:00:00.000Z";
    const entries = [sessionEntry("a", { archivedAt }), child("c-1", "a", { status: "running" }), sessionEntry("b", { archivedAt }), sessionEntry("p")];
    expect(workingSubagents(entries, new Map([["b", 2], ["p", 1]]))).toEqual(new Map([["p", 1]]));
  });

  it("puts the subagents first, where a narrow row does not cut them, and mentions working ones only", () => {
    const work = (working: number | undefined, backgroundWork?: DirectoryEntry["backgroundWork"]) => rowWork(sessionEntry("a", { backgroundWork }), working);
    expect(work(1)).toEqual({ label: "1 subagent", spoken: "1 subagent working", running: true });
    expect(work(2, { count: 1 })).toEqual({ label: "2 subagents · 1 background task", spoken: "2 subagents working · 1 background task", running: true });
    expect(work(0, { count: 2, runningCount: 1 })).toEqual({ label: "2 background tasks · 1 running", spoken: "2 background tasks · 1 running", running: true });
    expect(work(0, { count: 1, runningCount: 0 })).toEqual({ label: "1 background task · waiting", spoken: "1 background task · waiting", running: false });
    expect(work(1, { count: 1, runningCount: 0 })).toEqual({ label: "1 subagent · 1 background task · waiting", spoken: "1 subagent working · 1 background task · waiting", running: true });
    for (const nothing of [0, undefined]) expect(work(nothing, { count: 0 })).toEqual({ label: null, spoken: null, running: false });
  });

  it("tells none from not reported in Details", () => {
    expect([undefined, 0, 1, 2].map(subagentsDetail)).toEqual(["Not reported", "None working", "1 working", "2 working"]);
  });
});

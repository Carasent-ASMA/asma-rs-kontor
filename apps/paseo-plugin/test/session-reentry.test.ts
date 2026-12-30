import type { PaseoAgentListOptions, PaseoAgentListResult, PaseoAgentUpdate } from "@getpaseo/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

// Returning to Kontor remounts the screen while the plugin runtime lives on; these tests remount the hooks over fake hosts.
const react = vi.hoisted(() => ({
  slots: [] as Array<{ value?: unknown; deps?: unknown[]; cleanup?: (() => void) | void }>, cursor: 0, queue: [] as Array<() => void>,
  hosts: new Map<string, unknown>(), dispositions: undefined as unknown as ReturnType<typeof vi.fn>,
}));
vi.mock("react", () => {
  const slot = () => react.slots[react.cursor] ?? (react.slots[react.cursor] = {});
  return {
    useState: (initial: unknown) => { const s = slot(); react.cursor++; if (!("value" in s)) s.value = typeof initial === "function" ? initial() : initial;
      return [s.value, (next: unknown) => { s.value = typeof next === "function" ? next(s.value) : next; }]; },
    useRef: (initial: unknown) => { const s = slot(); react.cursor++; return s.value ?? (s.value = { current: initial }); },
    useMemo: (fn: () => unknown) => fn(), useCallback: (fn: unknown) => fn,
    useEffect: (fn: () => (() => void) | void, deps: unknown[]) => { const s = slot(); react.cursor++;
      if (s.deps && deps.every((d, i) => Object.is(d, s.deps![i]))) return; s.deps = deps; react.queue.push(() => { s.cleanup?.(); s.cleanup = fn(); }); },
  };
});
vi.mock("@getpaseo/plugin/client", () => ({
  getPaseoClient: (hostId: string) => react.hosts.get(hostId),
  useRpc: (rpc: { name: string }) => rpc.name === "sessions.lifecycle-dispositions" ? react.dispositions : async () => ({}),
}));
import { bindHostDirectory, disposeRetainedDirectories, startHostDirectory, useSessionDirectory, type HostStatus } from "../client/use-session-directory";
import { useSessionAvailability } from "../client/use-session-availability";
import { forgetWorkspaceDirectories, useWorkspaceDirectory } from "../client/use-workspace-directory";
import type { AgentDirectoryPage, DirectoryState } from "../client/session-directory";
import { sessionEntry } from "./session-fixtures";
import { startSwitchCounts } from "../client/session-state-shortcuts";
import { joinInstallations } from "../client/installations";
import { sessionPageEntry } from "../server/session-page";
import type { SessionPageInput } from "../shared/session-page";

type Observer = {
  snapshot: (snapshot: unknown) => void;
  update: (message: { type: "agent_update"; payload: PaseoAgentUpdate }) => void;
  error?: (error: unknown) => void;
};

function agent(id: string, archivedAt: string | null = null, title = `Session ${id}`): AgentDirectoryPage {
  return { agent: { id, title, status: "idle", provider: "fixture", cwd: "/fixture", workspaceId: null, model: null, labels: {},
    createdAt: "2026-10-22T09:00:00.000Z", updatedAt: "2026-10-22T10:00:00.000Z", archivedAt, pendingPermissions: [],
    requiresAttention: false, attentionReason: null, attentionTimestamp: null }, project: null } as unknown as AgentDirectoryPage;
}
const sessions = (count: number) => Array.from({ length: count }, (_, index) => agent(`s-${index}`));

/** A fictional host: offset cursors over `rows`, one owned subscription per subscribe call. */
function fakeHost(hostId: string, rows: AgentDirectoryPage[]) {
  const host = {
    rows, calls: [] as PaseoAgentListOptions[], observers: [] as Observer[], released: 0, gate: null as Promise<void> | null, gateFrom: 0, subscribeGate: null as Promise<void> | null,
    workspaces: vi.fn(async () => ({ entries: [{ id: `${hostId}-wks` }], pageInfo: { hasMore: false, nextCursor: null, prevCursor: null } })),
    projects: vi.fn(async () => ({ projects: [{ projectId: `${hostId}-prj` }] })),
    get subscribes() { return host.calls.filter((call) => call.subscribe); },
    get walks() { return host.calls.filter((call) => !call.subscribe); },
    holdWalk(from = 0) { host.gateFrom = from; let release!: () => void; host.gate = new Promise((resolve) => { release = resolve; }); return () => { host.gate = null; release(); }; },
    holdSubscribe() { let release!: () => void; host.subscribeGate = new Promise((resolve) => { release = resolve; }); return () => { host.subscribeGate = null; release(); }; },
  };
  const list = async (options: PaseoAgentListOptions = {}) => {
    host.calls.push(options);
    const visible = host.rows.filter((row) => options.filter?.includeArchived || row.agent.archivedAt === null);
    const start = Number(options.page?.cursor ?? 0), end = start + (options.page?.limit ?? 200);
    const result = { requestId: "fixture", entries: visible.slice(start, end),
      pageInfo: { hasMore: end < visible.length, nextCursor: end < visible.length ? String(end) : null, prevCursor: null } };
    if (!options.subscribe) { if (host.gate && start >= host.gateFrom) await host.gate; return result; }
    if (host.subscribeGate) await host.subscribeGate;
    const snapshot = { ...result, subscriptionId: `sub-${host.calls.length}` } as PaseoAgentListResult & { subscriptionId: string };
    return { ...snapshot, subscription: {
      subscriptionId: snapshot.subscriptionId, ready: Promise.resolve(snapshot),
      subscribe: (observer: Observer) => { host.observers.push(observer); observer.snapshot(snapshot); return () => undefined; },
      release: async () => { host.released += 1; },
    } };
  };
  react.hosts.set(hostId, { agents: { list }, workspaces: { list: host.workspaces }, projects: { list: host.projects } });
  return host;
}

type Deferred<T> = {
  readonly promise: Promise<T>;
  readonly resolve: (value: T) => void;
  readonly reject: (error: Error) => void;
};

function deferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void;
  let reject!: (error: Error) => void;
  const promise = new Promise<T>((settle, fail) => {
    resolve = settle;
    reject = fail;
  });
  return { promise, resolve, reject };
}

type OwnerSubscriptionResult = PaseoAgentListResult & {
  subscriptionId: string;
  subscription: {
    subscriptionId: string;
    ready: Promise<PaseoAgentListResult>;
    subscribe: (observer: Observer) => () => void;
    release: () => Promise<void>;
  };
};

function ownerFixture() {
  const subscriptions: Deferred<OwnerSubscriptionResult>[] = [];
  const reads: Deferred<PaseoAgentListResult>[] = [];
  let state: DirectoryState | null = null;
  const list = (options: PaseoAgentListOptions = {}) => {
    if (options.subscribe) {
      const gate = deferred<OwnerSubscriptionResult>();
      subscriptions.push(gate);
      return gate.promise;
    }
    const gate = deferred<PaseoAgentListResult>();
    reads.push(gate);
    return gate.promise;
  };
  react.hosts.set("host-a", { agents: { list } });
  const stop = bindHostDirectory((next) => {
    state = next;
  });
  return {
    subscriptions,
    reads,
    state: () => state,
    stop,
    activate(index: number) {
      const snapshot = {
        requestId: "fixture",
        entries: [agent("a")],
        pageInfo: { hasMore: false, nextCursor: null, prevCursor: null },
        subscriptionId: `sub-${index + 1}`,
      };
      subscriptions[index]!.resolve({
        ...snapshot,
        subscription: {
          subscriptionId: snapshot.subscriptionId,
          ready: Promise.resolve(snapshot),
          subscribe: (observer: Observer) => {
            observer.snapshot(snapshot);
            return () => undefined;
          },
          release: async () => undefined,
        },
      });
    },
  };
}

function render<T>(draw: () => T): T { react.cursor = 0; const value = draw(); for (const run of react.queue.splice(0)) run(); return value; }
function unmount() { for (const s of react.slots) s.cleanup?.(); react.slots = []; react.queue = []; }
async function settle() { for (let n = 0; n < 50; n++) await Promise.resolve(); }
function kontor(hostId = "host-a", hostStatus: HostStatus = "online", includeArchived = false) {
  return render(() => useSessionDirectory({ hostId, hostStatus, includeArchived }));
}

/** One mount with hooks of its own, so several can share the host's directory. */
function mount(includeArchived?: boolean, hostStatus: HostStatus = "online") {
  const own: typeof react.slots = [], input = { includeArchived, hostStatus };
  const draw = (patch: Partial<typeof input> = {}) => {
    Object.assign(input, patch);
    const outer = react.slots; react.slots = own;
    try { return render(() => useSessionDirectory({ hostId: "host-a", ...input })).state; } finally { react.slots = outer; }
  };
  draw();
  return { draw, unmount: () => { for (const s of own) s.cleanup?.(); own.length = 0; } };
}

beforeEach(async () => {
  unmount(); react.hosts.clear(); react.dispositions = vi.fn(async () => ({}));
  await disposeRetainedDirectories(); forgetWorkspaceDirectories();
});
afterEach(() => { unmount(); vi.useRealTimers(); });

describe("views that ask for different archive scopes on one directory", () => {
  const rows = () => [agent("open"), agent("gone", "2026-10-18T11:00:00.000Z")];
  const ids = (state: DirectoryState) => state.entries.map((entry) => entry.id).sort();
  const archiveReads = (host: ReturnType<typeof fakeHost>) => host.calls.filter((call) => call.filter?.includeArchived).length;

  it.each(["ordinary first", "archived first"])("keeps both scopes, %s, until the last ask is gone", async (order) => {
    const host = fakeHost("host-a", rows());
    const views = order === "ordinary first" ? [mount(false), mount(true)] as const : [mount(true), mount(false)] as const;
    const [ordinary, archived] = order === "ordinary first" ? views : [views[1], views[0]];
    // The composer reads the shared directory as it is.
    const composer = mount();
    await settle();
    expect(archived.draw()).toMatchObject({ includeArchived: true, inventoryComplete: true });
    expect(ids(archived.draw())).toEqual(["gone", "open"]);
    expect(ordinary.draw()).toMatchObject({ includeArchived: false, inventoryComplete: true });
    expect(ids(ordinary.draw())).toEqual(["open"]);
    expect(ids(composer.draw())).toEqual(["gone", "open"]);

    // Closing the ordinary view, or opening it again, takes nothing from the one that asks.
    ordinary.unmount(); await settle();
    expect(ids(archived.draw())).toEqual(["gone", "open"]);
    const again = mount(false); await settle();
    expect(ids(archived.draw())).toEqual(["gone", "open"]);
    expect(ids(again.draw())).toEqual(["open"]);

    // A second ask holds the scope after the first is gone; the last one returns the directory to ordinary sessions.
    const second = mount(true); await settle();
    archived.unmount(); await settle();
    expect(ids(second.draw())).toEqual(["gone", "open"]);
    second.draw({ includeArchived: false }); await settle();
    expect(composer.draw().includeArchived).toBe(false);
    expect(ids(composer.draw())).toEqual(["open"]);
    expect(composer.draw()).toMatchObject({ live: true, inventoryComplete: true });
    const reads = archiveReads(host);
    // The archive just read is kept, so choosing it again asks the host for nothing.
    second.draw({ includeArchived: true }); await settle();
    expect(ids(second.draw())).toEqual(["gone", "open"]);
    expect(archiveReads(host)).toBe(reads);
    for (const view of [second, again, composer]) view.unmount();
  });

  it("never reads the archive before a view asks for it", async () => {
    const host = fakeHost("host-a", rows());
    startHostDirectory("host-a");
    const view = mount(false), composer = mount(); await settle();
    expect(archiveReads(host)).toBe(0);
    view.draw({ includeArchived: true }); await settle();
    expect(archiveReads(host)).toBeGreaterThan(0);
    expect(ids(view.draw())).toEqual(["gone", "open"]);
    view.unmount(); composer.unmount();
  });

  it("keeps the last rows while the host is away, and applies the scope as it returns", async () => {
    fakeHost("host-a", rows());
    const view = mount(false); await settle();
    view.draw({ hostStatus: "offline" }); await settle();
    view.draw({ includeArchived: true }); await settle();
    // Not covered yet, and nothing lost: the view says so instead of claiming an empty archive.
    expect(view.draw()).toMatchObject({ includeArchived: false });
    expect(ids(view.draw())).toEqual(["open"]);
    view.draw({ hostStatus: "online" }); await settle();
    expect(view.draw()).toMatchObject({ includeArchived: true, inventoryComplete: true });
    expect(ids(view.draw())).toEqual(["gone", "open"]);
    view.draw({ hostStatus: "offline" }); await settle();
    view.draw({ includeArchived: false }); await settle();
    expect(ids(view.draw())).toEqual(["open"]);
    view.draw({ hostStatus: "online" }); await settle();
    expect(view.draw()).toMatchObject({ includeArchived: false, live: true, inventoryComplete: true });
    view.unmount();
  });
});

describe("returning to Kontor reuses the host's live session directory", () => {
  it("derives repeated composer state counts from the retained snapshot with zero extra inventory requests or subscriptions", async () => {
    const host = fakeHost("host-a", sessions(450));
    kontor(); await settle();
    const before = host.calls.length, subscriptions = host.subscribes.length;
    for (let render = 0; render < 8; render++) {
      const snapshot = kontor().state;
      const counts = startSwitchCounts(snapshot, "Live");
      expect(counts.running.text).toBe("0");
      expect(counts.needs_input.text).toBe("0");
      expect(counts.error.text).toBe("0");
    }
    expect(host.calls).toHaveLength(before);
    expect(host.subscribes).toHaveLength(subscriptions);
  });

  it("reconciles once on first entry after a provisional page, then returns to live rows without a read", async () => {
    const host = fakeHost("host-a", sessions(450));
    kontor(); await settle();
    expect(kontor().state).toMatchObject({ status: "ready", live: true, inventoryComplete: true });
    expect(kontor().state.entries).toHaveLength(450);
    expect(host.subscribes.map((call) => call.page)).toEqual([{ limit: 1 }]);
    expect(host.walks.map((call) => call.page)).toEqual([
      { limit: 200 },
      { limit: 200 },
      { limit: 200, cursor: "200" },
      { limit: 200, cursor: "400" },
    ]);

    unmount();
    const first = kontor();
    expect(first.state).toMatchObject({ status: "ready", live: true, inventoryComplete: true });
    expect(first.state.entries).toHaveLength(450);
    await settle();
    expect(host.calls).toHaveLength(5);
    expect(host.released).toBe(0);
  });

  it("reuses the directory a host contribution already started without another reconnect", async () => {
    const host = fakeHost("host-a", sessions(450));

    startHostDirectory("host-a");
    await settle();
    kontor();
    await settle();

    expect(kontor().state).toMatchObject({
      status: "ready",
      live: true,
      inventoryComplete: true,
    });
    expect(kontor().state.entries).toHaveLength(450);
    expect(host.subscribes).toHaveLength(1);
    expect(host.walks).toHaveLength(4);
  });

  it("joins a pending subscription after provisional rows are ready", async () => {
    const host = fakeHost("host-a", sessions(450));
    const release = host.holdSubscribe();
    let latest: DirectoryState | null = null;
    const unbind = bindHostDirectory((state) => {
      latest = state;
    });

    startHostDirectory("host-a");
    await settle();
    expect(latest).toMatchObject({
      status: "ready",
      live: false,
      inventoryComplete: false,
    });
    expect(host.subscribes).toHaveLength(1);
    expect(host.walks).toHaveLength(3);

    startHostDirectory("host-a");
    await settle();
    expect(host.subscribes).toHaveLength(1);
    expect(host.walks).toHaveLength(3);

    release();
    await settle();
    expect(latest).toMatchObject({
      status: "ready",
      live: true,
      inventoryComplete: true,
    });
    expect(host.subscribes).toHaveLength(1);
    unbind();
  });

  it("starts a fresh connection when a retained subscription rejects after provisional rows are ready", async () => {
    const host = ownerFixture();
    startHostDirectory("host-a");
    await settle();
    host.reads[0]!.resolve({
      requestId: "fixture",
      entries: [agent("a")],
      pageInfo: { hasMore: false, nextCursor: null, prevCursor: null },
    });
    await settle();
    host.subscriptions[0]!.reject(new Error("subscription timeout"));
    await settle();
    expect(host.state()).toMatchObject({
      status: "ready",
      live: false,
      inventoryComplete: false,
    });

    startHostDirectory("host-a");
    await settle();
    expect(host.subscriptions).toHaveLength(2);
    expect(host.reads).toHaveLength(2);
    host.stop();
  });

  it("starts a fresh connection when activation reconciliation fails", async () => {
    const host = ownerFixture();
    startHostDirectory("host-a");
    await settle();
    host.reads[0]!.resolve({
      requestId: "fixture",
      entries: [agent("a")],
      pageInfo: { hasMore: false, nextCursor: null, prevCursor: null },
    });
    await settle();
    host.activate(0);
    await settle();
    host.reads[1]!.reject(new Error("reconcile failure"));
    await settle();
    expect(host.state()).toMatchObject({
      status: "stale",
      live: false,
      inventoryComplete: false,
    });

    startHostDirectory("host-a");
    await settle();
    expect(host.subscriptions).toHaveLength(2);
    expect(host.reads).toHaveLength(3);
    host.stop();
  });

  it("joins an in-flight sidebar reconnect without a second subscription", async () => {
    const host = fakeHost("host-a", sessions(3));
    kontor();
    await settle();
    expect(host.subscribes).toHaveLength(1);
    expect(host.walks).toHaveLength(2);
    unmount();

    startHostDirectory("host-a", "offline");
    startHostDirectory("host-a", "online");
    kontor();
    await settle();

    expect(kontor().state).toMatchObject({ status: "ready", live: true });
    expect(host.subscribes).toHaveLength(2);
    expect(host.walks).toHaveLength(4);
  });

  it("renders the walk's first page as an incomplete read while the remaining pages load", async () => {
    const host = fakeHost("host-a", sessions(450));
    const release = host.holdWalk(200);

    kontor();
    await settle();
    const provisional = kontor();
    expect(provisional.state).toMatchObject({
      status: "loading",
      live: false,
      pages: 0,
      lastUpdatedAt: null,
      inventoryComplete: false,
    });
    expect(provisional.state.entries).toHaveLength(200);
    expect(host.subscribes.map((call) => call.page)).toEqual([{ limit: 1 }]);

    release();
    await settle();
    expect(kontor().state).toMatchObject({ status: "ready", live: true, inventoryComplete: true });
    expect(kontor().state.entries).toHaveLength(450);
    expect(host.subscribes).toHaveLength(1);
  });

  it("reads every page through this server's own Kontor and only the live updates from Paseo", async () => {
    const host = fakeHost("host-a", sessions(450));
    const read = vi.fn(async ({ limit, cursor }: SessionPageInput) => {
      const start = Number(cursor ?? 0), end = start + limit, more = end < host.rows.length;
      return { entries: host.rows.slice(start, end).map(sessionPageEntry), pageInfo: { hasMore: more, nextCursor: more ? String(end) : null } };
    });
    const leave = joinInstallations("host-a", { show() {}, hide() {}, open() {}, readPage: read });
    try {
      kontor(); await settle();
      expect(kontor().state).toMatchObject({ status: "ready", live: true, inventoryComplete: true });
      expect(kontor().state.entries).toHaveLength(450);
      expect(read).toHaveBeenLastCalledWith({ hostId: "host-a", includeArchived: false, limit: 200, cursor: "400" });
      expect(host.walks).toEqual([]);
      expect(host.subscribes.map((call) => call.page)).toEqual([{ limit: 1 }]);
      host.observers.at(-1)!.update({ type: "agent_update", payload: { kind: "upsert", ...agent("s-1", null, "Renamed live") } as PaseoAgentUpdate });
      expect(kontor().state.entries.find((entry) => entry.id === "s-1")?.title).toBe("Renamed live");
    } finally { leave(); }
  });

  it("shows native updates that arrived while Kontor was closed", async () => {
    const host = fakeHost("host-a", sessions(3));
    kontor(); await settle(); unmount();
    host.observers.at(-1)!.update({ type: "agent_update", payload: { kind: "upsert", ...agent("s-1", null, "Renamed while away") } as PaseoAgentUpdate });
    host.observers.at(-1)!.update({ type: "agent_update", payload: { kind: "remove", agentId: "s-2" } as PaseoAgentUpdate });
    const first = kontor();
    expect(first.state.entries.map((entry) => entry.title).sort()).toEqual(["Renamed while away", "Session s-0"]);
    expect(first.state.live).toBe(true);
    expect(host.calls).toHaveLength(3);
  });

  it("lets a first walk still in flight finish for the reopened screen instead of restarting it", async () => {
    const host = fakeHost("host-a", sessions(450));
    const release = host.holdWalk();
    kontor(); await settle();
    expect(kontor().state.status).toBe("loading");
    unmount();
    expect(kontor().state.status).toBe("loading");
    release(); await settle();
    expect(kontor().state).toMatchObject({ status: "ready", live: true });
    expect(host.subscribes).toHaveLength(1);
    expect(host.walks).toHaveLength(4);
  });

  it("keeps the last rows visibly stale and walks again on return when live updates had stopped", async () => {
    const host = fakeHost("host-a", sessions(3));
    kontor(); await settle(); unmount();
    host.observers.at(-1)!.error!(new Error("stream closed"));
    const first = kontor();
    expect(first.state).toMatchObject({ live: false, staleReason: expect.any(String) });
    expect(first.state.entries).toHaveLength(3);
    await settle();
    expect(kontor().state).toMatchObject({ status: "ready", live: true });
    expect(host.subscribes).toHaveLength(2);
    expect(host.walks).toHaveLength(4);
  });

  it("reconciles a host reconnect that happened while Kontor was closed", async () => {
    const host = fakeHost("host-a", sessions(3));
    kontor(); await settle(); unmount();
    host.rows = host.rows.slice(1);
    host.observers.at(-1)!.snapshot({});
    await settle();
    const first = kontor();
    expect(first.state).toMatchObject({ status: "ready", live: true });
    expect(first.state.entries.map((entry) => entry.id).sort()).toEqual(["s-1", "s-2"]);
    await settle();
    expect(host.walks).toHaveLength(3);
  });

  it("walks again on return after the host went offline", async () => {
    const host = fakeHost("host-a", sessions(3));
    kontor(); await settle(); kontor("host-a", "offline");
    expect(kontor("host-a", "offline").state).toMatchObject({ status: "stale", live: false });
    expect(host.released).toBe(1);
    unmount();
    kontor(); await settle();
    expect(kontor().state).toMatchObject({ status: "ready", live: true });
    expect(host.subscribes).toHaveLength(2);
  });

  it("never shows one host's sessions for another host", async () => {
    const a = fakeHost("host-a", sessions(3)), b = fakeHost("host-b", [agent("b-only")]);
    kontor("host-a"); await settle(); unmount();
    expect(kontor("host-b").state.entries).toEqual([]);
    await settle();
    expect(kontor("host-b").state.entries.map((entry) => entry.id)).toEqual(["b-only"]);
    expect(a.calls).toHaveLength(3);
    expect(b.calls).toHaveLength(3);
  });

  it("reconciles once with archived sessions when the returning scope includes them", async () => {
    const host = fakeHost("host-a", [agent("live"), agent("archived", "2026-10-21T00:00:00.000Z")]);
    kontor(); await settle(); unmount();
    kontor("host-a", "online", true); await settle();
    expect(kontor("host-a", "online", true).state.entries.map((entry) => entry.id).sort()).toEqual(["archived", "live"]);
    expect(host.subscribes.map((call) => call.filter)).toEqual([{ includeArchived: false }, { includeArchived: true }]);
    expect(host.walks).toHaveLength(4);
  });

  it("narrows a retained archive-inclusive directory back without a reconnect", async () => {
    const host = fakeHost("host-a", [agent("live"), agent("archived", "2026-10-21T00:00:00.000Z")]);
    kontor("host-a", "online", true); await settle();
    expect(kontor("host-a", "online", true).state).toMatchObject({ includeArchived: true, status: "ready", live: true, inventoryComplete: true });
    const subscribes = host.subscribes.length, walks = host.walks.length;
    kontor("host-a", "online", false); await settle();
    const state = kontor("host-a", "online", false).state;
    expect(state).toMatchObject({ includeArchived: false, status: "ready", live: true, inventoryComplete: true });
    expect(state.entries.map((entry) => entry.id)).toEqual(["live"]);
    expect(host.subscribes).toHaveLength(subscribes);
    expect(host.walks).toHaveLength(walks);
    expect(host.released).toBe(0);
  });

  it("re-widens from the retained archived rows without another walk or subscription", async () => {
    const host = fakeHost("host-a", [agent("live"), agent("archived", "2026-10-21T00:00:00.000Z")]);
    kontor("host-a", "online", true); await settle();
    expect(kontor("host-a", "online", true).state.entries.map((entry) => entry.id).sort()).toEqual(["archived", "live"]);
    const calls = host.calls.length;
    kontor("host-a", "online", false); await settle();
    expect(kontor("host-a", "online", false).state).toMatchObject({ includeArchived: false, status: "ready", live: true, inventoryComplete: true });
    expect(host.calls).toHaveLength(calls);
    host.observers.at(-1)!.update({ type: "agent_update", payload: { kind: "upsert", ...agent("archived", "2026-10-21T00:00:00.000Z", "Renamed archive") } as PaseoAgentUpdate });
    kontor("host-a", "online", true); await settle();
    const widened = kontor("host-a", "online", true);
    expect(widened.state).toMatchObject({ includeArchived: true, status: "ready", live: true, inventoryComplete: true, staleReason: null });
    expect(widened.state.entries.map((entry) => entry.id).sort()).toEqual(["archived", "live"]);
    expect(widened.state.entries.find((entry) => entry.id === "archived")?.title).toBe("Renamed archive");
    expect(host.calls).toHaveLength(calls);
  });

  it("lets the composer popover read the shared directory without changing the screen's Archived rows", async () => {
    const host = fakeHost("host-a", [agent("live"), agent("archived", "2026-10-21T00:00:00.000Z")]);
    kontor("host-a", "online", true); await settle();
    const [screen, popover] = render(() => [
      useSessionDirectory({ hostId: "host-a", hostStatus: "online", includeArchived: true }),
      useSessionDirectory({ hostId: "host-a", hostStatus: "online" }),
    ]);
    await settle();
    const ids = (state: { entries: readonly { id: string }[] }) => state.entries.map((entry) => entry.id).sort();
    expect(ids(screen!.state)).toEqual(["archived", "live"]);
    expect(ids(popover!.state)).toEqual(["archived", "live"]);
    expect(popover!.state.includeArchived).toBe(true);
    expect(host.subscribes.map((call) => call.filter)).toEqual([{ includeArchived: true }]);
    expect(host.walks).toHaveLength(2);
    // The popover may open before the screen ever did; it then starts the ordinary active-session directory.
    unmount(); await disposeRetainedDirectories();
    const cold = fakeHost("host-a", [agent("live"), agent("archived", "2026-10-21T00:00:00.000Z")]);
    render(() => useSessionDirectory({ hostId: "host-a", hostStatus: "online" })); await settle();
    expect(cold.subscribes.map((call) => call.filter)).toEqual([{ includeArchived: false }]);
  });

  it("releases the retained subscription on plugin cleanup; the next entry starts cold", async () => {
    const host = fakeHost("host-a", sessions(3));
    kontor(); await settle(); unmount();
    await disposeRetainedDirectories();
    expect(host.released).toBe(1);
    expect(kontor().state.entries).toEqual([]);
    await settle();
    expect(host.walks).toHaveLength(4);
  });
});

describe("removal receipts are read per set of sessions, not per order", () => {
  it("does not re-read dispositions when a session update only reorders the list", async () => {
    const a = sessionEntry("a"), b = sessionEntry("b");
    let entries = [a, b];
    const draw = () => render(() => useSessionAvailability("host-a", entries, false));
    draw(); await settle();
    expect(react.dispositions).toHaveBeenCalledTimes(1);
    entries = [{ ...b, updatedAt: "2026-10-22T11:00:00.000Z" }, a]; draw(); await settle();
    expect(react.dispositions).toHaveBeenCalledTimes(1);
    entries = [...entries, sessionEntry("c")]; draw(); await settle();
    expect(react.dispositions).toHaveBeenCalledTimes(2);
  });
});

describe("workspace and project lists on return", () => {
  const workspaces = (hostId = "host-a", online = true) => render(() => useWorkspaceDirectory(hostId, online));
  beforeEach(() => { vi.useFakeTimers(); vi.setSystemTime(new Date("2026-10-22T12:00:00Z")); });

  it("reuses a full read under 30 s old with its own read time and keeps the poll cadence", async () => {
    const host = fakeHost("host-a", []);
    workspaces(); await settle(); unmount();
    await vi.advanceTimersByTimeAsync(10_000);
    expect(workspaces()).toMatchObject({ entries: [{ id: "host-a-wks" }], readAt: "2026-10-22T12:00:00.000Z" });
    await settle();
    expect(host.workspaces).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(20_000);
    expect(host.workspaces).toHaveBeenCalledTimes(2);
    expect(workspaces().readAt).toBe("2026-10-22T12:00:30.000Z");
  });

  it("reads at once on return when the last read is old, failed, or the host was offline", async () => {
    const host = fakeHost("host-a", []);
    workspaces(); await settle(); unmount();
    await vi.advanceTimersByTimeAsync(30_000);
    workspaces(); await settle(); unmount();
    expect(host.workspaces).toHaveBeenCalledTimes(2);

    host.projects.mockRejectedValueOnce(new Error("project feed down"));
    await vi.advanceTimersByTimeAsync(30_000);
    workspaces(); await settle(); unmount();
    workspaces(); await settle(); unmount();
    expect(host.workspaces).toHaveBeenCalledTimes(4);

    workspaces("host-a", false); unmount();
    workspaces(); await settle();
    expect(host.workspaces).toHaveBeenCalledTimes(5);
  });

  it("does not keep another host's workspaces after a host switch", async () => {
    fakeHost("host-a", []); const b = fakeHost("host-b", []);
    b.workspaces.mockReturnValue(new Promise(() => {}));
    workspaces("host-a"); await settle(); workspaces("host-b");
    expect(workspaces("host-b")).toMatchObject({ entries: [], projects: [], readAt: null });
  });
});

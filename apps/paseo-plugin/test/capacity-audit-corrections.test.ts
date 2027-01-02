import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { createCapacityHistory } from "../server/capacity-history";
import { createRouteEvidence } from "../server/capacity-route-evidence";
import { rememberMove } from "../server/automatic-moves";
import { historyRouting } from "../server/capacity-reports";
import { contributeCapacity } from "../server/ai-capacity";
import { clearOpaqueIdentityCache, createOpaqueIdentity } from "../server/opaque-identity";
import { readCapacity, readRouting, readSwitches, readTimeline } from "../shared/ai-capacity";
import { accountLimits, formatObservedTime } from "../client/account-limits";
import { reportedFacts, traceEvents, type CapacityFacts } from "../client/capacity-trace";
import { limitEpisodes } from "../shared/capacity-history";

const M = 60_000, H = 60 * M;
const iso = (ms: number) => new Date(ms).toISOString();
const canonical = (ms: number) => iso(ms).replace(/\.000Z$/, "Z");
const D = (day: number, h = 0, m = 0) => Date.UTC(2026, 11, day, h, m);
const range = (from: string, to = from) => ({ from, to, fromOffsetMinutes: 0, endOffsetMinutes: 0 });

const homes: string[] = [];
afterEach(() => {
  clearOpaqueIdentityCache();
  for (const home of homes.splice(0)) rmSync(home, { recursive: true, force: true });
});
function tempHome() {
  const home = mkdtempSync(join(tmpdir(), "kontor-capacity-corrections-"));
  homes.push(home);
  return home;
}

type Rpc = typeof readCapacity | typeof readRouting | typeof readSwitches | typeof readTimeline;
type RpcInput<T extends Rpc> = Parameters<T["input"]["parse"]>[0];
type RpcOutput<T extends Rpc> = ReturnType<T["output"]["parse"]>;

type Host = {
  home: string;
  history: ReturnType<typeof createCapacityHistory>;
  routes: ReturnType<typeof createRouteEvidence>;
  call: <T extends Rpc>(rpc: T, input: RpcInput<T>) => Promise<RpcOutput<T>>;
  set: (next: { reports?: unknown[]; routing?: unknown; timelines?: Record<string, unknown[]> }) => void;
};

function host(home = tempHome(), options: { routes?: boolean; sampleIntervalMs?: number; now?: () => number } = {}): Host {
  let clock = options.now?.() ?? D(10);
  const now = () => { const value = options.now?.() ?? clock; return value; };
  const history = createCapacityHistory({ home, sampleIntervalMs: options.sampleIntervalMs ?? 10 * M, now });
  const routes = options.routes === false ? null : createRouteEvidence({ home, now });
  let state: { reports: unknown[]; routing: unknown; timelines: Record<string, unknown[]> } = {
    reports: [], routing: { version: 1, accounts: [], agents: [] }, timelines: {},
  };
  const handlers = new Map<string, (input: any, context: any) => Promise<unknown>>();
  const server = { handle: (contract: { name: string }, handler: (input: any, context: any) => Promise<unknown>) =>
    handlers.set(contract.name, handler) } as unknown as PluginServerContext;
  const paseo = {
    hosts: { list: async () => ({ self: { serverId: "host" } }) },
    providers: { listUsage: async () => ({ providers: [] }) },
    agents: { ref: (id: string) => ({
      address: { serverId: "host", agentId: id },
      timeline: { refetch: async () => ({ agentId: id, error: null, gap: false, hasNewer: false,
        entries: state.timelines[id] ?? [] }) },
    }) },
  };
  const client = {
    connect: async () => {}, close: async () => {},
    getLastServerInfoMessage: () => ({ serverId: "host", features: { usageSources: true } }),
    listUsageReports: async () => ({ reports: state.reports }),
    invokePluginRpc: async () => state.routing,
  };
  const usage = { providers: async () => ({ rows: [], partial: false }), stats: async () => null };
  contributeCapacity(server, (() => client) as never, usage as never, history,
    { sampling: false, routes });
  return {
    home, history, routes: routes!,
    set(next) { state = { ...state, ...next }; },
    async call<T extends Rpc>(rpc: T, input: RpcInput<T>): Promise<RpcOutput<T>> {
      const handler = handlers.get(rpc.name);
      if (!handler) throw new Error("Missing handler " + rpc.name);
      return rpc.output.parse(await handler(input, { paseo })) as RpcOutput<T>;
    },
  };
}

function routingState(accounts: { id: string; family?: string; status: string; limitedUntil?: string | null;
  windows?: { id: string; label: string; minutes: number; usedPercent: number; resetsAt: string }[];
  usage?: { fetchedAt: string; windows: { id: string; label: string; minutes: number; usedPercent: number; resetsAt: string }[] } | null }[],
agents: { agentId: string; family: string; accountId: string; pendingAccountId?: string | null }[] = [],
at = D(2, 0)) {
  return {
    version: 1,
    accounts: accounts.map(account => ({
      id: account.id, family: account.family ?? "codex", status: account.status,
      limitedUntil: account.limitedUntil ?? null,
      usage: account.usage ?? { fetchedAt: iso(at), windows: account.windows ?? [] },
    })),
    agents: agents.map(route => ({ ...route, pendingAccountId: route.pendingAccountId ?? null })),
  };
}
const weekly = (reset: number, usedPercent = 40) => ({
  id: "weekly", label: "Weekly", minutes: 10080, usedPercent, resetsAt: iso(reset),
});
const five = (reset: number, usedPercent = 10) => ({
  id: "five_hour", label: "5 hours", minutes: 300, usedPercent, resetsAt: iso(reset),
});
const sleep = (ms: number) => new Promise(resolve => setTimeout(resolve, ms));

describe("finished period coverage uses real bracketing observations", () => {
  for (const [cadence, offset] of [[M, 1], [M, 11], [10 * M, 1], [10 * M, 11], [10 * M, 17_345]] as const) {
    it(`proves a completed day at ${cadence / M}m cadence and ${offset}ms offset without leaking out-of-range peaks`, async () => {
      const home = tempHome(), identity = createOpaqueIdentity(home)!, I = cadence;
      const history = createCapacityHistory({ home, sampleIntervalMs: I, identity, now: () => D(3, 1) });
      for (let clock = D(2) - I + offset; clock <= D(3) + I + offset; clock += I) {
        const aLimited = clock >= D(2, 1) && clock < D(2, 3);
        const bLimited = clock >= D(2, 2) && clock < D(2, 4);
        const used = clock >= D(3) ? 100 : 40; // Post-period bracket is deliberately at 100%.
        const routing = historyRouting(routingState([
          { id: "a", status: aLimited ? "limited" : "ready", windows: [weekly(D(9), used)] },
          { id: "b", status: bLimited ? "limited" : "ready", windows: [weekly(D(9), used)] },
        ], [], clock), "host", identity)!;
        expect(await history.recordRouting({ hostId: "host", routing, at: clock })).toBe(true);
      }
      const h = host(home, { routes: false, sampleIntervalMs: I, now: () => D(3, 1) });
      const reply = await h.call(readTimeline, { hostId: "host", agentId: null, range: range("2026-12-02") });
      expect(reply.status).toBe("ok");
      if (reply.status !== "ok") throw new Error("missing timeline");
      const endpoints = reply.data.series.flatMap(series => series.points.filter(point => point.endpoint));
      expect(endpoints).toHaveLength(2);
      expect(endpoints.every(point => point.at === iso(D(3)) && point.used === 40)).toBe(true);
      expect(reply.data.series.every(series => limitEpisodes(series).length === 0)).toBe(true);
      const report = accountLimits(reply.data, [], []);
      expect(report).toMatchObject({ partial: false, count: 2, accountMs: 4 * H, elapsedMs: 3 * H, overlapMs: H });
      expect(report.rows.map(row => row.peak)).toEqual([40, 40]);
      expect(report.rows.every(row => row.coverage.length === 1 && row.coverage[0]!.start === D(2) && row.coverage[0]!.end === D(3))).toBe(true);
    }, 120000);
  }

  it("refuses to bridge a cadence gap or an unobserved reset change at the period boundary", async () => {
    const gapHome = tempHome(), gapIdentity = createOpaqueIdentity(gapHome)!;
    const gapHistory = createCapacityHistory({ home: gapHome, sampleIntervalMs: M, identity: gapIdentity, now: () => D(3, 1) });
    for (let clock = D(2) - M + 1; clock <= D(3) + 5 * M + 1; clock += M) {
      if (clock >= D(3) - 5 * M && clock < D(3) + 5 * M) continue;
      const routing = historyRouting(routingState([
        { id: "a", status: "ready", windows: [weekly(D(9))] },
        { id: "b", status: "ready", windows: [weekly(D(9))] },
      ], [], clock), "host", gapIdentity)!;
      await gapHistory.recordRouting({ hostId: "host", routing, at: clock });
    }
    const gapHost = host(gapHome, { routes: false, sampleIntervalMs: M, now: () => D(3, 1) });
    const gapReply = await gapHost.call(readTimeline, { hostId: "host", agentId: null, range: range("2026-12-02") });
    if (gapReply.status !== "ok") throw new Error("missing timeline");
    expect(gapReply.data.series.flatMap(series => series.points.filter(point => point.endpoint))).toHaveLength(0);
    expect(accountLimits(gapReply.data, [], [])).toMatchObject({ partial: true, overlapMs: null });

    const resetHome = tempHome(), resetIdentity = createOpaqueIdentity(resetHome)!;
    const resetHistory = createCapacityHistory({ home: resetHome, sampleIntervalMs: 10 * M, identity: resetIdentity, now: () => D(3, 1) });
    for (let clock = D(2) - 10 * M + 1; clock <= D(3) + 10 * M + 1; clock += 10 * M) {
      const reset = clock < D(3) ? D(3) : D(3) + 7 * 86400000;
      const routing = historyRouting(routingState([
        { id: "a", status: "ready", windows: [weekly(reset)] },
        { id: "b", status: "ready", windows: [weekly(reset)] },
      ], [], clock), "host", resetIdentity)!;
      await resetHistory.recordRouting({ hostId: "host", routing, at: clock });
    }
    const resetHost = host(resetHome, { routes: false, sampleIntervalMs: 10 * M, now: () => D(3, 1) });
    const resetReply = await resetHost.call(readTimeline, { hostId: "host", agentId: null, range: range("2026-12-02") });
    if (resetReply.status !== "ok") throw new Error("missing timeline");
    expect(resetReply.data.series.flatMap(series => series.points.filter(point => point.endpoint))).toHaveLength(0);
    expect(accountLimits(resetReply.data, [], [])).toMatchObject({ partial: true, overlapMs: null });
  }, 120000);
});

describe("limit duration distinguishes an own reset from an interior crossing", () => {
  for (const [cadence, offset] of [[M, 1], [M, 11], [10 * M, 11], [10 * M, 17_345]] as const) {
    it(`proves a 5-hour limit ending at its own reset at ${cadence / M}m cadence and ${offset}ms offset`, async () => {
      const home = tempHome(), identity = createOpaqueIdentity(home)!, I = cadence, R = D(2, 12);
      const history = createCapacityHistory({ home, sampleIntervalMs: I, identity, now: () => D(3, 1) });
      for (let clock = D(2) - I + offset; clock <= D(3) + I; clock += I) {
        const limited = clock >= D(2, 10) && clock < R;
        const nextFive = clock < R ? R : R + (Math.floor((clock - R) / (5 * H)) + 1) * 5 * H;
        const routing = historyRouting(routingState([
          { id: "a", status: limited ? "limited" : "ready", windows: [
            weekly(D(9), 40), five(nextFive, limited ? 100 : 20),
          ] },
        ], [], clock), "host", identity)!;
        expect(await history.recordRouting({ hostId: "host", routing, at: clock })).toBe(true);
      }
      const h = host(home, { routes: false, sampleIntervalMs: I, now: () => D(3, 1) });
      const reply = await h.call(readTimeline, { hostId: "host", agentId: null, range: range("2026-12-02") });
      if (reply.status !== "ok") throw new Error("missing timeline");
      const report = accountLimits(reply.data, [], []);
      expect(report).toMatchObject({ count: 1, accountMs: 2 * H, partial: false });
      expect(report.rows[0]!.blocks[0]).toMatchObject({ proven: true, proof: "observed",
        span: { start: D(2, 10) + offset, end: D(2, 12) + offset } });
    }, 120000);
  }

  it("still withholds an interior weekly reset, including at a non-zero sample offset", async () => {
    const home = tempHome(), identity = createOpaqueIdentity(home)!, I = 10 * M, offset = 17_345, reset = D(2, 2);
    const history = createCapacityHistory({ home, sampleIntervalMs: I, identity, now: () => D(3, 1) });
    for (let clock = D(2) - I + offset; clock <= D(3) + I; clock += I) {
      const limited = clock >= D(2, 1) && clock < D(2, 3);
      const nextWeekly = clock < reset ? reset : reset + 7 * 86400000;
      const nextFive = D(2, 6) + (clock < D(2, 6) ? 0 : (Math.floor((clock - D(2, 6)) / (5 * H)) + 1) * 5 * H);
      const routing = historyRouting(routingState([
        { id: "a", status: limited ? "limited" : "ready", windows: [
          weekly(nextWeekly, 40), five(nextFive, 10),
        ] },
      ], [], clock), "host", identity)!;
      expect(await history.recordRouting({ hostId: "host", routing, at: clock })).toBe(true);
    }
    const h = host(home, { routes: false, sampleIntervalMs: I, now: () => D(3, 1) });
    const reply = await h.call(readTimeline, { hostId: "host", agentId: null, range: range("2026-12-02") });
    if (reply.status !== "ok") throw new Error("missing timeline");
    const report = accountLimits(reply.data, [], []);
    expect(report.count).toBe(1);
    expect(report.accountMs).toBe(0);
    expect(report.partial).toBe(true);
    expect(report.rows[0]!.blocks[0]).toMatchObject({ proven: false, proof: "reset-crossing" });
    expect(report.rows[0]!.spans).toEqual([]);
    expect(formatObservedTime(report.accountMs, report.partial && !report.accountMs)).toBe("Unknown");
  }, 60000);
});

describe("routing and timeline observations reconcile without double counting", () => {
  function switchRow(at: string, from: string, to: string, reason = "limit", outcome = "switched", id = "row1") {
    return {
      timestamp: at,
      item: {
        type: "plugin", pluginId: "zerosub", kind: "zerosub-switch", version: 1, id,
        data: { at, family: "codex", from, to, continued: false, reason, outcome, continuedIn: null },
      },
    };
  }
  const routeAccounts = () => [
    { id: "a", status: "ready", windows: [weekly(Date.now() + 86400000)] },
    { id: "b", status: "ready", windows: [weekly(Date.now() + 86400000)] },
  ];

  it("merges routing-first and timeline-first observations and survives restart without losing the recorded reason", async () => {
    for (const order of ["routing-first", "timeline-first"] as const) {
      const home = tempHome(), h = host(home, { routes: true });
      const accountKey = (id: string) => h.history.identity!.key("account", "host", "codex", id);
      h.set({ routing: routingState(routeAccounts(), [{ agentId: "chat1", family: "codex", accountId: "a" }], Date.now()) });
      expect((await h.call(readRouting, { hostId: "host", agentId: null })).status).toBe("ok");
      await sleep(4);
      const switchedAt = Date.now();
      const row = switchRow(iso(switchedAt), "a", "b", "limit", "switched");
      h.set({ timelines: { chat1: [row] } });
      if (order === "timeline-first") {
        const early = await h.call(readSwitches, { hostId: "host", agentId: "chat1" });
        if (early.status !== "ok") throw new Error("missing switches");
        expect(traceEvents(early.data.events).filter(item => item.changed)).toHaveLength(1);
      }
      await sleep(3);
      h.set({ routing: routingState(routeAccounts(), [{ agentId: "chat1", family: "codex", accountId: "b" }], Date.now()) });
      expect((await h.call(readRouting, { hostId: "host", agentId: null })).status).toBe("ok");
      for (const call of ["first", "again"] as const) {
        const reply = await h.call(readSwitches, { hostId: "host", agentId: "chat1" });
        if (reply.status !== "ok") throw new Error("missing switches");
        const changed = traceEvents(reply.data.events).filter(item => item.changed);
        expect(changed, `${order} ${call}`).toHaveLength(1);
        expect(changed[0]!.event).toMatchObject({
          at: canonical(switchedAt), reason: "limit", outcome: "switched",
          route: { kind: "account", from: accountKey("a"), to: accountKey("b") },
        });
      }
      const stored = await h.routes.read({ hostId: "host", agentId: "chat1" });
      expect(stored.events).toHaveLength(1);
      expect(stored.events[0]).toMatchObject({ source: "timeline", reason: "limit" });
      const period = await h.call(readTimeline, { hostId: "host", agentId: null, range: range(iso(switchedAt).slice(0, 10)) });
      if (period.status !== "ok") throw new Error("missing timeline");
      expect(period.data.routeEvidence?.events).toHaveLength(1);
      expect(period.data.routeEvidence?.events[0]).toMatchObject({ reason: "limit", outcome: "switched" });

      const restarted = host(home, { routes: true });
      restarted.set({ timelines: { chat1: [row] } });
      const afterRestart = await restarted.call(readSwitches, { hostId: "host", agentId: "chat1" });
      if (afterRestart.status !== "ok") throw new Error("missing switches");
      expect(traceEvents(afterRestart.data.events).filter(item => item.changed)).toHaveLength(1);
      restarted.set({ timelines: { chat1: [] } });
      const recorded = await restarted.call(readSwitches, { hostId: "host", agentId: "chat1" });
      if (recorded.status !== "ok") throw new Error("missing switches");
      const changed = traceEvents(recorded.data.events).filter(item => item.changed);
      expect(changed).toHaveLength(1);
      expect(changed[0]!.event).toMatchObject({ recorded: true, reason: "limit" });
    }
  }, 60000);

  it("treats timestamp precision and UTC offset variants as one event", async () => {
    const home = tempHome(), h = host(home, { routes: true, now: () => D(4, 12) });
    for (const stamp of ["2026-12-01T10:00:00Z", "2026-12-01T10:00:00.000Z", "2026-12-01T11:00:00+01:00"]) {
      h.set({ timelines: { chat1: [switchRow(stamp, "a", "b")] } });
      for (const call of ["first", "again"] as const) {
        const reply = await h.call(readSwitches, { hostId: "host", agentId: "chat1" });
        if (reply.status !== "ok") throw new Error("missing switches");
        const changed = traceEvents(reply.data.events).filter(item => item.changed);
        expect(changed, `${stamp} ${call}`).toHaveLength(1);
        expect(changed[0]!.event?.at).toBe(canonical(Date.parse(stamp)));
      }
      h.set({ timelines: { chat1: [] } });
      const recorded = await h.call(readSwitches, { hostId: "host", agentId: "chat1" });
      if (recorded.status !== "ok") throw new Error("missing switches");
      expect(traceEvents(recorded.data.events).filter(item => item.changed)).toHaveLength(1);
      await h.routes.recordSwitches({ hostId: "host", agentId: "chat1", events: [], at: D(4, 12) });
    }
  }, 30000);

  it("keeps genuine repeated A-B-A-B changes and never turns routing-only observations into a cause", async () => {
    const h = host(tempHome(), { routes: true });
    const accountKey = (id: string) => h.history.identity!.key("account", "host", "codex", id);
    for (const accountId of ["a", "b", "a", "b"]) {
      h.set({ routing: routingState(routeAccounts(), [{ agentId: "chat1", family: "codex", accountId }], Date.now()) });
      expect((await h.call(readRouting, { hostId: "host", agentId: null })).status).toBe("ok");
      await sleep(2);
    }
    const reply = await h.call(readSwitches, { hostId: "host", agentId: "chat1" });
    if (reply.status !== "ok") throw new Error("missing switches");
    const changed = traceEvents(reply.data.events).filter(item => item.changed);
    expect(changed).toHaveLength(3);
    expect(changed.map(item => item.event.route)).toEqual([
      { kind: "account", from: accountKey("a"), to: accountKey("b") },
      { kind: "account", from: accountKey("b"), to: accountKey("a") },
      { kind: "account", from: accountKey("a"), to: accountKey("b") },
    ]);
    expect(changed.every(item => item.event.reason === "unknown" && item.event.route?.kind === "account" &&
      !(item.event.route as { automatic?: boolean }).automatic)).toBe(true);

    const timelineHome = tempHome(), timeline = host(timelineHome, { routes: true, now: () => D(4, 12) });
    const rows = [
      switchRow("2026-12-01T10:00:00Z", "a", "b", "limit", "switched", "r1"),
      switchRow("2026-12-01T10:01:00Z", "b", "a", "manual", "switched", "r2"),
      switchRow("2026-12-01T10:02:00Z", "a", "b", "limit", "switched", "r3"),
    ];
    timeline.set({ timelines: { chat1: rows } });
    const first = await timeline.call(readSwitches, { hostId: "host", agentId: "chat1" });
    if (first.status !== "ok") throw new Error("missing switches");
    expect(traceEvents(first.data.events).filter(item => item.changed)).toHaveLength(3);
    const restarted = host(timelineHome, { routes: true, now: () => D(4, 12) });
    restarted.set({ timelines: { chat1: [] } });
    const stored = await restarted.call(readSwitches, { hostId: "host", agentId: "chat1" });
    if (stored.status !== "ok") throw new Error("missing switches");
    expect(traceEvents(stored.data.events).filter(item => item.changed)).toHaveLength(3);
  }, 60000);
});

describe("period view shows receipt-only evidence distinctly", () => {
  it("lists a saved move receipt in the period view without opening the chat and never calls it an automatic takeover", async () => {
    const home = tempHome(), h = host(home, { routes: true, now: () => D(4, 12) });
    const AT = D(4, 10);
    expect(await rememberMove({} as PluginServerContext, {
      host: "host", agent: "unopened-chat", row: "private-row", from: "claude", to: "codex",
      fromModel: "claude-opus-4-6", toModel: "gpt-5.4", start: AT, end: AT + 10_000,
    }, h.routes)).toBe(true);
    const reply = await h.call(readTimeline, { hostId: "host", agentId: null, range: range("2026-12-04") });
    if (reply.status !== "ok") throw new Error("missing timeline");
    const summary = reply.data.routeEvidence;
    expect(summary?.state).toBe("recorded");
    expect(summary?.events).toEqual([]);
    expect(summary?.receipts).toEqual([{
      chat: h.history.identity!.key("chat", "host", "unopened-chat"),
      start: iso(AT), end: iso(AT + 10_000),
      from: "Claude", to: "Codex", fromModel: "claude-opus-4-6", toModel: "gpt-5.4", matched: false,
    }]);
    expect(JSON.stringify(reply)).not.toMatch(/unopened-chat|private-row/);
    expect(JSON.stringify(summary)).not.toMatch(/automatic takeover/);
  }, 30000);

  it("marks a receipt as matched only when a timeline provider switch proves the exact move", async () => {
    const home = tempHome(), h = host(home, { routes: true, now: () => D(4, 12) });
    const AT = D(4, 10), server = {} as PluginServerContext;
    expect(await rememberMove(server, {
      host: "host", agent: "chat1", row: "row1", from: "claude", to: "codex",
      fromModel: "claude-opus-4-6", toModel: "gpt-5.4", start: AT, end: AT + 10_000,
    }, h.routes)).toBe(true);
    const entries = [
      { timestamp: iso(AT), item: { type: "plugin", pluginId: "zerosub", id: "row1", kind: "zerosub-switch", version: 1,
        data: { at: iso(AT), family: "claude", from: "first", to: "first", outcome: "stayed", reason: "exhausted", continued: false, continuedIn: null } } },
      { timestamp: iso(AT + 5_000), item: { type: "provider_switch", fromProvider: "claude", toProvider: "codex",
        fromModel: "claude-opus-4-6", toModel: "gpt-5.4", fromSessionId: "private", toSessionId: "private" } },
    ];
    h.set({ timelines: { chat1: entries } });
    const switches = await h.call(readSwitches, { hostId: "host", agentId: "chat1" });
    if (switches.status !== "ok") throw new Error("missing switches");
    expect(switches.data.events.find(event => event.route?.kind === "provider")).toMatchObject({
      reason: "exhausted", route: { automatic: true },
    });
    const reply = await h.call(readTimeline, { hostId: "host", agentId: null, range: range("2026-12-04") });
    if (reply.status !== "ok") throw new Error("missing timeline");
    expect(reply.data.routeEvidence?.receipts).toHaveLength(1);
    expect(reply.data.routeEvidence?.receipts?.[0]?.matched).toBe(true);
    expect(reply.data.routeEvidence?.events.find(event => event.route?.kind === "provider")).toMatchObject({
      reason: "exhausted", route: { automatic: true },
    });
    expect((reply.data.routeEvidence?.events.find(event => event.route?.kind === "provider")?.route as { automatic?: boolean } | undefined)?.automatic).toBe(true);

    const wrongHome = tempHome(), wrong = host(wrongHome, { routes: true, now: () => D(4, 12) });
    expect(await rememberMove(server, {
      host: "host", agent: "chat1", row: "row1", from: "claude", to: "codex",
      fromModel: "claude-opus-4-6", toModel: "gpt-5.4", start: AT, end: AT + 10_000,
    }, wrong.routes)).toBe(true);
    wrong.set({ timelines: { chat1: entries.map(entry => entry.item.type === "provider_switch"
      ? { ...entry, timestamp: iso(AT + 30_000) } : entry) } });
    const timing = await wrong.call(readSwitches, { hostId: "host", agentId: "chat1" });
    if (timing.status !== "ok") throw new Error("missing switches");
    expect((timing.data.events.find(event => event.route?.kind === "provider")?.route as { automatic?: boolean } | undefined)?.automatic).toBeUndefined();
    const wrongPeriod = await wrong.call(readTimeline, { hostId: "host", agentId: null, range: range("2026-12-04") });
    if (wrongPeriod.status !== "ok") throw new Error("missing timeline");
    expect((wrongPeriod.data.routeEvidence?.events.find(event => event.route?.kind === "provider")?.route as { automatic?: boolean } | undefined)?.automatic).toBeUndefined();
    expect(wrongPeriod.data.routeEvidence?.receipts?.[0]?.matched).toBe(false);
  }, 30000);
});

describe("stale imported records mark delay totals incomplete", () => {
  it("keeps the observed delay and marks a snapshot older than the period incomplete", () => {
    const facts: CapacityFacts = {
      asOf: iso(D(2, 12)),
      waits: [{ chat: "c1", account: "a1", ready: iso(D(2, 9)), started: iso(D(2, 10)), cause: "limit" }],
      usage: [], charges: [], outages: [],
    };
    const scope = { start: D(2), end: D(5), keys: ["a1"], filtered: false, intervals: [] };
    const stale = reportedFacts(facts, scope);
    expect(stale.delay).toBe(H);
    expect(stale.limitDelay).toBe(H);
    expect(stale.stale).toBe(true);
    expect(stale.incomplete).toEqual({ limit: false, outage: false });
    const fresh = reportedFacts({ ...facts, asOf: iso(D(5)) }, scope);
    expect(fresh.stale).toBe(false);
    expect(fresh.delay).toBe(H);
  });
});

describe("cross-provider routing samples reconcile one-to-one with confirmed timeline switches", () => {
  it.each([
    ["no-samples", [], 1],
    ["only same-provider samples", [[6, 1], [8, 2]], 2],
    ["the sampled cross-provider transition", [[-57, 0], [71, 1]], 1],
    ["an extra same-provider change", [[-57, 0], [6, 1], [8, 2]], 2],
    ["a close return after the takeover", [[-57, 0], [6, 1], [8, 2], [10, 1]], 3],
  ] as const)("counts %s once in chat, period and persisted data after reopening", async (kind, samples, expected) => {
    const home = tempHome(), h = host(home, { routes: true, now: () => D(4, 12) });
    const AT = D(4, 10), server = {} as PluginServerContext;
    expect(await rememberMove(server, {
      host: "host", agent: "chat1", row: "row1", from: "claude", to: "codex",
      fromModel: "claude-opus-4-6", toModel: "gpt-5.4", start: AT, end: AT + 10_000,
    }, h.routes)).toBe(true);
    if (samples.length) {
      const accounts = [{ id: "first", family: "claude", status: "ready" }, { id: "second", family: "codex", status: "ready" }, { id: "third", family: "codex", status: "ready" }];
      for (const [offset, index] of samples) {
        const at = AT + 1000 * offset;
        const now = vi.spyOn(Date, "now").mockReturnValue(at);
        try {
          h.set({ routing: routingState(accounts, [{ agentId: "chat1", family: accounts[index]!.family, accountId: accounts[index]!.id }], at) });
          expect((await h.call(readRouting, { hostId: "host", agentId: null })).status).toBe("ok");
        } finally { now.mockRestore(); }
      }
    }
    const entries = [
      { timestamp: iso(AT), item: { type: "plugin", pluginId: "zerosub", id: "row1", kind: "zerosub-switch", version: 1,
        data: { at: iso(AT), family: "claude", from: "first", to: "first", outcome: "stayed", reason: "exhausted", continued: false, continuedIn: null } } },
      { timestamp: iso(AT + 5_000), item: { type: "provider_switch", fromProvider: "claude", toProvider: "codex",
        fromModel: "claude-opus-4-6", toModel: "gpt-5.4", fromSessionId: "private", toSessionId: "private" } },
    ];
    h.set({ timelines: { chat1: entries } });
    const switches = await h.call(readSwitches, { hostId: "host", agentId: "chat1" });
    if (switches.status !== "ok") throw new Error("missing switches");
    expect(switches.data.events.find(event => event.route?.kind === "provider")).toMatchObject({
      reason: "exhausted", route: { automatic: true },
    });
    const reply = await h.call(readTimeline, { hostId: "host", agentId: null, range: range("2026-12-04") });
    if (reply.status !== "ok") throw new Error("missing timeline");
    expect(reply.data.routeEvidence?.receipts).toHaveLength(1);
    expect(reply.data.routeEvidence?.receipts?.[0]?.matched).toBe(true);

    const changed = traceEvents(switches.data.events).filter(row => row.changed);
    const period = reply.data.routeEvidence?.events.filter(event => event.outcome === "switched") ?? [];
    const reopenedHost = host(home, { routes: true, now: () => D(4, 12) });
    const reopenedReply = await reopenedHost.call(readTimeline, { hostId: "host", agentId: null, range: range("2026-12-04") });
    if (reopenedReply.status !== "ok") throw new Error("missing timeline");
    const reopened = reopenedReply.data.routeEvidence?.events.filter(event => event.outcome === "switched") ?? [];
    const reopenedChat = await reopenedHost.call(readSwitches, { hostId: "host", agentId: "chat1" });
    if (reopenedChat.status !== "ok") throw new Error("missing switches");
    const reopenedChanged = traceEvents(reopenedChat.data.events).filter(row => row.changed);
    expect([changed.length, period.length, reopened.length, reopenedChanged.length], String(kind)).toEqual([expected, expected, expected, expected]);
    if (kind === "the sampled cross-provider transition" || kind === "an extra same-provider change" || kind === "a close return after the takeover") {
      const provider = reply.data.routeEvidence?.events.find(event => event.route?.kind === "provider");
      expect(provider?.at).toBe(iso(AT + 5_000));
    }
  }, 30000);

  it("reconciles the same cross-provider switch when timeline evidence arrives first", async () => {
    const home = tempHome(), h = host(home, { routes: true, now: () => D(4, 12) });
    const AT = D(4, 10), server = {} as PluginServerContext;
    const accounts = [{ id: "first", family: "claude", status: "ready" }, { id: "second", family: "codex", status: "ready" }];
    expect(await rememberMove(server, {
      host: "host", agent: "chat1", row: "row1", from: "claude", to: "codex",
      fromModel: "claude-opus-4-6", toModel: "gpt-5.4", start: AT, end: AT + 10_000,
    }, h.routes)).toBe(true);
    const entries = [
      { timestamp: iso(AT), item: { type: "plugin", pluginId: "zerosub", id: "row1", kind: "zerosub-switch", version: 1,
        data: { at: iso(AT), family: "claude", from: "first", to: "first", outcome: "stayed", reason: "exhausted", continued: false, continuedIn: null } } },
      { timestamp: iso(AT + 5_000), item: { type: "provider_switch", fromProvider: "claude", toProvider: "codex",
        fromModel: "claude-opus-4-6", toModel: "gpt-5.4", fromSessionId: "private", toSessionId: "private" } },
    ];
    h.set({ timelines: { chat1: entries } });
    const timelineFirst = await h.call(readSwitches, { hostId: "host", agentId: "chat1" });
    if (timelineFirst.status !== "ok") throw new Error("missing switches");
    expect(traceEvents(timelineFirst.data.events).filter(row => row.changed)).toHaveLength(1);
    for (const [offset, index] of [[-57, 0], [71, 1]] as const) {
      const at = AT + 1000 * offset;
      const now = vi.spyOn(Date, "now").mockReturnValue(at);
      try {
        h.set({ routing: routingState(accounts, [{ agentId: "chat1", family: accounts[index]!.family, accountId: accounts[index]!.id }], at) });
        expect((await h.call(readRouting, { hostId: "host", agentId: null })).status).toBe("ok");
      } finally { now.mockRestore(); }
    }
    const switches = await h.call(readSwitches, { hostId: "host", agentId: "chat1" });
    if (switches.status !== "ok") throw new Error("missing switches");
    expect(traceEvents(switches.data.events).filter(row => row.changed)).toHaveLength(1);
    const period = await h.call(readTimeline, { hostId: "host", agentId: null, range: range("2026-12-04") });
    if (period.status !== "ok") throw new Error("missing timeline");
    expect(period.data.routeEvidence?.events.filter(event => event.outcome === "switched")).toHaveLength(1);
    expect(period.data.routeEvidence?.events[0]?.at).toBe(iso(AT + 5_000));
    const restarted = host(home, { routes: true, now: () => D(4, 12) });
    const reopened = await restarted.call(readTimeline, { hostId: "host", agentId: null, range: range("2026-12-04") });
    if (reopened.status !== "ok") throw new Error("missing timeline");
    expect(reopened.data.routeEvidence?.events.filter(event => event.outcome === "switched")).toHaveLength(1);
  }, 30000);
});

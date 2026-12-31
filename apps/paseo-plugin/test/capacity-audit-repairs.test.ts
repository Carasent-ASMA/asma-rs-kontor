import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { createCapacityHistory } from "../server/capacity-history";
import { createRouteEvidence } from "../server/capacity-route-evidence";
import { rememberMove } from "../server/automatic-moves";
import { historyRouting, recentSwitches } from "../server/capacity-reports";
import { contributeCapacity } from "../server/ai-capacity";
import { clearOpaqueIdentityCache, createOpaqueIdentity } from "../server/opaque-identity";
import { readCapacity, readRouting, readSwitches, readTimeline } from "../shared/ai-capacity";
import { accountLimits, formatObservedTime } from "../client/account-limits";
import { reportedFacts, traceEvents } from "../client/capacity-trace";
import { limitEpisodes } from "../shared/capacity-history";

const M = 60_000, H = 60 * M;
const iso = (ms: number) => new Date(ms).toISOString();
const D = (day: number, h = 0, m = 0) => Date.UTC(2026, 11, day, h, m);
const range = (from: string, to = from) => ({ from, to, fromOffsetMinutes: 0, endOffsetMinutes: 0 });

const homes: string[] = [];
afterEach(() => {
  clearOpaqueIdentityCache();
  for (const home of homes.splice(0)) rmSync(home, { recursive: true, force: true });
});
function tempHome() {
  const home = mkdtempSync(join(tmpdir(), "kontor-capacity-audit-"));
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
  close: () => Promise<void>;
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
    async close() {},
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
const five = (reset: number) => ({ id: "five_hour", label: "5 hours", minutes: 300, usedPercent: 10, resetsAt: iso(reset) });

describe("M1 audit repairs through the real store and RPC", () => {
  it("keeps the prior history reader compatible while displaying OpenCode live", async () => {
    const now = D(4, 12);
    const h = host(tempHome(), { now: () => now });
    const at = D(4, 11);
    h.set({ reports: ["codex", "opencode"].map(sourceId => ({
      sourceId, id: sourceId + "-one", fetchedAt: iso(at),
      report: { status: "available", observedAt: iso(at),
        windows: [{ id: "weekly", label: "Weekly", remainingPct: 60, resetsAt: iso(at + 86400000) }] },
    })) });
    const live = await h.call(readCapacity, { hostId: "host", agentId: null });
    expect(live.status).toBe("ok");
    if (live.status !== "ok") throw new Error("missing live read");
    expect(live.data.rows.map(row => row.label.split(" · ")[0]).sort()).toEqual(["Codex", "OpenCode"]);
    // The read RPC records history as its byproduct; only the prior version's
    // stored provider vocabulary reaches history.json.
    const storeDir = join(h.home, "plugin-state", "kontor", "capacity-history-v1");
    expect(existsSync(join(storeDir, "route-evidence.json"))).toBe(false);
    const stored = JSON.parse(readFileSync(join(storeDir, "history.json"), "utf8"));
    const priorProviders = new Set(["Codex", "Claude", "Cursor", "Copilot", "Kimi", "Grok", "Z.ai", "Z.ai Coding Plan", "MiniMax", "OpenCode Go", "OpenRouter", "Pi", "Antigravity", "Other"]);
    for (const series of Object.values(stored.series) as { provider: string }[]) expect(priorProviders.has(series.provider)).toBe(true);
    expect(Object.keys(stored).sort()).toEqual(["limits", "points", "reduced", "segments", "series", "truncated", "version"]);
    const timeline = await h.call(readTimeline, { hostId: "host", agentId: null, range: range("2026-12-04") });
    expect(timeline.status).toBe("ok");
    if (timeline.status !== "ok") throw new Error("missing timeline");
    expect(timeline.data.series.map(series => series.provider)).toEqual(["Codex"]);
    expect(timeline.data.routeEvidence).toMatchObject({ state: "absent", events: [], readiness: [], partial: false });
    expect(existsSync(join(storeDir, "route-evidence.json"))).toBe(false);
    const emptySwitches = await h.call(readSwitches, { hostId: "host", agentId: "chat-empty" });
    expect(emptySwitches.status).toBe("ok");
    if (emptySwitches.status !== "ok") throw new Error("missing switches");
    expect(emptySwitches.data).toMatchObject({ events: [], recordedState: "absent" });
    expect(existsSync(join(storeDir, "route-evidence.json"))).toBe(false);
    // A faithful prior-reader contract check: read the head store, then write through the prior schema.
    const prior = structuredClone(stored);
    expect(prior.version).toBe(1);
    expect(JSON.parse(readFileSync(join(storeDir, "history.json"), "utf8")).series).toEqual(prior.series);
    const codexSeries = Object.values(prior.series).find((series: any) => series.provider === "Codex") as any;
    expect(codexSeries).toBeTruthy();
    const priorPoint = { s: Object.keys(prior.series)[0], a: at + 600000, c: now, u: 60, r: at + 86400000, q: "observed", f: null };
    prior.points.push(priorPoint);
    writeFileSync(join(storeDir, "history.json"), JSON.stringify(prior), { mode: 0o600 });
    const afterPriorWrite = await h.history.read({ hostId: "host", range: range("2026-12-04") });
    expect(afterPriorWrite.series[0]!.points).toHaveLength(2);
  }, 30000);

  it("proves a finished period at the half-open end and counts overlapping closed limits once", async () => {
    const home = tempHome();
    let clock = D(2, 0);
    const history = createCapacityHistory({ home, sampleIntervalMs: M, now: () => D(3, 0, 10) });
    const identity = history.identity!;
    const account = (id: string, limited: boolean, at: number, usedPercent: number, reset: number) => ({
      id, family: "codex", status: limited ? "limited" : "ready", limitedUntil: limited ? iso(D(9)) : null,
      usage: { fetchedAt: iso(at), windows: [weekly(reset, usedPercent)] },
    });
    const reset = D(9);
    for (clock = D(2, 0); clock <= D(3, 0); clock += M) {
      const aLimited = clock >= D(2, 1) && clock < D(2, 3);
      const bLimited = clock >= D(2, 2) && clock < D(2, 4);
      const endpoint = clock === D(3, 0);
      const routing = historyRouting(routingState([
        account("a", aLimited, clock, endpoint ? 100 : 40, reset),
        account("b", bLimited, clock, endpoint ? 100 : 40, reset),
      ], [], clock), "host", identity)!;
      expect(await history.recordRouting({ hostId: "host", routing, at: clock })).toBe(true);
    }
    const h = host(home, { routes: false, sampleIntervalMs: M, now: () => D(3, 0, 10) });
    const reply = await h.call(readTimeline, { hostId: "host", agentId: null, range: range("2026-12-02") });
    expect(reply.status).toBe("ok");
    if (reply.status !== "ok") throw new Error("missing timeline");
    const data = reply.data;
    const endpoints = data.series.flatMap(series => series.points.filter(point => point.endpoint));
    expect(endpoints).toHaveLength(2);
    expect(endpoints.every(point => point.at === iso(D(3, 0)))).toBe(true);
    // Endpoint usage is coverage evidence only: no peak and no episode from it.
    expect(data.series.every(series => limitEpisodes(series).length === 0)).toBe(true);
    const report = accountLimits(data, [], []);
    expect(report).toMatchObject({ partial: false, count: 2, accountMs: 4 * H, elapsedMs: 3 * H, overlapMs: H });
    expect(report.rows.map(row => row.peak)).toEqual([40, 40]);
    expect(report.rows.every(row => row.coverage.length === 1 && row.coverage[0]!.start === D(2, 0) && row.coverage[0]!.end === D(3, 0))).toBe(true);
    // Negative control: without a reading at the exclusive end, coverage stops at the last sample.
    const rawFile = join(home, "plugin-state", "kontor", "capacity-history-v1", "history.json");
    const withoutEnd = JSON.parse(readFileSync(rawFile, "utf8"));
    const endpointTimes = new Set<number>();
    for (const point of withoutEnd.points) if (point.a === D(3, 0)) endpointTimes.add(point.a);
    withoutEnd.points = withoutEnd.points.filter((point: any) => point.a !== D(3, 0));
    writeFileSync(rawFile, JSON.stringify(withoutEnd), { mode: 0o600 });
    const missingEnd = await h.call(readTimeline, { hostId: "host", agentId: null, range: range("2026-12-02") });
    if (missingEnd.status !== "ok") throw new Error("missing timeline");
    expect(missingEnd.data.series.flatMap(series => series.points.filter(point => point.endpoint))).toHaveLength(0);
    const partial = accountLimits(missingEnd.data, [], []);
    expect(partial.partial).toBe(true);
    expect(partial.overlapMs).toBeNull();
    expect(partial.end - partial.start - partial.rows[0]!.coverage.reduce((sum, span) => sum + span.end - span.start, 0)).toBe(M);
    // Negative control: an endpoint in another reset cycle cannot prove coverage across the reset.
    const wrongReset = structuredClone(withoutEnd);
    wrongReset.points.push({ s: wrongReset.points.find((p: any) => p.r === reset)!.s, a: D(3, 0), c: D(3, 0), u: 40, r: reset + 7 * 86400000, q: "observed", f: null });
    writeFileSync(rawFile, JSON.stringify(wrongReset), { mode: 0o600 });
    const resetEnd = await h.call(readTimeline, { hostId: "host", agentId: null, range: range("2026-12-02") });
    if (resetEnd.status !== "ok") throw new Error("missing timeline");
    expect(resetEnd.data.series.flatMap(series => series.points.filter(point => point.endpoint))).toHaveLength(0);
  }, 60000);

  it("withholds a block crossing a weekly reset even when a 5-hour series observes across it", async () => {
    const home = tempHome();
    const reset = D(2, 2);
    const identity = createOpaqueIdentity(home)!;
    const history = createCapacityHistory({ home, sampleIntervalMs: 10 * M, now: () => D(3, 0, 10), identity });
    const five0 = D(1, 23, 30);
    for (let clock = D(2, 0); clock <= D(3, 0); clock += 10 * M) {
      const limited = clock >= D(2, 1) && clock < D(2, 3);
      const windows = [
        weekly(clock < reset ? reset : reset + 7 * 86400000),
        five(five0 + (Math.floor((clock - five0) / (5 * H)) + 1) * 5 * H),
      ];
      const routing = historyRouting(routingState([{ id: "a", status: limited ? "limited" : "ready", windows }], [], clock), "host", identity)!;
      expect(await history.recordRouting({ hostId: "host", routing, at: clock })).toBe(true);
    }
    const h = host(home, { routes: false, now: () => D(3, 0, 10) });
    const reply = await h.call(readTimeline, { hostId: "host", agentId: null, range: range("2026-12-02") });
    if (reply.status !== "ok") throw new Error("missing timeline");
    expect(reply.data.series.map(series => series.window).sort()).toEqual(["5 hours", "Weekly"]);
    const report = accountLimits(reply.data, [], []);
    expect(report.count).toBe(1);
    expect(report.accountMs).toBe(0);
    expect(report.partial).toBe(true);
    expect(report.rows[0]!.blocks[0]).toMatchObject({ proven: false, proof: "reset-crossing", carried: false });
    expect(report.rows[0]!.spans).toEqual([]);
    // Negative control: same sampling with both resets outside the block proves exactly 120 minutes.
    const cleanHome = tempHome();
    const cleanIdentity = createOpaqueIdentity(cleanHome)!;
    const cleanHistory = createCapacityHistory({ home: cleanHome, sampleIntervalMs: 10 * M, now: () => D(3, 0, 10), identity: cleanIdentity });
    const cleanReset = D(2, 6);
    for (let clock = D(2, 0); clock <= D(3, 0); clock += 10 * M) {
      const limited = clock >= D(2, 1) && clock < D(2, 3);
      const windows = [
        weekly(clock < cleanReset ? cleanReset : cleanReset + 7 * 86400000),
        five(five0 + (Math.floor((clock - five0) / (5 * H)) + 1) * 5 * H),
      ];
      const routing = historyRouting(routingState([{ id: "a", status: limited ? "limited" : "ready", windows }], [], clock), "host", cleanIdentity)!;
      expect(await cleanHistory.recordRouting({ hostId: "host", routing, at: clock })).toBe(true);
    }
    const clean = host(cleanHome, { routes: false, now: () => D(3, 0, 10) });
    const cleanReply = await clean.call(readTimeline, { hostId: "host", agentId: null, range: range("2026-12-02") });
    if (cleanReply.status !== "ok") throw new Error("missing timeline");
    const cleanReport = accountLimits(cleanReply.data, [], []);
    expect(cleanReport).toMatchObject({ count: 1, accountMs: 2 * H, partial: false });
    expect(cleanReport.rows[0]!.blocks[0]).toMatchObject({ proven: true, proof: "observed" });
  }, 60000);

  it("carries a pre-period limit into the window, clips its span and never counts it as a new hit", async () => {
    const home = tempHome();
    const identity = createOpaqueIdentity(home)!;
    const history = createCapacityHistory({ home, sampleIntervalMs: 10 * M, now: () => D(3, 0, 10), identity });
    for (const clock of [D(1, 23, 50), D(2, 0), D(2, 0, 10), D(2, 0, 20)]) {
      const routing = historyRouting(routingState([{ id: "a", status: "limited", windows: [weekly(D(9))] }], [], clock), "host", identity)!;
      expect(await history.recordRouting({ hostId: "host", routing, at: clock })).toBe(true);
    }
    const h = host(home, { routes: false, now: () => D(3, 0, 10) });
    const reply = await h.call(readTimeline, { hostId: "host", agentId: null, range: range("2026-12-02") });
    if (reply.status !== "ok") throw new Error("missing timeline");
    expect(reply.data.limits.map(limit => limit.at)).toContain(iso(D(1, 23, 50)));
    const report = accountLimits(reply.data, [], []);
    expect(report.count).toBe(0);
    expect(report.accountMs).toBe(0);
    expect(report.partial).toBe(true);
    expect(report.rows[0]!.blocks[0]).toMatchObject({ carried: true, proven: false, proof: "open" });
    expect(formatObservedTime(report.accountMs, report.partial && !report.accountMs)).toBe("Unknown");
    // A carried block that ends inside the window is clipped to the window start and remains non-new.
    const endedHome = tempHome();
    const endedIdentity = createOpaqueIdentity(endedHome)!;
    const endedHistory = createCapacityHistory({ home: endedHome, sampleIntervalMs: 10 * M, now: () => D(3, 0, 10), identity: endedIdentity });
    for (let clock = D(1, 23, 50); clock <= D(3, 0); clock += 10 * M) {
      const limited = clock < D(2, 2);
      const routing = historyRouting(routingState([{ id: "a", status: limited ? "limited" : "ready", windows: [weekly(D(9))] }], [], clock), "host", endedIdentity)!;
      expect(await endedHistory.recordRouting({ hostId: "host", routing, at: clock })).toBe(true);
    }
    const ended = host(endedHome, { routes: false, now: () => D(3, 0, 10) });
    const endedReply = await ended.call(readTimeline, { hostId: "host", agentId: null, range: range("2026-12-02") });
    if (endedReply.status !== "ok") throw new Error("missing timeline");
    const endedReport = accountLimits(endedReply.data, [], []);
    expect(endedReport).toMatchObject({ count: 0, accountMs: 2 * H, partial: false });
    expect(endedReport.rows[0]!.blocks[0]).toMatchObject({ carried: true, proven: true, proof: "observed",
      span: { start: D(2, 0), end: D(2, 2) } });
  }, 60000);

  it("records outage and limit waits separately, links incidents by provider and time, and stays unknown when incomplete", async () => {
    const home = tempHome();
    const h = host(home, { routes: true, now: () => D(2, 23) });
    // Establish two account series with different providers through the real routing read.
    h.set({ routing: routingState([
      { id: "a", family: "codex", status: "ready", windows: [weekly(D(9))] },
      { id: "b", family: "claude", status: "ready", windows: [weekly(D(9))] },
    ], [{ agentId: "chat1", family: "codex", accountId: "a" }], D(2, 12)) });
    const routing = await h.call(readRouting, { hostId: "host", agentId: null });
    expect(routing.status).toBe("ok");
    const identity = h.history.identity!;
    const accountA = identity.key("account", "host", "codex", "a");
    const accountB = identity.key("account", "host", "claude", "b");
    // Seed history points inside the period at a real observation time.
    const seed = historyRouting(routingState([
      { id: "a", family: "codex", status: "ready", windows: [weekly(D(9))] },
      { id: "b", family: "claude", status: "ready", windows: [weekly(D(9))] },
    ], [], D(2, 12)), "host", identity)!;
    expect(await h.history.recordRouting({ hostId: "host", routing: seed, at: D(2, 12) })).toBe(true);
    const storeDir = join(home, "plugin-state", "kontor", "capacity-history-v1");
    mkdirSync(storeDir, { recursive: true, mode: 0o700 });
    const records = {
      version: 1, hostId: "host", asOf: iso(D(2, 22)),
      usage: [{ id: "u1", account: accountA, at: iso(D(2, 1)), role: "Keeper", tokens: 100 }],
      charges: [{ id: "c1", account: accountA, at: iso(D(2, 1)), kind: "subscription", currency: "EUR", minor: 3000 }],
      waits: [
        { chat: "job1", account: accountA, ready: iso(D(2, 1)), started: iso(D(2, 2)), cause: "limit" },
        { chat: "job1", account: accountA, ready: iso(D(2, 1, 30)), started: iso(D(2, 2, 30)), cause: "outage" },
        { chat: "job2", account: accountA, ready: iso(D(2, 4, 5)), started: iso(D(2, 4, 15)), cause: "outage" },
        { chat: "job3", account: accountB, ready: iso(D(2, 4)), started: iso(D(2, 4, 20)), cause: "outage" },
      ],
      outages: [
        { provider: "Codex", start: iso(D(2, 1)), end: iso(D(2, 3)) },
        { provider: "Claude", start: iso(D(2, 4)), end: iso(D(2, 4, 30)) },
      ],
    };
    writeFileSync(join(storeDir, "records.json"), JSON.stringify(records), { mode: 0o600 });
    const reply = await h.call(readTimeline, { hostId: "host", agentId: null, range: range("2026-12-02") });
    if (reply.status !== "ok") throw new Error("missing timeline");
    expect(reply.data.recordState).toBe("recorded");
    const facts = reply.data.facts!;
    const report = accountLimits(reply.data, [], []);
    const scope = {
      start: Date.parse(reply.data.from), end: Date.parse(reply.data.to),
      keys: report.rows.map(row => row.key), filtered: false,
      intervals: report.rows.map(row => ({ key: row.key, spans: row.spans, provider: row.provider })),
    };
    const values = reportedFacts(facts, scope);
    expect(values.limitDelay).toBe(60 * M);
    expect(values.outageDelay).toBe(60 * M + 10 * M + 20 * M);
    // job1 limit [01:00,02:00) and outage [01:30,02:30) overlap and count once.
    expect(values.delay).toBe(90 * M + 10 * M + 20 * M);
    expect(values.incomplete).toEqual({ limit: false, outage: false });
    const codexIncident = values.outages.find(incident => incident.provider === "Codex" && incident.start === iso(D(2, 1)))!;
    expect(codexIncident).toMatchObject({ linkedChats: 1, linkedMs: 60 * M });
    const claudeIncident = values.outages.find(incident => incident.provider === "Claude")!;
    // job3 is an explicit outage wait on a Claude account that overlaps the Claude incident.
    // job2 overlaps the Claude incident in time but its account is Codex, so it is not linked.
    expect(claudeIncident).toMatchObject({ linkedChats: 1, linkedMs: 20 * M });
    // A route event is linked by matching source provider and exact incident time only.
    const event = {
      at: iso(D(2, 2)), reason: "unknown" as const, outcome: "switched" as const, continuation: null,
      route: { kind: "provider" as const, from: "Codex", to: "Claude", fromModel: null, toModel: null },
    };
    const linked = traceEvents([event], { ...scope, outages: values.outages });
    expect(linked[0]!.inOutage).toMatchObject({ provider: "Codex" });
    const outside = traceEvents([{ ...event, at: iso(D(2, 4)) }], { ...scope, outages: values.outages });
    expect(outside[0]!.inOutage).toBeNull();
    const otherProvider = traceEvents([{ ...event, route: { ...event.route, from: "Claude", to: "Codex" } }],
      { ...scope, outages: values.outages });
    expect(otherProvider[0]!.inOutage).toBeNull();
    // Incomplete waits make the affected delays unknown rather than silently dropping them.
    writeFileSync(join(storeDir, "records.json"), JSON.stringify({
      ...records, waits: [{ chat: "job1", account: accountA, ready: iso(D(2, 1)), started: null, cause: "limit" }],
    }), { mode: 0o600 });
    const incomplete = await h.call(readTimeline, { hostId: "host", agentId: null, range: range("2026-12-02") });
    if (incomplete.status !== "ok") throw new Error("missing timeline");
    const missing = reportedFacts(incomplete.data.facts, scope);
    expect(missing).toMatchObject({ delay: null, limitDelay: null, outageDelay: null, incomplete: { limit: true, outage: false } });
  }, 30000);
});

describe("durable bounded private route evidence", () => {
  it("persists route changes, continuations, reasons, readiness and automatic takeover proof across restart", async () => {
    const home = tempHome();
    const h = host(home, { routes: true, now: () => D(4, 12) });
    const identity = h.routes.identity!;
    const AT = D(4, 10);
    const start = AT, end = AT + 10_000;
    expect(await h.routes.rememberMove({
      host: "host", agent: "chat1", row: "row1", from: "claude", to: "codex",
      fromModel: "claude-opus-4-6", toModel: "gpt-5.4", start, end,
    })).toBe(true);
    const zerosubRow = {
      timestamp: iso(AT), item: { type: "plugin", pluginId: "zerosub", id: "row1", kind: "zerosub-switch", version: 1,
        data: { at: iso(AT), family: "claude", from: "private-first-account", to: "private-first-account",
          continued: false, outcome: "stayed", reason: "exhausted", continuedIn: null } },
    };
    const providerSwitch = {
      timestamp: iso(AT + 5_000), item: { type: "provider_switch", fromProvider: "claude", toProvider: "codex",
        fromModel: "claude-opus-4-6", toModel: "gpt-5.4", fromSessionId: "private-session", toSessionId: "private-session" },
    };
    const switchRow = {
      timestamp: iso(AT + 1_000), item: { type: "plugin", pluginId: "zerosub", id: "row2", kind: "zerosub-switch", version: 1,
        data: { at: iso(AT + 1_000), family: "codex", from: "private-account-a", to: "private-account-b", outcome: "switched",
          reason: "limit", continued: false, continuedIn: { agentId: "chat3", title: "private title" } } },
    };
    h.set({ timelines: { chat1: [zerosubRow, providerSwitch], chat2: [switchRow] } });
    const first = await h.call(readSwitches, { hostId: "host", agentId: "chat1" });
    expect(first.status).toBe("ok");
    if (first.status !== "ok") throw new Error("missing switches");
    expect(first.data.events.find(event => event.route?.kind === "provider")).toMatchObject({
      reason: "exhausted", route: { automatic: true, from: "Claude", to: "Codex", fromModel: "claude-opus-4-6", toModel: "gpt-5.4" },
    });
    const second = await h.call(readSwitches, { hostId: "host", agentId: "chat2" });
    if (second.status !== "ok") throw new Error("missing switches");
    expect(second.data.events[0]).toMatchObject({ reason: "limit", outcome: "switched", continuation: "chat3" });
    const storeDir = join(home, "plugin-state", "kontor", "capacity-history-v1");
    const file = join(storeDir, "route-evidence.json");
    expect(statSync(storeDir).mode & 0o777).toBe(0o700);
    expect(statSync(file).mode & 0o777).toBe(0o600);
    const raw = readFileSync(file, "utf8");
    for (const secret of ["chat1", "chat2", "chat3", "private-first-account", "private-account-a", "private-account-b", "private title", "private-session", "row1"]) {
      expect(raw).not.toContain(secret);
    }
    // Restart: new service and server, old in-memory receipts are gone.
    const restarted = host(home, { routes: true, now: () => D(4, 12) });
    restarted.set({ timelines: { chat1: [zerosubRow, providerSwitch] } });
    const again = await restarted.call(readSwitches, { hostId: "host", agentId: "chat1" });
    if (again.status !== "ok") throw new Error("missing switches");
    expect(again.data.events.find(event => event.route?.kind === "provider")).toMatchObject({
      reason: "exhausted", route: { automatic: true, from: "Claude", to: "Codex" },
    });
    // Recorded route events remain after the original timeline entries are gone.
    restarted.set({ timelines: { chat1: [], chat2: [] } });
    const recordedChat1 = await restarted.call(readSwitches, { hostId: "host", agentId: "chat1" });
    if (recordedChat1.status !== "ok") throw new Error("missing switches");
    expect(recordedChat1.data.recordedState).toBe("recorded");
    expect(recordedChat1.data.events.find(event => event.route?.kind === "provider")).toMatchObject({
      recorded: true, reason: "exhausted", route: { automatic: true, from: "Claude", to: "Codex" },
    });
    const recordedChat2 = await restarted.call(readSwitches, { hostId: "host", agentId: "chat2" });
    if (recordedChat2.status !== "ok") throw new Error("missing switches");
    expect(recordedChat2.data.events[0]).toMatchObject({
      recorded: true, reason: "limit", outcome: "switched", route: { kind: "account" },
    });
    expect(recordedChat2.data.events[0]!.continuation).toBeTruthy();
    expect(recordedChat2.data.events[0]!.continuation).not.toBe("chat3");
    // Host scoping: another host sees none of this host's evidence.
    const otherHost = await restarted.routes.read({ hostId: "other" });
    expect(otherHost).toMatchObject({ state: "recorded", events: [], receipts: [], routes: [], readiness: [] });
    // Routing observations record actual account changes and latest readiness.
    const routeState = (accountId: string, status: string) => routingState([
      { id: "a1", status: status === "limited" ? "limited" : "ready", windows: [weekly(D(9))] },
      { id: "a2", status: status === "limited" ? "ready" : "limited", windows: [weekly(D(9))] },
    ], [{ agentId: "agent1", family: "codex", accountId }]);
    restarted.set({ routing: routeState("a1", "ready") });
    expect((await restarted.call(readRouting, { hostId: "host", agentId: null })).status).toBe("ok");
    restarted.set({ routing: routeState("a2", "limited") });
    expect((await restarted.call(readRouting, { hostId: "host", agentId: null })).status).toBe("ok");
    const today = new Date().toISOString().slice(0, 10);
    const timeline = await restarted.call(readTimeline, { hostId: "host", agentId: null, range: range(today) });
    if (timeline.status !== "ok") throw new Error("missing timeline");
    expect(timeline.data.routeEvidence?.events.some(event => event.route?.kind === "account" &&
      event.reason === "unknown" && event.outcome === "switched" && !event.continuation)).toBe(true);
    expect(timeline.data.routeEvidence?.readiness.some(row => row.state === "limited")).toBe(true);
    const storedRoute = await restarted.routes.read({ hostId: "host", agentId: "agent1" });
    expect(storedRoute.routes).toHaveLength(1);
    expect(storedRoute.routes[0]).toMatchObject({ state: "ready" });
    expect(JSON.stringify(storedRoute.routes)).not.toContain("agent1");
    const finalRaw = readFileSync(file, "utf8");
    expect(finalRaw).not.toContain("agent1");
  }, 30000);

  it("caps the store, rejects non-private files and never breaks native switch history", async () => {
    const home = tempHome();
    const h = host(home, { routes: true, now: () => D(4, 12) });
    const events = Array.from({ length: 2100 }, (_, index) => ({
      at: iso(D(4, 1) + index * 1000), reason: "manual" as const, outcome: "switched" as const,
      continuation: null,
    }));
    expect(await h.routes.recordSwitches({ hostId: "host", agentId: "chat1", events, at: D(4, 12) })).toBe(true);
    const bounded = await h.routes.read({ hostId: "host", agentId: "chat1" });
    expect(bounded.partial).toBe(true);
    expect(bounded.events).toHaveLength(2000);
    expect(bounded.events[0]!.at).toBeGreaterThan(D(4, 1));
    const file = join(home, "plugin-state", "kontor", "capacity-history-v1", "route-evidence.json");
    // A wide-readable or unreadable file is reported unavailable without hiding native timeline events.
    chmodSync(file, 0o644);
    expect((await h.routes.read({ hostId: "host" })).state).toBe("unavailable");
    h.set({ timelines: { chat1: [{
      timestamp: iso(D(4, 10)), item: { type: "provider_switch", fromProvider: "claude", toProvider: "codex",
        fromModel: "claude-opus-4-6", toModel: "gpt-5.4", fromSessionId: "private", toSessionId: "private" },
    }] } });
    const degraded = await h.call(readSwitches, { hostId: "host", agentId: "chat1" });
    if (degraded.status !== "ok") throw new Error("missing switches");
    expect(degraded.data).toMatchObject({ recordedState: "unavailable", events: [{ route: { kind: "provider" } }] });
    chmodSync(file, 0o600);
    writeFileSync(file, "{not json", { mode: 0o600 });
    expect((await h.routes.read({ hostId: "host" })).state).toBe("unavailable");
    const degradedTimeline = await h.call(readTimeline, { hostId: "host", agentId: null, range: range("2026-12-04") });
    expect(degradedTimeline.status).toBe("ok");
    if (degradedTimeline.status !== "ok") throw new Error("missing timeline");
    expect(degradedTimeline.data.routeEvidence).toMatchObject({ state: "unavailable", events: [], readiness: [] });
    // Invalid route evidence is refused rather than overwritten.
    expect(await h.routes.rememberMove({ host: "host", agent: "chat1", row: "row1", from: "claude", to: "codex",
      fromModel: null, toModel: null, start: D(4, 10), end: D(4, 10) })).toBe(false);
    expect(readFileSync(file, "utf8")).toBe("{not json");
  });

  it("persists a Kontor move receipt through the automatic-move sink and matches only the exact move after restart", async () => {
    const home = tempHome();
    const h = host(home, { routes: true, now: () => D(4, 12) });
    const server = {} as PluginServerContext;
    const AT = D(4, 10);
    expect(await rememberMove(server, { host: "host", agent: "chat1", row: "row1", from: "claude", to: "codex",
      fromModel: "claude-opus-4-6", toModel: "gpt-5.4", start: AT, end: AT + 10_000 }, h.routes)).toBe(true);
    const stored = await h.routes.read({ hostId: "host" });
    expect(stored.receipts).toHaveLength(1);
    expect(JSON.stringify(stored)).not.toContain("row1");
    const restarted = host(home, { routes: true, now: () => D(4, 12) });
    const entries = [
      { timestamp: iso(AT), item: { type: "plugin", pluginId: "zerosub", id: "row1", kind: "zerosub-switch", version: 1,
        data: { at: iso(AT), family: "claude", from: "first", to: "first", outcome: "stayed", reason: "exhausted", continued: false, continuedIn: null } } },
      { timestamp: iso(AT + 5_000), item: { type: "provider_switch", fromProvider: "claude", toProvider: "codex",
        fromModel: "claude-opus-4-6", toModel: "gpt-5.4" } },
    ];
    const identity = restarted.routes.identity!;
    const durable = await restarted.routes.read({ hostId: "host", agentId: "chat1" });
    const durableEvidence = { events: durable.events, receipts: durable.receipts, truncated: false };
    const confirmed = recentSwitches(entries, "chat1", "host", identity, {} as PluginServerContext, durableEvidence);
    expect(confirmed.events.find(event => event.route?.kind === "provider")).toMatchObject({
      reason: "exhausted", route: { kind: "provider", from: "Claude", to: "Codex", automatic: true },
    });
    const wrongTarget = recentSwitches(entries.map(entry => entry.item.type === "provider_switch"
      ? { ...entry, item: { ...entry.item, toProvider: "opencode" } } : entry), "chat1", "host", identity, {} as PluginServerContext, durableEvidence);
    expect(wrongTarget.events.find(event => event.route?.kind === "provider")?.reason).toBe("unknown");
    const wrongTime = recentSwitches(entries.map(entry => entry.item.type === "provider_switch"
      ? { ...entry, timestamp: iso(AT + 30_000) } : entry), "chat1", "host", identity, {} as PluginServerContext, durableEvidence);
    expect(wrongTime.events.find(event => event.route?.kind === "provider")?.reason).toBe("unknown");
  });

  it("keeps history.json compatible when route evidence exists and validates native provider vocabulary", async () => {
    const home = tempHome();
    const h = host(home, { routes: true, now: () => D(4, 12) });
    expect(await h.routes.rememberMove({ host: "host", agent: "chat1", row: "row1", from: "claude", to: "codex",
      fromModel: null, toModel: null, start: D(4, 10), end: D(4, 10, 1) })).toBe(true);
    expect(await h.routes.recordSwitches({ hostId: "host", agentId: "chat1", events: [{
      at: iso(D(4, 10)), reason: "unknown", outcome: "switched", continuation: null,
      route: { kind: "provider", from: "Private vendor", to: "Codex", fromModel: null, toModel: null },
    }], at: D(4, 12) })).toBe(false);
    const storeDir = join(home, "plugin-state", "kontor", "capacity-history-v1");
    expect(existsSync(join(storeDir, "history.json"))).toBe(false);
    expect(h.routes.read).toBeTruthy();
    expect(readFileSync(join(storeDir, "route-evidence.json"), "utf8")).not.toContain("Private vendor");
  });
});

import { createHash } from "node:crypto";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { afterEach, describe, expect, it, vi } from "vitest";
import { contributeCapacity } from "../server/ai-capacity";
import { accountRouting, nativeReports, recentSwitches } from "../server/capacity-reports";
import { readStats, readProviders, readCapacity, readRouting, readSwitches, readTimeline, type CapacityScope } from "../shared/ai-capacity";
import type { OpaqueIdentity } from "../server/opaque-identity";

const identity: OpaqueIdentity = {
  key: (kind, host, ...parts) => kind[0] + createHash("sha256").update(JSON.stringify([host, ...parts])).digest("hex").slice(0, 17),
  tag: key => key.slice(-8),
};
const date = "2026-01-01T00:00:00Z";
const privateText = "redacted@example.invalid";
const window = { id: "weekly", label: "Weekly", usedPct: 76, resetsAt: date };
const report = { status: "available", windows: [window], planLabel: privateText };
const entry = { id: "a", sourceId: "codex", account: { label: privateText }, fetchedAt: date, report };
const account = { family: "codex", status: "ready", limitedUntil: null, label: privateText, usage: null };
const route = { agentId: "one", family: "codex", accountId: "second", pendingAccountId: "first" };
const state = { version: 1, accounts: [{ ...account, id: "first" }, { ...account, id: "second", status: "limited" }], agents: [route] };
const item = { type: "plugin", pluginId: "zerosub", kind: "zerosub-switch", version: 1,
  data: { at: date, family: "codex", from: privateText, to: privateText, continued: false, outcome: "stayed", reason: "limit", continuedIn: { agentId: "two", title: privateText } } };

describe("capacity projection", () => {
  it("keeps distinct reports per provider, filters other sources, and never exposes arbitrary fields", () => {
    const result = nativeReports([entry, { ...entry, id: "b", refresh: "manual", report: { status: "not_fetched" } },
      entry, { ...entry, sourceId: "storage" }, null], false, "local", identity);
    expect(result?.partial).toBe(true);
    expect(result?.rows).toHaveLength(2);
    expect(result?.rows[0]?.label).not.toBe(result?.rows[1]?.label);
    expect(result?.rows[1]).toMatchObject({ status: "not_fetched", manual: true, windows: [] });
    expect(JSON.stringify(result)).not.toContain(privateText);
    expect(nativeReports({}, false, "local", identity)).toBeNull();
  });
  it("does not promote empty, unavailable, stale, or model-specific windows to account availability", () => {
    const result = nativeReports([{ ...entry, refreshDeferred: true, successfulAt: date, fetchedAt: "later",
      report: { ...report, windows: [window, { ...window, id: "weekly_model", label: "Weekly · Opus", usedPct: 100 },
        { ...window, usedPct: null }, { ...window, usedPct: 75, remainingPct: 99 },
        { ...window, id: "x", label: privateText, usedPct: null, remainingPct: 5 }, { ...window, usedPct: -1 }] } },
      { ...entry, id: "b", report: { status: "unavailable", problem: { kind: "no_quota" }, windows: [window] } },
      { ...entry, id: "c", report: { status: "error", error: privateText } }], false, "local", identity);
    expect(result?.partial).toBe(true);
    expect(result?.rows[0]).toMatchObject({ asOf: date, cached: true, windows: [
      { label: "Weekly", left: 24, reset: date }, { label: "Weekly · Opus", left: 0 }, { left: null }, { left: null }, { left: 5 },
    ] });
    expect(result?.rows[1]).toMatchObject({ status: "no_quota", windows: [] });
    expect(result?.rows[2]).toMatchObject({ status: "error", windows: [] });
    expect(JSON.stringify(result)).not.toContain(privateText);
  });
  it("keeps only measured balances, suppresses private labels and normalizes duration windows", () => {
    const result = nativeReports([{ ...entry, sourceId: "zai", report: { ...report,
      windows: [{ ...window, id: "x", durationSeconds: 18000 }],
      balances: [{ label: privateText, remaining: 14, unit: "credits" }, { unit: "usd", remaining: "invalid" }] } }], false, "local", identity);
    expect(result).toMatchObject({ partial: true, rows: [{ windows: [{ label: "5 hours" }],
      balances: [{ remaining: 14, unit: "credits", reset: null }] }] });
    expect(JSON.stringify(result)).not.toContain(privateText);
  });
  it("links host sessions only to unambiguous current accounts", () => {
    const confirmed = { ...route, pendingAccountId: null };
    const result = accountRouting({ ...state, agents: [confirmed] }, null, "local", identity)!;
    expect(result.routes).toEqual([{ agentId: "one", account: result.rows[1]!.label }]);
    for (const agents of [[route], [confirmed, confirmed], [{ ...confirmed, family: "other" }], [{ ...confirmed, agentId: privateText }],
      [{ ...confirmed, accountId: "other" }], [{ ...route, pendingAccountId: route.accountId }]])
      expect(accountRouting({ ...state, agents }, null, "local", identity)?.routes).toEqual([]);
  });
  it("preserves duplicate basic sources without claiming per-row timestamps", () => {
    const basic = { providerId: "claude", displayName: privateText, ...report };
    expect(nativeReports([basic, basic], true, "local", identity)).toMatchObject({ partial: true, basic: true,
      rows: [{ label: "Claude · Report 1", asOf: null }, { label: "Claude · Report 2", asOf: null }] });
  });
  it("distinguishes current from pending, never joins by label or provider and rejects ambiguous routes", () => {
    const rows = accountRouting(state, null, "local", identity)!.rows;
    expect(accountRouting({ ...state, version: undefined }, "one", "local", identity)).toEqual({ rows: [rows[0]], destination: rows[1]!.label });
    expect(accountRouting({ ...state, agents: [{ ...route, pendingAccountId: null }] }, "one", "local", identity)?.rows).toEqual([rows[1]]);
    expect(accountRouting(state, "other", "local", identity)?.rows).toEqual([]);
    expect(JSON.stringify(rows)).not.toContain(privateText);
    for (const invalid of [{ version: 2 }, { agents: [route, route] }, { accounts: [state.accounts[1]] },
      { agents: [{ ...route, family: "claude" }] }, { agents: [{ ...route, pendingAccountId: undefined }] }])
      expect(accountRouting({ ...state, ...invalid }, "one", "local", identity)).toBeNull();
  });
  it("uses only the documented plugin envelope and follows even stayed continuations, never continued alone", () => {
    const result = recentSwitches([{ item }, { item: { ...item, pluginId: "other" } }, { item: { ...item, version: 2 } },
      { item: { ...item, data: { ...item.data, outcome: "pending", continuedIn: null, continued: true } } }], "one");
    expect(result).toEqual({ partial: true, events: [
      { at: date, reason: "limit", outcome: "pending", continuation: null },
      { at: date, reason: "limit", outcome: "stayed", continuation: "two" },
    ] });
    expect(recentSwitches([{ item }], "two").events[0]?.continuation).toBeNull();
  });
});

function harness() {
  const info = { serverId: "local", features: { usageSources: true } };
  const client = {
    connect: vi.fn(async () => {}), close: vi.fn(async () => {}), getLastServerInfoMessage: vi.fn(() => info),
    listUsageReports: vi.fn(async () => ({ reports: [entry] })), invokePluginRpc: vi.fn(async (): Promise<unknown> => state),
  };
  const refetch = vi.fn(async () => ({ agentId: "one", entries: [{ item }] }));
  const address = vi.fn(() => ({ serverId: "local", agentId: "one" }));
  const list = vi.fn(async () => ({ self: { serverId: "local" } }));
  const listUsage = vi.fn(async () => ({ providers: [{ providerId: "claude", ...report }] }));
  const paseo = { hosts: { list }, providers: { listUsage }, agents: { ref: () => ({ get address() { return address(); }, timeline: { refetch } }) } };
  type Handler = (scope: CapacityScope, context: { paseo: unknown }) => Promise<unknown>;
  const handlers = new Map<string, Handler>();
  const open = vi.fn(() => client);
  const usage = { providers: vi.fn(async () => ({ rows: [], partial: false })), stats: vi.fn(async () => null) };
  const empty = { from: date, to: date, series: [], coverage: [], limits: [], partial: false, truncated: false, reduced: false, sampleIntervalMs: 600000 };
  const history = {
    identity, sampleIntervalMs: 600000, isAvailable: () => true,
    recordReports: vi.fn(async () => true), recordRouting: vi.fn(async () => true),
    read: vi.fn(async ({ range }: { range: { from: string; to: string } }) => ({
      ...empty, from: `${range.from}T00:00:00.000Z`, to: `${range.to}T23:59:59.999Z`,
    })),
  };
  contributeCapacity({ handle: ({ name }: { name: string }, handler: Handler) => handlers.set(name, handler) } as unknown as PluginServerContext, open as never, usage, history as never, { sampling: false });
  const call = async (rpc: typeof readCapacity | typeof readRouting | typeof readSwitches, agentId: string | null = "one") =>
    rpc.output.parse(await handlers.get(rpc.name)!({ hostId: "local", agentId }, { paseo }));
  return { usage, handlers, paseo, client, call, open, address, list, refetch, listUsage, history };
}

describe("scoped capacity RPCs", () => {
  afterEach(() => vi.useRealTimers());
  it("binds both OpenCode methods to the self host before and after reading", async () => {
    const { usage, handlers, paseo, list } = harness();
    const input = { hostId: "local", agentId: null, days: 7 as const };
    list.mockResolvedValueOnce({ self: { serverId: "other" } });
    expect(await handlers.get(readStats.name)!(input, { paseo })).toEqual({ ...input, status: "unavailable" });
    expect(usage.stats).not.toHaveBeenCalled();
    expect(await handlers.get(readStats.name)!(input, { paseo })).toEqual({ ...input, status: "unsupported" });
    expect(usage.stats).toHaveBeenCalledWith(7);
    list.mockResolvedValueOnce({ self: { serverId: "local" } }).mockResolvedValueOnce({ self: { serverId: "other" } });
    expect(await handlers.get(readProviders.name)!({ hostId: "local", agentId: null }, { paseo })).toMatchObject({ status: "unavailable" });
    expect(usage.providers).toHaveBeenCalledTimes(1);
  });
  it("reads only on demand, using the exact agent without force refresh, and closes connections", async () => {
    const { client, call, open, listUsage } = harness();
    expect(open).not.toHaveBeenCalled();
    expect(await call(readCapacity)).toMatchObject({ status: "ok", agentId: "one", data: { rows: [{ windows: [{ left: 24 }] }] } });
    expect(client.listUsageReports).toHaveBeenCalledWith({ agentId: "one" });
    expect(client.invokePluginRpc).not.toHaveBeenCalled();
    expect(await call(readRouting)).toMatchObject({ status: "ok", data: { rows: [{ status: "ready" }] } });
    expect(client.invokePluginRpc).toHaveBeenCalledWith("zerosub", "zerosub.state", {});
    expect(client.close).toHaveBeenCalledTimes(2);
    expect(listUsage).not.toHaveBeenCalled();
  });
  it("never records a session-scoped read as a host-wide observation", async () => {
    const { call, history } = harness();
    expect(await call(readCapacity)).toMatchObject({ status: "ok", agentId: "one" });
    expect(await call(readRouting)).toMatchObject({ status: "ok", agentId: "one" });
    expect(history.recordReports).not.toHaveBeenCalled();
    expect(history.recordRouting).not.toHaveBeenCalled();
  });
  it("allows a slow healthy host-wide ZeroSub read and records only after the host self-check", async () => {
    vi.useFakeTimers();
    const { handlers, paseo, client, history } = harness();
    client.invokePluginRpc.mockImplementationOnce(async () => {
      await new Promise(resolve => setTimeout(resolve, 5000));
      return state;
    });
    history.recordRouting.mockImplementationOnce(async () => {
      // The self-check has already read the self host before this write.
      expect(paseo.hosts.list.mock.calls.length).toBeGreaterThanOrEqual(2);
      return true;
    });
    const pending = handlers.get(readRouting.name)!({ hostId: "local", agentId: null }, { paseo });
    await vi.advanceTimersByTimeAsync(5200);
    expect(readRouting.output.parse(await pending)).toMatchObject({ status: "ok", agentId: null });
    expect(history.recordRouting).toHaveBeenCalledOnce();
    expect(client.close).toHaveBeenCalledOnce();
  });
  it("allows a busy host's 18-second ZeroSub route within the production bound", async () => {
    vi.useFakeTimers();
    const { handlers, paseo, client, history } = harness();
    client.invokePluginRpc.mockImplementationOnce(async () => {
      await new Promise(resolve => setTimeout(resolve, 18_000));
      return state;
    });
    const pending = handlers.get(readRouting.name)!({ hostId: "local", agentId: null }, { paseo });
    await vi.advanceTimersByTimeAsync(18_100);
    expect(readRouting.output.parse(await pending)).toMatchObject({ status: "ok", agentId: null });
    expect(history.recordRouting).toHaveBeenCalledOnce();
    expect(client.close).toHaveBeenCalledOnce();
  });
  it("only falls back for the host and suppresses private errors", async () => {
    const { client, call, listUsage } = harness();
    client.connect.mockRejectedValue(new Error(privateText));
    expect(await call(readCapacity)).toEqual({ hostId: "local", agentId: "one", status: "unavailable" });
    expect(listUsage).not.toHaveBeenCalled();
    expect(await call(readCapacity, null)).toMatchObject({ status: "ok", data: { basic: true } });
    expect(listUsage).toHaveBeenCalledTimes(1);
  });
  it("rejects a different origin, connector or agent before or after reading", async () => {
    const { list, client, call, address } = harness();
    list.mockResolvedValueOnce({ self: { serverId: "other" } });
    expect((await call(readCapacity, null)).status).toBe("unavailable");
    expect(client.connect).not.toHaveBeenCalled();
    client.getLastServerInfoMessage.mockReturnValueOnce({ serverId: "other", features: { usageSources: true } });
    expect((await call(readRouting)).status).toBe("unavailable");
    expect(client.invokePluginRpc).not.toHaveBeenCalled();
    client.invokePluginRpc.mockImplementationOnce(async () => {
      client.getLastServerInfoMessage.mockReturnValueOnce({ serverId: "other", features: { usageSources: true } });
      return state;
    });
    expect((await call(readRouting)).status).toBe("unavailable");
    address.mockReturnValueOnce({ serverId: "local", agentId: "one" }).mockReturnValueOnce({ serverId: "local", agentId: "two" });
    expect((await call(readCapacity)).status).toBe("unavailable");
    address.mockReturnValueOnce({ serverId: "other", agentId: "one" });
    expect((await call(readCapacity)).status).toBe("unavailable");
  });
  it("allows a slow native snapshot without retrying a timed out host read", async () => {
    vi.useFakeTimers();
    const { client, call, listUsage } = harness();
    client.listUsageReports.mockImplementationOnce(async () => {
      await new Promise(resolve => setTimeout(resolve, 5400));
      return { reports: [entry] };
    });
    const slow = call(readCapacity, null);
    await vi.advanceTimersByTimeAsync(5500);
    expect((await slow).status).toBe("ok");
    client.listUsageReports.mockImplementationOnce(() => new Promise(() => {}));
    const hung = call(readCapacity, null);
    await vi.advanceTimersByTimeAsync(10100);
    expect((await hung).status).toBe("timeout");
    expect(listUsage).not.toHaveBeenCalled();
  });
  it("bounds ZeroSub separately, ignores new formats and keeps the host result", async () => {
    vi.useFakeTimers();
    const { client, call } = harness();
    client.invokePluginRpc.mockImplementationOnce(() => new Promise(() => {}));
    const pending = call(readRouting);
    expect((await call(readCapacity)).status).toBe("ok");
    await vi.advanceTimersByTimeAsync(2500);
    expect((await pending).status).toBe("timeout");
    expect(client.close).toHaveBeenCalledTimes(2);
    client.invokePluginRpc.mockResolvedValueOnce({ ...state, version: 9 });
    expect((await call(readRouting)).status).toBe("unsupported");
  });
  it("echoes the validated calendar range on a host timeline read", async () => {
    const { handlers, paseo, history } = harness();
    const input = {
      hostId: "local", agentId: null,
      range: { from: "2026-12-01", to: "2026-12-13", fromOffsetMinutes: 0, endOffsetMinutes: 0 },
    };
    const result = readTimeline.output.parse(await handlers.get(readTimeline.name)!(input, { paseo }));
    expect(result).toMatchObject({ status: "ok", hostId: "local", agentId: null, range: input.range });
    expect(history.read).toHaveBeenCalledWith({ hostId: "local", range: input.range });
  });
  it("reads a bounded canonical tail for this agent and rejects a mismatched page", async () => {
    const { call, refetch } = harness();
    expect(await call(readSwitches)).toMatchObject({ status: "ok", data: { events: [{ continuation: "two" }] } });
    expect(refetch).toHaveBeenCalledWith({ direction: "tail", projection: "canonical", limit: 100 });
    refetch.mockResolvedValueOnce({ agentId: "two", entries: [{ item }] });
    expect((await call(readSwitches)).status).toBe("unavailable");
  });
});

describe("private switch history", () => {
  const routeChange = { timestamp:date, item:{ type:"provider_switch", fromProvider:"claude", toProvider:"codex",
    fromModel:"claude-opus-4-6", toModel:"gpt-5.4", fromSessionId:privateText, toSessionId:privateText } };
  it("projects a confirmed provider change once, without guessing its reason", () => {
    const history = recentSwitches([routeChange,routeChange], "one", "local", identity);
    expect(history.events).toEqual([{ at:date, reason:"unknown",outcome:"switched",continuation:null,
      route:{ kind:"provider",from:"Claude",to:"Codex",fromModel:"claude-opus-4-6",toModel:"gpt-5.4" } }]);
    expect(JSON.stringify(history)).not.toContain(privateText);
    expect(readSwitches.output.safeParse({hostId:"local",agentId:"one",status:"ok",data:history}).success).toBe(true);
  });
  it("uses a host-scoped account key and respects continuation versus provider change", () => {
    const data = { ...item.data, from:"first",to:"second",outcome:"switched",continuedIn:null };
    const entries = [{item:{...item,data}}];
    const here = recentSwitches(entries,"one","local",identity);
    const elsewhere = recentSwitches(entries,"one","another",identity);
    expect(here.events[0]?.route).toEqual({kind:"account",from:identity.key("account","local","codex","first"),
      to:identity.key("account","local","codex","second")});
    expect(here.events[0]?.route).not.toEqual(elsewhere.events[0]?.route);
    expect(JSON.stringify(here)).not.toContain("second");
    expect(recentSwitches([{item}],"one","local",identity).events[0]).toMatchObject({outcome:"stayed",continuation:"two"});
    expect(recentSwitches([{item:{...item,data:{...data,toFamily:"claude"}}}],"one","local",identity).events[0]?.route?.to)
      .toBe(identity.key("account","local","claude","second"));
  });
  it("rejects unsupported or private model text, uncertain transitions and malformed dates", () => {
    const masked = { ...routeChange, item:{...routeChange.item,fromModel:privateText,toModel:"gpt-5.4-"+privateText} };
    const result = recentSwitches([masked,{...routeChange,timestamp:"2026-01-01"},
      {...routeChange,item:{...routeChange.item,toProvider:"claude"}},
      {...routeChange,item:{...routeChange.item,toProvider:privateText}}],"one","local",identity);
    expect(result.partial).toBe(true);
    expect(result.events).toHaveLength(1);
    expect(result.events[0]?.route).toMatchObject({fromModel:null,toModel:null});
    expect(JSON.stringify(result)).not.toContain(privateText);
  });
});

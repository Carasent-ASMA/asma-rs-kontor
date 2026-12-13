import type { PluginServerContext } from "@getpaseo/plugin/server";
import { afterEach, describe, expect, it, vi } from "vitest";
import { contributeCapacity } from "../server/ai-capacity";
import { accountRouting, nativeReports, recentSwitches } from "../server/capacity-reports";
import { readStats, readProviders, readCapacity, readRouting, readSwitches, type CapacityScope } from "../shared/ai-capacity";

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
      entry, { ...entry, sourceId: "storage" }, null]);
    expect(result?.partial).toBe(true);
    expect(result?.rows).toHaveLength(2);
    expect(result?.rows[0]?.label).not.toBe(result?.rows[1]?.label);
    expect(result?.rows[1]).toMatchObject({ status: "not_fetched", manual: true, windows: [] });
    expect(JSON.stringify(result)).not.toContain(privateText);
    expect(nativeReports({})).toBeNull();
  });
  it("does not promote empty, unavailable, stale, or model-specific windows to account availability", () => {
    const result = nativeReports([{ ...entry, refreshDeferred: true, successfulAt: date, fetchedAt: "later",
      report: { ...report, windows: [window, { ...window, id: "weekly_model", label: "Weekly · Opus", usedPct: 100 },
        { ...window, usedPct: null }, { ...window, usedPct: 75, remainingPct: 99 },
        { ...window, id: "x", label: privateText, usedPct: null, remainingPct: 5 }, { ...window, usedPct: -1 }] } },
      { ...entry, id: "b", report: { status: "unavailable", problem: { kind: "no_quota" }, windows: [window] } },
      { ...entry, id: "c", report: { status: "error", error: privateText } }]);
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
      balances: [{ label: privateText, remaining: 14, unit: "credits" }, { unit: "usd", remaining: "invalid" }] } }]);
    expect(result).toMatchObject({ partial: true, rows: [{ windows: [{ label: "5 hours" }],
      balances: [{ remaining: 14, unit: "credits", reset: null }] }] });
    expect(JSON.stringify(result)).not.toContain(privateText);
  });
  it("links host sessions only to unambiguous current accounts", () => {
    const confirmed = { ...route, pendingAccountId: null };
    const result = accountRouting({ ...state, agents: [confirmed] }, null)!;
    expect(result.routes).toEqual([{ agentId: "one", account: result.rows[1]!.label }]);
    for (const agents of [[route], [confirmed, confirmed], [{ ...confirmed, family: "other" }], [{ ...confirmed, agentId: privateText }],
      [{ ...confirmed, accountId: "other" }], [{ ...route, pendingAccountId: route.accountId }]])
      expect(accountRouting({ ...state, agents }, null)?.routes).toEqual([]);
  });
  it("preserves duplicate basic sources without claiming per-row timestamps", () => {
    const basic = { providerId: "claude", displayName: privateText, ...report };
    expect(nativeReports([basic, basic], true)).toMatchObject({ partial: true, basic: true,
      rows: [{ label: "Claude · Report 1", asOf: null }, { label: "Claude · Report 2", asOf: null }] });
  });
  it("distinguishes current from pending, never joins by label or provider and rejects ambiguous routes", () => {
    const rows = accountRouting(state, null)!.rows;
    expect(accountRouting({ ...state, version: undefined }, "one")).toEqual({ rows: [rows[0]], destination: rows[1]!.label });
    expect(accountRouting({ ...state, agents: [{ ...route, pendingAccountId: null }] }, "one")?.rows).toEqual([rows[1]]);
    expect(accountRouting(state, "other")?.rows).toEqual([]);
    expect(JSON.stringify(rows)).not.toContain(privateText);
    for (const invalid of [{ version: 2 }, { agents: [route, route] }, { accounts: [state.accounts[1]] },
      { agents: [{ ...route, family: "claude" }] }, { agents: [{ ...route, pendingAccountId: undefined }] }])
      expect(accountRouting({ ...state, ...invalid }, "one")).toBeNull();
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
  const usage = { providers: vi.fn(async () => ({ asOf: new Date().toISOString(), rows: [], partial: false })), stats: vi.fn(async () => null) };
  contributeCapacity({ handle: ({ name }: { name: string }, handler: Handler) => handlers.set(name, handler) } as unknown as PluginServerContext, open as never, usage);
  const call = async (rpc: typeof readCapacity | typeof readRouting | typeof readSwitches, agentId: string | null = "one") =>
    rpc.output.parse(await handlers.get(rpc.name)!({ hostId: "local", agentId }, { paseo }));
  return { usage, handlers, paseo, client, call, open, address, list, refetch, listUsage };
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
  it("reads a bounded canonical tail for this agent and rejects a mismatched page", async () => {
    const { call, refetch } = harness();
    expect(await call(readSwitches)).toMatchObject({ status: "ok", data: { events: [{ continuation: "two" }] } });
    expect(refetch).toHaveBeenCalledWith({ direction: "tail", projection: "canonical", limit: 100 });
    refetch.mockResolvedValueOnce({ agentId: "two", entries: [{ item }] });
    expect((await call(readSwitches)).status).toBe("unavailable");
  });
});

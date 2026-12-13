import { createHash } from "node:crypto";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { OpaqueIdentity } from "../server/opaque-identity";
import {
  capacitySampleIntervalMs, DEFAULT_CAPACITY_SAMPLE_MS, MIN_CAPACITY_SAMPLE_MS,
} from "../server/capacity-history";
import { sampleCapacityOnce, startCapacitySampling } from "../server/capacity-sampler";

const identity: OpaqueIdentity = {
  key: (kind, host, ...parts) => kind[0] + createHash("sha256").update(JSON.stringify([host, ...parts])).digest("hex").slice(0, 17),
  tag: key => key.slice(-8),
};
const state = {
  version: 1,
  accounts: [{
    id: "account-one", family: "codex", status: "ready", limitedUntil: null,
    usage: {
      fetchedAt: new Date().toISOString(),
      windows: [{ id: "weekly", label: "Weekly", usedPercent: 50, resetsAt: new Date(Date.now() + 3600000).toISOString(), minutes: 10080 }],
    },
  }],
  agents: [],
};

function history() {
  return {
    identity, sampleIntervalMs: 600_000, isAvailable: () => true,
    recordReports: vi.fn(async (_input: unknown) => true), recordRouting: vi.fn(async (_input: unknown) => true),
    read: vi.fn(async () => { throw new Error("not used"); }),
  };
}

function client(overrides: Record<string, unknown> = {}) {
  return {
    connect: vi.fn(async () => {}), close: vi.fn(async () => {}),
    getLastServerInfoMessage: vi.fn(() => ({ serverId: "local", features: { usageSources: true } })),
    listUsageReports: vi.fn(async () => ({ reports: [{ id: "secret" }] })),
    invokePluginRpc: vi.fn(async () => state),
    ...overrides,
  };
}

describe("passive capacity sampler", () => {
  afterEach(() => vi.useRealTimers());

  it("samples only already-observed ZeroSub state and never lists usage reports", async () => {
    const store = history(), host = client();
    expect(await sampleCapacityOnce({ history: store as never, open: () => host as never, now: () => Date.now() })).toBe(true);
    expect(host.listUsageReports).not.toHaveBeenCalled();
    expect(host.invokePluginRpc).toHaveBeenCalledExactlyOnceWith("zerosub", "zerosub.state", {});
    expect(host.getLastServerInfoMessage).toHaveBeenCalledTimes(2);
    expect(store.recordReports).not.toHaveBeenCalled();
    expect(store.recordRouting).toHaveBeenCalledOnce();
    expect(store.recordRouting.mock.calls[0]![0]).toMatchObject({ hostId: "local" });
    expect(host.close).toHaveBeenCalledOnce();
  });

  it("fails closed when the loopback client cannot be opened", async () => {
    const store = history();
    expect(await sampleCapacityOnce({ history: store as never, open: () => { throw new Error("missing optional module"); } })).toBe(false);
    expect(store.recordRouting).not.toHaveBeenCalled();
  });

  it("drops a result when the host identity changes before it is recorded", async () => {
    const store = history();
    const host = client();
    host.getLastServerInfoMessage.mockReturnValueOnce({ serverId: "local", features: { usageSources: true } })
      .mockReturnValueOnce({ serverId: "other", features: { usageSources: true } });
    expect(await sampleCapacityOnce({ history: store as never, open: () => host as never })).toBe(false);
    expect(store.recordRouting).not.toHaveBeenCalled();
  });

  it("suppresses a late completion after cleanup and clears its timers", async () => {
    vi.useFakeTimers();
    const store = history();
    let resolve!: (value: unknown) => void;
    const pending = new Promise(done => { resolve = done; });
    const host = client({ invokePluginRpc: vi.fn(() => pending) });
    const stop = startCapacitySampling({
      history: store as never, open: () => host as never, intervalMs: 60_000, firstDelayMs: 0,
    });
    await vi.advanceTimersByTimeAsync(1);
    expect(host.invokePluginRpc).toHaveBeenCalledOnce();
    stop();
    resolve(state);
    await vi.advanceTimersByTimeAsync(120_000);
    expect(store.recordRouting).not.toHaveBeenCalled();
    expect(host.invokePluginRpc).toHaveBeenCalledOnce();
  });

  it("keeps a busy host's valid 18-second response inside the 50/54 second bounds", async () => {
    vi.useFakeTimers();
    const store = history();
    const host = client({
      invokePluginRpc: vi.fn(async () => {
        await new Promise(resolve => setTimeout(resolve, 18_000));
        return state;
      }),
    });
    const pending = sampleCapacityOnce({ history: store as never, open: () => host as never });
    await vi.advanceTimersByTimeAsync(18_100);
    expect(await pending).toBe(true);
    expect(store.recordRouting).toHaveBeenCalledOnce();
    expect(host.close).toHaveBeenCalledOnce();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("suppresses a reply at the 54-second outer deadline and cleans up timers", async () => {
    vi.useFakeTimers();
    const store = history();
    const host = client({
      connect: vi.fn(async () => { await new Promise(resolve => setTimeout(resolve, 5000)); }),
      invokePluginRpc: vi.fn(async () => {
        await new Promise(resolve => setTimeout(resolve, 49_500));
        return state;
      }),
    });
    const pending = sampleCapacityOnce({ history: store as never, open: () => host as never });
    await vi.advanceTimersByTimeAsync(54_100);
    expect(await pending).toBe(false);
    expect(store.recordRouting).not.toHaveBeenCalled();
    expect(host.close).toHaveBeenCalledOnce();
    await vi.advanceTimersByTimeAsync(2000);
    expect(store.recordRouting).not.toHaveBeenCalled();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("keeps at most one sample in flight across interval ticks", async () => {
    vi.useFakeTimers();
    const store = history();
    let active = 0, peak = 0;
    const host = client({
      invokePluginRpc: vi.fn(async () => {
        active += 1;
        peak = Math.max(peak, active);
        await new Promise(resolve => setTimeout(resolve, 49_000));
        active -= 1;
        return state;
      }),
    });
    const stop = startCapacitySampling({
      history: store as never, open: () => host as never, intervalMs: 60_000, firstDelayMs: 0,
    });
    await vi.advanceTimersByTimeAsync(125_000);
    expect(peak).toBe(1);
    expect(host.invokePluginRpc).toHaveBeenCalledTimes(3);
    await vi.advanceTimersByTimeAsync(50_000);
    expect(active).toBe(0);
    stop();
  });

  it("allows a slow healthy sample and bounds the configured interval", async () => {
    vi.useFakeTimers();
    const store = history();
    const host = client({
      invokePluginRpc: vi.fn(async () => {
        await new Promise(resolve => setTimeout(resolve, 5000));
        return state;
      }),
    });
    const first = sampleCapacityOnce({ history: store as never, open: () => host as never });
    await vi.advanceTimersByTimeAsync(5200);
    expect(await first).toBe(true);
    expect(store.recordRouting).toHaveBeenCalledOnce();
    expect(capacitySampleIntervalMs({ KONTOR_PLUGIN_CAPACITY_SAMPLE_MS: "1000" })).toBe(DEFAULT_CAPACITY_SAMPLE_MS);
    expect(capacitySampleIntervalMs({ KONTOR_PLUGIN_CAPACITY_SAMPLE_MS: String(MIN_CAPACITY_SAMPLE_MS) })).toBe(MIN_CAPACITY_SAMPLE_MS);
  });
});

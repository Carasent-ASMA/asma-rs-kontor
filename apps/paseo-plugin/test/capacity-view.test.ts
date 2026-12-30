import { affected, cached, comparison, measure, metrics, money, remaining, warning } from "../client/provider-view";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { CapacityReports, CapacityRow } from "../shared/ai-capacity";
import { accountEventLabel, compactCount, freshness, HOST_WIDE_ROUTE_TIMEOUT_MS, observeCapacity, summary } from "../client/capacity-view";

const now = Date.parse("2026-11-15T00:00:00Z");
const at = (ms: number) => new Date(now + ms).toISOString();
const row: CapacityRow = {
  key: null, label: "Example", manual: false, asOf: at(-1), cached: false, until: null, status: "reported",
  windows: [{ key: null, label: "Weekly · Opus", left: 0, reset: at(1000) }],
};
const data: CapacityReports = { rows: [row], partial: false, basic: false };
const scope = { hostId: "host", agentId: "agent" };
const reply = { ...scope, status: "ok" as const, data };

describe("capacity summary", () => {
  it("counts empty windows, never routable or globally limited accounts", () => {
    expect(summary(data, now)).toBe("1 report · 1 window at limit");
    expect(summary({ ...data, rows: [{ ...row, windows: [] }] }, now)).toBe("1 report · Quota unknown · Partial");
    expect(summary({ ...data, rows: [{ ...row, status: "error" }] }, now)).toBe("1 report · Quota unknown · Partial");
    expect(summary({ ...data, rows: [{ ...row, windows: [{ key: null, label: "Weekly", left: null, reset: null }] }] }, now)).toBe("1 report · Quota unknown · Partial");
    expect(summary({ ...data, rows: [] }, now)).toBe("No AI reports");
    expect(summary({ ...data, rows: [], partial: true }, now)).toBe("No verified reports · Partial");
  });
  it("ages stale, cached, reset and future reports out of the current count", () => {
    expect(freshness({ ...row, asOf: at(-899999) }, now)).toBe("Recent");
    expect(freshness({ ...row, asOf: at(-900000) }, now)).toBe("Stale");
    expect(freshness({ ...row, asOf: at(1) }, now)).toBe("Freshness unknown");
    expect(freshness({ ...row, asOf: null }, now)).toBe("Freshness unknown");
    expect(freshness({ ...row, cached: true }, now)).toBe("Stale");
    expect(summary(data, now + 1000)).toBe("1 report · Quota unknown · 1 stale · Partial");
  });
});

describe("capacity read lifetime", () => {
  afterEach(() => vi.useRealTimers());
  it("keeps the host-wide route client budget above the 54-second server bound", () => {
    expect(HOST_WIDE_ROUTE_TIMEOUT_MS).toBe(56_000);
  });
  it("rejects another host or agent and never exposes transport errors", async () => {
    for (const changes of [{ hostId: "other" }, { agentId: null }, { agentId: "other" }]) {
      vi.useFakeTimers();
      const show = vi.fn();
      observeCapacity(scope, async () => ({ ...reply, ...changes }), show);
      await vi.advanceTimersByTimeAsync(1);
      expect(show).toHaveBeenCalledExactlyOnceWith("unavailable");
    }
    const show = vi.fn();
    observeCapacity(scope, async () => { throw new Error("private"); }, show);
    await vi.advanceTimersByTimeAsync(1);
    expect(show).toHaveBeenCalledExactlyOnceWith("unavailable");
  });
  it("ignores a late read after switching, including returning to the same host", async () => {
    vi.useFakeTimers();
    let resolve!: (value: typeof reply) => void;
    const pending = new Promise<typeof reply>(done => { resolve = done; });
    const show = vi.fn();
    const stop = observeCapacity(scope, () => pending, show);
    await vi.advanceTimersByTimeAsync(1);
    stop();
    observeCapacity(scope, async () => reply, show);
    await vi.advanceTimersByTimeAsync(1);
    resolve(reply);
    await vi.advanceTimersByTimeAsync(7000);
    expect(show).toHaveBeenCalledExactlyOnceWith(data);
  });
  it("times out a hanging read once without polling or accepting late success", async () => {
    vi.useFakeTimers();
    let resolve!: (value: typeof reply) => void;
    const pending = new Promise<typeof reply>(done => { resolve = done; });
    const show = vi.fn(), read = vi.fn(() => pending);
    observeCapacity(scope, read, show);
    await vi.advanceTimersByTimeAsync(6000);
    resolve(reply);
    await vi.advanceTimersByTimeAsync(60000);
    expect(show).toHaveBeenCalledExactlyOnceWith("timeout");
    expect(read).toHaveBeenCalledExactlyOnceWith(scope);
  });
});

describe("host comparison", () => {
  const usage = { input: 70, read: 25, write: 5, output: 20, reasoning: 2, cost: 0.25, steps: 1 };
  const provider = { label: "Example", connected: true, balance: { status: "measured" as const, asOf: at(0),
    amounts: [{ currency: "USD" as const, value: 0.0001 }], available: true } };
  it("keeps unpriced, history-only and zero-history rows separate from live balances", () => {
    const rows = comparison({ partial: false, rows: [provider, { ...provider, label: "Other" }] },
      { asOf: at(0), partial: false, range: null, sessions: 3, unpriced: 1, total: usage, models: [
        { ...usage, provider: "Example", model: "A" }, { ...usage, cost: null, provider: "Example", model: "B" },
        { ...usage, provider: "History", model: "C" },
      ] });
    expect(rows).toMatchObject([{ total: { cost: 0.25, input: 140, read: 50, write: 10, output: 40, reasoning: 4 }, unpriced: 1 },
      { total: null }, { provider: { connected: false, balance: null } }]);
    expect(remaining(provider, now).text).toBe("<$0.001");
    expect(remaining(rows[2]!.provider, now)).toMatchObject({ text: "—", depleted: false });
    expect(money(null)).toBe("Unknown");
    expect(money(0)).toBe("$0.00");
    expect(cached(usage)).toBe("25%");
    expect(cached({ ...usage, input: 0, read: 0, write: 0 })).toBe("Unknown");
    expect(metrics.map(m => measure(usage, m))).toEqual([100, 20, 0.25, 25]);
  });
  it("shows setup and quota states without an amount, observation time or depletion warning", () => {
    for (const [status, text, help] of [
      ["disabled", "Disabled", "management key"], ["not_configured", "Not configured", "management key"],
      ["unavailable", "Unavailable", "permissions"], ["unsupported", "Unsupported", "no supported"],
      ["quota", "Quota only", "Accounts"],
    ] as const) {
      const result = remaining({ ...provider, label: "OpenRouter", balance: { status } }, now);
      expect(result).toMatchObject({ text, depleted: false, detail: expect.stringContaining(help) });
      expect(result.detail).not.toMatch(/As of|Last read|\$/);
    }
    expect(remaining({ ...provider, label: "DeepSeek", balance: { status: "disabled" } }, now).detail).toContain("DeepSeek");
  });
  it("expires each measured balance and its warning together, independent of the stats period", () => {
    const empty = { ...provider, label: "OpenRouter", balance: { ...provider.balance, available: null, amounts: [{ currency: "USD" as const, value: 0 }] } };
    expect(remaining(empty, now + 899999)).toMatchObject({ text: "$0.00", depleted: true });
    expect(remaining(empty, now + 900000)).toMatchObject({ text: "Stale", depleted: false });
    for (const asOf of [at(1), "invalid"]) {
      const result = remaining({ ...empty, balance: { ...empty.balance, asOf } }, now);
      expect(result).toEqual({ text: "Unavailable", detail: expect.not.stringContaining("As of"), depleted: false });
    }
    const multi = { ...provider, label: "DeepSeek", balance: { ...provider.balance, available: false,
      amounts: [{ currency: "CNY" as const, value: 0 }, ...provider.balance.amounts] } };
    expect(remaining(multi, now)).toMatchObject({ text: "CNY 0.00 · <$0.001 · Insufficient", depleted: true });
    expect(remaining({ ...multi, balance: { ...multi.balance, available: true } }, now).depleted).toBe(false);
    const live = { partial: false, rows: [multi] };
    for (const cost of [0.01, 120]) {
      const stats = { asOf: at(0), partial: false, range: null, sessions: 1, unpriced: 0, total: { ...usage, cost },
        models: [{ ...usage, cost, provider: "DeepSeek", model: "A" }] };
      expect(remaining(comparison(live, stats)[0]!.provider, now)).toEqual(remaining(multi, now));
      expect(remaining(comparison(live, stats)[0]!.provider, now + 900000).depleted).toBe(false);
      expect(remaining(comparison("timeout", stats)[0]!.provider, now)).toMatchObject({ text: "—", depleted: false });
    }
  });
  it("shows low warnings only while current and only links confirmed restrictions", () => {
    const low = { ...row, windows: [{ key: null, label: "Weekly", left: 10, reset: at(1000) }] };
    expect(warning(low, now)).toMatchObject({ level: 2, reset: at(1000) });
    expect(warning(row, now)).toMatchObject({ level: 1 });
    expect(warning(low, now + 1000)).toBeNull();
    expect(warning({ ...low, cached: true }, now)).toBeNull();
    const state = { observedAt: at(0), routes: [{ agentId: "a", account: "Example" }], destination: null, rows: [row] };
    expect(affected(state, now).size).toBe(0);
    const limited = { ...state, rows: [{ ...row, status: "limited" as const, until: at(1000) }] };
    expect([...affected(limited, now)]).toEqual(["a"]);
    expect(affected(limited, now + 1000).size).toBe(0);
    expect(affected({ ...limited, observedAt: at(-900000) }, now).size).toBe(0);
    expect(freshness({ ...row, balances: [{ remaining: 1, unit: "credits", reset: at(0) }] }, now)).toBe("Stale");
  });
  it("rejects replies for another period", async () => {
    vi.useFakeTimers();
    try {
      const show = vi.fn();
      observeCapacity({ ...scope, days: 0 }, async () => ({ ...reply, days: 7 }), show);
      await vi.advanceTimersByTimeAsync(1);
      expect(show).toHaveBeenCalledWith("unavailable");
    } finally { vi.useRealTimers(); }
  });
});

describe("compact counts", () => {
  it.each([
    [0, "0"], [999, "999"], [1000, "1K"], [1500, "1.5K"], [12300, "12.3K"], [125000, "125K"],
    [999499, "999K"], [999500, "1M"], [999999, "1M"], [1000000, "1M"], [12345678, "12.3M"],
    [999499999, "999M"], [999999999, "1B"], [1000000000, "1B"], [1435000000, "1.44B"], [1400000000, "1.4B"],
  ] as const)("formats %i as %s", (n, expected) => expect(compactCount(n)).toBe(expected));
});

it("reports an account event separately from fleet recovery", () => {
  const event = { at: at(0), reason: "near_limit" as const, continuation: null };
  expect(accountEventLabel({ ...event, outcome: "pending" })).toBe("Account change pending · near limit");
  expect(accountEventLabel({ ...event, outcome: "switched" })).toBe("Account changed · near limit");
  expect(accountEventLabel({ ...event, outcome: "continued" })).toBe("Follow-up recorded · near limit");
});

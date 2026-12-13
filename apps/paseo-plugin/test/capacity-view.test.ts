import { afterEach, describe, expect, it, vi } from "vitest";
import type { CapacityReports, CapacityRow } from "../shared/ai-capacity";
import { freshness, observeCapacity, summary } from "../client/capacity-view";

const now = Date.parse("2026-11-15T00:00:00Z");
const at = (ms: number) => new Date(now + ms).toISOString();
const row: CapacityRow = {
  label: "Example", manual: false, asOf: at(-1), cached: false, until: null, status: "reported",
  windows: [{ label: "Weekly · Opus", left: 0, reset: at(1000) }],
};
const data: CapacityReports = { rows: [row], partial: false, basic: false };
const scope = { hostId: "host", agentId: "agent" };
const reply = { ...scope, status: "ok" as const, data };

describe("capacity summary", () => {
  it("counts empty windows, never routable or globally limited accounts", () => {
    expect(summary(data, now)).toBe("1 report · 1 window at limit");
    expect(summary({ ...data, rows: [{ ...row, windows: [] }] }, now)).toBe("1 report · Quota unknown · Partial");
    expect(summary({ ...data, rows: [{ ...row, status: "error" }] }, now)).toBe("1 report · Quota unknown · Partial");
    expect(summary({ ...data, rows: [{ ...row, windows: [{ label: "Weekly", left: null, reset: null }] }] }, now)).toBe("1 report · Quota unknown · Partial");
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

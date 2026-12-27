import { beforeEach, describe, expect, it, vi } from "vitest";
const box = await vi.hoisted(async () => ({ hooks: (await import("./hermes-scoping")).deferredReact(), read: vi.fn() }));
vi.mock("react", async (original) => ({ ...await original<typeof import("react")>(), useState: (...args: unknown[]) => (box.hooks.react.useState as Function)(...args), useEffect: (...args: unknown[]) => (box.hooks.react.useEffect as Function)(...args), useRef: (...args: unknown[]) => (box.hooks.react.useRef as Function)(...args) }));
vi.mock("@getpaseo/plugin/client", () => ({ useRpc: () => box.read }));
import { useUsageTotals, usageTotalsRequest } from "../client/use-navigator";
import { sessionEntry } from "./session-fixtures";
beforeEach(async () => { box.hooks = (await import("./hermes-scoping")).deferredReact(); box.read.mockReset(); });
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));
const a = sessionEntry("a");
describe("vendor cumulative refresh", () => {
  it("keeps the same sessions' counts visible throughout a turn refresh and the debounce", async () => {
    vi.useFakeTimers();
    try {
      const b = sessionEntry("b");
      const before = { a: { input: 1200, output: 0, source: "First" }, b: { input: 850, output: 24, source: "Other" } };
      const after = { ...before, a: { input: 1620, output: 20, source: "Next" } };
      box.read.mockResolvedValueOnce(before).mockImplementationOnce(() => new Promise(resolve => setTimeout(() => resolve(after), 1500)));
      const draw = (rows: typeof a[]) => box.hooks.render(() =>
        useUsageTotals(true, "host", rows, { coalesceMs: 300 }));
      const streaming = [{ ...a, activeTurn: true, telemetry: { lastUsage: { inputTokens: 420 } } }, b];
      draw([a, b]);
      await vi.advanceTimersByTimeAsync(300);
      expect(Object.fromEntries(draw([a, b]))).toEqual(before);
      expect(Object.fromEntries(draw(streaming))).toEqual(before);
      await vi.advanceTimersByTimeAsync(1200);
      expect(Object.fromEntries(draw(streaming))).toEqual(before);
      await vi.advanceTimersByTimeAsync(600);
      expect(Object.fromEntries(draw(streaming))).toEqual(after);
      expect(box.read).toHaveBeenCalledTimes(2);
    } finally { vi.useRealTimers(); }
  });

  it("keeps a recorded report during a bounded scan, but clears it on a definitive unknown", async () => {
    vi.useFakeTimers();
    try {
      const recorded = { input: null, output: null, source: "Partial", recordedChildUsage: {
        scope: "recorded-child-responses", label: "Recorded child response usage", qualification: "Excludes parent history; completeness and billing unverified.",
        input: 700, output: 15, total: 715, responses: 2,
      } };
      const unknown = { input: null, output: null, source: "Native session changed" };
      box.read.mockResolvedValueOnce({ a: recorded })
        .mockResolvedValueOnce({ a: { input: null, output: null, source: "incomplete bounded source read" } })
        .mockResolvedValueOnce({ a: unknown });
      const draw = (activeTurn: boolean) => box.hooks.render(() => useUsageTotals(true, "host", [{ ...a, activeTurn }]));
      draw(false); await vi.advanceTimersByTimeAsync(0);
      expect(draw(true).get("a")).toEqual(recorded);
      await vi.advanceTimersByTimeAsync(999);
      expect(draw(true).get("a")).toEqual(recorded);
      await vi.advanceTimersByTimeAsync(1);
      expect(draw(true).get("a")).toEqual(unknown);
      expect(box.read).toHaveBeenCalledTimes(3);
    } finally { vi.useRealTimers(); }
  });

  it("retains only unchanged rows when sessions move, disappear or switch providers", async () => {
    const b = sessionEntry("b");
    const initial = { a: { input: 45, output: 7, source: "A" }, b: { input: 90, output: 21, source: "B" } };
    box.read.mockResolvedValueOnce(initial).mockImplementation(() => new Promise(() => {}));
    const draw = (rows: typeof a[], host = "host") => box.hooks.render(() => useUsageTotals(true, host, rows));
    draw([a, b]); await settle();
    expect(Object.fromEntries(draw([b, a]))).toEqual(initial);
    expect(box.read).toHaveBeenCalledTimes(1);
    expect(Object.fromEntries(draw([{ ...a, provider: "claude" }, b]))).toEqual({ b: initial.b });
    expect(Object.fromEntries(draw([b, sessionEntry("c")]))).toEqual({ b: initial.b });
    expect(draw([b], "second-host").size).toBe(0);
    expect(draw([b]).size).toBe(0);
  });

  it("clears only the restarted thread, and never substitutes its latest-turn telemetry", async () => {
    const b = sessionEntry("b");
    const row = (sessionId: string) => ({ ...a, telemetry: {
      runtimeInfo: { provider: "codex", sessionId }, lastUsage: { inputTokens: 200 },
    } });
    box.read.mockResolvedValueOnce({ a: { input: 75, output: 2, source: "A" }, b: { input: 9, output: 0, source: "B" } })
      .mockRejectedValueOnce(new Error("offline"));
    const draw = (sessionId: string) => box.hooks.render(() => useUsageTotals(true, "host", [row(sessionId), b]));
    draw("one"); await settle();
    expect(draw("one").get("a")?.input).toBe(75);
    expect([...draw("two").keys()]).toEqual(["b"]);
    await settle();
    expect(draw("two").size).toBe(0);
  });

  it("reads again on a real usage/turn revision and discards a late previous result", async () => {
    const finish: Array<(value: unknown) => void> = [];
    box.read.mockImplementation(() => new Promise((resolve) => finish.push(resolve)));
    const draw = (activeTurn = false, host = "host-a") => box.hooks.render(() => useUsageTotals(true, host, [a, { ...a, activeTurn }]));
    expect(draw().size).toBe(0); expect(box.read).toHaveBeenCalledExactlyOnceWith({ agentIds: ["a"] });
    draw(true); expect(box.read).toHaveBeenCalledTimes(1);
    finish[0]!({ a: { input: 100, output: 5, source: "Old fixture" } });
    await box.read.mock.results.at(-1)?.value; await settle();
    expect(box.read).toHaveBeenCalledTimes(2);
    finish[1]!({ a: { input: 200, output: 7, source: "Fixture cumulative", scope: "provider-cumulative" } });
    await box.read.mock.results.at(-1)?.value; await settle();
    expect(draw(true).get("a")?.input).toBe(200);
    expect(draw(true, "host-b").size).toBe(0); expect(box.read).toHaveBeenCalledTimes(3);
  });
  it("does not refetch for unrelated streaming metadata and does refresh for usage, native identity or completed turns", () => {
    const usageTotalsRevision = (host: string, rows: typeof a[]) => usageTotalsRequest(host, rows).key;
    const entry = sessionEntry("a"), base = usageTotalsRevision("host-a", [entry]);
    expect(usageTotalsRevision("host-a", [{ ...entry, updatedAt: "later", title: "renamed" }])).toBe(base);
    expect(usageTotalsRevision("host-b", [entry])).not.toBe(base);
    expect(usageTotalsRevision("host-a", [{ ...entry, telemetry: { runtimeInfo: { provider: "codex", sessionId: "new-native-thread" } } }])).not.toBe(base);
    expect(usageTotalsRevision("host-a", [{ ...entry, activeTurn: true }])).not.toBe(base);
    expect(usageTotalsRevision("host-a", [{ ...entry, telemetry: { lastUsage: { inputTokens: 1 } } }])).not.toBe(base);
  });
  it("keeps disabled capabilities and failed reads unknown without a zero fallback", async () => {
    expect(box.hooks.render(() => useUsageTotals(false, "host", [a])).size).toBe(0); expect(box.read).not.toHaveBeenCalled();
    box.read.mockRejectedValue(Error("Fixture unavailable"));
    box.hooks.render(() => useUsageTotals(true, "host", [a])); await settle();
    expect(box.hooks.render(() => useUsageTotals(true, "host", [a])).size).toBe(0);
  });
});

it("continues incomplete scans at an unchanged key and stops after completion", async () => {
 vi.useFakeTimers();
 try {
  box.read.mockResolvedValueOnce({ a: { input: null, output: null, source: "Codex cumulative usage unavailable: incomplete bounded source read." } })
   .mockResolvedValue({ a: { input: 200, output: 8, source: "Qualified fixture" } });
  const draw = () => box.hooks.render(() => useUsageTotals(true, "same", [a]));
  draw(); await vi.advanceTimersByTimeAsync(1000);
  expect(box.read).toHaveBeenCalledTimes(2);
  expect(draw().get("a")?.input).toBe(200);
  await vi.advanceTimersByTimeAsync(5000); expect(box.read).toHaveBeenCalledTimes(2);
 } finally { vi.useRealTimers(); }
});

it("coalesces overlapping revisions into one read", async () => {
  vi.useFakeTimers();
  try {
    box.read.mockResolvedValue({ a: { input: 1, output: 1, source: "Fixture" } });
    const draw = (revision: string) => box.hooks.render(() => useUsageTotals(true, revision, [a], { coalesceMs: 300 }));
    draw("one"); draw("two"); draw("three");
    expect(box.read).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(300);
    await box.read.mock.results.at(-1)?.value;
    expect(box.read).toHaveBeenCalledTimes(1);
  } finally { vi.useRealTimers(); }
});

it("clears prior totals while paused and does not read for the paused host", async () => {
  box.read.mockResolvedValue({ a: { input: 12, output: 3, source: "Fixture" } });
  const draw = (host: string, paused: boolean) => box.hooks.render(() => useUsageTotals(true, host, [a], { paused }));
  draw("host-a:turn1", false); await settle();
  expect(draw("host-a:turn1", false).get("a")?.input).toBe(12);
  expect(draw("host-b:turn1", true).size).toBe(0);
  expect(box.read).toHaveBeenCalledTimes(1);
});

it("queues the latest revision while a slow read is in flight", async () => {
  const finish: Array<(value: unknown) => void> = [];
  box.read.mockResolvedValueOnce({ a: { input: 35, output: 0, source: "Initial" } })
    .mockImplementation(() => new Promise((resolve) => finish.push(resolve)));
  const draw = (inputTokens: number) => box.hooks.render(() => useUsageTotals(true, "host", [{ ...a, telemetry: { lastUsage: { inputTokens } } }]));
  draw(1); await settle();
  expect(draw(2).get("a")?.input).toBe(35);
  expect(draw(3).get("a")?.input).toBe(35);
  expect(draw(4).get("a")?.input).toBe(35);
  expect(box.read).toHaveBeenCalledTimes(2);
  finish[0]!({ a: { input: 50, output: 1, source: "Fixture" } });
  await box.read.mock.results.at(-1)?.value;
  await settle();
  expect(box.read).toHaveBeenCalledTimes(3);
  expect(draw(4).get("a")?.input).toBe(35);
  finish[1]!({ a: { input: 99, output: 2, source: "Fixture latest" } });
  await box.read.mock.results.at(-1)?.value; await settle();
  expect(draw(4).get("a")?.input).toBe(99);
});

it("coalesces debounced revisions that arrive faster than the debounce window", async () => {
  vi.useFakeTimers();
  try {
    box.read.mockResolvedValue({ a: { input: 1, output: 1, source: "Fixture" } });
    const revision = { current: "one" };
    const draw = () => box.hooks.render(() => useUsageTotals(true, revision.current, [a], { coalesceMs: 300 }));
    draw(); revision.current = "two"; draw(); revision.current = "three"; draw();
    expect(box.read).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(300);
    await box.read.mock.results.at(-1)?.value;
    expect(box.read).toHaveBeenCalledTimes(1);
  } finally { vi.useRealTimers(); }
});

it("does not overlap reads when paused and resumed while a deferred read is still pending", async () => {
  vi.useFakeTimers();
  try {
    const finish: Array<(value: unknown) => void> = [];
    box.read.mockImplementation(() => new Promise((resolve) => finish.push(resolve)));
    const paused = { current: false };
    const draw = () => box.hooks.render(() => useUsageTotals(true, "rev", [a], { paused: paused.current }));
    draw();
    expect(box.read).toHaveBeenCalledTimes(1);
    paused.current = true; draw();
    expect(box.read).toHaveBeenCalledTimes(1);
    paused.current = false; draw();
    expect(box.read).toHaveBeenCalledTimes(1);
    finish[0]!({ a: { input: 7, output: 1, source: "Fixture" } });
    await box.read.mock.results.at(-1)?.value;
    await vi.advanceTimersByTimeAsync(0);
    expect(box.read).toHaveBeenCalledTimes(2);
    finish[1]!({ a: { input: 9, output: 2, source: "Fixture resumed" } });
    await box.read.mock.results.at(-1)?.value;
    await vi.advanceTimersByTimeAsync(0);
    expect(draw().get("a")?.input).toBe(9);
  } finally { vi.useRealTimers(); }
});

it("defers a debounced revision that arrives after the coalesce window while a read is still in flight", async () => {
  vi.useFakeTimers();
  try {
    const finish: Array<(value: unknown) => void> = [];
    box.read.mockImplementation(() => new Promise((resolve) => finish.push(resolve)));
    const revision = { current: "one" };
    const draw = () => box.hooks.render(() => useUsageTotals(true, revision.current, [a], { coalesceMs: 300 }));
    draw();
    await vi.advanceTimersByTimeAsync(300);
    expect(box.read).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1_200);
    revision.current = "four"; draw();
    await vi.advanceTimersByTimeAsync(300);
    expect(box.read).toHaveBeenCalledTimes(1);
    finish[0]!({ a: { input: 1, output: 1, source: "Fixture" } });
    await box.read.mock.results.at(-1)?.value;
    await vi.advanceTimersByTimeAsync(0);
    expect(box.read).toHaveBeenCalledTimes(2);
    finish[1]!({ a: { input: 4, output: 4, source: "Fixture four" } });
    await box.read.mock.results.at(-1)?.value;
    await vi.advanceTimersByTimeAsync(0);
    expect(draw().get("a")?.input).toBe(4);
  } finally { vi.useRealTimers(); }
});

it("holds the runway slot until every totals batch settles", async () => {
  const finish: Array<(value: unknown) => void> = [];
  const fail: Array<(error: Error) => void> = [];
  const ids = Array.from({ length: 201 }, (_, index) => `id-${index}`);
  box.read.mockImplementation(({ agentIds }: { agentIds: string[] }) => {
    if (agentIds.length === 200) return new Promise((resolve) => finish.push(resolve));
    return new Promise((_, reject) => fail.push(reject));
  });
  const draw = () => box.hooks.render(() => useUsageTotals(true, "multi", ids.map(id => sessionEntry(id))));
  draw();
  expect(box.read).toHaveBeenCalledTimes(2);
  finish[0]!({ "id-0": { input: 1, output: 1, source: "Fixture" } });
  await settle();
  expect(box.read).toHaveBeenCalledTimes(2);
  fail[0]!(new Error("late batch failed"));
  await settle();
  expect([...draw().keys()]).toEqual(["id-0"]);
  expect(box.read).toHaveBeenCalledTimes(2);
});

it("cancels a pending continuation when capability is disabled", async () => {
 vi.useFakeTimers();
 try {
  box.read.mockResolvedValue({ a: { input: null, output: null, source: "incomplete bounded source read" } });
  box.hooks.render(() => useUsageTotals(true, "host", [a]));
  await vi.advanceTimersByTimeAsync(0);
  box.hooks.render(() => useUsageTotals(false, "host", [a]));
  await vi.advanceTimersByTimeAsync(2000); expect(box.read).toHaveBeenCalledTimes(1);
 } finally { vi.useRealTimers(); }
});

it("does not poll an empty exact source and recovers after append and usage revision", async () => {
 const fs = await import("node:fs/promises"), { join } = await import("node:path"), { tmpdir } = await import("node:os");
 const { createCodexUsageReader } = await import("../server/codex-usage");
 const root = await fs.mkdtemp(join(tmpdir(), "kontor-empty-source-"));
 const id = "00000000-0000-4000-8000-000000000001";
 vi.useFakeTimers();
 try {
  await fs.mkdir(join(root, "sessions"));
  const source = join(root, "sessions", `rollout-${id}.jsonl`);
  await fs.writeFile(source, "");
  const reader = createCodexUsageReader(root, join(root, "cache"));
  box.read.mockImplementation(async () => ({ a: await reader.read(id) }));
  const draw = (revision: string) => box.hooks.render(() => useUsageTotals(true, "host", [{ ...a, activeTurn: revision === "appended" }]));
  draw("empty"); await box.read.mock.results[0]!.value;
  await vi.advanceTimersByTimeAsync(5000);
  expect(box.read).toHaveBeenCalledTimes(1);
  expect(draw("empty").get("a")).toMatchObject({ input: null, source: expect.stringContaining("awaiting source") });
  await fs.appendFile(source, [
   JSON.stringify({ type: "session_meta", payload: { id, session_id: id, cli_version: "0.160.0", originator: "codex_cli_rs", source: "cli" } }),
   JSON.stringify({ type: "event_msg", timestamp: "2026-01-01T00:00:00.000Z", payload: { type: "token_count", info: { total_token_usage: { input_tokens: 200, output_tokens: 8, total_tokens: 208 } } } }),
  ].join("\n") + "\n");
  draw("appended"); await box.read.mock.results[1]!.value;
  await vi.advanceTimersByTimeAsync(5000);
  expect(box.read).toHaveBeenCalledTimes(2);
  expect(draw("appended").get("a")).toMatchObject({ input: 200, output: 8 });
 } finally { vi.useRealTimers(); await fs.rm(root, { recursive: true, force: true }); }
});

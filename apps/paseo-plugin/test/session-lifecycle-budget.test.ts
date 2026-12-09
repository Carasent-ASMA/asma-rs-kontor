import { mkdtemp, readFile, readdir, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setImmediate as realSetImmediate, setTimeout as realSetTimeout } from "node:timers";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { PaseoAgentListResult } from "@getpaseo/client";
import { createLifecycleService, type LifecycleClient } from "../server/session-lifecycle";
import { DEFAULT_RECOVERY_TARGET as target, LIFECYCLE_BUDGET_MS, LIFECYCLE_EXECUTE_BUDGET_MS, LIFECYCLE_READ_CONCURRENCY } from "../shared/session-lifecycle";

type Agent = PaseoAgentListResult["entries"][number]["agent"];
const delay = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));
const realTick = () => new Promise<void>((resolve) => realSetImmediate(resolve));
const realPause = (ms: number) => new Promise<void>((resolve) => realSetTimeout(resolve, ms));

function agent(id: string, patch: Partial<Agent> = {}): Agent {
  return { id, provider: "codex", model: "gpt-6.1-sol", effectiveThinkingOptionId: "xhigh", cwd: "/fixtures/checkout", workspaceId: "workspace-a",
    title: id, status: "idle", lastError: undefined, createdAt: "2001-01-01", updatedAt: "2001-01-01", lastUserMessageAt: null,
    capabilities: { supportsStreaming: true, supportsSessionPersistence: true, supportsDynamicModes: false, supportsMcpServers: true, supportsReasoningStream: true, supportsToolInvocations: true },
    currentModeId: "full-access", availableModes: [], pendingPermissions: [], persistence: { provider: "codex", sessionId: `history-${id}` }, labels: {},
    requiresAttention: false, attentionReason: null, attentionTimestamp: null, archivedAt: null, ...patch };
}

/** A deliberately slow host: pages and exact reads take wall time, and reads are counted while in flight. */
function slowClient(initial: Agent[], options: { pageDelayMs: number; refreshDelayMs: number; archiveDelayMs?: number }) {
  const records = new Map(initial.map((value) => [value.id, value]));
  let listCalls = 0, activeReads = 0, maxActiveReads = 0;
  const list = vi.fn(async (request?: Parameters<LifecycleClient["agents"]["list"]>[0]): Promise<PaseoAgentListResult> => {
    listCalls += 1;
    await delay(options.pageDelayMs);
    const includeArchived = request?.filter?.includeArchived ?? false;
    const rows = [...records.values()].filter((value) => includeArchived || value.archivedAt == null);
    const start = Number(request?.page?.cursor ?? 0), limit = request?.page?.limit ?? 200;
    const page = rows.slice(start, start + limit), more = start + limit < rows.length;
    return { requestId: "fixture", entries: page.map((value) => ({ agent: value, project: null })), pageInfo: { hasMore: more, nextCursor: more ? String(start + limit) : null, prevCursor: null } } as unknown as PaseoAgentListResult;
  });
  const refresh = vi.fn(async (id: string) => {
    activeReads += 1; maxActiveReads = Math.max(maxActiveReads, activeReads);
    try { await delay(options.refreshDelayMs); const value = records.get(id); return value ? { agent: value, project: null } : null; }
    finally { activeReads -= 1; }
  });
  const archive = vi.fn(async (id: string) => {
    await delay(options.archiveDelayMs ?? 1_000);
    const current = records.get(id)!; records.set(id, { ...current, status: "closed", archivedAt: "2026-10-21", activeTurn: undefined });
    return { archivedAt: "2026-10-21" };
  });
  const client: LifecycleClient = { agents: {
    list,
    ref: (id) => ({ refresh: () => refresh(id), send: async () => {}, archive: () => archive(id),
      timeline: { refetch: async () => ({ entries: [{ type: "user_message", text: "Fictional task context" }], error: null }) } }),
  }, providers: { snapshot: vi.fn<LifecycleClient["providers"]["snapshot"]>(async () => ({ requestId: "fixture", generatedAt: "now", entries: [{ provider: "codex", enabled: true, status: "ready", models: [{ provider: "codex", id: "gpt-6.1-sol", label: "Sol", thinkingOptions: [{ id: "xhigh", label: "Extra high" }] }] }] })) } };
  return { client, list, refresh, archive, records, counts: () => ({ listCalls, maxActiveReads, activeReads }) };
}

const roots: string[] = [];
afterEach(async () => {
  vi.useRealTimers();
  for (const root of roots.splice(0)) await rm(root, { recursive: true, force: true });
});
async function setup(client: LifecycleClient) {
  const root = await mkdtemp(join(tmpdir(), "kontor-lifecycle-budget-")); roots.push(root);
  return { root, service: createLifecycleService(client, root) };
}

/**
 * Advance fake time until `promise` settles or the budget elapses, then let an old (unbounded) handler finish so the
 * assertion is a budget failure rather than a hung test. Returns the fake time at which the promise settled.
 */
async function answerWithin<T>(promise: Promise<T>, budgetMs: number): Promise<{ value: T; answeredAt: number }> {
  const started = Date.now();
  let settled = false, answeredAt = 0, value: T | undefined;
  const observed = promise.then((result) => { settled = true; answeredAt = Date.now(); value = result; return result; });
  while (!settled && Date.now() - started < budgetMs) {
    // Advance only when a timer is pending; local fs work must not consume the fake wall.
    if (vi.getTimerCount() === 0) { await realPause(1); continue; }
    await vi.advanceTimersByTimeAsync(Math.min(1_000, budgetMs - (Date.now() - started)));
    await realTick();
  }
  // Let a real fs save started at the wall finish before judging the answer time.
  for (let index = 0; index < 20 && !settled; index++) await realPause(5);
  if (!settled) {
    // The old handler has no wall; settle it so the test reports the elapsed time instead of timing out.
    await vi.advanceTimersByTimeAsync(300_000);
    await observed;
  }
  return { value: value!, answeredAt };
}

describe("lifecycle RPC budget", () => {

  it("previews inside the budget, returns a row for every selected session, and marks unverified reads unknown", async () => {
    vi.useFakeTimers();
    const selected = Array.from({ length: 16 }, (_, index) => agent(`s${index}`));
    const filler = Array.from({ length: 684 }, (_, index) => agent(`f${index}`));
    const fake = slowClient([...selected, ...filler], { pageDelayMs: 2_000, refreshDelayMs: 5_000 });
    const { service } = await setup(fake.client);

    const started = Date.now();
    const { value: review, answeredAt } = await answerWithin(service.preview({ action: "archive", scope: "filtered", agentIds: selected.map((value) => value.id), target }), LIFECYCLE_BUDGET_MS);

    expect(answeredAt - started).toBeLessThanOrEqual(LIFECYCLE_BUDGET_MS);
    expect(review.rows).toHaveLength(16);
    expect(new Set(review.rows.map((row) => row.id))).toEqual(new Set(selected.map((value) => value.id)));
    const unknown = review.rows.filter((row) => row.availability?.state === "unknown");
    expect(unknown.length).toBeGreaterThan(0);
    for (const row of unknown) {
      expect(row.eligible).toBe(false);
      expect(row.category).toBe("unknown");
      expect(row.availability?.state).toBe("unknown");
      expect(row.reason).toMatch(/not verified/i);
    }
    expect(fake.counts().maxActiveReads).toBeLessThanOrEqual(LIFECYCLE_READ_CONCURRENCY);
    expect(fake.counts().maxActiveReads).toBeGreaterThan(1);
    // One inventory walk, four pages on this 700-row host.
    expect(fake.list).toHaveBeenCalledTimes(4);
  });

  it("writes nothing after preview answers while timed-out reads are still settling", async () => {
    vi.useFakeTimers();
    const selected = Array.from({ length: 16 }, (_, index) => agent(`s${index}`));
    const filler = Array.from({ length: 684 }, (_, index) => agent(`f${index}`));
    const fake = slowClient([...selected, ...filler], { pageDelayMs: 2_000, refreshDelayMs: 5_000 });
    const { root, service } = await setup(fake.client);

    const { value: review } = await answerWithin(service.preview({ action: "archive", scope: "filtered", agentIds: selected.map((value) => value.id), target }), LIFECYCLE_BUDGET_MS);
    expect(review.rows.some((row) => row.availability?.state === "unknown")).toBe(true);
    const files = await readdir(root);
    await vi.advanceTimersByTimeAsync(120_000);
    await realTick();
    expect(await readdir(root)).toEqual(files);
  });

  it("executes six items with at most one inventory walk per execute and inside the budget", async () => {
    vi.useFakeTimers();
    const selected = Array.from({ length: 6 }, (_, index) => agent(`s${index}`));
    const fake = slowClient([...selected, agent("other-a"), agent("other-b")], { pageDelayMs: 2_000, refreshDelayMs: 5_000, archiveDelayMs: 1_000 });
    const { service } = await setup(fake.client);

    const previewStart = Date.now();
    const { value: review, answeredAt: previewAnsweredAt } = await answerWithin(service.preview({ action: "archive", scope: "filtered", agentIds: selected.map((value) => value.id), target }), LIFECYCLE_BUDGET_MS);
    expect(previewAnsweredAt - previewStart).toBeLessThanOrEqual(LIFECYCLE_BUDGET_MS);

    for (const value of selected) {
      const before = fake.counts().listCalls, started = Date.now();
      const { value: row, answeredAt } = await answerWithin(service.execute(review.id, value.id), LIFECYCLE_EXECUTE_BUDGET_MS);
      expect(row.outcome).toBe("archived");
      expect(answeredAt - started).toBeLessThanOrEqual(LIFECYCLE_EXECUTE_BUDGET_MS);
      expect(fake.counts().listCalls - before).toBeLessThanOrEqual(1);
    }
    // One preview walk, then one shared walk for the whole batch.
    expect(fake.list).toHaveBeenCalledTimes(2);
  });

  it("dispatches when two slow pre-dispatch reads fit the larger execute wall", async () => {
    vi.useFakeTimers();
    const fake = slowClient([agent("a")], { pageDelayMs: 500, refreshDelayMs: 10_000, archiveDelayMs: 1_000 });
    const { service } = await setup(fake.client);

    const { value: review } = await answerWithin(service.preview({ action: "archive", scope: "filtered", agentIds: ["a"], target }), LIFECYCLE_BUDGET_MS);
    const started = Date.now();
    const { value: row, answeredAt } = await answerWithin(service.execute(review.id, "a"), LIFECYCLE_EXECUTE_BUDGET_MS);

    // Two 10 s pre-dispatch reads plus the 0.5 s walk fit the 25 s working wall, so the archive is sent.
    expect(fake.archive).toHaveBeenCalledTimes(1);
    expect(answeredAt - started).toBeLessThanOrEqual(LIFECYCLE_EXECUTE_BUDGET_MS);
    // The post-archive read also takes 10 s and outlives the wall; the dispatch is still uncertain for reconcile.
    expect(row.outcome).toBe("uncertain");
  });

  it("returns uncertain inside the budget when a native archive outlives it, and writes nothing after answering", async () => {
    vi.useFakeTimers();
    const fake = slowClient([agent("a")], { pageDelayMs: 2_000, refreshDelayMs: 5_000, archiveDelayMs: 40_000 });
    const { root, service } = await setup(fake.client);

    const { value: review } = await answerWithin(service.preview({ action: "archive", scope: "filtered", agentIds: ["a"], target }), LIFECYCLE_BUDGET_MS);
    const started = Date.now();
    const { value: row, answeredAt } = await answerWithin(service.execute(review.id, "a"), LIFECYCLE_EXECUTE_BUDGET_MS);

    expect(row.outcome).toBe("uncertain");
    expect(row.message).toMatch(/budget|time/i);
    expect(answeredAt - started).toBeLessThanOrEqual(LIFECYCLE_EXECUTE_BUDGET_MS);
    const files = await readdir(root);
    const bytes = Object.fromEntries(await Promise.all(files.map(async (name) => [name, await readFile(join(root, name), "utf8")])));
    const receipt = files.find((name) => name.startsWith("result-"));
    expect(receipt).toBeDefined();
    // The pre-dispatch intent row is durable; the late archive reply must not rewrite it.
    expect(JSON.parse(bytes[receipt!]!).outcome).toBe("intent");
    expect(files.some((name) => name.startsWith("intent-"))).toBe(true);
    await vi.advanceTimersByTimeAsync(120_000);
    await realTick();
    expect(await readdir(root)).toEqual(files);
    for (const name of files) expect(await readFile(join(root, name), "utf8")).toBe(bytes[name]);
  });
});

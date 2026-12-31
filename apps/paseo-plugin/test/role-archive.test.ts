import { randomUUID } from "node:crypto";
import { mkdtemp, readFile, readdir, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { AgentToolContext } from "@getpaseo/plugin/server";
import { afterEach, expect, it, vi } from "vitest";
import { createLifecycleService, type LifecycleClient } from "../server/session-lifecycle";
import { roleArchiveTool } from "../server/role-archive";

const dirs: string[] = [];
afterEach(async () => { for (const path of dirs.splice(0)) await rm(path, { recursive: true, force: true }); });
const lead = randomUUID(), id = randomUUID(), other = randomUUID(), host = "here";
const owner = { agentId: lead, cwd: "/desk", workspaceId: "lead" };
const labels = { role: "SWE", task: "DEMO-1", orchestration: "paseo-direct",
  "paseo.parent-agent-id": lead, "paseo.parent-server-id": host };
async function setup(change = {}) {
  const root = await mkdtemp(join(tmpdir(), "kontor-roles-")); dirs.push(root);
  const role = { id, labels, workspaceId: "team", provider: "codex", title: "Role", cwd: "/team", status: "idle", lastSettledTurnId: "one",
    createdAt: "2026-10-20", updatedAt: "2026-10-21", archivedAt: null as null | string, capabilities: {}, pendingPermissions: [], ...change };
  const agents = new Map<string, typeof role>([[id, role], [lead, { ...role, ...owner, id: lead, labels: { ...labels, role: "LSA", "paseo.parent-agent-id": undefined } } as unknown as typeof role]]);
  const archive = vi.fn(async (target: string) => {
    const after = { ...agents.get(target)!, status: "closed", archivedAt: "2026-10-21" };
    agents.set(target, after);
    return { agentId: target, archivedAt: after.archivedAt };
  });
  const queue = vi.fn(async () => ({ held: false, items: [] }));
  const page = { agentId: id, agent: { id, lastSettledTurnId: "one" }, projection: "projected", epoch: "1",
    error: null, gap: false, reset: false, staleCursor: false, hasOlder: false, hasNewer: false,
    entries: [{ turnId: "one", item: { type: "tool_call", name: "agent_message", status: "completed",
      agentMessage: { event: "message", sender: { id: lead }, text: "Readiness test only. No delivery assignment. Reply ready." } } },
      { turnId: "one", item: { type: "assistant_message", text: "ready" } }] };
  const controller = new AbortController();
  const ctx = { agent: { id: lead }, signal: controller.signal, paseo: {
    hosts: { list: async () => ({ self: { serverId: host } }) },
    agents: { list: async () => ({ entries: [...agents.values()].map(agent => ({ agent })), pageInfo: { hasMore: false } }),
      ref: (target: string) => ({ refresh: async () => agents.has(target) ? { agent: agents.get(target) } : null, queue: { list: queue },
        timeline: { refetch: async () => page }, archive: () => archive(target) }) },
  } };
  const report = { status: "ok", lead, agents: [{ id, assigned: false, settledTurnIds: ["one"], settledOrders: ["order"], eligible: true, reason: "" }] };
  const run = vi.fn(async () => ({ stdout: JSON.stringify(report), code: 0, stderr: "", failure: null }));
  const schedules = vi.fn(async () => ({ complete: true as const, hostId: host, schedules: [] }));
  const tool = roleArchiveTool(owner, { root, run, schedules });
  const execute = (agentIds = [id]) => tool.execute({ agentIds }, ctx as unknown as AgentToolContext);
  return { root, agents, role, archive, ctx, page, run, report, queue, schedules, execute, controller };
}

it("archives a settled readiness role once with the original lead and a separate receipt", async () => {
  const s = await setup();
  expect(await s.execute()).toMatchObject({ isError: false, text: expect.stringContaining("Archived") });
  expect(s.run).toHaveBeenCalledWith(expect.any(String), ["archive-check", "--lead", lead, "--agent", id], "");
  const file = (await readdir(s.root)).find(name => /^[a-f0-9-]{36}\.json$/.test(name))!;
  expect(JSON.parse(await readFile(join(s.root, file), "utf8")).archiveLead).toBe(lead);
  expect(await readdir(s.root)).not.toContain("latest.json");
  await s.execute();
  expect(s.archive).toHaveBeenCalledTimes(1);
});

it("archives the verified role in a mixed selection and reports the busy role separately", async () => {
  const s = await setup();
  s.report.agents[0]!.assigned = true;
  s.agents.set(id, { ...s.role, labels: { ...labels, operation: "order" } as typeof labels });
  s.page.entries = [];
  s.agents.set(other, { ...s.role, id: other, status: "running" });
  const reply = await s.execute([other, id]);
  expect(reply).toMatchObject({ isError: true, text: expect.stringContaining(other) });
  expect(s.archive.mock.calls).toEqual([[id]]);
});

it.each([
  { status: "running" }, { activeTurn: {} }, { waitingOn: 1 }, { backgroundWork: { count: 1 } }, { pendingPermissions: [{}] },
  { lastError: "failed" }, { background: true }, { parentAgentId: other }, { labels: { ...labels, role: "LSA" } },
  { labels: { ...labels, "paseo.parent-agent-id": other } }, { labels: { ...labels, "paseo.parent-server-id": "away" } },
  { labels: { ...labels, orchestration: "managed" } },
])("protects an ineligible role %j", async change => {
  const s = await setup(change);
  expect(await s.execute()).toMatchObject({ isError: true });
  expect(s.archive).not.toHaveBeenCalled();
});

it("refuses unknown or conflicting evidence, new children, cancellation and changes before dispatch", async () => {
  for (const change of [
    s => { s.report.agents[0]!.eligible = false; },
    s => { s.report.lead = other; },
    s => { s.report.agents[0]!.id = other; },
    s => { s.page.hasOlder = true; },
    s => { s.page.entries[1]!.item.text = "idle"; },
    s => { s.page.entries[0]!.item.agentMessage!.sender.id = other; },
    s => { s.page.entries[0]!.item.agentMessage!.text = "Continue work"; },
    s => { s.page.entries.splice(1, 0, { turnId: "one", item: { type: "tool_call", text: "other work" } }); },
    s => { s.report.agents[0]!.assigned = true; s.report.agents[0]!.settledOrders = ["order", "old"]; s.report.agents[0]!.settledTurnIds = ["older", "one"]; s.agents.set(id, { ...s.role, labels: { ...labels, operation: "order" } as typeof labels }); },
    s => { s.agents.set(id, { ...s.role, labels: { ...labels, fleet: "launching" } as typeof labels }); },
    s => { s.page.agent.lastSettledTurnId = "two"; },
    s => { s.queue.mockResolvedValue({ held: true, items: [] }); },
    s => { s.schedules.mockRejectedValue(new Error()); },
    s => { s.ctx.agent.id = other; },
    s => { s.agents.set(other, { ...s.role, id: other, labels: { ...labels, "paseo.parent-agent-id": id } }); },
    s => { s.queue.mockImplementation(async () => { s.agents.set(id, { ...s.role, status: "running" }); return { held: false, items: [] }; }); },
    s => { s.queue.mockImplementation(async () => { s.controller.abort(); return { held: false, items: [] }; }); },
  ] as Array<(s: Awaited<ReturnType<typeof setup>>) => void>) {
    const s = await setup();
    change(s);
    expect(await s.execute()).toMatchObject({ isError: true });
    expect(s.archive).not.toHaveBeenCalled();
  }
});

it("keeps missing IDs out of personal dismissals", async () => {
  const s = await setup();
  expect(await s.execute([other])).toMatchObject({ isError: true });
  expect((await readdir(s.root)).some(file => file.startsWith("local-absence-"))).toBe(false);
});

it("permits local parent bindings without a remote host and reconciles a lost reply without replay", async () => {
  const { "paseo.parent-server-id": _, ...local } = labels;
  const s = await setup({ labels: local });
  s.archive.mockRejectedValueOnce(new Error("disconnected"));
  expect(await s.execute()).toMatchObject({ isError: true });
  const manual = createLifecycleService(s.ctx.paseo as unknown as LifecycleClient, s.root);
  const review = await manual.read();
  expect(review?.unresolved).toEqual([{ reviewId: review?.id, agentId: id }]);
  await expect(manual.execute(review!.id, id)).rejects.toThrow("original archive caller");
  s.agents.set(id, { ...s.role, status: "closed", archivedAt: "2026-10-22" });
  expect((await manual.reconcile(review!.id, id)).outcome).toBe("archived");
  expect(s.archive).toHaveBeenCalledTimes(1);
});

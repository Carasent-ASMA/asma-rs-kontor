import * as config from "../server/config";
import { randomUUID } from "node:crypto";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { afterEach, expect, it, vi } from "vitest";
import * as host from "../server/paseo-host";
import * as lifecycle from "../server/session-lifecycle";
import * as catalog from "../server/provider-catalog";
import * as trusted from "../server/scoped-permission-goals";
import * as project from "../server/project-identity";
import * as prompts from "../server/session-prompts";
import { contributeTeamRuns } from "../server/team-runs";
import { archiveSeat, archiveSeats, readSeat, reference, selectable, snapshotSchema } from "../shared/team-runs";

const dirs: string[] = [];
afterEach(async () => {
  vi.restoreAllMocks();
  for (const path of dirs.splice(0)) await rm(path, { recursive: true, force: true });
});

async function setup() {
  const root = await mkdtemp(join(tmpdir(), "teams-archive-"));
  dirs.push(root);
  vi.spyOn(trusted, "resolveTrustedPaseoHome").mockReturnValue({ root } as trusted.TrustedPaseoHome);
  vi.spyOn(project, "projectIdentity").mockReturnValue({ key: "DEMO", organization: "demo", site: "https://example.test" });
  vi.spyOn(prompts, "readBinding").mockResolvedValue({ schema_version: 1, paseo_project: "desk", project_key: "DEMO", bound_at: new Date(0).toISOString() });
  vi.spyOn(lifecycle, "lifecycleRoot").mockReturnValue(root);
  const schedules = vi.fn(async () => ({ complete: true as const, hostId: "local", schedules: [] as host.HostSchedule[] }));
  vi.spyOn(host, "createCompleteScheduleReader").mockReturnValue(schedules);
  const lead = randomUUID(), id = randomUUID(), scope = { serverId: "local", workspaceId: "desk", lead };
  const member = { id, workspaceId: "desk", provider: "claude", model: "claude-opus-5-6", thinkingOptionId: "xhigh",
    title: "QA", cwd: "/desk", status: "closed", lastSettledTurnId: "one", createdAt: "2026-10-20", updatedAt: "2026-10-21",
    archivedAt: null as null | string, capabilities: {}, pendingPermissions: [] as object[],
    labels: { "paseo.parent-agent-id": lead, task: "DEMO-2", role: "QA" } };
  const agents = new Map<string, object>([[lead, { id: lead, workspaceId: "desk", cwd: "/desk", labels: { role: "LSA" } }], [id, member]]);
  const archive = vi.fn(async (agentId: string) => {
    member.archivedAt = "2026-10-22";
    return { agentId, archivedAt: member.archivedAt };
  });
  const queue = vi.fn(async () => ({ held: false, items: [] }));
  const page = { agentId: id, agent: member, projection: "canonical", epoch: "v1", error: null, gap: false, reset: false,
    staleCursor: false, hasNewer: false, entries: [
      { turnId: "old", item: { type: "assistant_message", text: "Old" } },
      { turnId: "one", item: { type: "assistant_message", text: "**Passed** all checks." } },
      { turnId: "one", item: { type: "reasoning", text: "Private" } },
    ] };
  const refetch = vi.fn(async () => page);
  const paseo = {
    hosts: { list: async () => ({ self: { serverId: "local" } }) },
    config: { get: async () => ({ config: {} }) },
    workspaces: { ref: (key: string) => ({ refresh: async () => ({ id: key, projectId: "desk" }) }) },
    agents: {
      ref: (key: string) => ({ refresh: async () => ({ agent: agents.get(key) }), archive: () => archive(key),
        queue: { list: queue }, timeline: { refetch } }),
      list: async ({ filter }: { filter: { labels?: Record<string, string> } }) => ({
        entries: [...agents.values()].filter(a => !filter.labels || (a as typeof member).labels["paseo.parent-agent-id"] === filter.labels["paseo.parent-agent-id"])
          .map(agent => ({ agent })), pageInfo: { hasMore: false },
      }),
    },
  };
  const context = { paseo, account: { service: false }, origin: { sessionId: "demo", transport: "local_ipc" } };
  const handlers = new Map<string, (input: object, context: object) => Promise<unknown>>();
  contributeTeamRuns({ handle(c: { name: string }, f: never) { handlers.set(c.name, f); } } as unknown as PluginServerContext);
  const call = (name: string, input: object, ctx: object = context) => handlers.get(name)!(input, ctx);
  const snapshot = snapshotSchema.parse(await call("teams.runs", { ...scope, candidates: [], discover: true }));
  const team = snapshot.runs[0]!, seat = reference(team, team.slots[0]!)!;
  const send = () => call(archiveSeat.name, { ...scope, seat, confirmed: true });
  return { member, agents, archive, queue, schedules, page, refetch, context, call, send, scope, seat, team };
}

it("loads only the focused seat's picker labels and the last settled assistant report", async () => {
  const s = await setup();
  expect(s.refetch).not.toHaveBeenCalled();
  vi.spyOn(catalog, "readProviderCatalog").mockResolvedValue({ entries: [{ provider: "claude", label: "Claude",
    models: [{ id: "claude-opus-5-6", label: "Opus 5.6", thinkingOptions: [{ id: "xhigh", label: "Extra High" }] }] }] } as unknown as catalog.ProviderCatalog);
  const inspect = () => s.call(readSeat.name, { ...s.scope, seat: s.seat });
  expect(await inspect()).toMatchObject({ report: "Passed all checks.", modelLabel: "Opus 5.6", providerLabel: "Claude", effortLabel: "Extra High" });
  s.page.entries.splice(1, 1);
  expect(await inspect()).toMatchObject({ report: null });
  s.page.agentId = randomUUID();
  s.page.entries.push({ turnId: "one", item: { type: "assistant_message", text: "Foreign" } });
  expect(await inspect()).toMatchObject({ report: null });
  expect(s.archive).not.toHaveBeenCalled();
});

it("requires operator confirmation, exact placement and fresh membership, archiving one leaf only once", async () => {
  const s = await setup();
  const input = { ...s.scope, seat: s.seat };
  await expect(s.call(archiveSeat.name, input)).rejects.toThrow();
  await expect(s.call(archiveSeat.name, { ...input, confirmed: true }, { ...s.context, account: { service: true } })).rejects.toThrow();
  for (const patch of [{ role: "AUD" }, { agentId: s.scope.lead }, { ticket: "DEMO-3" }, { slot: "wrong" }, { stamp: "0".repeat(64) }])
    expect(await s.call(archiveSeat.name, { ...input, seat: { ...s.seat, ...patch }, confirmed: true })).toMatchObject({ outcome: "skipped" });
  expect(s.archive).not.toHaveBeenCalled();
  expect(await s.send()).toMatchObject({ outcome: "archived" });
  expect(await s.send()).toMatchObject({ outcome: "skipped" });
  expect(s.archive).toHaveBeenCalledExactlyOnceWith(s.seat.agentId);
  expect(s.refetch).not.toHaveBeenCalled();
});

it("protects active work, requests, changed assignments, queues, schedules and children", async () => {
  const s = await setup();
  const slot = s.team.slots[0]!;
  expect(selectable(s.team, slot)).toEqual(s.seat);
  expect(selectable(s.team, { ...slot, protected: true })).toBeNull();
  for (const patch of [{ status: "running" }, { status: "initializing" }, { activeTurn: {} }, { pendingPermissions: [{}] },
    { background: true }, { internal: true }, { waitingOn: "reply" }, { nextTurnPending: true }, { localWaitingOn: "input" }, { backgroundWork: { count: 1 } },
    { lastSettledTurnId: "new" }, { labels: { role: "QA" } }]) {
    s.agents.set(slot.agentId!, { ...s.member, ...patch });
    expect(await s.send()).toMatchObject({ outcome: "skipped" });
  }
  s.agents.set(s.member.id, s.member);
  const child = randomUUID();
  s.agents.set(child, { ...s.member, id: child, labels: { "paseo.parent-agent-id": s.member.id } });
  expect(await s.send()).toMatchObject({ outcome: "skipped", message: expect.stringMatching(/child/) });
  s.agents.delete(child);
  s.schedules.mockResolvedValueOnce({ complete: true, hostId: "other", schedules: [] });
  expect(await s.send()).toMatchObject({ outcome: "skipped", message: expect.stringMatching(/Scheduled/) });
  s.queue.mockResolvedValueOnce({ held: true, items: [] });
  expect(await s.send()).toMatchObject({ outcome: "skipped", message: expect.stringMatching(/queued/) });
  s.queue.mockImplementationOnce(async () => { s.member.status = "running"; return { held: false, items: [] }; });
  expect(await s.send()).toMatchObject({ outcome: "skipped" });
  expect(s.archive).not.toHaveBeenCalled();
});

it("keeps an uncertain dispatch fenced instead of repeating it or claiming success", async () => {
  const s = await setup();
  s.archive.mockRejectedValueOnce(new Error("lost acknowledgement"));
  expect(await s.send()).toMatchObject({ outcome: "uncertain" });
  expect(await s.send()).toMatchObject({ outcome: "uncertain" });
  expect(s.archive).toHaveBeenCalledOnce();
});

it("distinguishes observed archive membership from unreported runtime closure", async () => {
  const s = await setup();
  s.archive.mockImplementationOnce(async agentId => {
    s.member.status = "idle";
    s.member.archivedAt = "2026-10-22";
    return { agentId, archivedAt: s.member.archivedAt };
  });
  expect(await s.send()).toMatchObject({ outcome: "archived", message: expect.stringMatching(/did not report runtime closure/) });
});

async function batch(size: number) {
  const s = await setup();
  const { agents } = s.context.paseo;
  const inventory = vi.spyOn(agents, "list");
  const scoped = config.readConfig();
  vi.spyOn(config, "readConfig").mockReturnValue({ ...scoped, paseoHost: "fixture" });
  for (let i = 1; i < size; i++) {
    const id = randomUUID();
    s.agents.set(id, { ...s.member, id, labels: { ...s.member.labels, task: "DEMO-" + (i + 2) } });
  }
  const snapshot = snapshotSchema.parse(await s.call("teams.runs", { ...s.scope, candidates: [], discover: true }));
  const seats = snapshot.runs.flatMap(run => run.slots.map(slot => reference(run, slot)!));
  expect(seats).toHaveLength(size);
  inventory.mockClear();
  const closeItems = vi.fn(async ({ agentIds }: { agentIds: string[]; terminalIds: string[] }) => ({
    agents: agentIds.map(agentId => {
      const member = s.agents.get(agentId) as typeof s.member;
      member.archivedAt = "2026-10-22";
      return { agentId, archivedAt: member.archivedAt };
    }).reverse(),
  }));
  const server = { serverId: "local" };
  const client = { connect: vi.fn(async () => {}), close: vi.fn(async () => {}), getLastServerInfoMessage: () => server, closeItems };
  vi.spyOn(host, "loadPublicHostConnector").mockResolvedValue({ createHostClient: () => client });
  const run = async (selected = seats) => archiveSeats.output.parse(await s.call(archiveSeats.name, {
    ...s.scope, seats: selected, confirmed: true,
  }));
  return { ...s, seats, closeItems, run, server, inventory };
}

it("archives twenty seats in two native requests with one preview and one final scan per chunk", async () => {
  const s = await batch(20);
  const result = [...await s.run(s.seats.slice(0, 15)), ...await s.run(s.seats.slice(15))];
  expect(result.map(r => r.agentId)).toEqual(s.seats.map(seat => seat.agentId));
  expect(result.every(r => r.outcome === "archived")).toBe(true);
  expect(s.closeItems.mock.calls.map(([input]) => input.agentIds.length)).toEqual([15, 5]);
  expect(s.closeItems.mock.calls.every(([input]) => input.terminalIds.length === 0)).toBe(true);
  expect(s.inventory.mock.calls.filter(([input]) => !input.filter.labels)).toHaveLength(4);
  expect(s.schedules).toHaveBeenCalledTimes(2);
  expect(s.queue).toHaveBeenCalledTimes(20);
  expect(s.archive).not.toHaveBeenCalled();
});

it("rejects unconfirmed, duplicate, oversized and service requests before any native work", async () => {
  const s = await batch(16);
  const input = { ...s.scope, seats: [s.seat] };
  await expect(s.call(archiveSeats.name, input)).rejects.toThrow();
  await expect(s.call(archiveSeats.name, { ...input, confirmed: true }, { ...s.context, account: { service: true } })).rejects.toThrow();
  await expect(s.run([s.seat, s.seat])).rejects.toThrow();
  await expect(s.run()).rejects.toThrow();
  expect(s.inventory).not.toHaveBeenCalled();
  expect(s.closeItems).not.toHaveBeenCalled();
});

it("drops protected, changed, held, scheduled and parent sessions without stranding their peers", async () => {
  const s = await batch(8);
  const id = (n: number) => s.seats[n]!.agentId;
  s.seats[0]!.stamp = "0".repeat(64);
  Object.assign(s.agents.get(id(1))!, { status: "running" });
  Object.assign(s.agents.get(id(2))!, { pendingPermissions: [{}] });
  const child = randomUUID();
  s.agents.set(child, { ...s.member, id: child, labels: { "paseo.parent-agent-id": id(3) } });
  s.schedules.mockResolvedValue({ complete: true, hostId: "local",
    schedules: [{ status: "active", target: { type: "agent", agentId: id(4) } }] });
  const ref = s.context.paseo.agents.ref;
  s.context.paseo.agents.ref = key => key === id(5)
    ? { ...ref(key), queue: { list: vi.fn(async () => ({ held: true, items: [] })) } } : ref(key);
  const result = await s.run();
  expect(result.slice(0, 6).every(r => r.outcome === "skipped")).toBe(true);
  expect(result.slice(6).every(r => r.outcome === "archived")).toBe(true);
  expect(s.closeItems.mock.calls[0]![0].agentIds.sort()).toEqual([id(6), id(7)].sort());
});

it("requires the correct host and a fresh inactive state immediately before dispatch", async () => {
  const s = await batch(2);
  s.server.serverId = "other";
  expect((await s.run()).every(r => r.outcome === "skipped")).toBe(true);
  s.server.serverId = "local";
  s.queue.mockImplementationOnce(async () => { s.member.status = "running"; return { held: false, items: [] }; });
  const rows = await s.run();
  expect(rows.find(r => r.agentId === s.member.id)?.outcome).toBe("skipped");
  expect(s.closeItems).toHaveBeenCalledTimes(1);
  expect(s.closeItems.mock.calls[0]![0].agentIds).not.toContain(s.member.id);
});

it("requires both native acknowledgement and exact readback, with no replay after partial or lost replies", async () => {
  const s = await batch(3);
  const [first, second] = s.seats;
  const archivedAt = "2026-10-22";
  s.closeItems.mockImplementationOnce(async () => {
    Object.assign(s.agents.get(first!.agentId)!, { archivedAt });
    return { agents: [first!, second!].map(({ agentId }) => ({ agentId, archivedAt })) };
  });
  expect((await s.run()).map(r => r.outcome)).toEqual(["archived", "uncertain", "uncertain"]);
  await s.run();
  expect(s.closeItems).toHaveBeenCalledOnce();
  expect(s.archive).not.toHaveBeenCalled();
});

it("keeps uncertain receipts when a batch response is lost and never falls back to individual writes", async () => {
  const s = await batch(2);
  s.closeItems.mockRejectedValueOnce(new Error("connection lost"));
  expect((await s.run()).map(r => r.outcome)).toEqual(["uncertain", "uncertain"]);
  await s.run();
  expect(s.closeItems).toHaveBeenCalledOnce();
  expect(s.archive).not.toHaveBeenCalled();
});

it("releases unsent intents when the host changes after preflight and permits fresh confirmation", async () => {
  const s = await batch(3);
  s.queue.mockImplementationOnce(async () => {
    s.server.serverId = "other";
    return { held: false, items: [] };
  });
  expect((await s.run()).every(r => r.outcome === "skipped")).toBe(true);
  expect(s.closeItems).not.toHaveBeenCalled();
  s.server.serverId = "local";
  expect((await s.run()).every(r => r.outcome === "archived")).toBe(true);
  expect(s.closeItems).toHaveBeenCalledOnce();
});

it.each(["before", "after"])("handles expiration %s the native batch call without an unhandled rejection", async phase => {
  const s = await batch(3);
  const now = Date.now;
  let offset = 0;
  vi.spyOn(Date, "now").mockImplementation(() => now() + offset);
  if (phase === "before") {
    s.queue.mockImplementationOnce(async () => { offset = 90_000; return { held: false, items: [] }; });
  } else {
    s.closeItems.mockImplementationOnce(async () => { offset = 90_000; throw new Error("late response"); });
  }
  const first = await s.run();
  expect(first.every(r => r.outcome === (phase === "before" ? "skipped" : "uncertain"))).toBe(true);
  expect(s.closeItems).toHaveBeenCalledTimes(phase === "before" ? 0 : 1);
  const second = await s.run();
  expect(second.every(r => (r.outcome === "archived") === (phase === "before"))).toBe(true);
  expect(s.closeItems).toHaveBeenCalledOnce();
});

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
import { archiveSeat, readSeat, reference, selectable, snapshotSchema } from "../shared/team-runs";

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
  const schedules = vi.fn(async () => ({ complete: true as const, hostId: "local", schedules: [] }));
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

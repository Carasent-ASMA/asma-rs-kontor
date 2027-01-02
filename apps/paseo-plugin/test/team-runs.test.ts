import { afterEach, expect, it, vi } from "vitest";
import { mkdirSync, realpathSync, symlinkSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { createHash, randomUUID } from "node:crypto";
import { z } from "zod";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import * as fleet from "../server/fleet";
import * as jira from "../server/session-create";
import * as trusted from "../server/scoped-permission-goals";
import * as project from "../server/project-identity";
import * as prompts from "../server/session-prompts";
import { placementTool, contributeTeamRuns, verifyEpicPath } from "../server/team-runs";
import { contributeGoals, goalFolder } from "../server/goals";
import { snapshotSchema } from "../shared/team-runs";

const roots: string[] = [], cleanup: (() => void)[] = [];
afterEach(() => {
  cleanup.splice(0).forEach(stop => stop());
  vi.restoreAllMocks(); vi.unstubAllEnvs();
  roots.splice(0).forEach(path => rmSync(path, { recursive: true, force: true }));
});

it("reserves from selected Fleet, binds idle children, rechecks owner, workspace, exact question and send claim", async () => {
  const root = mkdtempSync(join(tmpdir(), "team-test-"));
  roots.push(root);
  vi.stubEnv("XDG_STATE_HOME", root);
  vi.spyOn(trusted, "resolveTrustedPaseoHome").mockReturnValue({ root } as trusted.TrustedPaseoHome);
  vi.spyOn(project, "projectIdentity").mockReturnValue({ key: "DEMO", organization: "demo", site: "https://example.test" });
  let bound = true;
  vi.spyOn(prompts, "readBinding").mockImplementation(async (_, id) => bound || id === "desk" ?
    { schema_version: 1, paseo_project: id, project_key: "DEMO", bound_at: new Date(0).toISOString() } : null);
  const dir = join(root, "orchestration");
  mkdirSync(dir);
  writeFileSync(join(dir, "orchestration.yml"), "fleet: orchestration/custom.yml\nproject: {key: DEMO, tracker: {project_key: DEMO}}");
  writeFileSync(join(dir, "custom.yml"), "fixture");
  writeFileSync(join(dir, "tooling.yml"), "direct_delivery: {slot_roles: {first: QA, second: QA}}");
  const revision = createHash("sha256").update("fixture").digest("hex");
  const stdout = JSON.stringify({ revision, folder: root, active: true, bindings: { "team/custom/first": "a", "team/custom/second": "b" } });
  vi.spyOn(fleet, "runEditCommand").mockResolvedValue({ code: 0, stderr: "", stdout, failure: null });
  vi.spyOn(jira, "runJiraSearch").mockResolvedValue({ issues: [{ key: "DEMO-2", summary: "Save draft" }] } as Awaited<ReturnType<typeof jira.runJiraSearch>>);
  const lead = randomUUID(), id = randomUUID(), query = { serverId: "local", lead, workspaceId: "desk", candidates: [id] };
  const agents = new Map<string, object>([[lead, { id: lead, workspaceId: "desk", cwd: root, labels: { role: "LSA" } }]]);
  const send = vi.fn();
  const paseo = {
    hosts: { list: async () => ({ self: { serverId: "local" } }) },
    workspaces: { ref: (key: string) => ({ refresh: async () => ({ id: key, projectId: key }) }) },
    agents: { ref: (key: string) => ({ refresh: async () => ({ agent: agents.get(key) }), send, queue: { list: async () => ({ items: [], held: false }) } }) },
  };
  const owner = { agentId: lead, cwd: root, workspaceId: "desk" };
  const tool = placementTool(owner);
  expect(z.toJSONSchema(tool.input)).toHaveProperty("properties.command");
  const call = async (command: object, agent = lead) => {
    const result = await tool.execute({ command } as never, { agent: { id: agent }, signal: new AbortController().signal, paseo } as never);
    return result.isError ? null : JSON.parse(result.text!);
  };
  const request = "request-A", reserve = { request, action: "reserve", ticket: "DEMO-2", workspace: "ticket", templateId: "custom" };
  expect(await call(reserve, randomUUID())).toBeNull();
  bound = false;
  expect(await call(reserve)).toBeNull();
  bound = true;
  const run = await call(reserve);
  expect(run.slots.map((s: { role: string }) => s.role)).toEqual(["QA", "QA"]);
  expect(await call(reserve)).toEqual(run);
  const operation = run.slots[0].operation;
  const labels = { role: "QA", task: reserve.ticket, orchestration: "paseo-direct", "paseo.parent-agent-id": lead, "team.placement": "wrong" };
  const child = { id, labels, pendingPermissions: [], workspaceId: "ticket", createdAt: new Date().toISOString(), provider: "fixture", status: "idle", lastSettledTurnId: "ready", archivedAt: null as string | null };
  agents.set(id, child);
  const bind = { request, action: "bind", revision: 1, slot: "first", operation, agentId: id };
  expect(await call(bind)).toBeNull();
  labels["team.placement"] = operation;
  child.status = "running";
  expect(await call(bind)).toBeNull();
  child.status = "idle";
  expect((await call(bind)).revision).toBe(2);
  const progress = { ...bind, action: "progress", revision: 2, turn: "ready", state: "done", detail: "Reviewed" };
  expect(await call(progress)).toBeNull();
  child.lastSettledTurnId = "work";
  expect(await call(progress)).toBeNull();
  const handlers = new Map<string, (input: object, context: object) => Promise<unknown>>();
  const server = { handle(c: { name: string }, f: never) { handlers.set(c.name, f); }, addHook: () => () => {} } as unknown as PluginServerContext;
  const start = () => contributeGoals(server, { timers: false, root: goalFolder(), creationRoot: root, runEdit: async () => ({ code: 0, stdout: '{"status":"saved"}', stderr: "", failure: null }) });
  mkdirSync(goalFolder(), { recursive: true });
  contributeTeamRuns(server);
  const context = { paseo, account: { service: false }, origin: { sessionId: "personal", transport: "local_ipc" } };
  const lookup = () => handlers.get("teams.index")!({ serverId: "local", leads: [{ lead, workspaceId: "desk" }] }, context);
  expect(await lookup()).toEqual([lead]);
  const leadAgent = agents.get(lead)!;
  agents.delete(lead);
  expect(await lookup()).toEqual([]);
  agents.set(lead, leadAgent);
  const read = async () => snapshotSchema.parse(await handlers.get("teams.runs")!(query, context));
  await expect(handlers.get("teams.runs")!(query, { ...context, account: { service: true } })).rejects.toThrow();
  await expect(handlers.get("teams.runs")!({ ...query, serverId: "elsewhere" }, context)).rejects.toThrow();
  expect((await read()).runs[0]).toMatchObject({ title: "Save draft", slots: [{ state: "idle" }, { state: "unknown" }] });
  // No placement command for these sessions. Discover across pages and
  // workspaces, coalesce the repeated ticket, and retain every QA target.
  const extra = (ticket: string, status: string, parent = lead) => ({
    ...child, id: randomUUID(), labels: { role: "QA", task: ticket, "paseo.parent-agent-id": parent },
    workspaceId: "qa", status, title: "Testing",
  });
  const closed = extra("DEMO-2", "closed"), review = extra("DEMO-3", "initializing"), error = extra("DEMO-3", "error");
  Object.assign(closed, { effectiveThinkingOptionId: "xhigh", model: "claude-opus-5-6" });
  const pages = vi.fn(async ({ page }: { page: { cursor?: string } }) => page.cursor === undefined ?
    { entries: [child, closed, review].map(agent => ({ agent })), pageInfo: { hasMore: true, nextCursor: "more" } } :
    { entries: [closed, error, extra("DEMO-4", "running", randomUUID()), extra("OTHER-1", "idle")].map(agent => ({ agent })),
      pageInfo: { hasMore: false } });
  Object.assign(paseo.agents, { list: pages });
  const discover = async () => snapshotSchema.parse(await handlers.get("teams.runs")!({ ...query, candidates: [], discover: true }, context));
  const discovered = await discover();
  expect(pages).toHaveBeenCalledTimes(2);
  expect(discovered.allChildrenListed).toBe(false);
  expect((await read()).allChildrenListed).toBeUndefined();
  const page = (children: object[]) => ({ entries: children.map(agent => ({ agent })), pageInfo: { hasMore: false } });
  Object.assign(paseo.agents, { list: async () => page([child, closed, review, error]) });
  expect((await discover()).allChildrenListed).toBe(true);
  const manual = { ...extra("OTHER-1", "idle"), workspaceId: "desk", title: "Research notes", pendingPermissions: [{ id: "p" }] };
  const monitor = { ...extra("DEMO-7", "running"), workspaceId: "desk", title: "Build monitor", background: true };
  const excluded = [
    { ...monitor, id: randomUUID(), internal: true }, { ...monitor, id: randomUUID(), archivedAt: "yesterday" },
    { ...monitor, id: randomUUID(), parentAgentId: randomUUID() },
    { ...monitor, id: randomUUID(), labels: { ...monitor.labels, "paseo.parent-server-id": "foreign" } },
  ];
  Object.assign(paseo.agents, { list: async () => page([child, manual, monitor, ...excluded]) });
  const related = await discover();
  expect(related.ungrouped).toEqual([{ agentId: manual.id, workspaceId: "desk", title: "Research notes", state: "permission" }]);
  expect(related.backgroundSessions).toEqual([{ agentId: monitor.id, workspaceId: "desk", title: "Build monitor", state: "working" }]);
  expect(related.runs.some(r => r.ticket === "DEMO-7")).toBe(false);
  expect(related.allChildrenListed).toBe(false);
  expect(related.mobileCoverage).toBe(false);
  const display = handlers.get("teams.display")!;
  const renew = { action: "renew", serverId: "local", lead, workspaceId: "desk", ids: [id, manual.id] };
  await expect(display({ action: "probe" }, context)).resolves.toEqual({ version: 0, lead: null, ids: [] });
  await expect(display(renew, { ...context, account: { service: true } })).rejects.toThrow();
  await expect(display(renew, context)).resolves.toMatchObject({ ids: [] });
  Object.assign(paseo.agents, { list: async () => page([child, { ...manual, pendingPermissions: [] }, monitor]) });
  expect((await discover()).mobileCoverage).toBe(true);
  // One reserved placement is still unconfirmed.
  await expect(display(renew, context)).resolves.toMatchObject({ ids: [] });
  const freshLead = randomUUID();
  agents.set(freshLead, { ...leadAgent, id: freshLead });
  const attached = (a: typeof manual | typeof monitor | typeof closed) => ({
    ...a, pendingPermissions: [], labels: { ...a.labels, "paseo.parent-agent-id": freshLead },
  });
  Object.assign(paseo.agents, { list: async () => page([attached(closed), attached(manual), attached(monitor)]) });
  const active = { ...renew, lead: freshLead, ids: [closed.id, manual.id] };
  await expect(display(active, context)).resolves.toMatchObject({ ids: active.ids });
  await expect(display({ ...active, ids: [closed.id, monitor.id] }, context)).resolves.toMatchObject({ ids: [] });
  await expect(display({ ...active, ids: [closed.id, closed.id] }, context)).resolves.toMatchObject({ ids: [] });
  for (const hidden of excluded) expect(JSON.stringify(related)).not.toContain(hidden.id);
  const unlisted = { ...extra("DEMO-5", "idle"), workspaceId: null };
  Object.assign(paseo.agents, { list: async () => page([child, closed, review, error, unlisted]) });
  const mixed = await discover();
  expect(mixed.allChildrenListed).toBe(false);
  expect(JSON.stringify(mixed)).not.toContain(unlisted.id);
  Object.assign(paseo.agents, { list: pages });
  expect(discovered.runs.map(r => r.ticket)).toEqual(["DEMO-3", "DEMO-2"]);
  expect(discovered.runs[1]!.slots.map(s => s.agentId)).toEqual([id, null, closed.id]);
  expect(discovered.runs[1]!.slots.at(-1)).toMatchObject({ state: "closed", effort: "xhigh", model: "claude-opus-5-6" });
  expect(discovered.runs[0]!.slots.find(s => s.agentId === review.id)?.state).toBe("working");
  expect(discovered.runs[0]!.slots.find(s => s.agentId === error.id)?.state).toBe("blocked");
  expect(discovered.runs[0]!.decision).toBeNull();
  expect((await discover()).runs[0]!.id).toBe(discovered.runs[0]!.id);
  bound = false;
  expect((await discover()).runs).toEqual([]);
  bound = true;
  const goal = { owner: lead, id: "goal", version: 2, status: "needs", name: "Drafts", result: "Save drafts", merge: false, release: false,
    now: "Store where?", limit: null, epic: null, runs: 1, started: null, suggested: null, button: null, history: [] };
  const write = () => writeFileSync(join(goalFolder(), lead + ".json"), JSON.stringify(goal));
  write();
  const question = { goalId: goal.id, version: goal.version, question: goal.now };
  const decision = { ...question, slot: "first", kind: "Product", why: "Sync", reason: "Offline", recommended: 0,
    options: [{ label: "Device", consequence: "Offline" }, { label: "Cloud", consequence: "Sync" }] };
  expect((await call({ request, action: "decision", decision, revision: 2 })).revision).toBe(3);
  expect((await read()).runs[0]!.decision).toEqual(decision);
  expect((await discover()).runs.find(r => r.ticket === "DEMO-2")).toMatchObject({ id: run.id, revision: 3, decision });
  writeFileSync(join(goalFolder(), lead + ".json"), "{");
  const unreadable = (await read()).runs[0]!;
  expect(unreadable.decision).toBeNull();
  expect(unreadable.slots[0]!.protected).toBe(true);
  const { reference } = await import("../shared/team-runs");
  const seat = reference(unreadable, unreadable.slots[0]!)!;
  expect(await handlers.get("teams.archive")!({ serverId: "local", lead, workspaceId: "desk", seat, confirmed: true }, context))
    .toMatchObject({ outcome: "skipped", message: expect.stringMatching(/protected/) });
  write();
  const answer = { agentId: lead, ...question, text: "Device", team: { serverId: "local", workspaceId: "desk", revision: 3, runId: run.id } };
  const reply = (input = answer) => handlers.get("goals.reply")!(input, context);
  const goals = start(); cleanup.push(goals.stop);
  expect(await reply({ ...answer, text: "Other" })).toMatchObject({ sent: false });
  expect(await reply({ ...answer, team: { ...answer.team, revision: 1 } })).toMatchObject({ sent: false });
  goal.now = "Changed"; write();
  expect((await read()).runs[0]!.slots[0]!.protected).toBeUndefined();
  expect(await reply()).toMatchObject({ sent: false });
  goal.now = question.question; write();
  bound = false;
  expect(await reply()).toMatchObject({ sent: false });
  expect((await read()).runs).toEqual([]);
  bound = true;
  expect(send).not.toHaveBeenCalled();
  await Promise.all([reply(), reply()]);
  goals.stop(); cleanup.push(start().stop);
  await reply();
  expect(send).toHaveBeenCalledExactlyOnceWith("Device", expect.objectContaining({ activeTurnBehavior: "queue" }));
  child.archivedAt = new Date().toISOString();
  expect((await read()).runs[0]!.decision).toBeNull();
  expect(JSON.stringify(await call({ action: "list" }))).not.toContain(id);
});

it("allows a relocated data root and refuses linked ticket directories", () => {
  const base = realpathSync(mkdtempSync(join(tmpdir(), "epic-placement-")));
  roots.push(base);
  const root = join(base, "epic-projects"), link = join(base, "selected"), epic = "DEMO-1";
  const dir = join(root, epic, "DEMO-2");
  mkdirSync(dir, { recursive: true });
  symlinkSync(root, link);
  verifyEpicPath(link, join(link, epic, "DEMO-2"), epic, "DEMO-2");
  verifyEpicPath(link, dir, epic, "DEMO-2");
  mkdirSync(join(root, epic, "DEMO-4"));
  expect(() => verifyEpicPath(link, dir, epic, "DEMO-4")).toThrow();
  const other = join(root, epic, "DEMO-3");
  symlinkSync(dir, other);
  expect(() => verifyEpicPath(link, other, epic, "DEMO-3")).toThrow();
  expect(() => verifyEpicPath(link, dir, epic, "DEMO-3")).toThrow();
});

import { randomUUID } from "node:crypto";
import { existsSync, mkdtempSync, rmSync, symlinkSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import * as config from "../server/config";
import * as trusted from "../server/scoped-permission-goals";
import * as project from "../server/project-identity";
import * as prompts from "../server/session-prompts";
import { ownedChild, projectSlot, projectRuns } from "../server/team-runs";
import { command, placedLeads, placements, type Binding, type Evidence, type Mutation, type Placement,
  type Scope, type Template } from "../server/team-placement";

const owner: Scope = { serverId: "host-a", project: "DEMO", lead: randomUUID(), workspaceId: "lead-workspace", nativeProject: "desk" };
const target = { workspace: "ticket-workspace", projectId: "epic" };
const template = (name: string, roles: string[]): Template => ({
  id: name, name, revision: "r1", slots: roles.map((role, i) => ({ id: "seat-" + i, role })),
});
const duplicate = template("Two checks", ["QA", "QA"]);
let home: string;
beforeEach(() => { home = mkdtempSync(join(tmpdir(), "placement-")); });
afterEach(() => { vi.restoreAllMocks(); rmSync(home, { recursive: true, force: true }); });
const read = (scope = owner) => placements(home, scope);
function write(input: Mutation, evidence: Evidence = {}, scope = owner) {
  const action = command.parse(input);
  if (action.action === "list") throw new Error("Expected a change");
  return placements(home, scope, { input: action, evidence }).runs.find(r => r.request === input.request)!;
}
const reserveInput = (request: string, t = duplicate) => ({
  action: "reserve" as const, request, ticket: "DEMO-1", templateId: t.id, workspace: target.workspace,
});
function reserve(request: string, t = duplicate, scope = owner) {
  return write(reserveInput(request, t), { template: t, target, title: "Save a draft" }, scope);
}
const session = (r: Placement): Binding => ({
  agentId: randomUUID(), created: new Date(r.started + 1).toISOString(), provider: "example",
});
function pin(r: Placement, b: Binding, i = 0) {
  return { request: r.request, revision: r.revision, slot: r.slots[i]!.id, operation: r.slots[i]!.operation, agentId: b.agentId };
}
function bind(r: Placement, binding: Binding, i = 0, scope = owner) {
  return write({ ...pin(r, binding, i), action: "bind" }, { binding }, scope);
}
const decision = {
  slot: "seat-0", goalId: "goal", version: 7, question: "Where should drafts be stored?", kind: "Product" as const,
  why: "This controls availability.", reason: "Offline access matters.", recommended: 0,
  options: [{ label: "Device", consequence: "Offline" }, { label: "Server", consequence: "Shared" }],
};
const ask = (r: Placement) => ({ action: "decision" as const, request: r.request, revision: r.revision, decision });

describe("Direct team placement persistence", () => {
  it("keeps 19 exact placements across five variable rosters and never manufactures completion", () => {
    const teams = [
      template("Standard", ["SA", "SWE", "QA", "AUD"]), template("High-stakes", ["SA", "SWE", "QA", "AUD"]),
      template("UX", ["UX", "SWE", "QA", "AUD"]), template("Tickets basic", ["SWE", "QA"]),
      template("Plan, build and verify", ["SA", "SWE", "QA", "AUD", "UAT"]),
    ];
    const agents: string[] = [];
    for (const t of teams) {
      let r = reserve(t.name, t);
      expect(r.slots.map(({ id, role }) => ({ id, role }))).toEqual(t.slots);
      for (let i = 0; i < t.slots.length; i++) {
        const b = session(r);
        agents.push(b.agentId);
        r = bind(r, b, i);
        if (i === 2 && t.slots.length === 4) {
          expect(r.slots.filter(s => s.binding)).toHaveLength(3);
          expect(r.slots[3]!.binding).toBeUndefined();
        }
      }
    }
    const { revision, runs } = read();
    expect(revision).toBe(24);
    expect(new Set(runs.map(r => r.id)).size).toBe(5);
    const slots = runs.flatMap(r => r.slots);
    expect(slots.map(s => s.binding?.agentId)).toEqual(agents);
    expect(new Set(slots.map(s => s.operation)).size).toBe(19);
    expect(slots.every(s => !s.progress)).toBe(true);
  });

  it("pins repeated requests across reopen and rejects conflicting keys, templates and workspaces", () => {
    expect(read()).toEqual({ revision: 0, runs: [] });
    expect(existsSync(join(home, "plugin-state"))).toBe(false);
    const first = reserve("first"), second = reserve("second");
    expect(second.id).not.toBe(first.id);
    expect(first.slots[0]!.operation).not.toBe(first.slots[1]!.operation);
    expect(reserve("first")).toEqual(first);
    for (const patch of [{ ticket: "DEMO-2" }, { workspace: "other" }, { templateId: "other" }])
      expect(() => write({ ...reserveInput("first"), ...patch })).toThrow();
    const repeated = { ...duplicate, slots: [duplicate.slots[0]!, duplicate.slots[0]!] };
    expect(() => reserve("bad", repeated)).toThrow();
    expect(() => reserve("empty", template("Empty", []))).toThrow();
    expect(read()).toEqual({ revision: 2, runs: [first, second] });
    const candidates = [owner, { ...owner, lead: randomUUID() }, { ...owner, workspaceId: "other" }];
    const lookup = () => placedLeads(home, owner.serverId, owner.project, candidates);
    expect(lookup()).toEqual([owner.lead]);
    expect(placedLeads(home, "other", owner.project, candidates)).toEqual([]);
    expect(placedLeads(home, owner.serverId, "OTHER", candidates)).toEqual([]);
    write({ action: "retire", request: first.request, revision: first.revision });
    expect(lookup()).toEqual([owner.lead]);
    write({ action: "retire", request: second.request, revision: second.revision });
    expect(lookup()).toEqual([]);
  });

  it("reconciles an acknowledged bind once and fences a second writer with a stale snapshot", () => {
    const r = reserve("race"), one = session(r), two = session(r);
    const winner = bind(r, one);
    expect(bind(r, one)).toEqual(winner);
    expect(() => bind(r, two, 1)).toThrow();
    expect(() => bind(winner, two, 0)).toThrow();
    expect(() => bind(winner, one, 1)).toThrow();
    expect(() => write({ ...pin(winner, two, 1), action: "bind", operation: winner.slots[0]!.operation }, { binding: two })).toThrow();
    expect(() => write({ ...pin(winner, two, 1), action: "bind" }, { binding: session(r) })).toThrow();
    expect(() => bind(winner, { ...two, created: new Date(r.started - 1).toISOString() }, 1)).toThrow();
    expect(read()).toEqual({ revision: 2, runs: [winner] });
    expect(bind(winner, two, 1).slots.map(s => s.binding)).toEqual([one, two]);
  });

  it("isolates every scope dimension and refuses simultaneous claims on one host", () => {
    const first = reserve("same"), b = session(first);
    const occupied = bind(first, b);
    for (const patch of [{ lead: randomUUID() }, { project: "OTHER" }, { nativeProject: "other" },
      { workspaceId: "other" }, { serverId: "host-b" }]) {
      const scope = { ...owner, ...patch };
      expect(read(scope)).toEqual({ revision: 0, runs: [] });
      const second = reserve("same", duplicate, scope);
      const other = { ...session(second), agentId: b.agentId };
      if ("serverId" in patch) expect(bind(second, other, 0, scope).slots[0]!.binding).toEqual(other);
      else {
        expect(() => bind(second, other, 0, scope)).toThrow();
        expect(read(scope)).toEqual({ revision: 1, runs: [second] });
      }
      expect(read().runs).toEqual([occupied]);
    }
  });

  it("invalidates a question and its predecessor turn when moving an idle seat", () => {
    const a = reserve("a"), b = session(a), assigned = bind(a, b);
    const done = write({ ...pin(assigned, b), action: "progress", detail: "Passed", state: "done", turn: "v1" }, { binding: b, turn: "v1" });
    expect(done.slots[0]!.progress?.turn).toBe("v1");
    const old = write(ask(done)), next = reserve("new");
    const move = { ...pin(next, b), action: "move" as const, from: old.request, fromRevision: old.revision };
    expect(() => write({ ...move, fromRevision: done.revision }, { binding: b })).toThrow();
    expect(() => write(move, { binding: { ...b, provider: "changed" } })).toThrow();
    expect(read().runs).toEqual([old, next]);
    const successor = write(move, { binding: b, turn: "v1" });
    expect(() => write({ ...pin(successor, b), action: "progress", state: "done", detail: "Previous", turn: "v1" },
      { binding: b, turn: "v1" })).toThrow();
    expect(successor.slots[0]!.binding).toEqual(b);
    expect(successor.slots[0]!.progress).toBeUndefined();
    const original = read().runs[0]!;
    expect(original.revision).toBe(old.revision + 1);
    expect(original.decision).toBeUndefined();
    expect(original.slots[0]!.binding).toBeUndefined();
    expect(original.slots[0]!.progress).toBeUndefined();
    expect(original.slots[0]!.operation).not.toBe(old.slots[0]!.operation);
    expect(() => write(move, { binding: b })).toThrow();
    expect(() => write({ ...pin(old, b), action: "detach" })).toThrow();
    expect(read().runs).toEqual([original, successor]);
  });

  it("requires exact choices on a bound slot, invalidates old answers and rotates the operation before replacement", () => {
    const r = reserve("question"), b = session(r);
    expect(() => write(ask(r))).toThrow();
    const bound = bind(r, b);
    for (const patch of [{ slot: "other" }, { recommended: 2 }, { options: [decision.options[0]!, decision.options[0]!] }])
      expect(() => write({ ...ask(bound), decision: { ...decision, ...patch } })).toThrow();
    const pending = write(ask(bound));
    expect(pending.decision).toEqual(decision);
    const other = reserve("other"), occupied = bind(other, session(other));
    expect(() => write(ask(occupied))).toThrow();
    expect(() => write({ ...pin(pending, b), action: "detach", agentId: randomUUID() })).toThrow();
    const detached = write({ ...pin(pending, b), action: "detach" });
    expect(detached.decision).toBeUndefined();
    expect(detached.slots[0]!.binding).toBeUndefined();
    const replacement = session(detached);
    expect(() => write({ ...pin(detached, replacement), action: "bind", operation: pending.slots[0]!.operation }, { binding: replacement })).toThrow();
    const rebound = bind(detached, replacement);
    expect(rebound.slots[0]!.binding).toEqual(replacement);
    expect(() => write(ask(pending))).toThrow();
    const retired = write({ action: "retire", request: rebound.request, revision: rebound.revision });
    expect(retired.retired).toBe(true);
    expect(reserve("question")).toEqual(retired);
    expect(() => write(ask(retired))).toThrow();
  });

  it("retains the previous roster on a competing SQLite transaction and refuses linked state", () => {
    const r = reserve("busy"), b = session(r);
    const file = join(home, "plugin-state", "kontor", "team-placement-v1", "runs.sqlite");
    const writer = new DatabaseSync(file);
    try {
      writer.exec("BEGIN IMMEDIATE");
      expect(() => bind(r, b)).toThrow();
      expect(read().runs).toEqual([r]);
    } finally { writer.close(); }
    const winner = bind(r, b);
    const alternate = mkdtempSync(join(home, "other-"));
    symlinkSync(join(home, "plugin-state"), join(alternate, "plugin-state"));
    expect(() => placements(alternate, owner)).toThrow();
    expect(read().runs).toEqual([winner]);
  });
});

function specialist(b: Binding, patch = {}, labels = {}) {
  return {
    id: b.agentId, createdAt: b.created, provider: b.provider, model: "Example", workspaceId: target.workspace,
    parentAgentId: owner.lead, status: "idle", lastSettledTurnId: "turn-a", pendingPermissions: [],
    labels: { role: "QA", task: "DEMO-1", orchestration: "paseo-direct", ...labels }, ...patch,
  } as unknown as Parameters<typeof ownedChild>[0];
}

describe("Live placement projection", () => {
  it("rejects conflicting parents, foreign hosts, managed seats and invisible children", () => {
    const b = session(reserve("parent"));
    expect(ownedChild(specialist(b), owner)).toBe(true);
    for (const labels of [{ "paseo.parent-agent-id": randomUUID() }, { "paseo.parent-server-id": "host-b" },
      { "kontor.role_slot_id": "runtime-slot" }])
      expect(ownedChild(specialist(b, {}, labels), owner)).toBe(false);
    for (const patch of [{ id: owner.lead }, { parentAgentId: randomUUID() }, { background: true }, { internal: true },
      { archivedAt: b.created }, { parentAgentId: null }])
      expect(ownedChild(specialist(b, patch), owner)).toBe(false);
    const label = { "paseo.parent-agent-id": owner.lead };
    expect(ownedChild(specialist(b, { parentAgentId: null, internal: false }, label), owner)).toBe(true);
    expect(ownedChild(specialist(b, { parentAgentId: null }, { ...label, "paseo.parent-server-id": owner.serverId }), owner)).toBe(true);
    expect(ownedChild(specialist(b, { parentAgentId: null }, { ...label, "paseo.parent-server-id": "host-b" }), owner)).toBe(false);
  });

  it("withholds identifiers and model when a slot has no matching live session", () => {
    const r = reserve("unknown"), b = session(r), child = specialist(b);
    const bound = bind(r, b);
    const unknown = { state: "unknown", agentId: null, model: null };
    expect(projectSlot(owner, r, r.slots[0]!, child)).toMatchObject(unknown);
    expect(projectSlot(owner, bound, bound.slots[1]!, child)).toMatchObject(unknown);
    expect(projectSlot(owner, bound, bound.slots[0]!)).toMatchObject(unknown);
    for (const patch of [{ id: randomUUID() }, { createdAt: new Date(0).toISOString() }, { provider: "other" },
      { parentAgentId: randomUUID() }, { workspaceId: "other" }])
      expect(projectSlot(owner, bound, bound.slots[0]!, specialist(b, patch))).toMatchObject(unknown);
    for (const labels of [{ task: "DEMO-2" }, { role: "AUD" }, { orchestration: "kontor" }])
      expect(projectSlot(owner, bound, bound.slots[0]!, specialist(b, {}, labels))).toMatchObject(unknown);
    expect(projectSlot(owner, bound, bound.slots[0]!, child)).toMatchObject({ state: "idle", agentId: b.agentId, model: "Example" });
    const seat = (patch: object) => projectSlot(owner, bound, bound.slots[0]!, specialist(b, patch));
    const routed = JSON.stringify(["example-route", "openai/gpt-6.2"]);
    expect(seat({ runtimeInfo: { model: "default", extra: { runtimeModel: routed }, thinkingOptionId: "low" },
      thinkingOptionId: "high", effectiveThinkingOptionId: "xhigh" })).toMatchObject({ model: "openai/gpt-6.2", effort: "xhigh" });
    expect(seat({ thinkingOptionId: "high", runtimeInfo: { thinkingOptionId: "low" } }).effort).toBe("high");
    expect(seat({ runtimeInfo: { thinkingOptionId: "max" } }).effort).toBe("max");
    expect(seat({ model: "[invalid" }).model).toBeNull();
    expect(seat({})).not.toHaveProperty("effort");
  });

  it("shows completion only for the settled turn and prioritizes native permissions and live activity", () => {
    const r = reserve("active"), b = session(r), assigned = bind(r, b);
    const progress = { ...pin(assigned, b), action: "progress" as const, detail: "Passed", state: "done" as const, turn: "turn-a" };
    expect(() => write(progress, { binding: b })).toThrow();
    expect(() => write({ ...progress, turn: "turn-old" }, { binding: b, turn: "turn-a" })).toThrow();
    expect(() => write(progress, { binding: { ...b, provider: "changed" }, turn: "turn-a" })).toThrow();
    const done = write(progress, { binding: b, turn: "turn-a" });
    const projected = (patch: object) => projectSlot(owner, done, done.slots[0]!, specialist(b, patch));
    expect(projected({})).toMatchObject({ state: "done", detail: "Passed" });
    expect(projected({ lastSettledTurnId: "turn-b" }).state).toBe("idle");
    expect(projected({ lastSettledTurnId: null }).state).toBe("idle");
    expect(projected({ activeTurn: {} }).state).toBe("working");
    expect(projected({ backgroundWork: { runningCount: 1 } }).state).toBe("working");
    expect(projected({ waitingOn: "child" }).state).not.toBe("done");
    expect(projected({ backgroundWork: { count: 1 } }).state).not.toBe("done");
    expect(projected({ lastError: "failed" }).state).toBe("blocked");
    expect(projected({ attentionReason: "error" }).state).toBe("blocked");
    expect(projected({ attentionReason: "permission", status: "running" }).state).toBe("permission");
    expect(projected({ pendingPermissions: [{}] }).state).toBe("permission");
    expect(projected({ archivedAt: b.created }).state).toBe("unknown");
  });
});

it("discards an in-flight projection when the pinned roster changes during an agent refresh", async () => {
  vi.spyOn(config, "rawPaseoHome").mockReturnValue(home);
  vi.spyOn(trusted, "resolveTrustedPaseoHome").mockReturnValue({ root: home } as trusted.TrustedPaseoHome);
  vi.spyOn(project, "projectIdentity").mockReturnValue({ key: owner.project, organization: "Test", site: "https://example.test" });
  let projectKey = owner.project;
  vi.spyOn(prompts, "readBinding").mockImplementation(async (_, id) => [owner.nativeProject, target.projectId].includes(id)
    ? { schema_version: 1, paseo_project: id, project_key: id === owner.nativeProject ? owner.project : projectKey, bound_at: new Date().toISOString() } : null);
  const r = reserve("changing"), b = session(r), bound = bind(r, b);
  let detach = false;
  const api = {
    hosts: { list: async () => ({ self: { serverId: owner.serverId } }) },
    workspaces: { ref: (id: string) => ({
      refresh: async () => ({ id, projectId: id === owner.workspaceId ? owner.nativeProject : target.projectId }),
    }) },
    agents: { ref: (id: string) => ({ refresh: async () => {
      if (id === owner.lead) return { agent: { id, labels: { role: "LSA" }, workspaceId: owner.workspaceId } };
      if (detach) write({ ...pin(bound, b), action: "detach" });
      return { agent: specialist(b) };
    } }) },
  } as unknown as Parameters<typeof projectRuns>[0];
  const query = { serverId: owner.serverId, lead: owner.lead, workspaceId: owner.workspaceId };
  projectKey = "OTHER";
  expect(await projectRuns(api, query, [b.agentId])).toMatchObject({ runs: [], ungrouped: [] });
  projectKey = owner.project;
  const before = await projectRuns(api, query);
  expect(before.runs[0]!.slots[0]!.agentId).toBe(b.agentId);
  detach = true;
  await expect(projectRuns(api, query)).rejects.toThrow();
  detach = false;
  const after = await projectRuns(api, query, [b.agentId, b.agentId]);
  expect(after.runs[0]!.slots[0]!.state).toBe("unknown");
  expect(after.ungrouped.map(a => a.agentId)).toEqual([b.agentId]);
});

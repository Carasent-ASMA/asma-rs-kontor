import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it, vi } from "vitest";
import {
  DESK_SETUP_DEFAULTS,
  createFileDeskSetupIntentStore,
  executeDeskSetup,
  memoryDeskSetupIntentStore,
  planDeskSetup,
  type DeskSetupHost,
  type DeskSetupIntent,
  type DeskSetupInventory,
  type DeskSetupPlan,
} from "../server/desk-setup";

const directories = { adam: "/work/adam", tickets: "/work/tickets", "pr-review": "/work/pr-review", "pr-keeper": "/work/pr-keeper" } as const;
const freshInventory = (): DeskSetupInventory => ({ projects: [], workspaces: [] });
const planAt = (overrides: Partial<Parameters<typeof planDeskSetup>[0]> = {}) => planDeskSetup({
  hostId: "host-a", inventory: freshInventory(), fresh: true, installation: "fresh", directories, ...overrides,
}, "2026-12-31T10:00:00.000Z");

function planOf(overrides: Partial<Parameters<typeof planDeskSetup>[0]> = {}): Extract<DeskSetupPlan, { status: "plan" }> {
  const planned = planAt(overrides);
  if (planned.status !== "plan") throw new Error(`expected plan, got ${planned.reason}`);
  return planned;
}

type HostOptions = {
  rawBasename?: boolean;
  renameAvailable?: boolean;
  failProject?: boolean;
  failWorkspaceOnce?: boolean;
  duplicateProjectOnCreate?: boolean;
  createName?: string;
};

function mutableHost(initial: DeskSetupInventory = freshInventory(), options: HostOptions = {}) {
  let inventory: DeskSetupInventory = structuredClone(initial);
  const calls: string[] = [];
  let projectSeq = 0, workspaceSeq = 0;
  let failWorkspace = options.failWorkspaceOnce === true;
  const host: DeskSetupHost = {
    async createProject({ requestId, name, directory }) {
      calls.push(`project:${name}:${directory}:${requestId}`);
      if (options.failProject) throw new Error("host refused project");
      const id = `proj_${++projectSeq}`;
      if (options.duplicateProjectOnCreate) {
        inventory = { ...inventory, projects: [...inventory.projects, { id, name, directory }, { id: `${id}_dup`, name, directory }] };
        return { id };
      }
      const storedName = options.rawBasename ? (directory.split("/").at(-1) ?? name) : options.createName ?? name;
      inventory = { ...inventory, projects: [...inventory.projects, { id, name: storedName, directory }] };
      return { id };
    },
    async renameProject({ requestId, projectId, name }) {
      calls.push(`rename:${projectId}:${name}:${requestId}`);
      if (options.renameAvailable === false) throw new Error("host refused rename");
      inventory = { ...inventory, projects: inventory.projects.map((project) => project.id === projectId ? { ...project, name } : project) };
    },
    async createWorkspace({ requestId, projectId, name, directory }) {
      calls.push(`workspace:${projectId}:${name}:${directory}:${requestId}`);
      if (failWorkspace) { failWorkspace = false; throw new Error("host refused workspace"); }
      const id = `wks_${++workspaceSeq}`;
      inventory = { ...inventory, workspaces: [...inventory.workspaces, { id, projectId, name, directory }] };
      return { id };
    },
    async readback() { calls.push("readback"); return structuredClone(inventory); },
  };
  return { host, calls, inventory: () => inventory };
}

describe("four default desks on genuinely fresh setup", () => {
  it("plans the four idempotent defaults with exact directories and baseline exclusions on fresh setup only, respecting disabled or custom choices", () => {
    const first = planOf({ inventory: { projects: [{ id: "proj_user", name: "My project", directory: "/work/user" }], workspaces: [] } });
    expect(first.writes.map((write) => write.projectName)).toEqual(DESK_SETUP_DEFAULTS.map((desk) => desk.projectName));
    expect(first.writes.map((write) => write.directory)).toEqual(DESK_SETUP_DEFAULTS.map((desk) => directories[desk.id]));
    expect(first.writes.every((write) => write.workspaceName === "ADHOC")).toBe(true);
    expect(first.writes.every((write) => write.projectRequestId.includes(first.intentId) && write.workspaceRequestId.includes(first.intentId))).toBe(true);
    expect(first.excludedProjectIds).toEqual(["proj_user"]);
    expect(first.excludedWorkspaceIds).toEqual([]);

    const choices = planOf({ choices: { disabled: ["pr-keeper"], customNames: { tickets: "DESK • TICKET DESK" } } });
    expect(choices.writes.map((write) => write.projectName)).toEqual(["DESK • ADAM", "DESK • TICKET DESK", "DESK • PR REVIEW"]);
    expect(planAt({ choices: { disabled: ["adam", "tickets", "pr-review", "pr-keeper"] } })).toMatchObject({ status: "skip", writes: [] });
    expect(planAt({ choices: { customNames: { adam: "Same", tickets: "same" } } })).toMatchObject({ status: "skip", reason: expect.stringContaining("Ambiguous custom desk names") });
    expect(planAt({ choices: { customNames: { tickets: "   " } } })).toMatchObject({ status: "skip", reason: expect.stringContaining("blank") });
  });

  it("never plans automatic changes on upgrade, existing or partially configured hosts, and preserves unrelated Paseo projects", () => {
    expect(planAt({ fresh: false, installation: "upgrade" })).toMatchObject({ status: "skip", writes: [] });
    expect(planAt({ fresh: false, installation: "existing" })).toMatchObject({ status: "skip", writes: [] });
    expect(planAt({ fresh: true, installation: "upgrade" })).toMatchObject({ status: "skip", writes: [] });
    // A fresh Kontor setup on a host that already has unrelated Paseo projects is still fresh.
    const unrelated = { projects: [{ id: "proj_user", name: "My project", directory: "/work/user" }], workspaces: [{ id: "wks_user", projectId: "proj_user", name: "main", directory: "/work/user" }] };
    const planned = planOf({ inventory: unrelated });
    expect(planned.writes).toHaveLength(4);
    expect(planned.excludedProjectIds).toEqual(["proj_user"]);
    expect(planned.excludedWorkspaceIds).toEqual(["wks_user"]);

    const partial = {
      projects: [{ id: "proj_adam", name: "DESK • ADAM", directory: "/work/adam" }],
      workspaces: [{ id: "wks_adam", projectId: "proj_adam", name: "ADAM", directory: "/work/adam" }],
    };
    expect(planAt({ inventory: partial, fresh: false, installation: "existing" })).toMatchObject({ status: "skip", writes: [] });
    // On a fresh setup an incomplete existing desk is not silently edited or duplicated.
    expect(planAt({ inventory: partial })).toMatchObject({ status: "skip", reason: expect.stringContaining("not a complete adam desk"), writes: [] });
    // A complete existing desk is reused with its supported ADHOC origin, never duplicated.
    const completeAdam = {
      projects: [{ id: "proj_adam", name: "DESK • ADAM", directory: "/work/adam" }],
      workspaces: [{ id: "wks_adam", projectId: "proj_adam", name: "ADHOC", directory: "/work/adam" }],
    };
    const remaining = planOf({ inventory: completeAdam });
    expect(remaining.writes.map((write) => write.projectName)).toEqual(["DESK • TICKETS", "DESK • PR REVIEW", "DESK • PR KEEPER"]);
    expect(remaining.excludedProjectIds).toEqual(["proj_adam"]);
    expect(remaining.excludedWorkspaceIds).toEqual(["wks_adam"]);
    // Custom name or desk-convention projects still match the same desk; ambiguity stops the plan.
    const customExisting = {
      projects: [{ id: "p1", name: "DESK • TICKET DESK", directory: "/work/tickets" }],
      workspaces: [{ id: "w1", projectId: "p1", name: "ADHOC", directory: "/work/tickets" }],
    };
    expect(planOf({ inventory: customExisting, choices: { customNames: { tickets: "DESK • TICKET DESK" } } }).writes.map((write) => write.id))
      .toEqual(["adam", "pr-review", "pr-keeper"]);
    expect(planAt({ inventory: { projects: [{ id: "p1", name: "DESK • ADAM", directory: "/work/adam" }, { id: "p2", name: "DESK • ADAM", directory: "/work/other" }], workspaces: [] } }))
      .toMatchObject({ status: "skip", reason: expect.stringContaining("Ambiguous existing projects") });
    expect(planAt({ inventory: { projects: [{ id: "p1", name: "DESK • ADAM", directory: "/work/adam" }], workspaces: [
      { id: "w1", projectId: "p1", name: "ADHOC", directory: "/work/adam" },
      { id: "w2", projectId: "p1", name: "ADHOC", directory: "/work/adam" },
    ] } })).toMatchObject({ status: "skip", reason: expect.stringContaining("Ambiguous ADHOC origin"), writes: [] });
  });

  it("is idempotent, skips a host whose four desks already exist and resumes an unsettled prior intent", () => {
    const complete = {
      projects: DESK_SETUP_DEFAULTS.map((desk, index) => ({ id: `proj_${index}`, name: desk.projectName, directory: directories[desk.id] })),
      workspaces: DESK_SETUP_DEFAULTS.map((desk, index) => ({ id: `wks_${index}`, projectId: `proj_${index}`, name: desk.workspaceName, directory: directories[desk.id] })),
    };
    expect(planAt({ inventory: complete, fresh: false, installation: "existing" })).toMatchObject({ status: "skip", reason: expect.stringContaining("already exist"), writes: [] });
    const completed: DeskSetupIntent = { schema: 1, intentId: "done", hostId: "host-a", planDigest: "x", createdAt: "2026-12-31T09:00:00.000Z", state: "completed", operations: [], readback: null, message: null };
    expect(planAt({ priorIntent: completed })).toMatchObject({ status: "skip", reason: expect.stringContaining("already set up"), writes: [] });
    const emptyOpen: DeskSetupIntent = { schema: 1, intentId: "open", hostId: "host-a", planDigest: "x", createdAt: "2026-12-31T09:00:00.000Z", state: "intent", operations: [], readback: null, message: null };
    expect(planAt({ priorIntent: emptyOpen })).toMatchObject({ status: "skip", reason: expect.stringContaining("unsettled"), writes: [] });
    expect(planAt({ priorIntent: { ...emptyOpen, hostId: "host-b" } })).toMatchObject({ status: "skip", reason: expect.stringContaining("another host"), writes: [] });
    const original = planOf();
    const unsettled: DeskSetupIntent = {
      schema: 1, intentId: original.intentId, hostId: original.hostId, planDigest: original.planDigest, createdAt: original.createdAt,
      state: "intent", readback: null, message: null, excludedProjectIds: original.excludedProjectIds, excludedWorkspaceIds: original.excludedWorkspaceIds,
      operations: original.writes.map((write) => ({ ...write, projectId: null, workspaceId: null })),
    };
    // A prior unsettled intent resumes even on a host now classified as existing, with the same exact plan.
    expect(planOf({ fresh: false, installation: "existing", priorIntent: unsettled })).toMatchObject({
      intentId: original.intentId, planDigest: original.planDigest, writes: original.writes,
    });
  });

  it("rejects ambiguous native IDs, blank IDs, missing directories, occupied directories and missing host identity", () => {
    expect(planAt({ inventory: { projects: [{ id: "p1", name: "A", directory: "/a" }, { id: "p1", name: "B", directory: "/b" }], workspaces: [] } }))
      .toMatchObject({ status: "skip", reason: expect.stringContaining("Ambiguous IDs") });
    expect(planAt({ inventory: { projects: [{ id: " ", name: "A", directory: "/a" }], workspaces: [] } }))
      .toMatchObject({ status: "skip", reason: expect.stringContaining("blank native") });
    expect(planAt({ directories: { ...directories, adam: "" } })).toMatchObject({ status: "skip", reason: expect.stringContaining("No directory") });
    expect(planAt({ inventory: { projects: [], workspaces: [{ id: "w", projectId: "p", name: "main", directory: "/work/adam" }] } }))
      .toMatchObject({ status: "skip", reason: expect.stringContaining("already used by an unrelated project or workspace") });
    expect(planAt({ hostId: " " })).toMatchObject({ status: "skip" });
  });
});

describe("explicit resumable desk setup execution", () => {
  it("persists intent before effects with exact paths, persists native IDs, confirms exact readback and never restarts", async () => {
    const state = mutableHost();
    const store = memoryDeskSetupIntentStore();
    const writes: string[] = [];
    const originalWrite = store.write.bind(store);
    store.write = async (intent) => { writes.push(`${intent.state}:${intent.operations.length}`); await originalWrite(intent); };
    const planned = planOf();
    const receipt = await executeDeskSetup(planned, store, state.host);
    expect(receipt).toMatchObject({ state: "completed", writes: 4 });
    if (receipt.state !== "completed") throw new Error("expected completion");
    expect(store.current()?.state).toBe("completed");
    expect(writes[0]).toBe("intent:4");
    expect(state.calls.find((call) => call.startsWith("project:"))).toBe(`project:DESK • ADAM:/work/adam:desk-setup:${planned.intentId}:adam:project`);
    expect(state.calls.some((call) => call.startsWith("project:"))).toBe(true);
    expect(state.calls.some((call) => call.startsWith("workspace:"))).toBe(true);
    expect(state.calls.some((call) => call.includes("/work/adam"))).toBe(true);
    const stored = store.current()!;
    expect(stored.operations).toHaveLength(4);
    expect(stored.operations.every((operation) => operation.projectId && operation.workspaceId && operation.directory)).toBe(true);
    expect(stored.readback?.projects.map((project) => project.name)).toEqual(DESK_SETUP_DEFAULTS.map((desk) => desk.projectName));
    expect(stored.readback?.workspaces.map((workspace) => workspace.directory)).toEqual(DESK_SETUP_DEFAULTS.map((desk) => directories[desk.id]));
    expect(state.inventory().projects).toHaveLength(4);
    expect(state.inventory().workspaces).toHaveLength(4);

    // Running again is idempotent: no host calls.
    const before = state.calls.length;
    expect(await executeDeskSetup(planned, store, state.host)).toMatchObject({ state: "skipped", writes: 0 });
    expect(state.calls.length).toBe(before);
  });

  it("resumes after a crash: adopts an unpersisted project at its exact directory, renames the raw basename and reconciles existing workspaces", async () => {
    const planned = planOf();
    const store = memoryDeskSetupIntentStore({
      schema: 1, intentId: planned.intentId, hostId: planned.hostId, planDigest: planned.planDigest, createdAt: planned.createdAt,
      state: "intent", readback: null, message: null,
      excludedProjectIds: planned.excludedProjectIds, excludedWorkspaceIds: planned.excludedWorkspaceIds,
      operations: planned.writes.map((write, index) => ({
        ...write,
        projectId: index === 0 ? "proj_adam_preexisting_intent" : null,
        workspaceId: index === 0 ? "wks_adam_preexisting_intent" : null,
      })),
    });
    const inventory: DeskSetupInventory = {
      projects: [
        // First desk's project and workspace recorded in the intent before the crash.
        { id: "proj_adam_preexisting_intent", name: "DESK • ADAM", directory: "/work/adam" },
        // Written by the host before the crash: raw directory basename, no persisted ID.
        { id: "proj_raw_adopt", name: "tickets", directory: "/work/tickets" },
        // Unrelated baseline project stays untouched.
        { id: "proj_baseline", name: "user", directory: "/work/baseline" },
      ],
      workspaces: [
        { id: "wks_adam_preexisting_intent", projectId: "proj_adam_preexisting_intent", name: "ADHOC", directory: "/work/adam" },
      ],
    };
    const state = mutableHost(inventory, { rawBasename: true });
    const receipt = await executeDeskSetup(planned, store, state.host);
    expect(receipt).toMatchObject({ state: "completed", writes: 4 });
    // The raw directory project is adopted and renamed rather than duplicated; the recorded exact IDs are verified untouched.
    expect(state.calls).toContain("rename:proj_raw_adopt:DESK • TICKETS:desk-setup:" + planned.intentId + ":tickets:project:rename");
    expect(state.calls.some((call) => call.startsWith("project:DESK • TICKETS"))).toBe(false);
    expect(state.calls.some((call) => call.startsWith("project:DESK • ADAM"))).toBe(false);
    expect(state.calls.some((call) => call.startsWith("workspace:") && call.includes("proj_raw_adopt"))).toBe(true);
    expect(state.calls.some((call) => call.startsWith("workspace:proj_adam_preexisting_intent"))).toBe(false);
    expect(state.inventory().projects.some((project) => project.id === "proj_baseline")).toBe(true);
    expect(state.inventory().projects.filter((project) => project.directory === "/work/tickets")).toHaveLength(1);
  });

  it("never adopts or mutates a baseline native project ID excluded at plan time", async () => {
    const planned = planOf({ inventory: { projects: [{ id: "proj_baseline", name: "user", directory: "/work/baseline" }], workspaces: [] } });
    expect(planned.excludedProjectIds).toContain("proj_baseline");
    const baselineState = mutableHost({ projects: [{ id: "proj_baseline", name: "adam", directory: "/work/adam" }], workspaces: [] }, { failProject: true });
    const store = memoryDeskSetupIntentStore();
    const result = await executeDeskSetup(planned, store, baselineState.host);
    expect(result).toMatchObject({ state: "blocked", reason: expect.stringContaining("host refused project") });
    // The excluded baseline at the exact directory was not renamed or adopted; the host was asked to create a new project.
    expect(baselineState.calls.some((call) => call.startsWith("rename:proj_baseline"))).toBe(false);
    expect(baselineState.calls.some((call) => call.startsWith("project:DESK • ADAM:/work/adam"))).toBe(true);
  });

  it("blocks a partial failure as unsettled and resumes the same plan without re-dispatching completed projects or workspaces", async () => {
    const planned = planOf();
    const state = mutableHost(freshInventory(), { failWorkspaceOnce: true });
    const store = memoryDeskSetupIntentStore();
    const failed = await executeDeskSetup(planned, store, state.host);
    expect(failed.state).toBe("blocked");
    expect(store.current()?.state).toBe("unsettled");
    expect(store.current()?.operations[0]?.projectId).not.toBeNull();
    expect(store.current()?.operations[0]?.workspaceId).toBeNull();
    const projectCallsAfterFailure = state.calls.filter((call) => call.startsWith("project:")).length;
    expect(projectCallsAfterFailure).toBe(1);
    // A different intent cannot start while the prior intent is unsettled.
    const otherPlan = planOf({ hostId: "host-b" });
    expect(await executeDeskSetup(otherPlan, store, state.host)).toMatchObject({ state: "blocked", reason: expect.stringContaining("unsettled") });
    // The same plan resumes, keeps the confirmed project ID and completes all four.
    const resumed = await executeDeskSetup(planned, store, state.host);
    expect(resumed).toMatchObject({ state: "completed", writes: 4 });
    expect(state.calls.filter((call) => call.startsWith("project:")).length).toBe(4);
    // The failed workspace attempt is retried once; the four successful workspaces are confirmed without duplication.
    expect(state.calls.filter((call) => call.startsWith("workspace:")).length).toBe(5);
    expect(state.inventory().workspaces).toHaveLength(4);
    expect(resumed.state === "completed" && resumed.intent.operations[0]?.projectId).toBe(store.current()?.operations[0]?.projectId);
  });

  it("refuses a concurrent run with the exclusive lock and reports readback ambiguity without completing", async () => {
    const planned = planOf();
    const store = memoryDeskSetupIntentStore();
    let release: () => void = () => {};
    const gate = new Promise<void>((resolve) => { release = resolve; });
    let readbackCalls = 0;
    const slowState = mutableHost();
    const slowHost: DeskSetupHost = {
      ...slowState.host,
      async createProject(input) { if (!readbackCalls) { await gate; readbackCalls = 1; } return slowState.host.createProject(input); },
    };
    const first = executeDeskSetup(planned, store, slowHost);
    await Promise.resolve(); await Promise.resolve();
    const second = await executeDeskSetup(planned, store, slowState.host);
    expect(second).toMatchObject({ state: "blocked", reason: expect.stringContaining("Another desk setup run"), writes: 0 });
    release();
    expect(await first).toMatchObject({ state: "completed", writes: 4 });

    const ambiguousState = mutableHost(freshInventory(), { duplicateProjectOnCreate: true });
    const ambiguousStore = memoryDeskSetupIntentStore();
    const ambiguous = await executeDeskSetup(planned, ambiguousStore, ambiguousState.host);
    expect(ambiguous.state).toBe("blocked");
    expect(ambiguousStore.current()?.state).toBe("unsettled");
    expect(ambiguousState.calls.some((call) => call.startsWith("workspace:"))).toBe(false);
  });

  it("does not begin on an already completed host and blocks when a required rename path is missing", async () => {
    const planned = planOf();
    const completedStore = memoryDeskSetupIntentStore({
      schema: 1, intentId: "prior", hostId: "host-a", planDigest: "d", createdAt: "2026-12-31T09:00:00.000Z", state: "completed",
      operations: [], readback: null, message: null,
    });
    const host = { createProject: vi.fn(), createWorkspace: vi.fn(), readback: vi.fn(async () => freshInventory()) } as unknown as DeskSetupHost;
    expect(await executeDeskSetup(planned, completedStore, host)).toMatchObject({ state: "skipped" });
    expect(host.createProject).not.toHaveBeenCalled();

    const rawState = mutableHost(freshInventory(), { rawBasename: true });
    const noRename: DeskSetupHost = { createProject: rawState.host.createProject, createWorkspace: rawState.host.createWorkspace, readback: rawState.host.readback };
    const store = memoryDeskSetupIntentStore();
    expect(await executeDeskSetup(planned, store, noRename)).toMatchObject({ state: "blocked", reason: expect.stringContaining("rename") });
    expect(store.current()?.state).toBe("unsettled");
  });

  it("writes intent atomically and reclaims only a stale lock from a dead process on this host", async () => {
    const dir = await mkdtemp(join(tmpdir(), "kontor-desk-store-"));
    try {
      const store = createFileDeskSetupIntentStore(dir, "host-a");
      const acquire = store.acquireLock!;
      const release = await acquire.call(store);
      expect(release).not.toBeNull();
      expect(await acquire.call(store)).toBeNull();
      await release!();
      const intent: DeskSetupIntent = {
        schema: 1, intentId: "i", hostId: "host-a", planDigest: "d", createdAt: "2026-12-31T10:00:00.000Z", state: "intent",
        operations: [], readback: null, message: null,
      };
      await store.write(intent);
      expect(await store.read()).toEqual(intent);
      // A stale lock from a dead PID on this host can be reclaimed.
      const { hostname } = await import("node:os");
      const { writeFile } = await import("node:fs/promises");
      await writeFile(join(dir, "host-a.json.lock"), JSON.stringify({ pid: 999999, host: hostname(), at: "2026-12-31T09:00:00.000Z" }));
      const reclaimed = await acquire.call(store);
      expect(reclaimed).not.toBeNull();
      await reclaimed!();
    } finally { await rm(dir, { recursive: true, force: true }); }
  });
});

import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it, vi } from "vitest";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { contributeDeskSetup, probeKontorInstallation, type KontorInstallationProbe } from "../server/desk-setup-service";
import { createFileDeskSetupIntentStore, memoryDeskSetupIntentStore, planDeskSetup, type DeskSetupIntent } from "../server/desk-setup";
import { ensureDeskSetupRpc, executeDeskSetupRpc, planDeskSetupRpc, readDeskSetupStatusRpc } from "../shared/desk-setup";

type Project = { projectId: string; projectDisplayName: string; projectCustomName: string | null; projectRootPath: string };
type Workspace = { id: string; projectId: string; name: string; title: string; workspaceDirectory: string; projectRootPath: string };

const defaultDirectories = {
  adam: "/paseo-home/kontor-desk-adam", tickets: "/paseo-home/kontor-desk-tickets",
  "pr-review": "/paseo-home/kontor-desk-pr-review", "pr-keeper": "/paseo-home/kontor-desk-pr-keeper",
} as const;

function fixture(options: {
  withWorkspace?: boolean;
  probe?: KontorInstallationProbe;
  autoSetup?: boolean;
  paseoWorktreesRoot?: string;
  store?: ReturnType<typeof memoryDeskSetupIntentStore> | null;
  load?: () => Promise<unknown>;
  directories?: Partial<Record<"adam" | "tickets" | "pr-review" | "pr-keeper", string>>;
  emptyInventory?: boolean;
} = {}) {
  const projects: Project[] = options.emptyInventory ? [] : [{ projectId: "proj_user", projectDisplayName: "My unrelated project", projectCustomName: null, projectRootPath: "/work/user" }];
  const workspaces: Workspace[] = options.emptyInventory ? [] : [{ id: "wks_user", projectId: "proj_user", name: "main", title: "main", workspaceDirectory: "/work/user", projectRootPath: "/work/user" }];
  let projectSeq = 0, workspaceSeq = 0;
  const calls: string[] = [];
  const createProjectDirectory = vi.fn(async (input: { parentPath: string; name: string }, requestId?: string) => {
    calls.push(`mkdir:${join(input.parentPath, input.name)}`);
    return { directoryPath: join(input.parentPath, input.name), project: null, error: null, errorCode: null };
  });
  const addProject = vi.fn(async (cwd: string, requestId?: string) => {
    calls.push(`add:${cwd}`);
    const project: Project = { projectId: `proj_${++projectSeq}`, projectDisplayName: cwd.split("/").at(-1) ?? "project", projectCustomName: null, projectRootPath: cwd };
    projects.push(project);
    return { project, error: null, errorCode: null };
  });
  const renameProject = vi.fn(async (projectId: string, customName: string | null, requestId?: string) => {
    calls.push(`rename:${projectId}:${customName}`);
    const project = projects.find((item) => item.projectId === projectId)!;
    project.projectCustomName = customName;
    project.projectDisplayName = customName ?? project.projectDisplayName;
    return { customName };
  });
  const createWorkspace = options.withWorkspace === false ? undefined : vi.fn(async (input: { source: { kind: "directory"; path: string; projectId?: string }; title?: string; idempotencyKey?: string }, requestId?: string) => {
    calls.push(`workspace:${input.source.projectId}:${input.title}`);
    const workspace: Workspace = { id: `wks_${++workspaceSeq}`, projectId: input.source.projectId!, name: input.title ?? "workspace", title: input.title ?? "workspace", workspaceDirectory: input.source.path, projectRootPath: input.source.path };
    workspaces.push(workspace);
    return { workspace, error: null };
  });
  const restartServer = vi.fn(async () => { calls.push("restart"); return { status: "restart_requested" }; });
  const listProjects = vi.fn(async () => ({ projects: structuredClone(projects), error: null }));
  const fetchWorkspaces = vi.fn(async () => ({ entries: structuredClone(workspaces), emptyProjects: [], pageInfo: { hasMore: false, nextCursor: null }, error: null }));
  const client = {
    connect: async () => {}, close: async () => {},
    getLastServerInfoMessage: () => ({ serverId: "server-1", version: "0.21.6" }),
    listProjects, fetchWorkspaces, createProjectDirectory, addProject, renameProject, restartServer,
    ...(createWorkspace ? { createWorkspace } : {}),
  };
  const handle = vi.fn();
  const store = options.store === undefined ? memoryDeskSetupIntentStore() : options.store;
  const stop = contributeDeskSetup({ handle } as unknown as PluginServerContext, {
    paseoHost: "127.0.0.1:6767", paseoWorktreesRoot: options.paseoWorktreesRoot ?? "/paseo-home/worktrees",
  }, {
    load: (options.load ?? (async () => ({ createHostClient: () => client }))) as never,
    now: () => "2026-12-31T10:00:00.000Z",
    installationProbe: async () => options.probe ?? { fresh: true, installation: "fresh" },
    ...(store ? { store: () => store } : {}),
    directories: options.directories ?? defaultDirectories,
    autoSetup: options.autoSetup ?? false,
  });
  const handler = (name: string) => handle.mock.calls.find(([rpc]) => (rpc as { name: string }).name === name)![1] as (input: unknown, ctx: { paseo: unknown }) => Promise<unknown>;
  const paseo = { hosts: { list: async () => ({ self: { serverId: "server-1" } }) } };
  const callPlan = (input: unknown = {}) => handler(planDeskSetupRpc.name)(planDeskSetupRpc.input.parse(input), { paseo }) as Promise<ReturnType<typeof planDeskSetupRpc.output.parse>>;
  const callExecute = (input: unknown) => handler(executeDeskSetupRpc.name)(executeDeskSetupRpc.input.parse(input), { paseo }) as Promise<ReturnType<typeof executeDeskSetupRpc.output.parse>>;
  const callEnsure = (input: unknown = {}) => handler(ensureDeskSetupRpc.name)(ensureDeskSetupRpc.input.parse(input), { paseo }) as Promise<ReturnType<typeof ensureDeskSetupRpc.output.parse>>;
  const callStatus = () => handler(readDeskSetupStatusRpc.name)(readDeskSetupStatusRpc.input.parse({}), { paseo }) as Promise<ReturnType<typeof readDeskSetupStatusRpc.output.parse>>;
  return { projects, workspaces, calls, listProjects, fetchWorkspaces, createProjectDirectory, addProject, renameProject, createWorkspace, restartServer, callPlan, callExecute, callEnsure, callStatus, store, stop };
}

describe("production desk setup caller", () => {
  it("plans on a fresh Kontor setup with unrelated Paseo projects, exact paths and exclusions, with zero writes or restarts", async () => {
    const f = fixture();
    const planned = await f.callPlan();
    expect(planned).toMatchObject({ status: "plan", hostId: "server-1" });
    if (planned.status !== "plan") throw new Error("expected plan");
    expect(planned.writes.map((write) => write.projectName)).toEqual(["DESK • ADAM", "DESK • TICKETS", "DESK • PR REVIEW", "DESK • PR KEEPER"]);
    expect(planned.writes.every((write) => write.workspaceName === "ADHOC")).toBe(true);
    expect(planned.writes.map((write) => write.directory)).toEqual(["adam", "tickets", "pr-review", "pr-keeper"].map((id) => defaultDirectories[id as keyof typeof defaultDirectories]));
    expect(planned.excludedProjectIds).toEqual(["proj_user"]);
    expect(planned.excludedWorkspaceIds).toEqual(["wks_user"]);
    expect(f.createProjectDirectory).not.toHaveBeenCalled();
    expect(f.addProject).not.toHaveBeenCalled();
    expect(f.renameProject).not.toHaveBeenCalled();
    expect(f.createWorkspace).not.toHaveBeenCalled();
    expect(f.restartServer).not.toHaveBeenCalled();
    expect(f.projects.map((project) => project.projectDisplayName)).toEqual(["My unrelated project"]);
    f.stop();
  });

  it("skips automatic ensure on upgrades and existing installations without changing anything or restarting; an explicit operator plan stays read-only", async () => {
    for (const probe of [{ fresh: false, installation: "upgrade" } as const, { fresh: false, installation: "existing" } as const]) {
      const f = fixture({ probe });
      // An explicit Settings review may inspect missing defaults without writing; automatic ensure
      // and plugin load never create them on an existing or upgraded installation.
      const planned = await f.callPlan();
      expect(planned).toMatchObject({ status: "plan", writes: expect.arrayContaining([expect.objectContaining({ id: "adam" })]) });
      await expect(f.callEnsure()).resolves.toMatchObject({ state: "skipped", writes: 0, reason: expect.stringContaining("genuinely fresh") });
      expect(f.createProjectDirectory).not.toHaveBeenCalled();
      expect(f.addProject).not.toHaveBeenCalled();
      expect(f.createWorkspace).not.toHaveBeenCalled();
      expect(f.restartServer).not.toHaveBeenCalled();
      f.stop();
    }
  });

  it("executes the exact reviewed plan through supported operations with durable intent, exact paths and readback, respecting custom and disabled choices", async () => {
    const f = fixture();
    const planned = await f.callPlan({ disabled: ["pr-keeper"], customNames: { tickets: "DESK • TICKET DESK" } });
    if (planned.status !== "plan") throw new Error("expected plan");
    expect(planned.writes.map((write) => write.projectName)).toEqual(["DESK • ADAM", "DESK • TICKET DESK", "DESK • PR REVIEW"]);
    // A mismatched review never writes.
    await expect(f.callExecute({ intentId: planned.intentId, planDigest: "0".repeat(64), createdAt: planned.createdAt }))
      .resolves.toMatchObject({ state: "blocked", writes: 0 });
    expect(f.createProjectDirectory).not.toHaveBeenCalled();

    const receipt = await f.callExecute({
      intentId: planned.intentId, planDigest: planned.planDigest, createdAt: planned.createdAt,
      choices: { disabled: ["pr-keeper"], customNames: { tickets: "DESK • TICKET DESK" } },
    });
    expect(receipt).toMatchObject({ state: "completed", writes: 3 });
    expect(receipt).not.toHaveProperty("restarted");
    if (receipt.state !== "completed") throw new Error("expected completion");
    expect(receipt.readback.projects).toEqual(expect.arrayContaining(["My unrelated project", "DESK • ADAM", "DESK • TICKET DESK", "DESK • PR REVIEW"]));
    expect(receipt.readback.projects).not.toContain("DESK • PR KEEPER");
    expect(receipt.readback.workspaces.filter((name) => name === "ADHOC")).toHaveLength(3);
    expect(f.calls.filter((call) => call.startsWith("mkdir:")).length).toBe(3);
    expect(f.addProject).toHaveBeenCalledTimes(3);
    expect(f.renameProject).toHaveBeenCalledTimes(3);
    expect(f.createWorkspace).toHaveBeenCalledTimes(3);
    expect(f.restartServer).not.toHaveBeenCalled();
    const stored = f.store!.current()!;
    expect(stored.state).toBe("completed");
    expect(stored.operations.map((operation) => operation.directory)).toEqual(planned.writes.map((write) => write.directory));
    expect(stored.operations.every((operation) => operation.projectId && operation.workspaceId)).toBe(true);
    // Repeating the same request is idempotent and never dispatches again.
    f.calls.length = 0;
    await expect(f.callExecute({
      intentId: planned.intentId, planDigest: planned.planDigest, createdAt: planned.createdAt,
      choices: { disabled: ["pr-keeper"], customNames: { tickets: "DESK • TICKET DESK" } },
    })).resolves.toMatchObject({ state: "skipped", writes: 0 });
    expect(f.calls).toEqual([]);
    f.stop();
  });

  it("resumes a prior unsettled intent through the plan and execute RPCs with the same exact plan", async () => {
    const store = memoryDeskSetupIntentStore();
    const f = fixture({ store });
    const planned = await f.callPlan();
    if (planned.status !== "plan") throw new Error("expected plan");
    const prior: DeskSetupIntent = {
      schema: 1, intentId: planned.intentId, hostId: planned.hostId, planDigest: planned.planDigest, createdAt: planned.createdAt,
      state: "unsettled", readback: null, message: "interrupted", excludedProjectIds: planned.excludedProjectIds, excludedWorkspaceIds: planned.excludedWorkspaceIds,
      operations: planned.writes.map((write) => ({
        id: write.id, projectRequestId: `desk-setup:${planned.intentId}:${write.id}:project`, workspaceRequestId: `desk-setup:${planned.intentId}:${write.id}:workspace`,
        projectName: write.projectName, workspaceName: write.workspaceName, directory: write.directory, projectId: null, workspaceId: null,
      })),
    };
    await store.write(prior);
    const resumedPlan = await f.callPlan();
    expect(resumedPlan).toEqual(planned);
    const receipt = await f.callExecute({ intentId: planned.intentId, planDigest: planned.planDigest, createdAt: planned.createdAt });
    expect(receipt).toMatchObject({ state: "completed", writes: 4 });
    expect(f.restartServer).not.toHaveBeenCalled();
    f.stop();
  });

  it("reports the exact capability gap and writes nothing when supported operations are absent", async () => {
    const f = fixture({ withWorkspace: false });
    const planned = await f.callPlan();
    expect(planned).toEqual({ status: "skip", reason: expect.stringContaining("createWorkspace"), writes: [] });
    expect(f.createProjectDirectory).not.toHaveBeenCalled();
    f.stop();
  });

  it("uses the supported addProject fallback when the project directory already exists, and still verifies exact readback", async () => {
    const temp = await mkdtemp(join(tmpdir(), "kontor-desk-adapter-"));
    const directories = Object.fromEntries(["adam", "tickets", "pr-review", "pr-keeper"].map((id) => [id, join(temp, `desk-${id}`)])) as Record<"adam" | "tickets" | "pr-review" | "pr-keeper", string>;
    const f = fixture({ directories });
    f.createProjectDirectory.mockImplementation((async (input: { parentPath: string; name: string }) => {
      const directory = join(input.parentPath, input.name);
      f.calls.push(`mkdir-exists:${directory}`);
      await mkdir(directory, { recursive: true });
      return { directoryPath: directory, project: null, error: "already exists", errorCode: "exists" };
    }) as never);
    try {
      const planned = await f.callPlan();
      if (planned.status !== "plan") throw new Error("expected plan");
      const receipt = await f.callExecute({ intentId: planned.intentId, planDigest: planned.planDigest, createdAt: planned.createdAt });
      expect(receipt).toMatchObject({ state: "completed", writes: 4 });
      // The existing directories were added through addProject and renamed to the exact desk names.
      expect(f.addProject).toHaveBeenCalledTimes(4);
      expect(f.renameProject).toHaveBeenCalledTimes(4);
      expect(f.restartServer).not.toHaveBeenCalled();
    } finally {
      f.stop();
      await rm(temp, { recursive: true, force: true });
    }
  });

  it("probes fresh, existing and upgraded Kontor installations from genuine state, ignoring sampler telemetry", async () => {
    const home = await mkdtemp(join(tmpdir(), "kontor-desk-probe-"));
    try {
      await expect(probeKontorInstallation(home)).resolves.toEqual({ fresh: true, installation: "fresh" });
      // Sampler telemetry is not installation evidence.
      for (const entry of ["capacity-history-v1", "capacity-identity-v1", "vendor-usage-cache-v1"]) {
        await mkdir(join(home, "plugin-state", "kontor", entry), { recursive: true });
        await writeFile(join(home, "plugin-state", "kontor", entry, "entry.json"), "{}");
      }
      await expect(probeKontorInstallation(home)).resolves.toEqual({ fresh: true, installation: "fresh" });
      await mkdir(join(home, "plugin-state", "kontor", "desk-setup-v1"), { recursive: true });
      // An empty desk setup directory is not persisted state; a intent record is.
      await expect(probeKontorInstallation(home)).resolves.toEqual({ fresh: true, installation: "fresh" });
      await mkdir(join(home, "plugin-state", "kontor", "desk-setup-v1", "hosts"), { recursive: true });
      await writeFile(join(home, "plugin-state", "kontor", "desk-setup-v1", "hosts", "server-1.json"), JSON.stringify({ state: "intent" }));
      await expect(probeKontorInstallation(home)).resolves.toEqual({ fresh: false, installation: "existing" });
      await mkdir(join(home, "plugin-state", "kontor", "session-create-v1"), { recursive: true });
      await expect(probeKontorInstallation(home)).resolves.toEqual({ fresh: false, installation: "upgrade" });
      await rm(join(home, "plugin-state", "kontor", "session-create-v1"), { recursive: true, force: true });
      await mkdir(join(home, "plugin-config", "kontor"), { recursive: true });
      await writeFile(join(home, "plugin-config", "kontor", "create.json"), "{}");
      await expect(probeKontorInstallation(home)).resolves.toEqual({ fresh: false, installation: "upgrade" });
    } finally { await rm(home, { recursive: true, force: true }); }
  });

  it("runs the automatic fresh-install setup once through supported operations and never connects on upgrade or existing installs", async () => {
    // Fresh with an empty native inventory: the background trigger plans and executes the four defaults.
    const store = memoryDeskSetupIntentStore();
    const fresh = fixture({ store, autoSetup: true, emptyInventory: true });
    await vi.waitFor(() => { expect(store.current()?.state).toBe("completed"); });
    expect(fresh.restartServer).not.toHaveBeenCalled();
    expect(store.current()?.operations).toHaveLength(4);
    fresh.stop();

    // A prior install with user projects but no saved Kontor state is not a genuine first launch.
    const projectHome = await mkdtemp(join(tmpdir(), "kontor-desk-existing-projects-"));
    try {
      const upgradeStore = memoryDeskSetupIntentStore();
      const upgradeWithProjects = fixture({ store: upgradeStore, autoSetup: true, paseoWorktreesRoot: join(projectHome, "worktrees") });
      await vi.waitFor(async () => {
        const status = await upgradeWithProjects.callStatus();
        expect(status.last?.state).toBe("skipped");
      });
      expect(upgradeStore.current()).toBeNull();
      expect(upgradeWithProjects.createProjectDirectory).not.toHaveBeenCalled();
      expect(upgradeWithProjects.workspaces).toHaveLength(1);
      upgradeWithProjects.stop();
    } finally { await rm(projectHome, { recursive: true, force: true }); }

    // Upgrade: returns before connecting, so ordinary load never touches the host.
    const upgradeLoad = vi.fn(async () => ({ createHostClient: () => { throw new Error("must not connect"); } }));
    const upgrade = fixture({ probe: { fresh: false, installation: "upgrade" }, autoSetup: true, load: upgradeLoad });
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(upgradeLoad).not.toHaveBeenCalled();
    expect(upgrade.createProjectDirectory).not.toHaveBeenCalled();
    upgrade.stop();

    // Existing state with no unsettled intent file likewise returns before connecting.
    const home = await mkdtemp(join(tmpdir(), "kontor-desk-auto-"));
    try {
      const existingLoad = vi.fn(async () => ({ createHostClient: () => { throw new Error("must not connect"); } }));
      const existing = fixture({
        probe: { fresh: false, installation: "existing" }, autoSetup: true, load: existingLoad,
        paseoWorktreesRoot: join(home, "worktrees"),
      });
      await mkdir(join(home, "plugin-state", "kontor", "desk-setup-v1", "hosts"), { recursive: true });
      await writeFile(join(home, "plugin-state", "kontor", "desk-setup-v1", "hosts", "server-1.json"), JSON.stringify({ state: "completed" }));
      await new Promise((resolve) => setTimeout(resolve, 20));
      expect(existingLoad).not.toHaveBeenCalled();
      expect(existing.createProjectDirectory).not.toHaveBeenCalled();
      existing.stop();
    } finally { await rm(home, { recursive: true, force: true }); }
  });

  it("automatically resumes an unsettled prior intent on an existing installation", async () => {
    const home = await mkdtemp(join(tmpdir(), "kontor-desk-resume-"));
    try {
      const worktreesRoot = join(home, "worktrees");
      const storeDir = join(home, "plugin-state", "kontor", "desk-setup-v1", "hosts");
      const planned = planDeskSetup({
        hostId: "server-1", inventory: { projects: [], workspaces: [] }, fresh: true, installation: "fresh",
        directories: defaultDirectories, choices: undefined,
      }, "2026-12-31T09:00:00.000Z");
      if (planned.status !== "plan") throw new Error("expected plan");
      const fileStore = createFileDeskSetupIntentStore(storeDir, "server-1");
      await fileStore.write({
        schema: 1, intentId: planned.intentId, hostId: planned.hostId, planDigest: planned.planDigest, createdAt: planned.createdAt,
        state: "unsettled", readback: null, message: "interrupted", excludedProjectIds: planned.excludedProjectIds, excludedWorkspaceIds: planned.excludedWorkspaceIds,
        operations: planned.writes.map((write) => ({
          id: write.id, projectRequestId: `desk-setup:${planned.intentId}:${write.id}:project`, workspaceRequestId: `desk-setup:${planned.intentId}:${write.id}:workspace`,
          projectName: write.projectName, workspaceName: write.workspaceName, directory: write.directory, projectId: null, workspaceId: null,
        })),
      });
      const f = fixture({ probe: { fresh: false, installation: "existing" }, autoSetup: true, paseoWorktreesRoot: worktreesRoot, store: null });
      await vi.waitFor(async () => { expect((await fileStore.read())?.state).toBe("completed"); });
      expect(f.restartServer).not.toHaveBeenCalled();
      expect((await fileStore.read())?.operations).toHaveLength(4);
      f.stop();
    } finally { await rm(home, { recursive: true, force: true }); }
  });

  it("resumes an interrupted setup on a later load after ordinary Kontor state has appeared (upgrade probe), preserving completed desks", async () => {
    const home = await mkdtemp(join(tmpdir(), "kontor-desk-upgrade-resume-"));
    try {
      const worktreesRoot = join(home, "worktrees");
      const storeDir = join(home, "plugin-state", "kontor", "desk-setup-v1", "hosts");
      const planned = planDeskSetup({
        hostId: "server-1", inventory: { projects: [], workspaces: [] }, fresh: true, installation: "fresh",
        directories: defaultDirectories, choices: undefined,
      }, "2026-12-31T09:00:00.000Z");
      if (planned.status !== "plan") throw new Error("expected plan");
      const fileStore = createFileDeskSetupIntentStore(storeDir, "server-1");
      await fileStore.write({
        schema: 1, intentId: planned.intentId, hostId: planned.hostId, planDigest: planned.planDigest, createdAt: planned.createdAt,
        state: "unsettled", readback: null, message: "interrupted", excludedProjectIds: planned.excludedProjectIds, excludedWorkspaceIds: planned.excludedWorkspaceIds,
        operations: planned.writes.map((write) => ({
          id: write.id, projectRequestId: `desk-setup:${planned.intentId}:${write.id}:project`, workspaceRequestId: `desk-setup:${planned.intentId}:${write.id}:workspace`,
          projectName: write.projectName, workspaceName: write.workspaceName, directory: write.directory, projectId: null, workspaceId: null,
        })),
      });
      // Ordinary plugin state makes the installation probe return "upgrade"; the unsettled intent
      // is checked before that return and still resumes without duplicating completed desks.
      await mkdir(join(home, "plugin-state", "kontor", "session-create-v1"), { recursive: true });
      await writeFile(join(home, "plugin-state", "kontor", "session-create-v1", "x.json"), "{}");
      const f = fixture({ probe: { fresh: false, installation: "upgrade" }, autoSetup: true, paseoWorktreesRoot: worktreesRoot, store: null });
      await vi.waitFor(async () => { expect((await fileStore.read())?.state).toBe("completed"); });
      expect(f.restartServer).not.toHaveBeenCalled();
      expect((await fileStore.read())?.operations).toHaveLength(4);
      expect(f.createProjectDirectory).toHaveBeenCalledTimes(4);
      expect(f.createWorkspace).toHaveBeenCalledTimes(4);
      f.stop();
    } finally { await rm(home, { recursive: true, force: true }); }
  });

  it("recovers an interrupted setup explicitly through desks.setup-ensure when ordinary state exists", async () => {
    const store = memoryDeskSetupIntentStore();
    const f = fixture({ probe: { fresh: false, installation: "upgrade" }, store });
    const planned = await f.callPlan();
    if (planned.status !== "plan") throw new Error("expected plan");
    await store.write({
      schema: 1, intentId: planned.intentId, hostId: planned.hostId, planDigest: planned.planDigest, createdAt: planned.createdAt,
      state: "unsettled", readback: null, message: "interrupted", excludedProjectIds: planned.excludedProjectIds, excludedWorkspaceIds: planned.excludedWorkspaceIds,
      operations: planned.writes.map((write) => ({
        id: write.id, projectRequestId: `desk-setup:${planned.intentId}:${write.id}:project`, workspaceRequestId: `desk-setup:${planned.intentId}:${write.id}:workspace`,
        projectName: write.projectName, workspaceName: write.workspaceName, directory: write.directory, projectId: null, workspaceId: null,
      })),
    });
    const receipt = await f.callEnsure();
    expect(receipt).toMatchObject({ state: "completed", writes: 4 });
    expect(f.restartServer).not.toHaveBeenCalled();
    expect(f.workspaces.filter((workspace) => workspace.name === "ADHOC")).toHaveLength(4);
    f.stop();
  });
});

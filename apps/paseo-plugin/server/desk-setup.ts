import { createHash, randomBytes } from "node:crypto";
import { hostname } from "node:os";
import { mkdir, open, readFile, rename, unlink } from "node:fs/promises";
import { basename, dirname, join } from "node:path";

/**
 * The setup owner for Kontor's four default desks.
 *
 * Automatic defaults are created only on a genuinely fresh Kontor setup with an empty native
 * Paseo inventory; an existing Paseo home with user projects is never treated as a first
 * launch. The operator can still review and create missing defaults explicitly from Settings.
 * Disabled or custom choices are respected, unrelated projects are preserved, existing desks
 * are never duplicated, ambiguous IDs/names stop the plan, and every write is preceded by a
 * durable intent, confirmed by exact native ID/name/directory readback, and resumed safely
 * after a crash without a restart.
 */

// Every default desk starts with the supported ADHOC origin workspace the native lead
// creation and folder placement paths recognise. A fresh Adam desk therefore has the
// origin New chat/New lead and promotion require, while the other desks have a checkout.
export const DESK_SETUP_DEFAULTS = [
  { id: "adam", projectName: "DESK • ADAM", workspaceName: "ADHOC" },
  { id: "tickets", projectName: "DESK • TICKETS", workspaceName: "ADHOC" },
  { id: "pr-review", projectName: "DESK • PR REVIEW", workspaceName: "ADHOC" },
  { id: "pr-keeper", projectName: "DESK • PR KEEPER", workspaceName: "ADHOC" },
] as const;
export type DeskSetupId = (typeof DESK_SETUP_DEFAULTS)[number]["id"];

export type DeskSetupProject = { readonly id: string; readonly name: string; readonly directory: string };
export type DeskSetupWorkspace = { readonly id: string; readonly projectId: string; readonly name: string; readonly directory: string };
export type DeskSetupInventory = {
  readonly projects: readonly DeskSetupProject[];
  readonly workspaces: readonly DeskSetupWorkspace[];
};

export type DeskSetupChoices = {
  /** Desk defaults the operator disabled; they are never created. */
  readonly disabled?: readonly DeskSetupId[];
  /** Operator-named replacements for a desk default. */
  readonly customNames?: Partial<Record<DeskSetupId, string>>;
};

export type DeskSetupContext = {
  readonly hostId: string;
  readonly inventory: DeskSetupInventory;
  /** True only when the setup owner proved this is a genuinely fresh installation. */
  readonly fresh: boolean;
  /** An upgraded or existing installation never receives automatic defaults. */
  readonly installation: "fresh" | "existing" | "upgrade";
  /** A prior durable setup intent or completion receipt, if any. */
  readonly priorIntent?: DeskSetupIntent | null;
  /** Directory the setup owner will use for each desk's project/workspace. */
  readonly directories: Partial<Record<DeskSetupId, string>>;
  readonly choices?: DeskSetupChoices;
  /**
   * True only when the operator explicitly asks for a setup plan (or retries it from Settings).
   * An explicit request may plan missing defaults on an existing or upgraded installation; it
   * still never modifies unrelated projects and stays idempotent for existing complete desks.
   */
  readonly explicit?: boolean;
};

export type DeskSetupWrite = {
  readonly id: DeskSetupId;
  readonly projectName: string;
  readonly workspaceName: string;
  readonly directory: string;
  readonly projectRequestId: string;
  readonly workspaceRequestId: string;
};

export type DeskSetupPlan =
  | { readonly status: "skip"; readonly reason: string; readonly writes: readonly [] }
  | {
    readonly status: "plan";
    readonly hostId: string;
    readonly intentId: string;
    readonly planDigest: string;
    readonly createdAt: string;
    readonly writes: readonly DeskSetupWrite[];
    /** Native IDs that existed before this intent; they are never adopted, renamed or modified. */
    readonly excludedProjectIds: readonly string[];
    readonly excludedWorkspaceIds: readonly string[];
    /** True when an operator explicitly planned missing defaults beyond an earlier completed setup. */
    readonly explicit?: boolean;
  };

export type DeskSetupIntentOperation = {
  readonly id: DeskSetupId;
  readonly projectRequestId: string;
  readonly workspaceRequestId: string;
  readonly projectName: string;
  readonly workspaceName: string;
  readonly directory: string;
  readonly projectId: string | null;
  readonly workspaceId: string | null;
};

export type DeskSetupIntent = {
  readonly schema: 1;
  readonly intentId: string;
  readonly hostId: string;
  readonly planDigest: string;
  readonly createdAt: string;
  readonly state: "intent" | "completed" | "unsettled";
  readonly operations: readonly DeskSetupIntentOperation[];
  readonly readback: DeskSetupInventory | null;
  readonly message: string | null;
  readonly excludedProjectIds?: readonly string[];
  readonly excludedWorkspaceIds?: readonly string[];
};

export type DeskSetupIntentStore = {
  read(): Promise<DeskSetupIntent | null>;
  write(intent: DeskSetupIntent): Promise<void>;
  /** Exclusive per-host lock so parallel or repeated dispatch cannot create duplicates. */
  acquireLock?(): Promise<(() => Promise<void>) | null>;
};

export function memoryDeskSetupIntentStore(initial: DeskSetupIntent | null = null): DeskSetupIntentStore & { current(): DeskSetupIntent | null } {
  let value = initial;
  let locked = false;
  return {
    async read() { return value; },
    async write(intent) { value = intent; },
    async acquireLock() {
      if (locked) return null;
      locked = true;
      return async () => { locked = false; };
    },
    current() { return value; },
  };
}

function processAlive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return !(error && typeof error === "object" && "code" in error && error.code === "ESRCH");
  }
}

/** Durable intent store: one record per host, written atomically before dispatch, with an exclusive lock. */
export function createFileDeskSetupIntentStore(directory: string, hostId: string): DeskSetupIntentStore {
  const safeHost = hostId.replace(/[^A-Za-z0-9_-]/g, "_");
  const file = join(directory, `${safeHost}.json`);
  const lockFile = `${file}.lock`;
  return {
    async read() {
      try { return JSON.parse(await readFile(file, "utf8")) as DeskSetupIntent; }
      catch (error) {
        if (error && typeof error === "object" && "code" in error && error.code === "ENOENT") return null;
        throw error;
      }
    },
    async write(intent) {
      await mkdir(directory, { recursive: true, mode: 0o700 });
      // A crash before rename leaves the last complete record intact; the temporary name is unique
      // per write so concurrent writers cannot overwrite each other's temporary file.
      const temporary = `${file}.${process.pid}.${randomBytes(8).toString("hex")}.tmp`;
      const handle = await open(temporary, "wx", 0o600);
      try {
        await handle.writeFile(JSON.stringify(intent), "utf8");
        await handle.sync();
      } finally {
        await handle.close();
      }
      try {
        await rename(temporary, file);
      } catch (error) {
        await unlink(temporary).catch(() => {});
        throw error;
      }
      // Best-effort directory sync so the rename survives a crash.
      try {
        const dir = await open(directory, "r");
        try { await dir.sync(); } finally { await dir.close(); }
      } catch { /* directory fsync is unavailable on some platforms */ }
    },
    async acquireLock() {
      await mkdir(directory, { recursive: true, mode: 0o700 });
      for (let attempt = 0; attempt < 2; attempt += 1) {
        try {
          const handle = await open(lockFile, "wx", 0o600);
          try {
            await handle.writeFile(JSON.stringify({ pid: process.pid, host: hostname(), at: new Date().toISOString() }), "utf8");
            await handle.sync();
          } finally {
            await handle.close();
          }
          return async () => { await unlink(lockFile).catch(() => {}); };
        } catch (error) {
          if (!(error && typeof error === "object" && "code" in error) || error.code !== "EEXIST") throw error;
          try {
            const lock = JSON.parse(await readFile(lockFile, "utf8")) as { pid?: number; host?: string };
            // A lock left by a crashed process on this host is stale; another live process holds it.
            if (attempt === 0 && typeof lock.pid === "number" && lock.host === hostname() && !processAlive(lock.pid)) {
              await unlink(lockFile).catch(() => {});
              continue;
            }
          } catch { /* unreadable lock is treated as held */ }
          return null;
        }
      }
      return null;
    },
  };
}

export function deskSetupPlanDigest(writes: readonly DeskSetupWrite[]): string {
  return createHash("sha256").update(JSON.stringify(writes)).digest("hex");
}

function normalizedName(value: string): string {
  return value.trim().toLocaleLowerCase();
}

function normalizedDirectory(value: string | undefined | null): string {
  return (value ?? "").trim();
}

function deskCategory(value: string): DeskSetupId | null {
  const parts = value.split("•");
  if (parts.length < 2 || parts[0]!.trim().toLocaleLowerCase() !== "desk") return null;
  const name = parts.slice(1).join("•").trim().toLocaleLowerCase().replace(/[\s_]+/g, " ");
  if (name === "adam") return "adam";
  if (name === "tickets" || name === "ticket") return "tickets";
  if (name === "pr review" || name === "pr-review") return "pr-review";
  if (name === "pr keeper" || name === "pr-keeper") return "pr-keeper";
  return null;
}

function origins(inventory: DeskSetupInventory, projectId: string): DeskSetupWorkspace[] {
  return inventory.workspaces.filter((workspace) =>
    workspace.projectId === projectId && normalizedName(workspace.name) === "adhoc");
}

function completeDesks(inventory: DeskSetupInventory): Set<DeskSetupId> {
  const complete = new Set<DeskSetupId>();
  for (const desk of DESK_SETUP_DEFAULTS) {
    const projects = inventory.projects.filter((project) => normalizedName(project.name) === normalizedName(desk.projectName));
    if (projects.length === 1) {
      if (origins(inventory, projects[0]!.id).length === 1) complete.add(desk.id);
    }
  }
  return complete;
}

function duplicateIds<T extends { readonly id: string }>(rows: readonly T[]): boolean {
  return new Set(rows.map((row) => row.id)).size !== rows.length;
}

function intentWrites(intent: DeskSetupIntent): DeskSetupWrite[] {
  return intent.operations.map((operation) => ({
    id: operation.id,
    projectName: operation.projectName,
    workspaceName: operation.workspaceName,
    directory: operation.directory,
    projectRequestId: operation.projectRequestId,
    workspaceRequestId: operation.workspaceRequestId,
  }));
}

/** Build the idempotent plan for the first explicit setup or resume an unsettled intent. Never writes. */
export function planDeskSetup(context: DeskSetupContext, now = new Date().toISOString()): DeskSetupPlan {
  const skip = (reason: string): DeskSetupPlan => ({ status: "skip", reason, writes: [] });
  const { inventory, choices } = context;
  if (duplicateIds(inventory.projects) || duplicateIds(inventory.workspaces)) return skip("Ambiguous IDs in the native project or workspace inventory.");
  if (inventory.projects.some((project) => !project.id.trim()) || inventory.workspaces.some((workspace) => !workspace.id.trim())) return skip("Ambiguous blank native project or workspace ID.");
  if (context.priorIntent) {
    if (context.priorIntent.state !== "completed") {
      if (context.priorIntent.hostId !== context.hostId.trim()) return skip("A prior desk setup intent belongs to another host; nothing was changed.");
      const writes = intentWrites(context.priorIntent);
      if (writes.length === 0) return skip("A prior desk setup intent is unsettled; reconcile it before planning another.");
      return {
        status: "plan",
        hostId: context.priorIntent.hostId,
        intentId: context.priorIntent.intentId,
        planDigest: context.priorIntent.planDigest,
        createdAt: context.priorIntent.createdAt,
        writes,
        excludedProjectIds: context.priorIntent.excludedProjectIds ?? [],
        excludedWorkspaceIds: context.priorIntent.excludedWorkspaceIds ?? [],
      };
    }
    // A completed intent is idempotent for automatic setup. An explicit operator plan may still
    // find newly enabled or missing defaults from the current inventory.
    if (!context.explicit) return skip("Desk defaults were already set up on this host; nothing to do.");
  }
  if (context.installation !== "fresh" || !context.fresh) {
    if (completeDesks(inventory).size === DESK_SETUP_DEFAULTS.length) return skip("All four desk defaults already exist; nothing to do.");
    if (!context.explicit) return skip("Defaults are created only on a genuinely fresh setup; existing or upgraded installations receive no automatic changes.");
  }
  const disabled = new Set(choices?.disabled ?? []);
  const selected = DESK_SETUP_DEFAULTS.filter((desk) => !disabled.has(desk.id));
  if (selected.length === 0) return skip("Every default desk is disabled by the operator.");
  const names = selected.map((desk) => (choices?.customNames?.[desk.id] ?? desk.projectName).trim());
  if (names.some((name) => !name)) return skip("A custom desk name is blank.");
  if (new Set(names.map(normalizedName)).size !== names.length) return skip("Ambiguous custom desk names: two desks would share one native project name.");
  const hostId = context.hostId.trim();
  if (!hostId) return skip("No host identity for the setup intent.");
  const intentId = createHash("sha256").update(JSON.stringify([hostId, now, names])).digest("hex");
  const excludedProjectIds = inventory.projects.map((project) => project.id).sort();
  const excludedWorkspaceIds = inventory.workspaces.map((workspace) => workspace.id).sort();
  const writes: DeskSetupWrite[] = [];
  for (const desk of selected) {
    const projectName = (choices?.customNames?.[desk.id] ?? desk.projectName).trim();
    // Existing unrelated projects and workspaces are preserved. A desk this setup already
    // owns — matched by its exact name or desk convention, never by title similarity — is
    // reused only when its supported ADHOC origin is already present; otherwise stop
    // rather than duplicate or modify an existing desk.
    const byName = inventory.projects.filter((project) => normalizedName(project.name) === normalizedName(projectName));
    const byConvention = inventory.projects.filter((project) => deskCategory(project.name) === desk.id && normalizedName(project.name) !== normalizedName(projectName));
    const candidates = [...new Map([...byName, ...byConvention].map((project) => [project.id, project])).values()];
    if (candidates.length > 1) return skip(`Ambiguous existing projects for ${projectName}; nothing was created.`);
    if (candidates.length === 1) {
      const existing = origins(inventory, candidates[0]!.id);
      if (existing.length === 1) continue;
      if (existing.length > 1) return skip(`Ambiguous ADHOC origin workspaces for existing desk ${candidates[0]!.name}; nothing was created.`);
      return skip(`The existing project ${candidates[0]!.name} is not a complete ${desk.id} desk with one ADHOC origin workspace; nothing was created.`);
    }
    const directory = normalizedDirectory(context.directories[desk.id]);
    if (!directory) return skip(`No directory is configured for ${projectName}; nothing was created.`);
    const occupied = inventory.projects.some((project) => normalizedDirectory(project.directory) === directory)
      || inventory.workspaces.some((workspace) => normalizedDirectory(workspace.directory) === directory);
    if (occupied) return skip(`The directory ${directory} is already used by an unrelated project or workspace; nothing was created.`);
    writes.push({
      id: desk.id,
      projectName,
      workspaceName: desk.workspaceName,
      directory,
      projectRequestId: `desk-setup:${intentId}:${desk.id}:project`,
      workspaceRequestId: `desk-setup:${intentId}:${desk.id}:workspace`,
    });
  }
  if (writes.length === 0) return skip("All selected desk defaults already exist; nothing to do.");
  return { status: "plan", hostId, intentId, planDigest: deskSetupPlanDigest(writes), createdAt: now, writes, excludedProjectIds, excludedWorkspaceIds, ...(context.explicit ? { explicit: true } : {}) };
}

export type DeskSetupHost = {
  /** Supported Paseo project/workspace operations, never direct store edits. */
  createProject(input: { readonly requestId: string; readonly name: string; readonly directory: string }): Promise<{ readonly id: string }>;
  /** Supported rename used to complete an interrupted create before rename. */
  renameProject?(input: { readonly requestId: string; readonly projectId: string; readonly name: string }): Promise<void>;
  createWorkspace(input: { readonly requestId: string; readonly projectId: string; readonly name: string; readonly directory: string }): Promise<{ readonly id: string }>;
  /** Read the native project/workspace registry after an operation. */
  readback(): Promise<DeskSetupInventory>;
  now?(): string;
};

export type DeskSetupReceipt =
  | { readonly state: "skipped"; readonly reason: string; readonly writes: 0 }
  | { readonly state: "blocked"; readonly reason: string; readonly writes: number }
  | { readonly state: "completed"; readonly intent: DeskSetupIntent; readonly writes: number };

async function withLock<T>(store: DeskSetupIntentStore, work: () => Promise<T>, locked: () => T): Promise<T> {
  const release = store.acquireLock ? await store.acquireLock() : async () => {};
  if (!release) return locked();
  try {
    return await work();
  } finally {
    await release();
  }
}

function projectById(inventory: DeskSetupInventory, id: string): DeskSetupProject {
  const matches = inventory.projects.filter((project) => project.id === id);
  if (matches.length !== 1) throw new Error(`Project ${id} did not read back uniquely by native ID.`);
  return matches[0]!;
}

function workspaceById(inventory: DeskSetupInventory, id: string): DeskSetupWorkspace {
  const matches = inventory.workspaces.filter((workspace) => workspace.id === id);
  if (matches.length !== 1) throw new Error(`Workspace ${id} did not read back uniquely by native ID.`);
  return matches[0]!;
}

function verifyProjectExact(inventory: DeskSetupInventory, id: string, name: string, directory: string): DeskSetupProject {
  const project = projectById(inventory, id);
  if (project.name !== name) throw new Error(`Project ${name} did not read back with its exact native name.`);
  if (normalizedDirectory(project.directory) !== normalizedDirectory(directory)) {
    throw new Error(`Project ${name} did not read back with its exact directory ${directory}.`);
  }
  const sameName = inventory.projects.filter((item) => item.name === name);
  if (sameName.length !== 1) throw new Error(`Project name ${name} is ambiguous after readback (${sameName.length} projects).`);
  const sameDirectory = inventory.projects.filter((item) => normalizedDirectory(item.directory) === normalizedDirectory(directory));
  if (sameDirectory.length !== 1) throw new Error(`Project directory ${directory} is ambiguous after readback (${sameDirectory.length} projects).`);
  return project;
}

function verifyWorkspaceExact(inventory: DeskSetupInventory, id: string, projectId: string, name: string, directory: string): DeskSetupWorkspace {
  const workspace = workspaceById(inventory, id);
  if (workspace.projectId !== projectId || workspace.name !== name || normalizedDirectory(workspace.directory) !== normalizedDirectory(directory)) {
    throw new Error(`Workspace ${name} did not read back with its exact ID, project, name and directory.`);
  }
  const sameName = inventory.workspaces.filter((item) => item.projectId === projectId && item.name === name);
  if (sameName.length !== 1) throw new Error(`Workspace ${name} is ambiguous in project ${projectId} after readback (${sameName.length} workspaces).`);
  return workspace;
}

async function ensureProject(
  operation: DeskSetupIntentOperation,
  excludedProjectIds: ReadonlySet<string>,
  host: DeskSetupHost,
): Promise<DeskSetupProject> {
  let inventory = await host.readback();
  const excluded = (project: DeskSetupProject) => excludedProjectIds.has(project.id);
  if (operation.projectId) {
    let project = projectById(inventory, operation.projectId);
    if (excluded(project)) throw new Error(`Intent ${operation.id} points at an excluded prior project ID.`);
    if (project.name !== operation.projectName) {
      if (!host.renameProject) throw new Error(`Project ${operation.projectName} needs a rename the host does not expose.`);
      await host.renameProject({ requestId: `${operation.projectRequestId}:rename`, projectId: project.id, name: operation.projectName });
      inventory = await host.readback();
      project = projectById(inventory, project.id);
    }
    return verifyProjectExact(inventory, project.id, operation.projectName, operation.directory);
  }
  const directory = normalizedDirectory(operation.directory);
  const candidates = inventory.projects.filter((project) => !excluded(project) && normalizedDirectory(project.directory) === directory);
  if (candidates.length > 1) throw new Error(`Directory ${operation.directory} has several candidate projects; inspect the host before retrying.`);
  if (candidates.length === 1) {
    const candidate = candidates[0]!;
    const allowedNames = new Set([operation.projectName, basename(directory)]);
    if (!allowedNames.has(candidate.name)) throw new Error(`Directory ${operation.directory} contains an unrelated project ${candidate.name}; inspect the host before retrying.`);
    if (candidate.name !== operation.projectName) {
      if (!host.renameProject) throw new Error(`Project ${operation.projectName} needs a rename the host does not expose.`);
      await host.renameProject({ requestId: `${operation.projectRequestId}:rename`, projectId: candidate.id, name: operation.projectName });
      inventory = await host.readback();
    }
    return verifyProjectExact(inventory, candidate.id, operation.projectName, operation.directory);
  }
  const created = await host.createProject({ requestId: operation.projectRequestId, name: operation.projectName, directory: operation.directory });
  inventory = await host.readback();
  const createdProject = projectById(inventory, created.id);
  if (createdProject.name !== operation.projectName) {
    // A host that creates a project under its directory basename still needs the exact desk name.
    if (createdProject.name !== basename(directory)) {
      throw new Error(`Project ${operation.projectName} read back with an unexpected name ${createdProject.name}.`);
    }
    if (!host.renameProject) throw new Error(`Project ${operation.projectName} needs a rename the host does not expose.`);
    await host.renameProject({ requestId: `${operation.projectRequestId}:rename`, projectId: created.id, name: operation.projectName });
    inventory = await host.readback();
  }
  return verifyProjectExact(inventory, created.id, operation.projectName, operation.directory);
}

async function ensureWorkspace(
  operation: DeskSetupIntentOperation,
  project: DeskSetupProject,
  excludedWorkspaceIds: ReadonlySet<string>,
  host: DeskSetupHost,
): Promise<DeskSetupWorkspace> {
  let inventory = await host.readback();
  const excluded = (workspace: DeskSetupWorkspace) => excludedWorkspaceIds.has(workspace.id);
  const directory = normalizedDirectory(operation.directory);
  const matches = (workspace: DeskSetupWorkspace) =>
    workspace.projectId === project.id && workspace.name === operation.workspaceName && normalizedDirectory(workspace.directory) === directory;
  if (operation.workspaceId) {
    const workspace = workspaceById(inventory, operation.workspaceId);
    if (excluded(workspace)) throw new Error(`Intent ${operation.id} points at an excluded prior workspace ID.`);
    return verifyWorkspaceExact(inventory, workspace.id, project.id, operation.workspaceName, operation.directory);
  }
  const candidates = inventory.workspaces.filter((workspace) => !excluded(workspace) && matches(workspace));
  if (candidates.length > 1) throw new Error(`Workspace ${operation.workspaceName} has several candidates in project ${project.id}; inspect the host before retrying.`);
  if (candidates.length === 1) {
    return verifyWorkspaceExact(inventory, candidates[0]!.id, project.id, operation.workspaceName, operation.directory);
  }
  const created = await host.createWorkspace({ requestId: operation.workspaceRequestId, projectId: project.id, name: operation.workspaceName, directory: operation.directory });
  inventory = await host.readback();
  return verifyWorkspaceExact(inventory, created.id, project.id, operation.workspaceName, operation.directory);
}

/**
 * Execute one explicitly planned setup. The intent is persisted before any host call; every step
 * is reconciled by exact native ID, name and directory, adopted only when it is not a baseline
 * excluded ID, resumed after a crash or interrupted rename, and confirmed by authoritative
 * readback. No restart is requested.
 */
export async function executeDeskSetup(plan: DeskSetupPlan, store: DeskSetupIntentStore, host: DeskSetupHost): Promise<DeskSetupReceipt> {
  if (plan.status !== "plan") return { state: "skipped", reason: plan.reason, writes: 0 };
  return withLock(store, async () => {
    const existing = await store.read();
    if (existing && existing.intentId !== plan.intentId) {
      if (existing.state === "completed") {
        // Automatic/default plans never supersede a completed setup. Only a newly reviewed explicit
        // operator plan for still-missing defaults may follow it.
        if (!plan.explicit) return { state: "skipped", reason: "Desk defaults were already set up on this host; nothing to do.", writes: 0 };
      } else {
        return { state: "blocked", reason: "A prior desk setup intent is unsettled; reconcile it before starting another.", writes: 0 };
      }
    }
    if (existing && existing.intentId === plan.intentId && existing.state === "completed") {
      return { state: "skipped", reason: "Desk defaults were already set up on this host; nothing to do.", writes: 0 };
    }
    // A completed earlier intent may be superseded only by a newly reviewed explicit plan whose
    // missing desks are not complete yet; planDeskSetup already verified the current inventory.
    const resume = existing && existing.intentId === plan.intentId ? existing : null;

    const excludedProjectIds = new Set(resume?.excludedProjectIds ?? plan.excludedProjectIds);
    const excludedWorkspaceIds = new Set(resume?.excludedWorkspaceIds ?? plan.excludedWorkspaceIds);
    let currentOperations: DeskSetupIntentOperation[] = (resume?.operations ?? plan.writes.map((write) => ({
      id: write.id,
      projectRequestId: write.projectRequestId,
      workspaceRequestId: write.workspaceRequestId,
      projectName: write.projectName,
      workspaceName: write.workspaceName,
      directory: write.directory,
      projectId: null,
      workspaceId: null,
    }))).map((operation) => ({ ...operation }));
    const createdAt = resume?.createdAt ?? plan.createdAt;
    let intent: DeskSetupIntent = {
      schema: 1,
      intentId: plan.intentId,
      hostId: plan.hostId,
      planDigest: plan.planDigest,
      createdAt,
      state: "intent",
      operations: currentOperations,
      readback: resume?.readback ?? null,
      message: null,
      excludedProjectIds: [...excludedProjectIds],
      excludedWorkspaceIds: [...excludedWorkspaceIds],
    };
    await store.write(intent);

    const save = async (state: DeskSetupIntent["state"], extra: Partial<DeskSetupIntent> = {}) => {
      intent = { ...intent, ...extra, state, operations: currentOperations.map((operation) => ({ ...operation })) };
      await store.write(intent);
    };
    try {
      for (let index = 0; index < currentOperations.length; index += 1) {
        let operation = currentOperations[index]!;
        const project = await ensureProject(operation, excludedProjectIds, host);
        if (operation.projectId !== project.id) {
          operation = { ...operation, projectId: project.id };
          currentOperations[index] = operation;
          await save("intent");
        }
        const workspace = await ensureWorkspace(operation, project, excludedWorkspaceIds, host);
        if (operation.workspaceId !== workspace.id) {
          operation = { ...operation, workspaceId: workspace.id };
          currentOperations[index] = operation;
          await save("intent");
        }
      }
      const finalInventory = await host.readback();
      for (const operation of currentOperations) {
        if (!operation.projectId || !operation.workspaceId) throw new Error("Desk setup intent is missing a confirmed native ID.");
        verifyProjectExact(finalInventory, operation.projectId, operation.projectName, operation.directory);
        verifyWorkspaceExact(finalInventory, operation.workspaceId, operation.projectId, operation.workspaceName, operation.directory);
      }
      const completed: DeskSetupIntent = {
        ...intent,
        state: "completed",
        operations: currentOperations,
        readback: finalInventory,
        message: null,
      };
      await store.write(completed);
      return { state: "completed", intent: completed, writes: currentOperations.length };
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      const unsettled: DeskSetupIntent = {
        ...intent,
        state: "unsettled",
        operations: currentOperations.map((operation) => ({ ...operation })),
        message,
      };
      await store.write(unsettled).catch(() => {});
      // An unsettled intent blocks another dispatch; resuming settles it by exact readback only.
      return { state: "blocked", reason: message, writes: currentOperations.filter((operation) => operation.workspaceId !== null).length };
    }
  }, () => ({ state: "blocked", reason: "Another desk setup run is active on this host; wait for it to finish.", writes: 0 }));
}

export { memoryDeskSetupIntentStore as memoryStore };

import { readdir, readFile, stat } from "node:fs/promises";
import { basename, dirname, join } from "node:path";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import type { PaseoApi } from "@getpaseo/client";
import {
  createFileDeskSetupIntentStore,
  deskSetupPlanDigest,
  executeDeskSetup,
  memoryDeskSetupIntentStore,
  planDeskSetup,
  type DeskSetupChoices,
  type DeskSetupHost,
  type DeskSetupId,
  type DeskSetupIntent,
  type DeskSetupIntentStore,
  type DeskSetupInventory,
  type DeskSetupPlan,
  type DeskSetupReceipt,
  type DeskSetupWrite,
} from "./desk-setup";
import { primeInBackground, publicConnectorGap, safeHostError, withPublicHostClient, type PublicHostClient } from "./host-connector";
import { loadPublicHostConnector, type LoadPublicNodeConnector, type PublicNodeConnector } from "./paseo-host";
import type { KontorPluginConfig } from "./config";
import {
  ensureDeskSetupRpc,
  executeDeskSetupRpc,
  planDeskSetupRpc,
  type DeskSetupChoicesInput,
  type DeskSetupPlanView,
  type DeskSetupReceiptView,
} from "../shared/desk-setup";

const CLIENT_ID = "kontor-paseo-plugin";
const STATE_DIR = "plugin-state";
const KONTOR_STATE = "kontor";
const DESK_SETUP_STATE = "desk-setup-v1";
const DESK_SETUP_HOSTS = "hosts";
const MAX_WORKSPACE_PAGES = 100;

/**
 * Sampler-created state is ephemeral telemetry, not evidence of an installed Kontor setup.
 * A clean install can gain these entries before the first desk setup runs.
 */
const SAMPLER_STATE_ENTRIES = new Set(["capacity-history-v1", "capacity-identity-v1", "vendor-usage-cache-v1"]);

type HostProject = {
  projectId?: string;
  projectDisplayName?: string | null;
  projectCustomName?: string | null;
  projectRootPath?: string | null;
};

type HostWorkspace = {
  id?: string;
  projectId?: string;
  name?: string | null;
  title?: string | null;
  workspaceDirectory?: string | null;
  projectRootPath?: string | null;
  archivingAt?: string | null;
};

type DeskSetupHostClient = PublicHostClient & {
  listProjects?(options?: unknown): Promise<{ projects?: HostProject[]; error?: string | null }>;
  fetchWorkspaces?(options?: { page?: { limit?: number; cursor?: string } }): Promise<{
    entries?: HostWorkspace[];
    emptyProjects?: HostProject[];
    pageInfo?: { hasMore?: boolean; nextCursor?: string | null };
    error?: string | null;
  }>;
  addProject?(cwd: string, requestId?: string): Promise<{ project?: HostProject | null; error?: string | null; errorCode?: string | null }>;
  createProjectDirectory?(input: { parentPath: string; name: string }, requestId?: string): Promise<{ directoryPath?: string | null; project?: HostProject | null; error?: string | null; errorCode?: string | null }>;
  renameProject?(projectId: string, customName: string | null, requestId?: string): Promise<{ customName?: string | null }>;
  createWorkspace?(input: {
    source: { kind: "directory"; path: string; projectId?: string };
    title?: string;
    idempotencyKey?: string;
  }, requestId?: string): Promise<{
    workspace?: HostWorkspace | null;
    error?: string | null;
  }>;
};

export type KontorInstallationProbe = {
  readonly fresh: boolean;
  readonly installation: "fresh" | "existing" | "upgrade";
};

async function directoryHasEntries(path: string): Promise<{ present: boolean; error: string | null }> {
  try {
    const entries = await readdir(path);
    return { present: entries.length > 0, error: null };
  } catch (error) {
    if (error && typeof error === "object" && "code" in error) {
      if (error.code === "ENOENT") return { present: false, error: null };
      if (error.code === "ENOTDIR") {
        try {
          await stat(path);
          return { present: true, error: null };
        } catch {
          return { present: false, error: "unreadable" };
        }
      }
    }
    return { present: false, error: "unreadable" };
  }
}

/** A desk setup directory is genuine state only once it holds a persisted host intent record. */
async function hasDeskSetupRecord(root: string): Promise<boolean> {
  const hosts = join(root, DESK_SETUP_STATE, DESK_SETUP_HOSTS);
  try {
    const entries = await readdir(hosts);
    if (entries.some((entry) => entry.endsWith(".json"))) return true;
  } catch (error) {
    if (!(error && typeof error === "object" && "code" in error && error.code === "ENOENT")) return true;
  }
  // A record from an earlier layout directly under desk-setup-v1 is also installation evidence.
  try {
    const entries = await readdir(join(root, DESK_SETUP_STATE));
    return entries.some((entry) => entry.endsWith(".json"));
  } catch {
    return false;
  }
}

/**
 * Installation evidence, not Paseo projects: a genuinely fresh Kontor setup has no genuine
 * Kontor state or config. Sampler telemetry (capacity history/identity, vendor usage cache)
 * does not make an installation old. Persisted desk setup state alone is an existing setup;
 * any other Kontor state or config means an upgrade.
 */
export async function probeKontorInstallation(paseoHome: string): Promise<KontorInstallationProbe> {
  const statePath = join(paseoHome, STATE_DIR, KONTOR_STATE);
  const configPath = join(paseoHome, "plugin-config", KONTOR_STATE);
  let stateEntries: string[] = [];
  try {
    stateEntries = await readdir(statePath);
  } catch (error) {
    if (!(error && typeof error === "object" && "code" in error && error.code === "ENOENT")) {
      return { fresh: false, installation: "existing" };
    }
  }
  const relevantState = stateEntries.filter((entry) => !SAMPLER_STATE_ENTRIES.has(entry));
  const config = await directoryHasEntries(configPath);
  if (config.error) return { fresh: false, installation: "existing" };
  const otherState = relevantState.filter((entry) => entry !== DESK_SETUP_STATE);
  const deskStatePresent = relevantState.includes(DESK_SETUP_STATE) ? await hasDeskSetupRecord(statePath) : false;
  if (otherState.length === 0 && !config.present) {
    return deskStatePresent
      ? { fresh: false, installation: "existing" }
      : { fresh: true, installation: "fresh" };
  }
  return { fresh: false, installation: "upgrade" };
}

function projectNameOf(project: HostProject): string {
  return (project.projectCustomName ?? project.projectDisplayName ?? "").trim();
}

function workspaceNameOf(workspace: HostWorkspace): string {
  return (workspace.name ?? workspace.title ?? "").trim();
}

function hostInventory(projects: readonly HostProject[], workspaces: readonly HostWorkspace[]): DeskSetupInventory {
  const byId = new Map<string, { id: string; name: string; directory: string }>();
  for (const project of projects) {
    if (!project.projectId?.trim()) continue;
    byId.set(project.projectId, {
      id: project.projectId,
      name: projectNameOf(project),
      directory: (project.projectRootPath ?? "").trim(),
    });
  }
  const resultWorkspaces = workspaces.flatMap((workspace) => {
    if (!workspace.id?.trim() || !workspace.projectId?.trim() || workspace.archivingAt) return [];
    return [{
      id: workspace.id,
      projectId: workspace.projectId,
      name: workspaceNameOf(workspace),
      directory: (workspace.workspaceDirectory ?? workspace.projectRootPath ?? "").trim(),
    }];
  });
  return { projects: [...byId.values()], workspaces: resultWorkspaces };
}

function capabilityProblem(client: DeskSetupHostClient): string | null {
  const missing = [
    typeof client.listProjects === "function" ? null : "listProjects",
    typeof client.fetchWorkspaces === "function" ? null : "fetchWorkspaces",
    typeof client.createProjectDirectory === "function" ? null : "createProjectDirectory",
    typeof client.addProject === "function" ? null : "addProject",
    typeof client.renameProject === "function" ? null : "renameProject",
    typeof client.createWorkspace === "function" ? null : "createWorkspace",
  ].filter((name): name is string => name !== null);
  return missing.length ? `The public host client does not expose the supported desk setup operations (${missing.join(", ")}), so nothing was planned or changed.` : null;
}

async function readHostInventory(client: DeskSetupHostClient): Promise<DeskSetupInventory> {
  const projectsList = await client.listProjects!();
  if (projectsList?.error) throw safeHostError(`The host could not list projects: ${projectsList.error}`);
  const projects: HostProject[] = [...(projectsList?.projects ?? [])];
  const workspaces: HostWorkspace[] = [];
  let cursor: string | undefined;
  let pages = 0;
  do {
    const page = await client.fetchWorkspaces!({ page: { limit: 200, ...(cursor ? { cursor } : {}) } });
    if (!page || !Array.isArray(page.entries)) throw safeHostError("The host returned an unreadable workspace inventory.");
    workspaces.push(...page.entries);
    if (page.emptyProjects) projects.push(...page.emptyProjects);
    const next = page.pageInfo?.nextCursor ?? undefined;
    if (page.pageInfo?.hasMore && next === cursor) throw safeHostError("The host workspace inventory repeated its cursor.");
    cursor = page.pageInfo?.hasMore ? next : undefined;
    pages += 1;
  } while (cursor && pages < MAX_WORKSPACE_PAGES);
  if (cursor) throw safeHostError("The host workspace inventory exceeded its page bound.");
  const byId = new Map<string, HostProject>();
  for (const project of projects) if (project.projectId && !byId.has(project.projectId)) byId.set(project.projectId, project);
  return hostInventory([...byId.values()], workspaces);
}

function createAdapter(client: DeskSetupHostClient, now: () => string): DeskSetupHost {
  const rename = async (projectId: string, name: string, requestId: string) => {
    if (typeof client.renameProject !== "function") throw safeHostError("The host does not expose the supported project rename operation.");
    const renamed = await client.renameProject(projectId, name, requestId);
    if (renamed?.customName !== name) throw safeHostError(`The host did not confirm the ${name} project name.`);
  };
  return {
    async createProject({ requestId, name, directory }) {
      const parentPath = dirname(directory);
      const directoryName = basename(directory);
      let created = await client.createProjectDirectory!({ parentPath, name: directoryName }, `${requestId}:dir`);
      if (created?.error) {
        // A crash after directory creation but before project registration leaves the directory
        // on disk; add the existing exact directory through the supported operation instead.
        let existingDirectory = false;
        try { existingDirectory = (await stat(directory)).isDirectory(); } catch { existingDirectory = false; }
        if (!existingDirectory) throw safeHostError(`The host refused the ${name} project directory: ${created.error}`);
        created = { project: null, error: null };
      }
      let project = created?.project ?? null;
      if (!project) {
        const added = await client.addProject!(directory, `${requestId}:add`);
        if (added?.error) throw safeHostError(`The host refused the ${name} project: ${added.error}`);
        project = added?.project ?? null;
      }
      const projectId = project?.projectId?.trim();
      if (!projectId) throw safeHostError(`The host did not return a native project ID for ${name}.`);
      if (projectNameOf(project!) !== name) await rename(projectId, name, `${requestId}:name`);
      return { id: projectId };
    },
    async renameProject({ requestId, projectId, name }) {
      await rename(projectId, name, requestId);
    },
    async createWorkspace({ requestId, projectId, name, directory }) {
      const created = await client.createWorkspace!({
        source: { kind: "directory", path: directory, projectId },
        title: name,
        idempotencyKey: requestId,
      }, `${requestId}:create`);
      if (created?.error) throw safeHostError(`The host refused the ${name} workspace: ${created.error}`);
      const workspaceId = created?.workspace?.id?.trim();
      if (!workspaceId) throw safeHostError(`The host did not return a native workspace ID for ${name}.`);
      return { id: workspaceId };
    },
    async readback() { return readHostInventory(client); },
    now,
  };
}

export type DeskSetupServiceDeps = {
  readonly load?: LoadPublicNodeConnector;
  readonly now?: () => string;
  readonly installationProbe?: (paseoHome: string) => Promise<KontorInstallationProbe>;
  /** Test seam: replaces the durable host intent store. Production always uses the file store. */
  readonly store?: (hostId: string) => DeskSetupIntentStore;
  readonly directories?: Partial<Record<DeskSetupId, string>>;
  /** Automatic fresh-install setup on entry; tests that only exercise RPCs turn it off. */
  readonly autoSetup?: boolean;
};

function choicesOf(input: DeskSetupChoicesInput | undefined): DeskSetupChoices | undefined {
  if (!input) return undefined;
  const disabled = input.disabled ? [...input.disabled] : undefined;
  const customNames = input.customNames ? { ...input.customNames } : undefined;
  return disabled || customNames ? { ...(disabled ? { disabled } : {}), ...(customNames ? { customNames } : {}) } : undefined;
}

function planView(plan: DeskSetupPlan): DeskSetupPlanView {
  if (plan.status === "skip") return { status: "skip", reason: plan.reason, writes: [] };
  return {
    status: "plan", hostId: plan.hostId, intentId: plan.intentId, planDigest: plan.planDigest, createdAt: plan.createdAt,
    writes: plan.writes.map((write) => ({ id: write.id, projectName: write.projectName, workspaceName: write.workspaceName, directory: write.directory })),
    excludedProjectIds: [...plan.excludedProjectIds],
    excludedWorkspaceIds: [...plan.excludedWorkspaceIds],
  };
}

function receiptView(receipt: DeskSetupReceipt): DeskSetupReceiptView {
  if (receipt.state === "skipped") return { state: "skipped", reason: receipt.reason, writes: 0 };
  if (receipt.state === "blocked") return { state: "blocked", reason: receipt.reason, writes: receipt.writes };
  return {
    state: "completed", intentId: receipt.intent.intentId, writes: receipt.writes,
    readback: {
      projects: receipt.intent.readback?.projects.map((project) => project.name) ?? [],
      workspaces: receipt.intent.readback?.workspaces.map((workspace) => workspace.name) ?? [],
    },
  };
}

function defaultDirectories(config: Pick<KontorPluginConfig, "paseoWorktreesRoot">): Partial<Record<DeskSetupId, string>> {
  const base = dirname(config.paseoWorktreesRoot);
  return {
    adam: join(base, "kontor-desk-adam"),
    tickets: join(base, "kontor-desk-tickets"),
    "pr-review": join(base, "kontor-desk-pr-review"),
    "pr-keeper": join(base, "kontor-desk-pr-keeper"),
  };
}

async function selfServerId(paseo: PaseoApi): Promise<string> {
  const self = (await paseo.hosts.list()).self.serverId?.trim();
  if (!self) throw new Error("The host identity is unavailable, so desk setup cannot be host-qualified.");
  return self;
}

function storeFor(config: Pick<KontorPluginConfig, "paseoWorktreesRoot">, hostId: string, deps: DeskSetupServiceDeps): DeskSetupIntentStore {
  if (deps.store) return deps.store(hostId);
  return createFileDeskSetupIntentStore(join(dirname(config.paseoWorktreesRoot), STATE_DIR, KONTOR_STATE, DESK_SETUP_STATE, DESK_SETUP_HOSTS), hostId);
}

async function priorIntent(store: DeskSetupIntentStore): Promise<{ intent: DeskSetupIntent | null; error: string | null }> {
  try { return { intent: await store.read(), error: null }; }
  catch (error) { return { intent: null, error: error instanceof Error ? error.message : String(error) }; }
}

function writesFromIntent(intent: DeskSetupIntent): DeskSetupWrite[] {
  return intent.operations.map((operation) => ({
    id: operation.id,
    projectName: operation.projectName,
    workspaceName: operation.workspaceName,
    directory: operation.directory,
    projectRequestId: operation.projectRequestId,
    workspaceRequestId: operation.workspaceRequestId,
  }));
}

type DirectHost = { readonly client: DeskSetupHostClient; readonly serverId: string };

/** Direct public node connection for the automatic fresh-install entry; verifies a stable host id. */
async function withDirectHost<T>(connection: string, load: LoadPublicNodeConnector, work: (host: DirectHost) => Promise<T>): Promise<{ ok: true; value: T } | { ok: false; gap: string }> {
  if (!connection.trim()) return { ok: false, gap: "No server-selected paired host is configured for desk setup." };
  const connector: PublicNodeConnector | null = await load();
  if (!connector) return { ok: false, gap: "The installed host runtime does not provide the public node connector, so desk setup is unavailable." };
  let client: DeskSetupHostClient | null = null;
  try {
    client = connector.createHostClient(connection, { clientId: CLIENT_ID, connectTimeoutMs: 10_000 }) as DeskSetupHostClient;
    if (typeof client.connect !== "function" || typeof client.close !== "function") return { ok: false, gap: "The public node connector did not provide a connectable host client." };
    await client.connect();
    const before = client.getLastServerInfoMessage?.()?.serverId?.trim();
    if (!before) return { ok: false, gap: "The public host connector did not report a stable daemon server identity." };
    const value = await work({ client, serverId: before });
    const after = client.getLastServerInfoMessage?.()?.serverId?.trim();
    if (!after || after !== before) return { ok: false, gap: "The daemon server identity changed during desk setup, so its result is not host-qualified." };
    return { ok: true, value };
  } catch (error) {
    return { ok: false, gap: error instanceof Error ? error.message : String(error) };
  } finally {
    await client?.close?.().catch(() => {});
  }
}

/**
 * Registers the explicit desk setup RPCs and the real fresh-install entry trigger.
 * Planning is read-only; execution requires the exact reviewed plan, persists intent before any
 * effect and confirms every effect by exact readback. Plugin load never mutates an existing or
 * upgraded installation and never restarts the host.
 */
export function contributeDeskSetup(server: PluginServerContext, config: Pick<KontorPluginConfig, "paseoHost" | "paseoWorktreesRoot">, deps: DeskSetupServiceDeps = {}): () => void {
  const load = deps.load ?? loadPublicHostConnector;
  primeInBackground(load);
  const now = deps.now ?? (() => new Date().toISOString());
  const probe = deps.installationProbe ?? probeKontorInstallation;
  const paseoHome = dirname(config.paseoWorktreesRoot);
  const directories = deps.directories ?? defaultDirectories(config);
  let disposed = false;

  const connect = async <T>(paseo: PaseoApi, work: (client: DeskSetupHostClient) => Promise<T>) => {
    const self = await selfServerId(paseo);
    if (!config.paseoHost?.trim() && publicConnectorGap() !== null) return { ok: false as const, gap: publicConnectorGap() ?? "No server-selected paired host is configured for desk setup." };
    return withPublicHostClient(config.paseoHost ?? "", CLIENT_ID, self, async (client) => work(client as DeskSetupHostClient), load);
  };
  const unavailablePlan = (reason: string): DeskSetupPlanView => ({ status: "skip", reason, writes: [] });
  const blockedReceipt = (reason: string, writes = 0): DeskSetupReceiptView => ({ state: "blocked", reason, writes });
  const availability = async (paseo: PaseoApi, work: (client: DeskSetupHostClient) => Promise<DeskSetupPlanView>): Promise<DeskSetupPlanView> => {
    if (disposed) return unavailablePlan("Kontor is stopping, so desk setup is unavailable.");
    const connected = await connect(paseo, async (client) => {
      const problem = capabilityProblem(client);
      return problem ? unavailablePlan(problem) : work(client);
    }).catch((error: unknown) => ({ ok: false as const, gap: error instanceof Error ? error.message : String(error), ran: false }));
    return connected.ok ? connected.value : unavailablePlan(connected.gap);
  };

  const ensureSetup = async (
    client: DeskSetupHostClient,
    hostId: string,
    installation: KontorInstallationProbe,
    choices: DeskSetupChoices | undefined,
    fallbackGap: (gap: string) => DeskSetupReceiptView,
  ): Promise<DeskSetupReceiptView> => {
    const problem = capabilityProblem(client);
    if (problem) return blockedReceipt(problem);
    const store = storeFor(config, hostId, deps);
    const prior = await priorIntent(store);
    if (prior.error) return blockedReceipt(`The desk setup state could not be read: ${prior.error}`);
    if (prior.intent?.state === "completed") {
      return { state: "skipped", reason: "Desk defaults were already set up on this host; nothing to do.", writes: 0 };
    }
    if (!installation.fresh && !prior.intent) {
      return {
        state: "skipped",
        reason: "Defaults are created only on a genuinely fresh setup; existing or upgraded installations receive no automatic changes.",
        writes: 0,
      };
    }
    let inventory: DeskSetupInventory;
    try { inventory = await readHostInventory(client); } catch (error) {
      return fallbackGap(error instanceof Error ? error.message : String(error));
    }
    const plan = planDeskSetup({
      hostId, inventory, fresh: installation.fresh, installation: installation.installation,
      priorIntent: prior.intent, directories, choices,
    }, now());
    if (plan.status !== "plan") return { state: "skipped", reason: plan.reason, writes: 0 };
    const host = createAdapter(client, now);
    return receiptView(await executeDeskSetup(plan, store, host));
  };

  server.handle(planDeskSetupRpc, async (input, { paseo }) => {
    return availability(paseo, async (client) => {
      let self: string;
      try { self = await selfServerId(paseo); } catch (error) { return unavailablePlan(error instanceof Error ? error.message : String(error)); }
      const installation = await probe(paseoHome);
      const store = storeFor(config, self, deps);
      const prior = await priorIntent(store);
      if (prior.error) return unavailablePlan(`The desk setup state could not be read: ${prior.error}`);
      let inventory: DeskSetupInventory;
      try { inventory = await readHostInventory(client); } catch (error) { return unavailablePlan(error instanceof Error ? error.message : String(error)); }
      const plan = planDeskSetup({
        hostId: self, inventory, fresh: installation.fresh, installation: installation.installation,
        priorIntent: prior.intent, directories, choices: choicesOf(input),
      }, now());
      return planView(plan);
    });
  });

  server.handle(executeDeskSetupRpc, async (input, { paseo }): Promise<DeskSetupReceiptView> => {
    if (disposed) return blockedReceipt("Kontor is stopping, so desk setup is unavailable.");
    let self: string;
    try { self = await selfServerId(paseo); } catch (error) { return blockedReceipt(error instanceof Error ? error.message : String(error)); }
    const store = storeFor(config, self, deps);
    const prior = await priorIntent(store);
    if (prior.error) return blockedReceipt(`The desk setup state could not be read: ${prior.error}`);
    const existing = prior.intent && prior.intent.intentId === input.intentId ? prior.intent : null;
    const connected = await connect(paseo, async (client): Promise<DeskSetupReceiptView> => {
      const problem = capabilityProblem(client);
      if (problem) return blockedReceipt(problem);
      let plan: DeskSetupPlan;
      if (existing) {
        if (existing.hostId !== self || existing.planDigest !== input.planDigest) {
          return blockedReceipt("The desk setup plan does not match the recorded intent on this host; nothing was changed.");
        }
        plan = {
          status: "plan", hostId: existing.hostId, intentId: existing.intentId, planDigest: existing.planDigest,
          createdAt: existing.createdAt, writes: writesFromIntent(existing),
          excludedProjectIds: existing.excludedProjectIds ?? [], excludedWorkspaceIds: existing.excludedWorkspaceIds ?? [],
        };
      } else {
        const installation = await probe(paseoHome);
        let inventory: DeskSetupInventory;
        try { inventory = await readHostInventory(client); } catch (error) { return blockedReceipt(error instanceof Error ? error.message : String(error)); }
        const replanned = planDeskSetup({
          hostId: self, inventory, fresh: installation.fresh, installation: installation.installation,
          priorIntent: prior.intent, directories, choices: choicesOf(input.choices),
        }, input.createdAt);
        if (replanned.status !== "plan") return blockedReceipt(`The desk setup plan changed before execution: ${replanned.reason}`);
        if (replanned.hostId !== self || replanned.intentId !== input.intentId || replanned.planDigest !== input.planDigest) {
          return blockedReceipt("The desk setup plan no longer matches this host's inventory; review a fresh plan before executing.");
        }
        plan = replanned;
      }
      const host = createAdapter(client, now);
      return receiptView(await executeDeskSetup(plan, store, host));
    }).catch((error: unknown) => ({ ok: false as const, gap: error instanceof Error ? error.message : String(error), ran: false }));
    return connected.ok ? connected.value : blockedReceipt(connected.gap);
  });

  server.handle(ensureDeskSetupRpc, async (input, { paseo }): Promise<DeskSetupReceiptView> => {
    if (disposed) return blockedReceipt("Kontor is stopping, so desk setup is unavailable.");
    let self: string;
    try { self = await selfServerId(paseo); } catch (error) { return blockedReceipt(error instanceof Error ? error.message : String(error)); }
    const installation = await probe(paseoHome);
    const store = storeFor(config, self, deps);
    const prior = await priorIntent(store);
    if (prior.error) return blockedReceipt(`The desk setup state could not be read: ${prior.error}`);
    if (prior.intent?.state === "completed") {
      return { state: "skipped", reason: "Desk defaults were already set up on this host; nothing to do.", writes: 0 };
    }
    if (!installation.fresh && !prior.intent) {
      return { state: "skipped", reason: "Defaults are created only on a genuinely fresh setup; existing or upgraded installations receive no automatic changes.", writes: 0 };
    }
    const connected = await connect(paseo, (client) => ensureSetup(client, self, installation, choicesOf(input), blockedReceipt))
      .catch((error: unknown) => ({ ok: false as const, gap: error instanceof Error ? error.message : String(error), ran: false }));
    return connected.ok ? connected.value : blockedReceipt(connected.gap);
  });

  const storeDirectory = join(dirname(config.paseoWorktreesRoot), STATE_DIR, KONTOR_STATE, DESK_SETUP_STATE, DESK_SETUP_HOSTS);
  const hasUnsettledFileIntent = async (): Promise<boolean> => {
    try {
      for (const entry of await readdir(storeDirectory)) {
        if (!entry.endsWith(".json")) continue;
        try {
          const stored = JSON.parse(await readFile(join(storeDirectory, entry), "utf8")) as { state?: unknown };
          if (!stored || stored.state !== "completed") return true;
        } catch {
          return true;
        }
      }
      return false;
    } catch (error) {
      return !(error && typeof error === "object" && "code" in error && error.code === "ENOENT");
    }
  };

  // Fresh-install trigger: only on a genuinely fresh setup or when a durable prior intent still
  // needs verified resume. Existing/upgraded installs with no unsettled intent return before
  // connecting, so ordinary plugin load never mutates them.
  if (deps.autoSetup !== false) {
    void (async () => {
      try {
        if (disposed) return;
        const installation = await probe(paseoHome);
        if (installation.installation === "upgrade") return;
        if (!installation.fresh && !(await hasUnsettledFileIntent())) return;
        if (disposed) return;
        const connected = await withDirectHost(config.paseoHost ?? "", load, async ({ client, serverId }) => {
          if (disposed) return;
          return ensureSetup(client, serverId, installation, undefined, (gap) => blockedReceipt(gap));
        });
        void connected;
      } catch {
        // Automatic fresh setup is best effort; the explicit RPCs report exact gaps and recovery.
      }
    })();
  }

  return () => { disposed = true; };
}

export { deskSetupPlanDigest, memoryDeskSetupIntentStore };

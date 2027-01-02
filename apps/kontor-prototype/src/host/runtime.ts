import { fleetRpc } from "../fixtures/fleet";
import { fixtureFolder } from "./projects";
import { tokenomicsRpc } from "../fixtures/tokenomics";
import { capacityFixture } from "../fixtures/ai-capacity";
import type { CapacityScope } from "../../../paseo-plugin/shared/ai-capacity";
import type { PaseoApi } from "@getpaseo/client";
import { DEFAULT_ORGANIZATION_SETTINGS, organizationDocumentSchema, organizationFoldersSchema, organizationSettingsSchema, type OrganizationDocumentSettings, type OrganizationSettings } from "../../../paseo-plugin/shared/organization";
import { DEFAULT_KEYBOARD_SETTINGS, keyboardSettingsSchema, type KeyboardSettings } from "../../../paseo-plugin/shared/keyboard";
import { DEFAULT_HOST_MONITOR_SETTINGS, hostMonitorSettingsSchema, type HostMonitorSettings } from "../../../paseo-plugin/shared/host-monitor-settings";
import { topicOfferSettingsSchema, type TopicOfferSettings } from "../../../paseo-plugin/shared/session-create";
import { separateWorkSessions } from "../fixtures/separate-work";
import { separateWorkRpc } from "./separate-work";
import { limitSwitchSettingsSchema, type LimitSwitchSettings } from "../../../paseo-plugin/shared/limit-switch";
import { baseSessions, deskSessions, DESK_PROJECTS, DESK_WORKSPACES, longSessions, roleSessions, scrollSessions, timeSessions, WORKSPACES, type FixtureSession } from "../fixtures/sessions";
import { modelUsageSessions } from "../fixtures/model-usage";
import { lifecycleSessions } from "../fixtures/lifecycle";
import { archivedSessions } from "../fixtures/archived";
import { FOLDER_PROJECTS, FOLDER_WORKSPACES, folderSessions } from "../fixtures/folders";
import { recoverySessions } from "../fixtures/recovery";
import { subagentAnswer, subagentSessions } from "../fixtures/subagents";
import { fixtureLifecycle } from "./session-lifecycle";
import { fixtureCleanup } from "./session-cleanup";
import { fixtureCreate, fixtureDesk } from "./session-create";
import { fixtureNavigator } from "./session-navigator";
import { fixtureTakeover, isTakeoverSimMode } from "./session-takeover";
import { integrationSessions, SYNTHETIC_RECORDED_TOTALS, SYNTHETIC_TOTALS } from "../fixtures/integration";
import { capturedFixture } from "../fixtures/captured";
import { recentStorageKey } from "../../../paseo-plugin/client/recent-sessions";
import { deskFixture, sourceFixtures } from "../fixtures/supervision";
import { DECISIONS_CAPTURE, SOURCE_READS } from "../fixtures/sources";
import { responsibilityFixture } from "../fixtures/responsibility";
import { SCENARIOS, type Scenario } from "../scenarios";
import { logHostEvent } from "./event-log";

/**
 * The fixture host: one fictional Paseo server whose sessions, workspaces,
 * configured sources and plugin settings live in this page's memory. Nothing
 * here opens a network connection; a reload resets everything.
 */
const personal = new URLSearchParams(window.location.search).get("host") === "personal";
export const HOST_ID = personal ? "srv_personal" : "srv_prototype";
export const HOST_LABEL = personal ? "Personal host" : "Prototype host";

const params = new URLSearchParams(window.location.search);
export const scenario: Scenario = SCENARIOS.find((value) => value.id === params.get("scenario")) ?? SCENARIOS[0]!;
/** SIMULATED outcome switches: `takeoverSim` overrides the scenario's, `clipboard=denied` refuses copies, `create=pending` holds an unsettled creation. */
const takeoverSim = isTakeoverSimMode(params.get("takeoverSim")) ? params.get("takeoverSim") as Scenario["takeoverSim"] : scenario.takeoverSim;
const switches = [takeoverSim && takeoverSim !== "success" ? `takeoverSim=${takeoverSim}` : null, params.get("clipboard") === "denied" ? "clipboard=denied" : null, params.get("create") === "pending" ? "create=pending" : null].filter(Boolean);
if (switches.length) logHostEvent("simulated.switch", `SIMULATED outcomes: ${switches.join(", ")}`);

type HostStatus = "idle" | "connecting" | "online" | "offline" | "error";
let hostStatus: HostStatus = "online";
const hostListeners = new Set<() => void>();
export function currentHostStatus(): HostStatus { return hostStatus; }
export function setHostStatus(next: HostStatus): void {
  hostStatus = next;
  for (const listener of hostListeners) listener();
}
export function subscribeHost(listener: () => void): () => void {
  hostListeners.add(listener);
  return () => hostListeners.delete(listener);
}

// Sessions ------------------------------------------------------------------

const sessions = new Map<string, FixtureSession>();
const captured = scenario.inventory === "captured" ? capturedFixture() : null;
if (scenario.inventory === "captured") {
  logHostEvent(captured ? "captured.loaded" : "captured.missing", captured ? `${captured.sessions.length} sessions captured ${captured.provenance.capturedAt}; Last visited order simulated` : "No local capture: set KONTOR_PROTOTYPE_FIXTURE; the host is empty");
  // A reload resets the simulated Last visited order, like every other fixture.
  try { globalThis.localStorage?.setItem(recentStorageKey(HOST_ID), JSON.stringify({ clearedAt: null, visits: captured?.visits ?? [] })); } catch { /* storage refused: Last visited starts empty */ }
}
const inventory = { none: () => [], large: scrollSessions, long: longSessions, roles: roleSessions, times: timeSessions, base: baseSessions, usage: modelUsageSessions, desks: deskSessions, lifecycle: lifecycleSessions, archived: archivedSessions, integration: integrationSessions, recovery: recoverySessions, subagents: subagentSessions,
  captured: (): FixtureSession[] => captured?.sessions ?? [], "separate-work": separateWorkSessions, folders: folderSessions }[scenario.inventory];
for (const value of inventory()) sessions.set(value.agent.id, value);

type Observer = { snapshot?: (value: unknown) => void; update?: (message: unknown) => void; error?: (error: unknown) => void };
const observers = new Set<Observer>();

export function fixtureSessions(): FixtureSession[] {
  return [...sessions.values()];
}

/** Stores a row and streams it like an agent_update. */
function upsert(row: FixtureSession): void {
  sessions.set(row.agent.id, row);
  for (const observer of observers) observer.update?.({ type: "agent_update", payload: { kind: "upsert", agent: row.agent, project: row.project } });
}

/** Applies a simulated native change and streams it like an agent_update. */
export function simulateUpdate(agentId: string, patch: Partial<FixtureSession["agent"]>, note: string): void {
  const current = sessions.get(agentId);
  if (!current) return;
  logHostEvent("simulated.update", `${agentId}: ${note}`);
  upsert({ ...current, agent: { ...current.agent, ...patch, updatedAt: new Date().toISOString() } });
}

// A second app connection, with its own Kontor under `&kontor=2`. Repeat a native ID to catch navigation by ID alone.
export const otherKontor = params.get("hosts") === "2" && params.get("kontor") === "2";
export const otherServer = HOST_ID === "srv_personal" ? "srv_prototype" : "srv_personal";
export const remoteSessions: FixtureSession[] = baseSessions().slice(0, 2).map((row, index) => ({
  ...row, agent: { ...row.agent, title: index ? "Remote planning" : "Remote report", lastUserMessageAt: new Date(Date.now() - (index + 1) * 3_600_000).toISOString() },
}));
const remoteObservers = new Set<Observer>();

function listAgents(options: { filter?: { includeArchived?: boolean }; page?: { limit?: number; cursor?: string }; subscribe?: object } = {}, remote = false) {
  const listeners = remote ? remoteObservers : observers;
  if (!remote && hostStatus !== "online") return Promise.reject(new Error("Prototype host is offline (simulated)."));
  const includeArchived = options.filter?.includeArchived === true;
  const all = (remote ? remoteSessions : [...sessions.values()])
    .filter((value) => includeArchived || !value.agent.archivedAt)
    .sort((left, right) => right.agent.updatedAt.localeCompare(left.agent.updatedAt));
  const limit = options.page?.limit ?? 200;
  const start = Number(options.page?.cursor ?? 0);
  const page = all.slice(start, start + limit);
  const hasMore = start + limit < all.length;
  const result: Record<string, unknown> = {
    requestId: `req_${Date.now()}`,
    entries: page.map((value) => ({ agent: value.agent, project: value.project })),
    pageInfo: { hasMore, nextCursor: hasMore ? String(start + limit) : null, totalCount: all.length },
  };
  if (options.subscribe) {
    let observer: Observer | null = null;
    result.subscriptionId = `sub_${Date.now()}`;
    result.subscription = {
      subscribe(next: Observer) {
        observer = next; listeners.add(next);
        queueMicrotask(() => next.snapshot?.(result));
        return () => { if (observer) listeners.delete(observer); };
      },
      release() { if (observer) listeners.delete(observer); return Promise.resolve(); },
    };
  }
  return Promise.resolve(result);
}

function listWorkspaces(options: { page?: { limit?: number; cursor?: string } } = {}) {
  if (hostStatus !== "online") return Promise.reject(new Error("Prototype host is offline (simulated)."));
  const limit = options.page?.limit ?? 200;
  const start = Number(options.page?.cursor ?? 0);
  const rows = scenario.inventory === "none" ? [] : scenario.inventory === "captured" ? captured?.workspaces ?? [] : scenario.inventory === "desks" ? DESK_WORKSPACES : scenario.inventory === "folders" ? FOLDER_WORKSPACES : scenario.inventory === "integration" ? [...WORKSPACES, ...DESK_WORKSPACES] : WORKSPACES;
  const hasMore = start + limit < rows.length;
  return Promise.resolve({ requestId: `req_${Date.now()}`, entries: rows.slice(start, start + limit), pageInfo: { hasMore, nextCursor: hasMore ? String(start + limit) : null } });
}

/** Only the native reads the plugin performs; any other call is logged and refused. */
function unsupported(path: string): never {
  logHostEvent("paseo.unsupported", path);
  throw new Error(`${path} is not available in the review prototype.`);
}
function refusingProxy(path: string, known: Record<string, unknown>): unknown {
  return new Proxy(known, {
    get(target, property) {
      if (typeof property !== "string") return undefined;
      if (property in target) return target[property];
      if (property === "then") return undefined;
      return () => unsupported(`${path}.${property}`);
    },
  });
}
export const remotePaseo = refusingProxy("remote", {
  agents: refusingProxy("remote.agents", { list: (options: Parameters<typeof listAgents>[0]) => listAgents(options, true) }),
  projects: refusingProxy("remote.projects", { list: async () => ({ requestId: "remote-projects", projects: [] }) }),
  workspaces: refusingProxy("remote.workspaces", { list: async () => ({ requestId: "remote-workspaces", entries: [], pageInfo: { hasMore: false, nextCursor: null } }) }),
}) as PaseoApi;
export const fakePaseo = refusingProxy("paseo", {
  projects: refusingProxy("paseo.projects", { list: async () => {
    if (hostStatus !== "online") throw new Error("Prototype host is offline (simulated).");
    const base = [...new Map(WORKSPACES.map(workspace => [workspace.projectId, { projectId: workspace.projectId,
      projectKey: workspace.projectId, projectDisplayName: workspace.projectDisplayName, projectCustomName: workspace.projectCustomName,
      projectRootPath: `/fixture/${workspace.projectId}`, projectKind: "non_git", projectCustomIconRevision: null, projectIconRevision: "automatic:none:v1" }])).values()];
    // The capture read no project names; its projects stay unnamed rather than invented.
    return { requestId: "fixture-projects", projects: scenario.inventory === "none" || scenario.inventory === "captured" ? [] : scenario.inventory === "desks" ? DESK_PROJECTS : scenario.inventory === "folders" ? FOLDER_PROJECTS : scenario.inventory === "integration" ? [...base, ...DESK_PROJECTS] : base };
  } }),
  agents: refusingProxy("paseo.agents", { list: listAgents }),
  workspaces: refusingProxy("paseo.workspaces", { list: listWorkspaces }),
}) as PaseoApi;

// Configured sources (plugin RPC) --------------------------------------------

const largeCatalog = scenario.id === "source-health" || scenario.id === "source-stale";
const reads = largeCatalog ? sourceFixtures() : scenario.sources ? [...SOURCE_READS, ...(scenario.decisions ? [DECISIONS_CAPTURE] : [])] : [];
const lifecycleRpc = fixtureLifecycle(fixtureSessions, simulateUpdate);
const cleanupRpc = fixtureCleanup(fixtureSessions, HOST_ID);
const navigator = fixtureNavigator(fixtureSessions, scenario.syntheticTotals === "recorded-child" ? SYNTHETIC_RECORDED_TOTALS : scenario.syntheticTotals ? SYNTHETIC_TOTALS : null);
const takeover = fixtureTakeover({ get: fixtureSessions, update: simulateUpdate, navigator, mode: takeoverSim, add: (row) => { upsert(row); logHostEvent("simulated.update", `Created ${row.agent.id} in fixture memory only`); } });
const NAVIGATOR_RPCS = new Set(["sessions.navigator-capabilities", "sessions.usage-totals", "sessions.summary-save", "sessions.summary-read", "sessions.summary-latest", "sessions.summary-attach"]);
const creator = (store: (row: FixtureSession) => void, read: (id: string) => FixtureSession["agent"] | undefined) => fixtureCreate(scenario.inventory === "integration" || scenario.inventory === "desks" || scenario.inventory === "captured", { add: (request, title, workspaceId, features) => {
  const id = `agt_fixture_create_${request.requestId}`;
  const seed = baseSessions()[0]!;
  const workspaceName = request.start === "ad-hoc" ? "ADHOC" : request.role;
  const row: FixtureSession = { ...seed, agent: { ...seed.agent, id, title, status: "idle", requiresAttention: false, attentionReason: null,
    workspaceId, cwd: fixtureDesk(request.projectId).cwd, provider: request.provider, model: request.model,
    effectiveThinkingOptionId: request.effort ?? undefined, currentModeId: request.modeId ?? undefined, archivedAt: null,
    labels: { role: request.role, scope: request.issueKey ?? "ADHOC", "create.request": request.requestId }, ...(features ? { features } : {}), createdAt: new Date().toISOString(), updatedAt: new Date().toISOString() },
    project: { projectKey: fixtureDesk(request.projectId).projectId, projectName: fixtureDesk(request.projectId).project, workspaceName } };
  store(row);
  logHostEvent("simulated.update", `Created ${id} in fixture memory only`);
  return id;
}, read }, navigator, params.get("create") === "pending");
const createRpc = creator(upsert, (id) => sessions.get(id)?.agent);
const otherCreateRpc = creator((row) => {
  remoteSessions.unshift(row);
  for (const observer of remoteObservers) observer.update?.({ type: "agent_update", payload: { kind: "upsert", agent: row.agent, project: row.project } });
}, (id) => remoteSessions.find((row) => row.agent.id === id)?.agent);
/** The second server's own Kontor: its identity and creations are its own; reads with no fixture there stay unavailable. */
export async function invokeOtherRpc(method: string, input: unknown): Promise<unknown> {
  logHostEvent("other.rpc", method);
  await new Promise((resolve) => setTimeout(resolve, 60));
  if (method === "projects.host") return otherServer;
  if (method === "sessions.create-options" || method === "sessions.create" || method === "sessions.create-check" || method === "sessions.create-features") return otherCreateRpc(method, input);
  return invokeRpc(method, input);
}
export async function invokeRpc(method: string, input: unknown): Promise<unknown> {
  await new Promise((resolve) => setTimeout(resolve, 60));
  if (hostStatus !== "online") throw new Error("Prototype host is offline (simulated).");
  if (method === "projects.host") return params.get("mismatch") === "1" ? "srv_unrelated" : HOST_ID;
  // Not this Kontor's own list: the fixture host keeps answering its pages, with their simulated failures.
  if (method === "sessions.page") return null;
  if (method === "sessions.subagents") return scenario.inventory === "subagents" ? subagentAnswer(input as Parameters<typeof subagentAnswer>[0]) : null;
  if (method === "projects.folder") return fixtureFolder(HOST_ID, input as Parameters<typeof fixtureFolder>[1]);
  if (method.startsWith("capacity.")) {
    const scope = input as CapacityScope;
    if (scope.hostId !== HOST_ID || scenario.id !== "integrated-review") return { ...scope, status: "unavailable" };
    return capacityFixture(method, scope, params.get("capacity"));
  }
  if (method === "sessions.create-options" || method === "sessions.create" || method === "sessions.create-check" || method === "sessions.create-features") return createRpc(method, input);
  // Explicit fixture-only pending read: the real hook must keep missing counts unknown.
  if (method === "sessions.usage-totals" && params.get("usage") === "pending") return new Promise(() => {});
  if (NAVIGATOR_RPCS.has(method)) return navigator.invoke(method, input);
  if (method.startsWith("sessions.takeover-")) return takeover.invoke(method, input);
  if (method === "sessions.topic-choice" && scenario.id === "separate-work") return separateWorkRpc(method, input);
  if (method === "sessions.placement-reconciliation") return cleanupRpc(method, input);
  if (method.startsWith("sessions.")) return lifecycleRpc(method, input);
  if (method.startsWith("fleet.")) return fleetRpc(method, input);
  if (method === "pr-desk.read") {
    const mode = params.get("desk") ?? "normal";
    return scenario.id === "desk-review" && mode !== "missing" ? deskFixture(mode) : null;
  }
  if (largeCatalog && method === "teams.sources.read") throw new Error("Synthetic adapter failure");
  const catalog = { sources: reads.map((read) => read.source), diagnostics: [], registry: { path: "fixtures/workstreams.json", revision: "fixture-registry-1", workstreams: { kontor: { name: "Kontor" } }, desks: { review: { name: "Review desk" } }, diagnostics: [] } };
  switch (method) {
    case "tokenomics.read":
    case "tokenomics.export":
    case "tokenomics.usage": {
      if (scenario.tokenomicsSource !== "local") return tokenomicsRpc(method, input, scenario.id === "tokenomics-scroll", scenario.id === "tokenomics-stages");
      const response = await fetch("/__kontor_tokenomics", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ method, input }), cache: "no-store" });
      if (!response.ok) throw new Error("Local Tokenomics report read failed");
      return response.json();
    }
    case "sources.list":
      return catalog;
    case "sources.summaries":
      logHostEvent("sources.summaries", `${reads.length} metadata-only fixture reads`);
      return { ...catalog, reads: Object.fromEntries(reads.filter(read => !largeCatalog || (read.source.id !== "sample-12" && read.source.id !== "operator")).map(read => {
        const summary = { ...read, content: null, graph: null, records: null };
        // A metadata-only summary carries Jira history only for Jira captures; otherwise pending reads would look complete.
        if (read.source.kind !== "jira") { delete summary.jiraHistory; delete summary.epicIdentity; }
        return [read.source.id, summary];
      })) };
    case "responsibility.read":
      return responsibilityFixture();
    case "kontor.status":
      return { observation: "ready", composition: "composed", checkedAt: new Date().toISOString() };
    case "sources.read": {
      const id = (input as { sourceId: string }).sourceId;
      const read = reads.find((value) => value.source.id === id);
      if (!read) throw new Error(`Unknown fixture source ${id}`);
      logHostEvent("sources.read", id);
      return { ...read, readAt: new Date().toISOString() };
    }
    case "sources.associations":
      return { status: "ready", associations: { agt_swe_99103: ["plan-99101"] }, sources: reads.map((read) => read.source), error: null };
    default:
      logHostEvent("paseo.unsupported", `RPC ${method}`);
      throw new Error(`RPC ${method} is not served by the review prototype.`);
  }
}

// Plugin settings --------------------------------------------------------------

type SettingsListener = () => void;
const scenarioOrganization = organizationSettingsSchema.parse({ ...DEFAULT_ORGANIZATION_SETTINGS, ...scenario.settings });
let settingsValues: OrganizationDocumentSettings = organizationDocumentSchema.parse({
  ...scenarioOrganization,
  grouping: scenarioOrganization.grouping === "folders" ? "hierarchy" : scenarioOrganization.grouping,
});
let settingsRevision = 1;
let saving = false;
const settingsListeners = new Set<SettingsListener>();
export function settingsSnapshot() {
  return { values: settingsValues, revision: `rev-${settingsRevision}`, saving };
}
export function subscribeSettings(listener: SettingsListener): () => void {
  settingsListeners.add(listener);
  return () => settingsListeners.delete(listener);
}
/** Stands in for the host's v1 organization document: validates, bumps the revision, and logs every save. */
export async function saveSettings(values: unknown, revision: string): Promise<boolean> {
  if (revision !== `rev-${settingsRevision}`) return false;
  const parsed = organizationDocumentSchema.safeParse(values);
  if (!parsed.success) return false;
  const changed = Object.keys(parsed.data).filter((key) => JSON.stringify(parsed.data[key as keyof OrganizationDocumentSettings]) !== JSON.stringify(settingsValues[key as keyof OrganizationDocumentSettings]));
  saving = true; for (const listener of settingsListeners) listener();
  await new Promise((resolve) => setTimeout(resolve, 40));
  settingsValues = parsed.data; settingsRevision += 1; saving = false;
  logHostEvent("settings.save", `rev-${settingsRevision} · changed ${changed.join(", ") || "nothing"}${changed.includes("expandedGroups") ? ` · expandedGroups ${JSON.stringify(parsed.data.expandedGroups)}` : ""}`);
  for (const listener of settingsListeners) listener();
  return true;
}

// The folder view choice is its own host document, so the v1 document never stores "folders".
let foldersValues: { folders: boolean } = organizationFoldersSchema.parse({ folders: scenarioOrganization.grouping === "folders" });
let foldersRevision = 1;
let foldersSaving = false;
const foldersListeners = new Set<SettingsListener>();
export function foldersSnapshot() {
  return { values: foldersValues, revision: `rev-${foldersRevision}`, saving: foldersSaving };
}
export function subscribeFolders(listener: SettingsListener): () => void {
  foldersListeners.add(listener);
  return () => foldersListeners.delete(listener);
}
export async function saveFolders(values: unknown, revision: string): Promise<boolean> {
  if (revision !== `rev-${foldersRevision}`) return false;
  const parsed = organizationFoldersSchema.safeParse(values);
  if (!parsed.success) return false;
  foldersSaving = true; for (const listener of foldersListeners) listener();
  await new Promise((resolve) => setTimeout(resolve, 40));
  foldersValues = parsed.data; foldersRevision += 1; foldersSaving = false;
  logHostEvent("organization-folders.save", `rev-${foldersRevision} · folders ${parsed.data.folders}`);
  for (const listener of foldersListeners) listener();
  return true;
}

// The keyboard document is a second settings file, as on the host: saving one leaves the other alone.
let keyboardValues: KeyboardSettings = keyboardSettingsSchema.parse({ ...DEFAULT_KEYBOARD_SETTINGS, ...scenario.keyboard });
let keyboardRevision = 1;
let keyboardSaving = false;
const keyboardListeners = new Set<SettingsListener>();
export function keyboardSnapshot() {
  return { values: keyboardValues, revision: `rev-${keyboardRevision}`, saving: keyboardSaving };
}
export function subscribeKeyboard(listener: SettingsListener): () => void {
  keyboardListeners.add(listener);
  return () => keyboardListeners.delete(listener);
}
export async function saveKeyboard(values: unknown, revision: string): Promise<boolean> {
  if (revision !== `rev-${keyboardRevision}`) return false;
  const parsed = keyboardSettingsSchema.safeParse(values);
  if (!parsed.success) return false;
  keyboardSaving = true; for (const listener of keyboardListeners) listener();
  await new Promise((resolve) => setTimeout(resolve, 40));
  keyboardValues = parsed.data; keyboardRevision += 1; keyboardSaving = false;
  logHostEvent("keyboard.save", `rev-${keyboardRevision} · backShortcut ${parsed.data.backShortcut}`);
  for (const listener of keyboardListeners) listener();
  return true;
}

// The separate-work wait setting is a host document like the one in Kontor Settings; it stays in page memory.
let topicOfferValues: TopicOfferSettings = topicOfferSettingsSchema.parse({ ...(scenario.topicOffer ?? {}) });
let topicOfferRevision = 1;
let topicOfferSaving = false;
const topicOfferListeners = new Set<SettingsListener>();
export function topicOfferSnapshot() {
  return { values: topicOfferValues, revision: `rev-${topicOfferRevision}`, saving: topicOfferSaving };
}
export function subscribeTopicOffer(listener: SettingsListener): () => void {
  topicOfferListeners.add(listener);
  return () => topicOfferListeners.delete(listener);
}
export async function saveTopicOffer(values: unknown, revision: string): Promise<boolean> {
  if (revision !== `rev-${topicOfferRevision}`) return false;
  const parsed = topicOfferSettingsSchema.safeParse(values);
  if (!parsed.success) return false;
  topicOfferSaving = true; for (const listener of topicOfferListeners) listener();
  await new Promise((resolve) => setTimeout(resolve, 40));
  topicOfferValues = parsed.data; topicOfferRevision += 1; topicOfferSaving = false;
  logHostEvent("topic-offer.save", `rev-${topicOfferRevision} · waitMinutes ${parsed.data.waitMinutes}`);
  for (const listener of topicOfferListeners) listener();
  return true;
}

// The host monitor document is fixture memory only; it starts disabled and never reads host state.
let hostMonitorValues: HostMonitorSettings = hostMonitorSettingsSchema.parse({ ...DEFAULT_HOST_MONITOR_SETTINGS });
let hostMonitorRevision = 1;
let hostMonitorSaving = false;
const hostMonitorListeners = new Set<SettingsListener>();
export function hostMonitorSnapshot() {
  return { values: hostMonitorValues, revision: `rev-${hostMonitorRevision}`, saving: hostMonitorSaving };
}
export function subscribeHostMonitor(listener: SettingsListener): () => void {
  hostMonitorListeners.add(listener);
  return () => hostMonitorListeners.delete(listener);
}
export async function saveHostMonitor(values: unknown, revision: string): Promise<boolean> {
  if (revision !== `rev-${hostMonitorRevision}`) return false;
  const parsed = hostMonitorSettingsSchema.safeParse(values);
  if (!parsed.success) return false;
  hostMonitorSaving = true; for (const listener of hostMonitorListeners) listener();
  await new Promise((resolve) => setTimeout(resolve, 40));
  hostMonitorValues = parsed.data; hostMonitorRevision += 1; hostMonitorSaving = false;
  logHostEvent("host-monitor.save", `rev-${hostMonitorRevision} · enabled ${parsed.data.enabled}`);
  for (const listener of hostMonitorListeners) listener();
  return true;
}

// The Limit switch settings document lives in fixture memory; it starts empty (off).
let limitSwitchValues: LimitSwitchSettings = limitSwitchSettingsSchema.parse({});
let limitSwitchRevision = 1;
let limitSwitchSaving = false;
const limitSwitchListeners = new Set<SettingsListener>();
export function limitSwitchSnapshot() {
  return { values: limitSwitchValues, revision: `rev-${limitSwitchRevision}`, saving: limitSwitchSaving };
}
export function subscribeLimitSwitch(listener: SettingsListener): () => void {
  limitSwitchListeners.add(listener);
  return () => limitSwitchListeners.delete(listener);
}
export async function saveLimitSwitch(values: unknown, revision: string): Promise<boolean> {
  if (revision !== `rev-${limitSwitchRevision}`) return false;
  const parsed = limitSwitchSettingsSchema.safeParse(values);
  if (!parsed.success) return false;
  limitSwitchSaving = true; for (const listener of limitSwitchListeners) listener();
  await new Promise((resolve) => setTimeout(resolve, 40));
  limitSwitchValues = parsed.data; limitSwitchRevision += 1; limitSwitchSaving = false;
  logHostEvent("limit-switch.save", `rev-${limitSwitchRevision} · next ${parsed.data.next.length}`);
  for (const listener of limitSwitchListeners) listener();
  return true;
}


/** Read-only view of the simulated drafts, creation pins and takeovers, for review evidence; never exported by the plugin. */
Object.assign(window, { __kontorNavigatorFixture: { inspect: navigator.inspect, takeover: takeover.inspect, seat: (id: string) => structuredClone(sessions.get(id)?.agent ?? null) } });

/** Disposable fault injection for the availability prototype; never exported by the plugin. */
Object.assign(window, { __kontorP1Fixtures: {
  availability(id: string, state: "readable" | "missing" | "unknown") {
    if (!id.startsWith("agt_recovery_")) throw new Error("Fictional recovery IDs only");
    const row = sessions.get(id); if (!row) throw new Error("Fixture not found");
    sessions.set(id, { ...row, agent: { ...row.agent, labels: { ...row.agent.labels, "fixture.availability": state } } });
  },
  read(id: string) { const a = sessions.get(id)?.agent; return a ? { id: a.id, archivedAt: a.archivedAt, status: a.status, persistence: a.persistence } : null; },
  settle(id: string) {
    if (id !== "agt_recovery_archive_failure") throw new Error("Fictional close-failure ID only");
    simulateUpdate(id, { status: "closed" }, "SIMULATED runtime retirement observed");
  },
} });

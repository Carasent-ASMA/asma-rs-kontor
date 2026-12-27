import { spawn } from "node:child_process";
import { dirname, join } from "node:path";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { z } from "zod";
import {
  applyFleet, chatProviders, checkFleet, draftKey, familyForVendor, fleetChainsSchema, readFleet, readFleetRoom, vendorLabel,
  type FleetApplied, type FleetCheck, type FleetDraft, type FleetView, type VendorRoom,
} from "../shared/fleet";
import { teamsSourceBindings } from "../shared/teams-source-bindings";
import type { TeamsTemplatesData } from "../shared/teams-source-snapshot";
import { readConfig, type KontorPluginConfig } from "./config";
import { sourceCatalog } from "./read-sources";
import { createTeamsSourceAdapter } from "./teams-source-adapter";
import { connected, openLocal, type Open } from "./capacity-host";
import { zerosubAccountReady, zerosubState, type ZeroSubAccount } from "./zerosub";

export const FLEET_OUTPUT_LIMIT = 256 * 1024;
export const FLEET_CALL_WAIT_MS = 20_000;
/** The program is local; a read stops inside one plugin call, a check gets 90 seconds and answers running while busy. */
export const FLEET_READ_BUDGET_MS = 20_000;
export const FLEET_CHECK_BUDGET_MS = 90_000;
export const FLEET_COMMAND_BUDGET_MS = FLEET_READ_BUDGET_MS;
export const FLEET_COMMAND_KILL_MS = 3_000;
export const FLEET_ROOM_TIMEOUT_MS = 50_000;

export const FLEET_MISSING_MESSAGE = "The kontor-fleet program could not be found. Update Kontor or its plugin configuration.";
export const OLD_PROGRAM_MESSAGE = "This kontor-fleet program cannot edit the fleet. Update Kontor to change the fleet here.";
export const APPLY_UNCLEAR_MESSAGE = "Kontor did not answer clearly. Check what is active before you change anything again.";
export const CHECK_UNCLEAR_MESSAGE = "The fleet editor did not answer clearly. Nothing was changed.";
export const READ_UNCLEAR_MESSAGE = "The fleet could not be read.";
const MAX_TRACKED = 64;
const RUNNING = Symbol("running");

export type EditFailure = "missing" | "timeout" | "size" | "spawn" | null;
export type EditOutcome = { stdout: string; stderr: string; code: number | null; failure: EditFailure };
export type ApplyOutcome = { stdout: string; code: number | null; failure: "missing" | "spawn" | "size" | null };
export type RunEdit = (command: string, args: string[], stdin: string) => Promise<EditOutcome>;
export type SpawnApply = (command: string, args: string[], stdin: string) => Promise<ApplyOutcome>;

type Templates = TeamsTemplatesData["templates"];
export type FleetDependencies = {
  config?: KontorPluginConfig;
  runEdit?: RunEdit;
  spawnApply?: SpawnApply;
  readTemplates?: () => Promise<Templates>;
  open?: Open;
  waitMs?: number;
  now?: () => number;
};

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);
const messageOf = (reason: unknown, fallback: string) =>
  typeof reason === "string" && reason.trim() ? reason.trim() : fallback;

/** `kontor-fleet` lives beside the configured `kontor`; a bare command is looked up on PATH. */
export function fleetCommand(config: Pick<KontorPluginConfig, "cliCommand">): string {
  const command = config.cliCommand;
  return command.includes("/") || command.includes("\\") ? join(dirname(command), "kontor-fleet") : "kontor-fleet";
}

export function editEnvironment(): NodeJS.ProcessEnv {
  return {
    PATH: process.env.PATH ?? "",
    HOME: process.env.HOME ?? "",
    ...(process.env.XDG_STATE_HOME ? { XDG_STATE_HOME: process.env.XDG_STATE_HOME } : {}),
  };
}

export const runEditCommand: RunEdit = (command, args, stdin) => new Promise((resolve) => {
  const child = spawn(command, args, { env: editEnvironment(), stdio: ["pipe", "pipe", "pipe"], windowsHide: true });
  let stdout = "", stderr = "", size = 0, code: number | null = null, failure: EditFailure = null, done = false;
  let timer: ReturnType<typeof setTimeout> | undefined, killTimer: ReturnType<typeof setTimeout> | undefined;
  const finish = () => {
    if (done) return;
    done = true;
    if (timer) clearTimeout(timer);
    if (killTimer) clearTimeout(killTimer);
    resolve({ stdout, stderr, code, failure });
  };
  const budget = args.includes("--draft") ? FLEET_CHECK_BUDGET_MS : FLEET_READ_BUDGET_MS;
  timer = setTimeout(() => {
    if (done) return;
    failure = "timeout";
    child.kill("SIGTERM");
    killTimer = setTimeout(() => { if (!done) child.kill("SIGKILL"); }, FLEET_COMMAND_KILL_MS);
  }, budget);
  child.stdout?.on("data", (chunk: Buffer) => {
    if (done) return;
    size += chunk.length;
    if (size > FLEET_OUTPUT_LIMIT) { failure = "size"; child.kill("SIGKILL"); finish(); return; }
    stdout += chunk.toString("utf8");
  });
  child.stderr?.on("data", (chunk: Buffer) => { if (stderr.length < 64 * 1024) stderr += chunk.toString("utf8"); });
  child.on("error", (error) => {
    failure = (error as NodeJS.ErrnoException).code === "ENOENT" ? "missing" : "spawn";
    finish();
  });
  child.on("close", (exitCode) => { code = exitCode; finish(); });
  child.stdin?.on("error", () => {});
  child.stdin?.end(stdin);
});

export const spawnApplyCommand: SpawnApply = (command, args, stdin) => new Promise((resolve) => {
  const child = spawn(command, args, { detached: true, env: editEnvironment(), stdio: ["pipe", "pipe", "ignore"], windowsHide: true });
  let stdout = "", size = 0, code: number | null = null, failure: "missing" | "spawn" | "size" | null = null, done = false;
  const finish = () => {
    if (done) return;
    done = true;
    resolve({ stdout, code, failure });
  };
  child.stdout?.on("data", (chunk: Buffer) => {
    if (done) return;
    size += chunk.length;
    if (size > FLEET_OUTPUT_LIMIT) { failure = "size"; child.kill("SIGTERM"); finish(); return; }
    stdout += chunk.toString("utf8");
  });
  child.on("error", (error) => {
    failure = (error as NodeJS.ErrnoException).code === "ENOENT" ? "missing" : "spawn";
    finish();
  });
  child.on("close", (exitCode) => { code = exitCode; finish(); });
  child.stdin?.on("error", () => {});
  child.stdin?.end(stdin);
  // Detached: a plugin reload or worker exit never kills a running update.
  child.unref();
});

const fileModelSchema = z.object({
  alias: z.string(), id: z.string(), vendor: z.string(),
  domain: z.string().optional(), provider: z.string().optional(),
  efforts: z.array(z.string()), free: z.boolean(), usable: z.boolean(),
});
const activeModelSchema = fileModelSchema.extend({ domain: z.string(), provider: z.string() });
const activePolicySchema = z.object({
  models: z.array(activeModelSchema), chains: fleetChainsSchema, bindings: z.record(z.string(), z.string()),
});
export type ActiveFleetPolicy = z.infer<typeof activePolicySchema>;
const policySchema = z.object({
  revision: z.string(), active: z.boolean(), folder: z.string(),
  models: z.array(fileModelSchema), chains: fleetChainsSchema,
  bindings: z.record(z.string(), z.string()), independent_of: z.record(z.string(), z.string()),
  groups: z.record(z.string(), z.string()).optional(),
  active_policy: activePolicySchema.optional(),
});
type PolicyView = z.infer<typeof policySchema>;

const approvalSchema = z.object({
  status: z.literal("approval_required"), approval: z.string().min(1),
  roles: z.record(z.string(), z.object({
    before: z.array(z.array(z.string().min(1))), after: z.array(z.array(z.string().min(1))),
    settings: z.array(z.string()), now: z.string().nullable(),
  })),
  changes: z.array(z.string()), restart: z.boolean(),
});

type ProgramDocument = { document: Record<string, unknown> } | { problem: string };
type CheckedDraft = { revision: string; chains: Record<string, string[][]>; bindings: Record<string, string>; other: string[] };

function programDocument(outcome: EditOutcome, requireStatus = true): ProgramDocument {
  if (outcome.failure === "missing") return { problem: FLEET_MISSING_MESSAGE };
  try {
    const parsed: unknown = JSON.parse(outcome.stdout.trim());
    if (isRecord(parsed) && (!requireStatus || typeof parsed.status === "string")) return { document: parsed };
  } catch { /* fall through to the failure sentence */ }
  if (outcome.failure === "size") return { problem: "The fleet editor answered with too much output." };
  if (outcome.failure === "timeout") return { problem: "The fleet editor did not answer in time." };
  if (outcome.code === 2 || /invalid choice|unrecognized arguments|usage:/i.test(outcome.stderr)) return { problem: OLD_PROGRAM_MESSAGE };
  return { problem: READ_UNCLEAR_MESSAGE };
}

function applyDocument(outcome: ApplyOutcome, other = false): FleetApplied {
  if (outcome.failure === "missing") return { state: "uncertain", message: FLEET_MISSING_MESSAGE };
  if (outcome.failure === "size") return { state: "uncertain", message: "The fleet editor answered with too much output." };
  if (outcome.failure === "spawn") return { state: "uncertain", message: APPLY_UNCLEAR_MESSAGE };
  let parsed: unknown;
  try { parsed = JSON.parse(outcome.stdout.trim()); } catch { parsed = null; }
  if (!isRecord(parsed) || typeof parsed.status !== "string") {
    if (outcome.code === 2 || /invalid choice|unrecognized arguments|usage:/i.test(outcome.stdout)) return { state: "uncertain", message: OLD_PROGRAM_MESSAGE };
    return { state: "uncertain", message: APPLY_UNCLEAR_MESSAGE };
  }
  const status = parsed.status;
  const reason = typeof parsed.reason === "string" && parsed.reason.trim() ? parsed.reason.trim() : null;
  if (status === "applied") {
    const roles = typeof parsed.roles === "number" && Number.isInteger(parsed.roles) && parsed.roles > 0 ? parsed.roles : 0;
    const changed = [roles ? `${roles} ${roles === 1 ? "role" : "roles"}` : "", other ? "other settings" : ""].filter(Boolean).join(" and ");
    return { state: "applied", message: `Applied${changed ? ` to ${changed}` : ""}. New work uses it, and the file is saved.` };
  }
  if (status === "unchanged") return { state: "applied", message: "Kontor already runs this fleet." };
  if (status === "restored") return { state: "restored", message: reason ?? "The previous fleet is back, and your edits are still here." };
  if (status === "held") return { state: "restored", message: reason ?? "Nothing was changed." };
  if (status === "uncertain") return { state: "uncertain", message: reason ?? APPLY_UNCLEAR_MESSAGE };
  return { state: "uncertain", message: reason ?? APPLY_UNCLEAR_MESSAGE };
}

/** Team names come from the existing team-templates source; no separate list is kept here. */
export async function readTeamTemplates(): Promise<Templates> {
  try {
    const catalog = sourceCatalog();
    const { formats } = teamsSourceBindings(catalog.sources);
    if (!formats.templates) return [];
    const snapshot = await createTeamsSourceAdapter(catalog, formats).read({ sourceId: "templates" });
    return snapshot.data?.kind === "templates" ? snapshot.data.templates : [];
  } catch {
    return [];
  }
}

const ABBREVIATIONS = new Set(["LSA", "TPM", "PR", "QA", "UX"]);
const opaqueId = (value: string) => /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(value)
  || /^[0-9a-f]{16,}$/i.test(value) || /^\d+$/.test(value);
const capital = (value: string) => value ? value.charAt(0).toUpperCase() + value.slice(1) : value;
export const displayRole = (value: string) => value.split(/[-_\s]+/).filter(Boolean)
  .map((word, index) => {
    const upper = word.toUpperCase();
    if (ABBREVIATIONS.has(upper) || word.length === 1) return upper;
    const lower = word.toLowerCase();
    return index === 0 ? capital(lower) : lower;
  }).join(" ");

type GroupKind = "team" | "committee" | "leadership" | "advisor";
type GroupRef = { kind: GroupKind; groupId: string; slotId: string | null };
function groupOf(ref: string): GroupRef | null {
  const parts = ref.split("/");
  if ((parts[0] === "team" || parts[0] === "committee") && parts.length === 3)
    return { kind: parts[0], groupId: parts[1]!, slotId: parts[2]! };
  if (parts[0] === "leadership" && parts.length === 3)
    return { kind: "leadership", groupId: parts[1]!, slotId: parts[2]! };
  if (parts[0] === "advisor" && parts.length === 2)
    return { kind: "advisor", groupId: parts[1]!, slotId: null };
  return null;
}

/** Every configured binding becomes one page role; names prefer templates, file headings and readable words. */
export function rolesFromBindings(
  bindings: Readonly<Record<string, string>>, independentOf: Readonly<Record<string, string>>, templates: Templates,
  groups: Readonly<Record<string, string>> = {},
): FleetView["roles"] {
  const ordered = [...templates].sort((a, b) => b.version - a.version);
  const fallback = (kind: GroupKind) => kind === "team" ? "Team" : kind === "committee" ? "Committee" : kind === "leadership" ? "Leadership" : "Advisors";
  const keyOf = (group: GroupRef) => group.kind === "advisor" ? "advisor" : `${group.kind}/${group.groupId}`;
  const baseName = (group: GroupRef) => {
    if (group.kind === "advisor") return "Advisors";
    const template = ordered.find((item) => item.id === group.groupId);
    if (template?.name.trim()) return template.name.trim();
    const heading = groups[`${group.kind}/${group.groupId}`];
    if (typeof heading === "string" && heading.trim()) return capital(heading.trim());
    if (!opaqueId(group.groupId)) {
      const readable = displayRole(group.groupId);
      if (readable) return readable;
    }
    return fallback(group.kind);
  };
  const parsed = Object.entries(bindings).map(([ref, chain]) => ({ ref, chain, group: groupOf(ref) }));
  const keys: string[] = [];
  const bases = new Map<string, string>();
  for (const { group } of parsed) {
    if (!group) continue;
    const key = keyOf(group);
    if (!bases.has(key)) { keys.push(key); bases.set(key, baseName(group)); }
  }
  const counts = new Map<string, number>();
  for (const key of keys) counts.set(bases.get(key)!, (counts.get(bases.get(key)!) ?? 0) + 1);
  const seen = new Map<string, number>(), names = new Map<string, string>();
  for (const key of keys) {
    const base = bases.get(key)!;
    if ((counts.get(base) ?? 0) > 1) {
      const index = (seen.get(base) ?? 0) + 1;
      seen.set(base, index);
      names.set(key, `${base} ${index}`);
    } else names.set(key, base);
  }
  return parsed.map(({ ref, chain, group }) => {
    if (!group) {
      const last = ref.split("/").at(-1) ?? "";
      return { ref, team: "Other", name: !opaqueId(last) && displayRole(last) ? displayRole(last) : "Role", chain, avoids: independentOf[ref] ?? null };
    }
    const team = names.get(keyOf(group))!;
    let name = group.kind === "advisor"
      ? (opaqueId(group.groupId) ? displayRole(chain) : displayRole(group.groupId))
      : (group.slotId && !opaqueId(group.slotId) ? displayRole(group.slotId) : displayRole(chain));
    if (!name || opaqueId(name)) name = group.kind === "advisor" ? "Advisor" : "Role";
    return { ref, team, name, chain, avoids: independentOf[ref] ?? null };
  });
}

function accountAtLimit(account: ZeroSubAccount): boolean {
  if (account.disabled || account.auth !== "subscription" || ["signed_out", "disabled", "checking"].includes(account.status)) return false;
  return account.limitedUntil !== null || account.ceilingHit === true || /^(?:limited|exhausted)$/i.test(account.status);
}

function earliestUntil(accounts: readonly ZeroSubAccount[]): string | null {
  const times = accounts.map((account) => account.limitedUntil).filter((value): value is string => typeof value === "string" && value.length > 0);
  if (!times.length) return null;
  const dated = times.map((value) => [Date.parse(value), value] as const).filter(([parsed]) => Number.isFinite(parsed));
  if (!dated.length) return times[0]!;
  dated.sort((left, right) => left[0] - right[0]);
  return dated[0]![1];
}

/** Room for one vendor: ready only under Limit switch's account rule; limited with earliest reset; else unknown. */
export function roomsForVendors(vendors: readonly string[], accounts: readonly ZeroSubAccount[] | null): Record<string, VendorRoom> {
  const result: Record<string, VendorRoom> = {};
  for (const vendor of new Set(vendors)) {
    const family = familyForVendor(vendor);
    const label = vendorLabel(vendor);
    if (accounts === null || family === null) { result[vendor] = { vendor, label, state: "unknown", until: null }; continue; }
    const mine = accounts.filter((account) => account.family === family);
    if (!mine.length) { result[vendor] = { vendor, label, state: "unknown", until: null }; continue; }
    if (mine.some(zerosubAccountReady)) { result[vendor] = { vendor, label, state: "ready", until: null }; continue; }
    const limited = mine.filter(accountAtLimit);
    if (limited.length) { result[vendor] = { vendor, label, state: "limited", until: earliestUntil(limited) }; continue; }
    result[vendor] = { vendor, label, state: "unknown", until: null };
  }
  return result;
}

function remember<K, V>(map: Map<K, V>, key: K, value: V) {
  map.set(key, value);
  if (map.size > MAX_TRACKED) map.delete(map.keys().next().value as K);
}

async function waitOrRunning<T>(promise: Promise<T>, ms: number): Promise<T | typeof RUNNING> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    return await Promise.race([
      promise,
      new Promise<typeof RUNNING>((resolve) => { timer = setTimeout(() => resolve(RUNNING), ms); }),
    ]);
  } finally {
    if (timer) clearTimeout(timer);
  }
}

async function zerosubAccounts(hostId: string, open: Open): Promise<ZeroSubAccount[] | null> {
  try {
    const raw = await connected(hostId, open, FLEET_ROOM_TIMEOUT_MS, (client) => client.invokePluginRpc("zerosub", "zerosub.state", {}));
    const parsed = zerosubState.safeParse(raw);
    return parsed.success ? parsed.data.accounts : null;
  } catch {
    return null;
  }
}

function activePolicyOf(policy: PolicyView): ActiveFleetPolicy | null {
  if (policy.active_policy) return policy.active_policy;
  // An older reader has no separate active projection; its file fields represent the active fleet only while fresh.
  if (policy.active) {
    const fallback = activePolicySchema.safeParse({
      models: policy.models, chains: policy.chains, bindings: policy.bindings,
    });
    if (fallback.success) return fallback.data;
  }
  return null;
}

/** Reads the active fleet's plain steps and model providers fresh, for a chat that reached a usage limit. */
export async function readActiveFleetPolicy(config: Pick<KontorPluginConfig, "cliCommand">, runEdit: RunEdit = runEditCommand): Promise<ActiveFleetPolicy> {
  const outcome = await runEdit(fleetCommand(config), ["edit"], "");
  const result = programDocument(outcome, false);
  if ("problem" in result) throw new Error(result.problem);
  if (result.document.status === "held") throw new Error(messageOf(result.document.reason, READ_UNCLEAR_MESSAGE));
  const parsed = policySchema.safeParse(result.document);
  if (!parsed.success) throw new Error(READ_UNCLEAR_MESSAGE);
  const active = activePolicyOf(parsed.data);
  if (active) return active;
  throw new Error(READ_UNCLEAR_MESSAGE);
}

export function contributeFleet(server: PluginServerContext, deps: FleetDependencies = {}): () => void {
  const config = deps.config ?? readConfig();
  const runEdit = deps.runEdit ?? runEditCommand;
  const spawnApply = deps.spawnApply ?? spawnApplyCommand;
  const templates = deps.readTemplates ?? readTeamTemplates;
  const open = deps.open ?? openLocal;
  const waitMs = deps.waitMs ?? FLEET_CALL_WAIT_MS;
  const command = fleetCommand(config);
  const checked = new Map<string, CheckedDraft>();
  const jobs = new Map<string, { promise: Promise<FleetApplied>; settled: boolean }>();
  const checkJobs = new Map<string, Promise<FleetCheck>>();
  const roomJobs = new Map<string, Promise<Record<string, VendorRoom>>>();

  async function readView(): Promise<FleetView> {
    const outcome = await runEdit(command, ["edit"], "");
    const result = programDocument(outcome, false);
    if ("problem" in result) throw new Error(result.problem);
    const document = result.document;
    if (document.status === "held") throw new Error(messageOf(document.reason, READ_UNCLEAR_MESSAGE));
    const parsed = policySchema.safeParse(document);
    if (!parsed.success) throw new Error(READ_UNCLEAR_MESSAGE);
    const policy: PolicyView = parsed.data, active = activePolicyOf(policy);
    return {
      revision: policy.revision, active: policy.active, activeSince: null, folder: policy.folder,
      models: policy.models, chains: policy.chains,
      ...(active ? { activeProviders: chatProviders(active) } : {}),
      roles: rolesFromBindings(policy.bindings, policy.independent_of, await templates(), policy.groups ?? {}), room: [],
    };
  }

  server.handle(readFleet, async () => readView());
  async function runCheck(input: { revision: string; draft: FleetDraft }): Promise<FleetCheck> {
    const outcome = await runEdit(command, ["edit", "--draft", "-"], JSON.stringify({
      revision: input.revision, chains: input.draft.chains, bindings: input.draft.bindings,
    }));
    const result = programDocument(outcome);
    if ("problem" in result) return { approval: null, changes: [], other: [], restart: false, problems: [result.problem], unchanged: false };
    const document = result.document;
    if (document.status === "held") {
      return { approval: null, changes: [], other: [], restart: false, problems: [messageOf(document.reason, CHECK_UNCLEAR_MESSAGE)], unchanged: false };
    }
    if (document.status === "unchanged") return { approval: null, changes: [], other: [], restart: false, problems: [], unchanged: true };
    const parsed = approvalSchema.safeParse(document);
    if (!parsed.success) return { approval: null, changes: [], other: [], restart: false, problems: [CHECK_UNCLEAR_MESSAGE], unchanged: false };
    const approval = parsed.data;
    remember(checked, approval.approval, {
      revision: input.revision,
      chains: JSON.parse(JSON.stringify(input.draft.chains)),
      bindings: JSON.parse(JSON.stringify(input.draft.bindings)),
      other: [...approval.changes],
    });
    const previous = jobs.get(approval.approval);
    if (previous?.settled) jobs.delete(approval.approval);
    return {
      approval: approval.approval,
      changes: Object.entries(approval.roles).map(([ref, role]) => ({
        ref, before: role.before, after: role.after, settings: role.settings, now: role.now,
      })),
      other: approval.changes,
      restart: approval.restart, problems: [], unchanged: false,
    };
  }
  server.handle(checkFleet, async (input) => {
    const key = JSON.stringify([input.revision, draftKey(input.draft)]);
    let job = checkJobs.get(key);
    if (!job) {
      job = runCheck(input);
      remember(checkJobs, key, job);
    }
    try {
      const result = await waitOrRunning(job, waitMs);
      if (result === RUNNING) return { state: "running" as const };
      if (checkJobs.get(key) === job) checkJobs.delete(key);
      return result;
    } catch (error) {
      if (checkJobs.get(key) === job) checkJobs.delete(key);
      throw error;
    }
  });
  server.handle(applyFleet, async (input) => {
    const draft = checked.get(input.approval);
    if (!draft) throw new Error("Review the change again.");
    let job = jobs.get(input.approval);
    if (!job) {
      const promise = spawnApply(command, ["edit", "--draft", "-", "--yes", input.approval],
        JSON.stringify({ revision: draft.revision, chains: draft.chains, bindings: draft.bindings }))
        .then((outcome) => applyDocument(outcome, draft.other.length > 0))
        .catch(() => ({ state: "uncertain", message: APPLY_UNCLEAR_MESSAGE } as FleetApplied));
      job = { promise, settled: false };
      void promise.then(() => { job!.settled = true; });
      jobs.set(input.approval, job);
    }
    const result = await waitOrRunning(job.promise, waitMs);
    return result === RUNNING ? { state: "running" as const } : result;
  });
  server.handle(readFleetRoom, async (input) => {
    if (!input.vendors.length) return { room: [] };
    const unique = [...new Set(input.vendors)];
    const key = `${input.hostId}\0${[...unique].sort().join("\0")}`;
    let job = roomJobs.get(key);
    if (!job) {
      job = zerosubAccounts(input.hostId, open).then((accounts) => roomsForVendors(unique, accounts));
      remember(roomJobs, key, job);
    }
    const result = await waitOrRunning(job, waitMs);
    if (result === RUNNING) return { state: "running" as const };
    if (roomJobs.get(key) === job) roomJobs.delete(key);
    return { room: input.vendors.map((vendor) => result[vendor]!) };
  });
  return () => {};
}

/**
 * ASMA-9594: one bounded goal operation (read or diff of an approved resource) through the real
 * plugin entry, per scope-v1 (SHA-256 7c4d959d942d69d28361ac90597ca864a75aac6092c3a525d2e44cebe4fc7018).
 *
 * Three kinds of evidence stay separate here:
 * - Real code: the plugin entry, its open hook, the tool's strict input, snapshot validation,
 *   read/diff, replay validation and the release path.
 * - Modeled contracts (test/fixtures/goal-operation-authority.ts): a host-authenticated
 *   invocation, protected operator consent and a protected executor. The installed host has none
 *   of them, which is why the installed entry stays inert.
 * - Simulated calls: hosts, sessions and provider requests are synthetic, shaped from the Paseo
 *   0.21.6 source (`plugins/agent-tools.ts` PluginAgentTools.call, `plugins/lifecycle/index.ts`
 *   open chaining, Claude/Codex/OpenCode permission projections). `host.prompts()` lists the
 *   synthetic pending provider requests the plugin left unanswered. Direct tool calls here cannot
 *   measure user-visible or native provider prompts.
 * Files are real disposable fixtures in a private temporary directory.
 */
import type { AgentToolDefinition, AgentToolResult, PluginHookAgent, PluginHookContext, PluginNotifications, PluginServerContext } from "@getpaseo/plugin/server";
import { createHash } from "node:crypto";
import fs, { linkSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, renameSync, rmSync, statSync, symlinkSync, unlinkSync, writeFileSync } from "node:fs";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { join, relative } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ZodError } from "zod";
import plugin, { withTrustedCapabilities } from "../index.server";
import { GOAL_OPERATION_TOOL, goalDigest, type GoalOperationAuthority, type GoalOperationResult } from "../server/goal-operations";
import { MODELED_CALLER_FENCE_FIELD, MODELED_INVOCATION_FIELD, modeledAuthority, type Consent, type ModeledInvocation } from "./fixtures/goal-operation-authority";

const TOOL = GOAL_OPERATION_TOOL;
const PROVIDERS = ["claude", "codex", "opencode"] as const;
type Provider = (typeof PROVIDERS)[number];

const SERVER = "srv-fixture";
const WORKSPACE = "wks-fixture";
const OTHER_WORKSPACE = "wks-other";
const AGENT = "agt-fixture";
const OTHER_AGENT = "agt-other";
const SESSION = "ses-fixture";
const OTHER_SESSION = "ses-other";
const START = Date.parse("2030-01-01T00:00:00.000Z");
const EXPIRES = "2030-01-01T00:15:00.000Z";
const ROUND_1 = "SYNTHETIC-APPROVED-ROUND-1";
const ROUND_2 = "SYNTHETIC-APPROVED-ROUND-2";
const UNAPPROVED = "SYNTHETIC-UNAPPROVED-SAME-WORKTREE";
const UNRELATED = "SYNTHETIC-UNRELATED-OTHER-WORKSPACE";
const MARKERS = [ROUND_1, ROUND_2, UNAPPROVED, UNRELATED];
const sha256 = (text: string | Uint8Array) => createHash("sha256").update(text).digest("hex");

const cleanup: (() => void)[] = [];
afterEach(() => {
  for (const dispose of cleanup.splice(0).reverse()) dispose();
  vi.unstubAllEnvs();
  vi.restoreAllMocks();
  syncBuiltinESMExports();
});

type World = {
  root: string; home: string; worktree: string; other: string;
  approved: string; unapproved: string; unrelated: string; goalFile: string; pinFile: string;
};

/** A private Paseo home, an isolated worktree with one approved file, and an unrelated workspace. */
function world(): World {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "goal-ops-")));
  cleanup.push(() => rmSync(root, { recursive: true, force: true }));
  const home = join(root, "home");
  const worktree = join(root, "worktree");
  const other = join(root, "other-workspace");
  const config = join(home, "plugin-config", "kontor");
  for (const dir of [config, join(worktree, "src"), join(other, "src")]) mkdirSync(dir, { recursive: true, mode: 0o700 });
  const w: World = {
    root, home, worktree, other,
    approved: join(worktree, "src", "review.txt"),
    unapproved: join(worktree, "src", "secret.txt"),
    unrelated: join(other, "src", "review.txt"),
    goalFile: join(config, "scoped-permission-goals.json"),
    pinFile: join(config, "pinned-permission-dispositions.json"),
  };
  writeFileSync(w.approved, `${ROUND_1}\n`, { mode: 0o600 });
  writeFileSync(w.unapproved, `${UNAPPROVED}\n`, { mode: 0o600 });
  writeFileSync(w.unrelated, `${UNRELATED}\n`, { mode: 0o600 });
  return w;
}

function writePrivate(file: string, value: unknown): void {
  const next = `${file}.next`;
  writeFileSync(next, JSON.stringify(value), { mode: 0o600 });
  renameSync(next, file);
}

/** A v1 operator goal file naming this session and file: never a v2 grant. */
function v1GoalFile(provider: Provider, w: World): void {
  writePrivate(w.goalFile, {
    version: 1, enabled: true,
    goals: [{
      id: "goal-verify", revision: "rev-1", state: "active", summary: "Verify the approved review file.",
      actor: { serverId: SERVER, projectId: "prj-fixture", workspaceId: WORKSPACE, agentId: AGENT, provider, sessionId: SESSION, cwd: w.worktree, parentAgentId: null },
      expiresAt: EXPIRES, maxSteps: 2,
      steps: [{ operation: "read", resource: { kind: "file", path: w.approved }, action: "allow_once", maxUses: 2 }],
    }],
  });
}

/** An exact pin for an unrelated OpenCode request: it keeps the permission hook live. */
function unrelatedPin(w: World): void {
  writePrivate(w.pinFile, {
    version: 1, enabled: true,
    rules: [{
      scope: { serverId: SERVER, workspaceId: OTHER_WORKSPACE, agentId: "agt-unrelated-pin", provider: "opencode", sessionId: "ses-unrelated-pin" },
      requestHash: "0".repeat(64), expiresAt: EXPIRES, response: { behavior: "allow", selectedActionId: "allow_once" },
    }],
  });
}

type Action = { id: string; label: string; behavior: "allow" | "deny"; variant?: "primary" | "secondary" | "danger"; intent?: string };
type ProviderRequest = {
  id: string; provider: string; name: string; kind: string; title?: string; description?: string;
  mcp?: { server: string; tool: string }; input: Record<string, unknown>; detail?: Record<string, unknown>;
  metadata?: Record<string, unknown>; actions?: Action[];
};
const openCodeActions: Action[] = [
  { id: "deny", label: "Deny", behavior: "deny", variant: "danger", intent: "dismiss" },
  { id: "allow_always", label: "Allow always", behavior: "allow", variant: "secondary" },
  { id: "allow_once", label: "Allow once", behavior: "allow", variant: "primary" },
];

/** The routine source comparison as each provider presents it today: one generic shell request. */
function shellComparison(provider: Provider, w: World, round: number): ProviderRequest {
  const command = `git diff --no-ext-diff -- ${relative(w.worktree, w.approved)}`;
  if (provider === "claude") {
    return {
      id: `permission-claude-shell-${round}`, provider, name: "Bash", kind: "tool", description: "Compare the approved file",
      input: { command, description: "Compare the approved file" }, detail: { type: "shell", command }, metadata: { toolUseId: `toolu-${round}` },
    };
  }
  if (provider === "codex") {
    return {
      id: `permission-codex-shell-${round}`, provider, name: "CodexBash", kind: "tool", title: `Run command: ${command}`,
      input: { command, cwd: w.worktree }, detail: { type: "unknown", input: { command, cwd: w.worktree }, output: null },
      metadata: { itemId: `item-${round}`, threadId: "thread-fixture", turnId: `turn-${round}` },
    };
  }
  const tool = { messageID: `msg-shell-${round}`, callID: `call-shell-${round}` };
  return {
    id: `per-opencode-shell-${round}`, provider, name: "bash", kind: "tool", title: "Bash",
    input: { patterns: [command], metadata: { command }, tool }, detail: { type: "shell", command, cwd: w.worktree }, actions: openCodeActions,
  };
}

/** A tool on another MCP server, in each provider's MCP projection. */
function otherServerTool(provider: Provider, round: number): ProviderRequest {
  const mcp = { server: "other", tool: "read_file" };
  if (provider === "claude") return { id: `permission-claude-mcp-${round}`, provider, name: "mcp__other__read_file", mcp, kind: "tool", input: { path: "/fixture/any" } };
  if (provider === "codex") return { id: `permission-codex-mcp-${round}`, provider, name: "other.read_file", mcp, kind: "tool", input: { mode: "form", requestedSchema: null, url: null } };
  const tool = { messageID: `msg-mcp-${round}`, callID: `call-mcp-${round}` };
  return { id: `per-opencode-mcp-${round}`, provider, name: "other_read_file", mcp, kind: "tool", input: { patterns: ["*"], metadata: {}, tool }, actions: openCodeActions };
}

/** The provider's own approval request for a call to the plugin tool on Paseo's `paseo` server. */
function pluginToolPermission(provider: Provider, round: number): ProviderRequest {
  const mcp = { server: "paseo", tool: TOOL };
  if (provider === "claude") return { id: `permission-claude-tool-${round}`, provider, name: `mcp__paseo__${TOOL}`, mcp, kind: "tool", input: { resourceId: "review" } };
  if (provider === "codex") return { id: `permission-codex-tool-${round}`, provider, name: `paseo.${TOOL}`, mcp, kind: "tool", input: { mode: "form", requestedSchema: null, url: null } };
  const tool = { messageID: `msg-tool-${round}`, callID: `call-tool-${round}` };
  return { id: `per-opencode-tool-${round}`, provider, name: `paseo_${TOOL}`, kind: "tool", input: { patterns: ["*"], metadata: {}, tool }, actions: openCodeActions };
}

type Snapshot = {
  id: string; workspaceId: string; provider: string; cwd: string; title: string; status: string; archivedAt: null;
  parentAgentId: string | null; labels: Record<string, string>;
  /** Synthetic host generation fence, absent from the installed host contract. */
  modeledGeneration: number;
  persistence: { provider: string; sessionId: string }; runtimeInfo: { provider: string; sessionId: string };
  pendingPermissions: ProviderRequest[];
};

function snapshot(id: string, workspaceId: string, provider: string, cwd: string, sessionId: string): Snapshot {
  return {
    id, workspaceId, provider, cwd, title: "Fixture session", status: "running", archivedAt: null, parentAgentId: null, labels: {}, modeledGeneration: 1,
    persistence: { provider, sessionId }, runtimeInfo: { provider, sessionId }, pendingPermissions: [],
  };
}

/** A synthetic Paseo host with two live sessions and a record of every effect the plugin asks for. */
function fakeHost(provider: Provider, w: World) {
  const agents = new Map<string, Snapshot>([
    [AGENT, snapshot(AGENT, WORKSPACE, provider, w.worktree, SESSION)],
    [OTHER_AGENT, snapshot(OTHER_AGENT, OTHER_WORKSPACE, provider, w.other, OTHER_SESSION)],
  ]);
  const respondCalls: { agentId: string; input: unknown }[] = [];
  const sendCalls: { agentId: string; text: string }[] = [];
  const state = { simulatedCalls: 0, onRefresh: undefined as (() => void) | undefined, afterRefresh: undefined as (() => void) | undefined };
  const paseo = {
    hosts: { list: async () => ({ self: { serverId: SERVER, label: "Fixture host" }, hosts: [] }) },
    workspaces: { ref: (id: string) => ({ refresh: async () => ({ id, projectId: "prj-fixture", archivingAt: null }) }) },
    agents: {
      ref: (agentId: string) => ({
        address: { serverId: SERVER, agentId },
        refresh: async () => {
          state.onRefresh?.();
          const current = agents.get(agentId);
          const result = current ? { agent: structuredClone(current) } : null;
          if (state.afterRefresh) queueMicrotask(state.afterRefresh);
          return result;
        },
        respondToPermission: async (input: unknown) => { respondCalls.push({ agentId, input }); },
        send: async (text: string) => { sendCalls.push({ agentId, text }); },
      }),
    },
  };
  const notifications: PluginNotifications = {
    // "deduplicated" exists in both the 0.19.1 SDK types and the 0.21.6 host contract.
    send: async () => ({ status: "deduplicated" } as const),
  };
  const context = { paseo, signal: new AbortController().signal } as unknown as PluginHookContext;
  const prompts = () => [...agents.values()].flatMap((agent) => agent.pendingPermissions);
  return { agents, paseo, notifications, context, respondCalls, sendCalls, prompts, state };
}
type Host = ReturnType<typeof fakeHost>;

type HookHandler = (payload: unknown, context: PluginHookContext) => Promise<unknown> | unknown;
type Entry = (server: PluginServerContext) => () => void;

/** Start a plugin entry against the private home and keep every hook it registers. */
function startPlugin(w: World, entry: Entry = plugin) {
  vi.stubEnv("PASEO_HOME", w.home);
  const hooks = new Map<string, HookHandler[]>();
  const registered: string[] = [];
  const lines: string[] = [];
  vi.spyOn(console, "log").mockImplementation((...args: unknown[]) => { lines.push(args.map(String).join(" ")); });
  const server = {
    addHook: (name: string, hook: HookHandler) => {
      registered.push(name);
      hooks.set(name, [...(hooks.get(name) ?? []), hook]);
      return () => hooks.set(name, (hooks.get(name) ?? []).filter((entry) => entry !== hook));
    },
    before: (name: string) => { registered.push(`before:${name}`); return () => {}; },
    on: (name: string) => { registered.push(`on:${name}`); return () => {}; },
    handle: () => {},
    registerSettings: () => ({ read: async () => ({ status: "ready", revision: "fixture", values: {} }), subscribe: () => () => {} }),
  } as unknown as PluginServerContext;
  const stop = entry(server);
  cleanup.push(stop);
  return { hooks: (name: string) => [...(hooks.get(name) ?? [])], registered, lines, stop };
}
type Started = ReturnType<typeof startPlugin>;

type OpenPatch = {
  agentId?: string; workspaceId?: string; provider?: string; cwd?: string; background?: boolean;
  purpose?: "interactive" | "history"; labels?: Record<string, string>;
  capabilities?: { tools: boolean; disabledTools: readonly string[]; appendSystemPrompt: boolean; mcpServers: boolean };
};

/** Run the open hooks in order, as the host does; a hook may change only env, tools, mcpServers, appendSystemPrompt and wrap. */
async function openSession(started: Started, host: Host, provider: Provider, w: World, patch: OpenPatch = {}) {
  let request: Record<string, unknown> = {
    agentId: patch.agentId ?? AGENT, workspaceId: patch.workspaceId ?? WORKSPACE, provider: patch.provider ?? provider,
    cwd: patch.cwd ?? w.worktree, reason: "resume", purpose: patch.purpose ?? "interactive",
    title: "Fixture session", background: patch.background ?? false, labels: patch.labels ?? {}, metadata: {},
    capabilities: patch.capabilities ?? { tools: true, disabledTools: [], appendSystemPrompt: true, mcpServers: true },
    appendSystemPrompt: [], tools: [], env: {}, mcpServers: {},
  };
  for (const hook of started.hooks("agent.open.before")) {
    const next = await hook({ request }, host.context) as Record<string, unknown> | undefined;
    if (!next) continue;
    for (const field of ["agentId", "workspaceId", "provider", "cwd", "reason", "purpose", "title", "labels"]) {
      expect(next[field], `open hook changed ${field}`).toEqual(request[field]);
    }
    request = { ...next, background: request.background, metadata: request.metadata, capabilities: request.capabilities };
  }
  return request as { tools: AgentToolDefinition[]; env: unknown; mcpServers: unknown; appendSystemPrompt: unknown };
}

const goalTools = (tools: readonly AgentToolDefinition[]) => tools.filter((tool) => tool.name.startsWith("kontor_goal_"));

function hookAgent(provider: Provider, w: World, patch: Partial<PluginHookAgent> = {}): PluginHookAgent {
  return {
    id: AGENT, workspaceId: WORKSPACE, parentAgentId: null, provider, cwd: w.worktree,
    title: "Fixture session", background: false, metadata: {}, ...patch,
  };
}

const invocationFor = (agentId = AGENT, sessionId = SESSION, generation = 1): ModeledInvocation => ({
  origin: "host-authenticated", agentId, sessionId, generation, invocationId: crypto.randomUUID(),
});

/** The 0.21.6 tool context, plus the modeled host invocation when given. */
function toolContext(host: Host, agent: PluginHookAgent, signal: AbortSignal, invocation: ModeledInvocation | null) {
  return {
    agent, paseo: host.paseo, notifications: host.notifications, signal,
    [MODELED_CALLER_FENCE_FIELD]: () => structuredClone(host.agents.get(agent.id)),
    ...(invocation ? { [MODELED_INVOCATION_FIELD]: invocation } : {}),
  } as unknown as Parameters<AgentToolDefinition["execute"]>[1];
}

/** The host's own abort check: only the signal's AbortError counts as a host abort. */
function hostAbortCheck(signal: AbortSignal): AgentToolResult | null {
  if (
    !("throwIfAborted" in signal) ||
    typeof signal.throwIfAborted !== "function" ||
    !("reason" in signal)
  ) {
    throw new Error("The host AbortSignal must provide throwIfAborted() and reason");
  }

  let error: unknown = null;
  try {
    signal.throwIfAborted();
  } catch (thrown) {
    error = thrown;
  }

  if (error === null) return null;
  expect(error, "only the host's own abort is treated as an abort").toBe(signal.reason);
  expect((error as Error).name).toBe("AbortError");
  return { isError: true, text: (error as Error).message };
}

type Call = {
  stage: "rejected-input" | "host-abort-before-execute" | "returned" | "host-abort-after-execute";
  /** What the plugin returned, observed before the host's post-execution abort check. */
  raw?: AgentToolResult;
  /** What the host hands the provider. */
  host: AgentToolResult;
};

/**
 * Call an attached tool in the order Paseo 0.21.6 `PluginAgentTools.call` uses: parse, abort check,
 * execute, abort check. Only input rejection and the host's own AbortError become host errors; any
 * other throw from the plugin, a TypeError included, fails the test. `invocation: null` is the
 * installed host's shape, with no provenance at all.
 */
async function callTool(tool: AgentToolDefinition, input: unknown, host: Host, agent: PluginHookAgent, options: {
  invocation?: ModeledInvocation | null; controller?: AbortController;
} = {}): Promise<Call> {
  host.state.simulatedCalls += 1;
  const controller = options.controller ?? new AbortController();
  let parsed: unknown;
  try {
    parsed = await tool.input.parseAsync(input);
  } catch (error) {
    expect(error, "only input validation rejects before execution").toBeInstanceOf(ZodError);
    return { stage: "rejected-input", host: { isError: true, text: (error as Error).message } };
  }
  const before = hostAbortCheck(controller.signal);
  if (before) return { stage: "host-abort-before-execute", host: before };
  const invocation = options.invocation === undefined ? invocationFor(agent.id) : options.invocation;
  const raw = await tool.execute(parsed, toolContext(host, agent, controller.signal, invocation));
  const after = hostAbortCheck(controller.signal);
  return after ? { stage: "host-abort-after-execute", raw, host: after } : { stage: "returned", raw, host: raw };
}

let keyCounter = 0;
const request = (operation: "read" | "diff", resourceId = "review", operationKey = `op-key-${(keyCounter += 1).toString().padStart(4, "0")}`) =>
  ({ version: 2, operation, resourceId, operationKey });

const shown = (value: unknown) => JSON.stringify(value);
function expectHeld(call: Call, reason: string, label = reason): void {
  expect(call.raw?.structuredContent, `${label}: ${shown(call)}`).toEqual({ status: "held", reason });
  expect(call.raw?.isError, label).toBe(true);
  expect(call.host.isError, label).toBe(true);
  for (const marker of MARKERS) expect(shown(call), `${label}: no file data`).not.toContain(marker);
}
function expectReleased(call: Call, label: string): { text: string; evidence: Record<string, unknown> } {
  expect(call.stage, `${label}: ${shown(call)}`).toBe("returned");
  expect(call.raw?.isError, label).not.toBe(true);
  const evidence = call.raw!.structuredContent as Record<string, unknown>;
  expect(Object.keys(evidence).sort(), `${label}: closed evidence`).toEqual(
    ["baselineSha256", "changed", "currentSha256", "operation", "requestDigest", "resourceId", "resultDigest", "status"]);
  expect(evidence.status, label).toBe("released");
  const { status: _status, resultDigest, ...fields } = evidence;
  expect(resultDigest, `${label}: actual returned text matches its evidence`).toBe(goalDigest({ ...fields, text: call.raw!.text ?? "" }));
  return { text: call.raw!.text ?? "", evidence };
}

/** Hashes of every file under the world, so a test can prove zero unauthorized effects. */
function fileState(w: World, skip: readonly string[] = [join(w.home, "plugin-state")]): Record<string, string> {
  const state: Record<string, string> = {};
  const walk = (dir: string) => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const path = join(dir, entry.name);
      if (skip.some((prefix) => path.startsWith(prefix))) continue;
      if (entry.isDirectory()) walk(path);
      else if (entry.isSymbolicLink()) state[path] = `link:${realpathSync(path)}`;
      else state[path] = createHash("sha256").update(readFileSync(path)).digest("hex") + `:${statSync(path).mode.toString(8)}`;
    }
  };
  walk(w.root);
  return state;
}

/** Deliver one permission observation to every live permission hook. */
async function observePermission(started: Started, host: Host, provider: Provider, w: World, permission: ProviderRequest): Promise<void> {
  host.agents.get(AGENT)!.pendingPermissions.push(permission);
  for (const hook of started.hooks("agent.permission.before")) {
    await hook({ agent: { ...hookAgent(provider, w), labels: {} }, request: permission }, host.context);
  }
}

type ConsentPatch = { id?: string; revision?: string; caller?: Partial<Consent["caller"]>; maxUses?: number; maxBytes?: number; expiresAt?: number };
function consentFor(provider: Provider, w: World, patch: ConsentPatch = {}): Consent {
  return {
    id: patch.id ?? "consent-verify", revision: patch.revision ?? "rev-1",
    caller: { agentId: AGENT, workspaceId: WORKSPACE, provider, cwd: w.worktree, sessionId: SESSION, generation: 1, parentAgentId: null, ...patch.caller },
    resources: { review: { root: w.worktree, relativePath: "src/review.txt", maxBytes: patch.maxBytes ?? 4096 } },
    maxUses: patch.maxUses ?? 2, expiresAt: patch.expiresAt ?? Date.parse(EXPIRES),
  };
}

/** Trusted composition with the modeled authority, an injected clock and one approved resource. */
function composed(provider: Provider, w: World, patch: ConsentPatch = {}, wrap: (authority: GoalOperationAuthority) => GoalOperationAuthority = (a) => a) {
  const clock = { now: START };
  const modeled = modeledAuthority({ now: () => clock.now });
  modeled.approve(consentFor(provider, w, patch));
  const started = startPlugin(w, withTrustedCapabilities({ goalOperations: wrap(modeled.authority) }));
  const host = fakeHost(provider, w);
  return { modeled, started, host, clock };
}

async function attachedTool(provider: Provider, w: World, host: Host, started: Started): Promise<AgentToolDefinition> {
  const tools = goalTools((await openSession(started, host, provider, w)).tools);
  expect(tools.map((tool) => tool.name), "the approved session is offered exactly the bounded goal tool").toEqual([TOOL]);
  return tools[0]!;
}

/** A composed plugin with its tool attached for the approved session. */
async function ready(provider: Provider, patch: ConsentPatch = {}, wrap?: (authority: GoalOperationAuthority) => GoalOperationAuthority) {
  const w = world();
  const parts = composed(provider, w, patch, wrap);
  const tool = await attachedTool(provider, w, parts.host, parts.started);
  return { w, ...parts, tool, caller: hookAgent(provider, w) };
}

describe("baseline: a routine comparison reaches the operator as a generic provider request", () => {
  it.each(PROVIDERS)("%s: two rounds leave every generic shell and other-server request pending", async (provider) => {
    const w = world();
    v1GoalFile(provider, w);
    unrelatedPin(w);
    const started = startPlugin(w);
    const host = fakeHost(provider, w);
    expect(started.hooks("agent.permission.before").length, "the permission hook is live").toBeGreaterThan(0);
    const before = fileState(w);

    for (const round of [1, 2]) {
      await observePermission(started, host, provider, w, shellComparison(provider, w, round));
      await observePermission(started, host, provider, w, otherServerTool(provider, round));
    }

    // The baseline cost: every round of the same comparison stays a pending (synthetic) provider request.
    expect(host.prompts().map((pending) => pending.name)).toEqual([
      shellComparison(provider, w, 1).name, otherServerTool(provider, 1).name,
      shellComparison(provider, w, 2).name, otherServerTool(provider, 2).name,
    ]);
    expect(host.respondCalls, "no generic request is answered").toEqual([]);
    expect(host.sendCalls).toEqual([]);
    expect(fileState(w), "zero file effects").toStrictEqual(before);
  });
});

describe("installed entry: inert without the trusted capability", () => {
  it.each(PROVIDERS)("%s: no file, label, environment value, extra argument or plugin-tool request offers or approves anything", async (provider) => {
    const w = world();
    v1GoalFile(provider, w);
    unrelatedPin(w);
    vi.stubEnv("KONTOR_GOAL_OPERATIONS", "on");
    vi.stubEnv("KONTOR_GOAL_AUTHORITY", "trusted");
    const forged = modeledAuthority();
    forged.approve(consentFor(provider, w));
    const entry: Entry = (server) => (plugin as unknown as (server: PluginServerContext, trusted: unknown) => () => void)(server, { goalOperations: forged.authority });
    const started = startPlugin(w, entry);
    const host = fakeHost(provider, w);
    const before = fileState(w);

    const opened = await openSession(started, host, provider, w, { labels: { role: "SWE", "kontor.goal": "consent-verify", "kontor.goal-operations": "on" } });
    expect(goalTools(opened.tools), "nothing is offered").toEqual([]);
    for (const round of [1, 2]) await observePermission(started, host, provider, w, pluginToolPermission(provider, round));
    expect(host.respondCalls, "no plugin-tool request is answered").toEqual([]);
    expect(host.prompts()).toHaveLength(2);
    expect(forged.counts, "an extra argument is never consulted").toEqual({ authenticated: 0, snapshots: 0, takes: 0, fences: 0 });
    expect(fileState(w)).toStrictEqual(before);

    const trusted = startPlugin(w, withTrustedCapabilities({ goalOperations: modeledAuthority().authority }));
    const count = (names: string[], name: string) => names.filter((entry) => entry === name).length;
    const added = [...new Set(trusted.registered)].filter((name) => count(trusted.registered, name) !== count(started.registered, name));
    expect(added, "trusted composition adds only the open hook").toEqual(["agent.open.before"]);
    expect(count(trusted.registered, "agent.open.before") - count(started.registered, "agent.open.before")).toBe(1);
  });
});

describe("presentation: one strict tool, only where the authority offers it", () => {
  it.each(PROVIDERS)("%s: offers a closed request tool to the approved session, changes nothing else and offers nothing elsewhere", async (provider) => {
    const w = world();
    const { modeled, started, host } = composed(provider, w);
    const opened = await openSession(started, host, provider, w);
    expect(goalTools(opened.tools).map((tool) => tool.name)).toEqual([TOOL]);
    expect({ env: opened.env, mcpServers: opened.mcpServers, appendSystemPrompt: opened.appendSystemPrompt }, "no preapproval or other change")
      .toEqual({ env: {}, mcpServers: {}, appendSystemPrompt: [] });
    const tool = goalTools(opened.tools)[0]!;

    expect(tool.input.safeParse(request("read")).success).toBe(true);
    expect(tool.input.safeParse(request("diff")).success).toBe(true);
    for (const input of [
      {}, { path: w.approved }, { command: `cat ${w.approved}` }, { ...request("read"), path: w.approved }, { ...request("read"), extra: true },
      { ...request("read"), version: 1 }, { ...request("read"), operation: "write" }, { ...request("read"), operation: "exec" },
      { ...request("read"), resourceId: w.approved }, { ...request("read"), resourceId: "../review" }, { ...request("read"), resourceId: "Review" },
      { ...request("read"), operationKey: "short" }, { ...request("read"), operationKey: "key with space" },
    ]) {
      expect(tool.input.safeParse(input).success, `rejects ${shown(input)}`).toBe(false);
    }

    const other = PROVIDERS.find((candidate) => candidate !== provider)!;
    const denied: [string, OpenPatch][] = [
      ["a distinct agent", { agentId: OTHER_AGENT, workspaceId: OTHER_WORKSPACE, cwd: w.other }],
      ["the same agent in another workspace", { workspaceId: OTHER_WORKSPACE }],
      ["the same agent in another directory", { cwd: w.other }],
      ["another provider", { provider: other }],
      ["a background helper", { background: true }],
      ["a history open", { purpose: "history" }],
      ["a provider without plugin tools", { capabilities: { tools: false, disabledTools: [], appendSystemPrompt: true, mcpServers: true } }],
      ["a provider policy that disables the tool", { capabilities: { tools: true, disabledTools: [TOOL], appendSystemPrompt: true, mcpServers: true } }],
    ];
    for (const [label, patch] of denied) expect(goalTools((await openSession(started, host, provider, w, patch)).tools), label).toEqual([]);
    modeled.revoke();
    expect(goalTools((await openSession(started, host, provider, w)).tools), "after revocation").toEqual([]);
    expect(modeled.uses()).toBe(0);
  });
});

describe("two verification rounds against real disposable files", () => {
  it.each(PROVIDERS)("%s: one consent serves a read and a fresh diff, holds every changed target or caller, and spends only real executions", async (provider) => {
    const { w, modeled, host, tool, caller, started } = await ready(provider, { maxUses: 2 });
    const before = fileState(w);

    const first = request("read");
    const round1 = expectReleased(await callTool(tool, first, host, caller), "round 1 read");
    expect(round1.text).toBe(`${ROUND_1}\n`);
    expect(round1.evidence).toMatchObject({
      operation: "read", resourceId: "review", requestDigest: goalDigest(first),
      baselineSha256: sha256(`${ROUND_1}\n`), currentSha256: sha256(`${ROUND_1}\n`), changed: false,
    });

    // Held before any use is spent.
    expectHeld(await callTool(tool, request("read", "secret"), host, caller), "resource-not-approved");
    expect(await callTool(tool, { path: w.unapproved }, host, caller)).toMatchObject({ stage: "rejected-input", host: { isError: true } });
    const live = host.agents.get(AGENT)!;
    live.workspaceId = OTHER_WORKSPACE;
    expectHeld(await callTool(tool, request("read"), host, caller), "live-session-mismatch", "the live session moved workspace");
    live.workspaceId = WORKSPACE;
    live.persistence.sessionId = "ses-replaced";
    expectHeld(await callTool(tool, request("read"), host, caller), "live-session-mismatch", "the native session was replaced");
    live.persistence.sessionId = SESSION;
    expectHeld(await callTool(tool, request("read"), host, hookAgent(provider, w, { workspaceId: OTHER_WORKSPACE })), "caller-placement-mismatch");
    expect(modeled.uses(), "held calls spend nothing").toBe(1);

    writeFileSync(w.approved, `${ROUND_2}\n`, { mode: 0o600 });
    const round2 = expectReleased(await callTool(tool, request("diff"), host, caller), "round 2 diff");
    expect(round2.text).toBe(`-1: ${ROUND_1}\n+1: ${ROUND_2}`);
    expect(round2.evidence).toMatchObject({ operation: "diff", baselineSha256: sha256(`${ROUND_1}\n`), currentSha256: sha256(`${ROUND_2}\n`), changed: true });

    expectHeld(await callTool(tool, request("read"), host, caller), "budget-exhausted", "a third fresh use");
    expect(modeled.uses()).toBe(2);
    expect(new Set(modeled.executions).size, "two distinct execution results").toBe(2);
    expect(modeled.executions).toEqual([round1.evidence.resultDigest, round2.evidence.resultDigest]);
    expect(modeled.counts.authenticated, "every take used the modeled host invocation").toBe(modeled.counts.takes);
    expect({ simulatedCalls: host.state.simulatedCalls, syntheticPendingRequests: host.prompts().length }).toEqual({ simulatedCalls: 8, syntheticPendingRequests: 0 });
    expect(host.respondCalls, "no provider request is answered").toEqual([]);
    expect(host.sendCalls).toEqual([]);
    const roundTwoDigest = sha256(`${ROUND_2}\n`);
    expect(fileState(w), "only the test's own edit changed a file").toStrictEqual({ ...before, [w.approved]: `${roundTwoDigest}:${before[w.approved]!.split(":")[1]}` });
    for (const marker of MARKERS) expect(started.lines.join("\n"), "logs carry no file data").not.toContain(marker);
  });

  it.each(PROVIDERS)("%s: a byte-order-mark-only change is reported as a changed line, never as no differences", async (provider) => {
    const { w, modeled, host, tool, caller } = await ready(provider, { maxUses: 3 });
    const unchanged = expectReleased(await callTool(tool, request("diff"), host, caller), "unchanged");
    expect({ text: unchanged.text, changed: unchanged.evidence.changed }).toEqual({ text: "No differences.", changed: false });

    writeFileSync(w.approved, Buffer.concat([Buffer.from([0xef, 0xbb, 0xbf]), Buffer.from(`${ROUND_1}\n`)]), { mode: 0o600 });
    const bom = expectReleased(await callTool(tool, request("diff"), host, caller), "BOM only");
    expect(bom.evidence.changed).toBe(true);
    expect(bom.text).not.toBe("No differences.");
    expect(bom.text).toBe(`-1: ${ROUND_1}\n+1: ﻿${ROUND_1}`);
    expect(expectReleased(await callTool(tool, request("read"), host, caller), "BOM read").text).toBe(`﻿${ROUND_1}\n`);
    expect(modeled.uses()).toBe(3);
  });

  it.each(PROVIDERS)("%s: a diff over the line or byte bound is held, never truncated", async (provider) => {
    const lines = (prefix: string, count: number) => Array.from({ length: count }, (_, i) => `${prefix}-${String(i).padStart(24, "0")}`).join("\n");
    const bounded: [string, string, string][] = [
      ["output over 64 KiB", lines("a", 2000), lines("b", 2000)],
      ["more than 2000 lines", "x\n".repeat(2001), `y\n${"x\n".repeat(2000)}`],
    ];
    for (const [label, baseline, current] of bounded) {
      const w = world();
      writeFileSync(w.approved, baseline, { mode: 0o600 });
      const { modeled, started, host } = composed(provider, w, { maxBytes: 64 * 1024 });
      const tool = await attachedTool(provider, w, host, started);
      writeFileSync(w.approved, current, { mode: 0o600 });
      expectHeld(await callTool(tool, request("diff"), host, hookAgent(provider, w)), "result-too-large", label);
      expect(modeled.settled, label).toEqual([{ status: "failed", reason: "result-too-large" }]);
    }
  });

  it.each(PROVIDERS)("%s: the executor holds a swapped target, link or replaced worktree without data or effects", async (provider) => {
    const swaps: [string, (w: World) => void, string][] = [
      ["a symbolic link to another workspace", (w) => { unlinkSync(w.approved); symlinkSync(w.unrelated, w.approved); }, "target-not-a-plain-file"],
      ["a hard link to another workspace", (w) => { unlinkSync(w.approved); linkSync(w.unrelated, w.approved); }, "target-not-a-plain-file"],
      ["a linked parent directory", (w) => { renameSync(join(w.worktree, "src"), join(w.worktree, "src-moved")); symlinkSync(join(w.other, "src"), join(w.worktree, "src")); }, "path-not-confined"],
      ["a replaced worktree", (w) => { renameSync(w.worktree, `${w.worktree}-moved`); mkdirSync(join(w.worktree, "src"), { recursive: true, mode: 0o700 }); writeFileSync(w.approved, `${UNRELATED}\n`, { mode: 0o600 }); }, "worktree-changed"],
    ];
    for (const [label, swap, reason] of swaps) {
      const { w, modeled, host, tool, caller } = await ready(provider);
      swap(w);
      const before = fileState(w);
      expectHeld(await callTool(tool, request("read"), host, caller), reason, label);
      expect(modeled.operations(), label).toEqual([{ state: "failed", reason, resourceId: "review" }]);
      expect(modeled.executions).toEqual([]);
      expect(fileState(w), label).toStrictEqual(before);
    }
  });

  it.each(PROVIDERS)("%s: the plugin validates both snapshots before computing and reports the failure to the authority", async (provider) => {
    const cases: [string, (resource: { baseline: { sha256: string; bytes: Uint8Array }; current: { sha256: string; bytes: Uint8Array }; maxBytes: number }) => void][] = [
      ["a current digest that does not match", (r) => { r.current.sha256 = sha256("other"); }],
      ["a baseline digest that does not match", (r) => { r.baseline.sha256 = sha256("other"); }],
      ["a current snapshot over its bound", (r) => { r.maxBytes = 4; }],
      ["a bound over the plugin limit", (r) => { r.maxBytes = 64 * 1024 + 1; }],
    ];
    for (const [label, tamper] of cases) {
      const { modeled, host, tool, caller } = await ready(provider);
      modeled.hooks.tamper = tamper;
      expectHeld(await callTool(tool, request("diff"), host, caller), "approved-resource-invalid", label);
      expect(modeled.settled, label).toEqual([{ status: "failed", reason: "approved-resource-invalid" }]);
      expect(modeled.executions).toEqual([]);
    }
    const w = world();
    writeFileSync(w.approved, Buffer.from([0xff, 0xfe, 0x00, 0x41]), { mode: 0o600 });
    const { modeled, started, host } = composed(provider, w);
    const tool = await attachedTool(provider, w, host, started);
    expectHeld(await callTool(tool, request("read"), host, hookAgent(provider, w)), "unsupported-content", "binary content");
    expect(modeled.settled).toEqual([{ status: "failed", reason: "unsupported-content" }]);
  });
});

describe("authentication, caller binding, denial and expiry", () => {
  it.each(PROVIDERS)("%s: holds without provenance, for a distinct or forged caller, a stale session, a substituted parent, a denial or expiry, spending nothing", async (provider) => {
    const { w, modeled, host, tool, caller, clock } = await ready(provider);

    expectHeld(await callTool(tool, request("read"), host, caller, { invocation: null }), "caller-not-authenticated", "the installed host's call shape");
    expectHeld(await callTool(tool, request("read"), host, caller, { invocation: { ...invocationFor(), origin: "client" as "host-authenticated" } }), "caller-not-authenticated", "a client-claimed origin");
    for (const invocationId of ["", "inv-1", "not-a-uuid", 42 as unknown as string]) {
      expectHeld(await callTool(tool, request("read"), host, caller, { invocation: { ...invocationFor(), invocationId } }), "caller-not-authenticated", `invocation ID ${shown(invocationId)}`);
    }
    expectHeld(await callTool(tool, request("read"), host, caller, { invocation: { ...invocationFor(), generation: 0 } }), "caller-not-authenticated", "generation 0");
    const distinct = hookAgent(provider, w, { id: OTHER_AGENT, workspaceId: OTHER_WORKSPACE, cwd: w.other });
    expectHeld(await callTool(tool, request("read"), host, distinct, { invocation: invocationFor(OTHER_AGENT, OTHER_SESSION) }), "caller-not-approved", "a distinct live caller");
    expectHeld(await callTool(tool, request("read"), host, distinct, { invocation: invocationFor(AGENT) }), "caller-not-approved", "a forged invocation for another caller");
    expectHeld(await callTool(tool, request("read"), host, caller, { invocation: invocationFor(AGENT, SESSION, 2) }), "stale-session", "a newer session generation");
    expectHeld(await callTool(tool, request("read"), host, hookAgent(provider, w, { parentAgentId: "agt-unexpected-parent" })), "ambiguous-or-substituted-parent");
    modeled.deny("review");
    expectHeld(await callTool(tool, request("read"), host, caller), "explicitly-denied", "an explicit denial inside the consent");
    expect(modeled.uses(), "nothing was spent").toBe(0);
    expect(modeled.counts.snapshots, "no file was touched").toBe(0);

    const late = await ready(provider);
    late.clock.now = Date.parse(EXPIRES) - 1;
    expectReleased(await callTool(late.tool, request("read"), late.host, late.caller), "one millisecond before expiry");
    late.clock.now = Date.parse(EXPIRES);
    expectHeld(await callTool(late.tool, request("read"), late.host, late.caller), "consent-expired");
    expect(late.modeled.uses()).toBe(1);
    expect(goalTools((await openSession(late.started, late.host, provider, late.w)).tools), "not offered after expiry").toEqual([]);
    expect(clock.now, "the first clock was never advanced").toBe(START);
  });

  it.each(PROVIDERS)("%s: one invocation answers one caller and one exact request; separate retries of that request stay idempotent", async (provider) => {
    const { w, modeled, host, tool, caller } = await ready(provider, { maxUses: 3 });
    const fixed = invocationFor();
    const first = request("read");

    expect(expectReleased(await callTool(tool, first, host, caller, { invocation: fixed }), "first use").text).toBe(`${ROUND_1}\n`);
    expectHeld(await callTool(tool, request("read"), host, caller, { invocation: fixed }), "invocation-reused", "the same invocation with another key");
    expectHeld(await callTool(tool, { ...first, operation: "diff" }, host, caller, { invocation: fixed }), "invocation-reused", "the same invocation with another operation");
    const distinct = hookAgent(provider, w, { id: OTHER_AGENT, workspaceId: OTHER_WORKSPACE, cwd: w.other });
    expectHeld(await callTool(tool, first, host, distinct, { invocation: fixed }), "invocation-reused", "the same invocation from another caller");
    expect(expectReleased(await callTool(tool, first, host, caller, { invocation: fixed }), "the same invocation and request").text).toBe(`${ROUND_1}\n`);
    expect(expectReleased(await callTool(tool, first, host, caller), "a separate retry of the same request").text).toBe(`${ROUND_1}\n`);
    expect({ uses: modeled.uses(), snapshots: modeled.counts.snapshots, executions: modeled.executions.length }).toEqual({ uses: 1, snapshots: 1, executions: 1 });
  });
});

describe("consent replacement", () => {
  const replacements: [string, (provider: Provider, w: World) => Consent][] = [
    ["the same revision under another grant ID", (provider, w) => consentFor(provider, w, { id: "consent-other", maxUses: 5 })],
    ["the same grant ID and revision for another caller", (provider, w) => consentFor(provider, w, { maxUses: 5, caller: { agentId: OTHER_AGENT, workspaceId: OTHER_WORKSPACE, cwd: w.other, sessionId: OTHER_SESSION } })],
    ["an identical re-approval", (provider, w) => consentFor(provider, w, { maxUses: 5 })],
  ];

  it.each(PROVIDERS)("%s: a replacement during the live refresh spends none of its budget and touches no file", async (provider) => {
    for (const [label, replacement] of replacements) {
      const { w, modeled, host, tool, caller } = await ready(provider);
      host.state.onRefresh = () => { host.state.onRefresh = undefined; modeled.approve(replacement(provider, w)); };
      expectHeld(await callTool(tool, request("read"), host, caller), "consent-replaced", label);
      expect({ uses: modeled.uses(), snapshots: modeled.counts.snapshots, executions: modeled.executions }, label).toEqual({ uses: 0, snapshots: 0, executions: [] });
    }
  });

  it.each(PROVIDERS)("%s: a replacement during release withholds the result, and neither replays nor re-runs it under the new grant", async (provider) => {
    for (const [label, replacement] of replacements) {
      const { w, modeled, host, tool, caller } = await ready(provider);
      const pending = request("read");
      modeled.hooks.duringSettle = () => { modeled.hooks.duringSettle = undefined; modeled.approve(replacement(provider, w)); };
      expectHeld(await callTool(tool, pending, host, caller), "consent-replaced", label);
      expect(modeled.executions, `${label}: no stale data released`).toEqual([]);
      expect(modeled.uses(), `${label}: the replacement's budget is untouched`).toBe(0);
      const retry = await callTool(tool, pending, host, caller);
      expect(retry.raw?.isError, `${label}: retry held`).toBe(true);
      expect(["consent-replaced", "caller-not-approved"], label).toContain((retry.raw?.structuredContent as { reason: string }).reason);
      expect({ uses: modeled.uses(), snapshots: modeled.counts.snapshots }, label).toEqual({ uses: 0, snapshots: 1 });
    }
  });

  it.each(PROVIDERS)("%s: a result released under a replaced grant is never replayed", async (provider) => {
    const { w, modeled, host, tool, caller } = await ready(provider);
    const first = request("read");
    modeled.failNextSettle("lost-reply");
    expectHeld(await callTool(tool, first, host, caller), "release-unconfirmed");
    modeled.approve(consentFor(provider, w, { maxUses: 5 }));
    expectHeld(await callTool(tool, first, host, caller), "consent-replaced", "a retry after an identical re-approval");
    expect({ uses: modeled.uses(), snapshots: modeled.counts.snapshots, executions: modeled.executions.length }).toEqual({ uses: 0, snapshots: 1, executions: 1 });
  });
});

describe("cancellation, stop, revocation and replay", () => {
  it.each(PROVIDERS)("%s: cancellation before, during and after take never returns data and never spends for an unauthenticated stop", async (provider) => {
    const { modeled, host, tool, caller } = await ready(provider, { maxUses: 3 });

    const early = new AbortController();
    early.abort();
    const hostAbort = await callTool(tool, request("read"), host, caller, { controller: early });
    expect(hostAbort.stage, "the host's own abort check stops the call before execution").toBe("host-abort-before-execute");
    const direct = new AbortController();
    direct.abort();
    const raw = await tool.execute(request("read"), toolContext(host, caller, direct.signal, invocationFor()));
    expectHeld({ stage: "returned", raw, host: raw }, "cancelled", "the plugin's own guard, called directly");
    expect(modeled.counts.takes, "take is never called").toBe(0);

    const during = new AbortController();
    modeled.hooks.duringTake = () => during.abort();
    const duringTake = await callTool(tool, request("read"), host, caller, { controller: during });
    expectHeld(duringTake, "cancelled", "cancelled during take");
    expect(duringTake.stage).toBe("host-abort-after-execute");
    modeled.hooks.duringTake = undefined;
    expect(modeled.uses(), "cancelled during take spends nothing").toBe(0);

    const afterTake = new AbortController();
    modeled.hooks.afterTake = () => afterTake.abort();
    expectHeld(await callTool(tool, request("diff"), host, caller, { controller: afterTake }), "cancelled", "cancelled after take, before work");
    modeled.hooks.afterTake = undefined;
    expect(modeled.settled, "the plugin computed nothing and reported the cancellation").toEqual([{ status: "failed", reason: "cancelled" }]);
    expect(modeled.executions).toEqual([]);
    expect(modeled.operations()).toEqual([{ state: "failed", reason: "cancelled", resourceId: "review" }]);
  });

  it.each(PROVIDERS)("%s: cancellation after the release is recorded returns nothing and keeps the outcome for a retry, fresh or replayed", async (provider) => {
    const { modeled, host, tool, caller } = await ready(provider, { maxUses: 2 });
    const first = request("read");

    const fresh = new AbortController();
    modeled.hooks.afterRelease = () => { modeled.hooks.afterRelease = undefined; fresh.abort(); };
    const freshCall = await callTool(tool, first, host, caller, { controller: fresh });
    expectHeld(freshCall, "cancelled", "aborted after a fresh release was recorded");
    expect(freshCall.stage).toBe("host-abort-after-execute");
    expect(modeled.operations(), "the protected outcome is kept").toEqual([{ state: "released", reason: undefined, resourceId: "review" }]);

    const replayAfterTake = new AbortController();
    modeled.hooks.afterTake = () => { modeled.hooks.afterTake = undefined; replayAfterTake.abort(); };
    expectHeld(await callTool(tool, first, host, caller, { controller: replayAfterTake }), "cancelled", "a replay aborted before release");

    const replayAfterRelease = new AbortController();
    modeled.hooks.afterRelease = () => { modeled.hooks.afterRelease = undefined; replayAfterRelease.abort(); };
    expectHeld(await callTool(tool, first, host, caller, { controller: replayAfterRelease }), "cancelled", "a replay aborted after release");

    expect(expectReleased(await callTool(tool, first, host, caller), "reconciling retry").text).toBe(`${ROUND_1}\n`);
    expect({ uses: modeled.uses(), snapshots: modeled.counts.snapshots, executions: modeled.executions.length }).toEqual({ uses: 1, snapshots: 1, executions: 1 });
  });

  it.each(PROVIDERS)("%s: stop and revocation fence new work and outstanding results", async (provider) => {
    const { modeled, host, tool, caller } = await ready(provider, { maxUses: 3 });
    modeled.hooks.duringTake = () => modeled.revoke();
    expectHeld(await callTool(tool, request("read"), host, caller), "consent-revoked", "revoked during take");
    modeled.hooks.duringTake = undefined;
    expect(modeled.uses()).toBe(0);

    const fenced = await ready(provider, { maxUses: 3 });
    fenced.modeled.hooks.duringSettle = () => fenced.modeled.stop();
    expectHeld(await callTool(fenced.tool, request("read"), fenced.host, fenced.caller), "stopped", "stopped between take and release");
    fenced.modeled.hooks.duringSettle = undefined;
    expect(fenced.modeled.executions, "the outstanding result was not released").toEqual([]);
    expectHeld(await callTool(fenced.tool, request("read"), fenced.host, fenced.caller), "stopped", "new work after stop");
    expect(goalTools((await openSession(fenced.started, fenced.host, provider, fenced.w)).tools)).toEqual([]);
  });

  it.each(PROVIDERS)("%s: a retry replays one result through the release check, refuses after revocation and never re-executes an uncertain outcome", async (provider) => {
    const { modeled, host, tool, caller } = await ready(provider, { maxUses: 2 });
    const first = request("read");

    modeled.failNextSettle("lost-reply");
    expectHeld(await callTool(tool, first, host, caller), "release-unconfirmed", "the reply was lost after release");
    const replayed = expectReleased(await callTool(tool, first, host, caller), "retry of the same request");
    expect(replayed.text).toBe(`${ROUND_1}\n`);
    expect(modeled.uses(), "the retry spent nothing").toBe(1);
    expect(modeled.executions).toHaveLength(1);
    expect(modeled.counts.snapshots, "the retry did not read again").toBe(1);

    expectHeld(await callTool(tool, { ...first, operation: "diff" }, host, caller), "operation-key-conflict", "the same key for another request");

    const [a, b] = await Promise.all([callTool(tool, first, host, caller), callTool(tool, first, host, caller)]);
    for (const call of [a, b]) expect(expectReleased(call, "concurrent replay").text).toBe(`${ROUND_1}\n`);
    expect(modeled.uses()).toBe(1);

    modeled.hooks.duringSettle = () => modeled.revoke();
    expectHeld(await callTool(tool, first, host, caller), "consent-revoked", "revoked during replay");
    modeled.hooks.duringSettle = undefined;
    expectHeld(await callTool(tool, first, host, caller), "consent-revoked", "a replay after revocation");
    expect(modeled.uses(), "replays spent nothing").toBe(1);

    const uncertain = await ready(provider, { maxUses: 2 });
    const pending = request("read");
    uncertain.modeled.failNextSettle("before-record");
    expectHeld(await callTool(uncertain.tool, pending, uncertain.host, uncertain.caller), "release-unconfirmed", "the outcome was never recorded");
    expectHeld(await callTool(uncertain.tool, pending, uncertain.host, uncertain.caller), "outcome-uncertain-reconcile-first", "a retry of an uncertain outcome");
    expect(uncertain.modeled.counts.snapshots, "no blind re-execution").toBe(1);
    expect(uncertain.modeled.executions).toEqual([]);

    const [x, y] = await Promise.all([
      callTool(uncertain.tool, request("read"), uncertain.host, uncertain.caller),
      callTool(uncertain.tool, request("read"), uncertain.host, uncertain.caller),
    ]);
    expect([x, y].filter((call) => call.raw?.isError !== true), "one fresh use left serves one of two concurrent calls").toHaveLength(1);
    expect(uncertain.modeled.uses()).toBe(2);
  });

  it.each(PROVIDERS)("%s: a replay must carry the closed result of this exact request", async (provider) => {
    const { modeled, host, tool, caller } = await ready(provider, { maxUses: 2 });
    const keyA = request("read");
    const keyB = request("read");
    const a = expectReleased(await callTool(tool, keyA, host, caller), "key A");
    expectReleased(await callTool(tool, keyB, host, caller), "key B");
    const { status: _status, resultDigest: digestA, ...fieldsA } = a.evidence;
    const resultA = { ...fieldsA, text: a.text } as GoalOperationResult;
    expect(goalDigest(resultA), "key A's result is valid on its own").toBe(digestA);

    const forgeries: [string, (replay: { result: GoalOperationResult; resultDigest: string }) => void][] = [
      ["another key's valid result for the same resource", (replay) => { replay.result = resultA; replay.resultDigest = digestA as string; }],
      ["an extra field", (replay) => { replay.result = { ...replay.result, path: "/fixture/other" } as GoalOperationResult; replay.resultDigest = goalDigest(replay.result); }],
      ["a malformed digest field", (replay) => { replay.result = { ...replay.result, currentSha256: "f".repeat(63) }; replay.resultDigest = goalDigest(replay.result); }],
      ["a changed flag that contradicts the digests", (replay) => { replay.result = { ...replay.result, changed: true }; replay.resultDigest = goalDigest(replay.result); }],
      ["a result over the bound", (replay) => { replay.result = { ...replay.result, text: "x".repeat(64 * 1024 + 1) }; replay.resultDigest = goalDigest(replay.result); }],
      ["a digest that does not match", (replay) => { replay.resultDigest = sha256("other"); }],
    ];
    for (const [label, forge] of forgeries) {
      modeled.hooks.tamperReplay = forge;
      expectHeld(await callTool(tool, keyB, host, caller), "replay-invalid", label);
    }
    modeled.hooks.tamperReplay = undefined;
    expect(expectReleased(await callTool(tool, keyB, host, caller), "an honest replay").text).toBe(`${ROUND_1}\n`);
    expect(modeled.uses()).toBe(2);
  });
});

describe("a malformed or throwing authority", () => {
  it.each(PROVIDERS)("%s: yields only safe held reasons and never breaks the open", async (provider) => {
    const leak = `${ROUND_1} Held: fake`;
    const cases: [string, (authority: GoalOperationAuthority) => GoalOperationAuthority, string][] = [
      ["take throws synchronously", (a) => ({ ...a, take: () => { throw new TypeError(leak); } }), "authority-unavailable"],
      ["take rejects", (a) => ({ ...a, take: async () => { throw new Error(leak); } }), "authority-unavailable"],
      ["take returns nothing", (a) => ({ ...a, take: async () => undefined as never }), "authority-response-invalid"],
      ["take returns an unknown status", (a) => ({ ...a, take: async () => ({ status: "approved" }) as never }), "authority-response-invalid"],
      ["take holds with an unsafe reason", (a) => ({ ...a, take: async () => ({ status: "held", reason: leak }) }), "authority-response-invalid"],
      ["settle throws synchronously", (a) => ({ ...a, settle: () => { throw new TypeError(leak); } }), "release-unconfirmed"],
      ["settle withholds with an unsafe reason", (a) => ({ ...a, settle: async () => ({ status: "withheld", reason: leak }) }), "authority-response-invalid"],
      ["settle returns an unknown status", (a) => ({ ...a, settle: async () => ({ status: "ok" }) as never }), "authority-response-invalid"],
      ["settle releases a failed outcome", (a) => ({
        ...a,
        take: async (call) => {
          const take = await a.take(call);
          if (take.status === "granted") take.resource.current.sha256 = "0".repeat(64);
          return take;
        },
        settle: async (ticket, outcome, signal) => { await a.settle(ticket, outcome, signal); return { status: "released" }; },
      }), "approved-resource-invalid"],
      ["a result rebound to another request on its way to release", (a) => ({
        ...a,
        settle: async (ticket, outcome, signal) => {
          if (outcome.status !== "result") return a.settle(ticket, outcome, signal);
          const result = { ...outcome.result, requestDigest: goalDigest(request("read")) };
          return a.settle(ticket, { status: "result", result, resultDigest: goalDigest(result) }, signal);
        },
      }), "result-not-bound"],
    ];
    for (const [label, wrap, reason] of cases) {
      const { host, tool, caller } = await ready(provider, {}, wrap);
      expectHeld(await callTool(tool, request("read"), host, caller), reason, label);
    }
    for (const offer of [() => { throw new TypeError(leak); }, async () => { throw new Error(leak); }, async () => "yes" as never]) {
      const w = world();
      const { started, host } = composed(provider, w, {}, (a) => ({ ...a, offer }));
      expect(goalTools((await openSession(started, host, provider, w)).tools), "no tool, and the open still succeeds").toEqual([]);
    }
  });
});

describe("bounded release regressions", () => {
  it.each(["take", "settle"] as const)("unknown token-shaped %s reason must be mapped to a public code", async (where) => {
    const marker = "synthetic-private-record-12345678";
    const wrap = (a: GoalOperationAuthority): GoalOperationAuthority => where === "take"
      ? { ...a, take: async () => ({ status: "held", reason: marker }) }
      : { ...a, settle: async () => ({ status: "withheld", reason: marker }) };
    const {tool, host, caller} = await ready("codex", {}, wrap);
    const call = await callTool(tool, request("read"), host, caller);
    expect(call.raw?.text).not.toContain(marker);
    expect(JSON.stringify(call.raw?.structuredContent)).not.toContain(marker);
    expectHeld(call, "authority-response-invalid");
  });
  it.each(["baseline", "current"] as const)("a self-consistent substituted %s must not pass the authority release binding", async (side) => {
    const {tool, host, caller, modeled, w} = await ready("codex");
    writeFileSync(w.approved, `${ROUND_2}\n`);
    modeled.hooks.tamper = (resource) => {
      resource[side].bytes = new TextEncoder().encode("synthetic-substituted-snapshot\n");
      resource[side].sha256 = sha256(resource[side].bytes);
    };
    expectHeld(await callTool(tool, request("diff"), host, caller), "result-not-bound");
    expect(modeled.executions).toEqual([]);
  });
  it("the plugin must return the exact outcome digest the authority released", async () => {
    let tamper = true;
    const {tool, host, caller, w, modeled} = await ready("codex", {}, (a) => ({
      ...a,
      settle: async (ticket, outcome, signal) => {
        const release = await a.settle(ticket, outcome, signal);
        if (tamper && outcome.status === "result") {
          outcome.result.text = "synthetic-mutated-after-release";
          outcome.resultDigest = goalDigest(outcome.result);
        }
        return release;
      },
    }));
    const input = request("read");
    const call = await callTool(tool, input, host, caller);
    const returned = call.raw!.structuredContent as Record<string, unknown>;
    const {status, resultDigest, ...fields} = returned;
    expect(status).toBe("released");
    expect(resultDigest, "actual text and fields must still match released digest").toBe(goalDigest({...fields, text:call.raw!.text}));
    expect(call.raw!.text).toBe(`${ROUND_1}\n`);
    writeFileSync(w.approved, `${ROUND_2}\n`);
    expect(expectReleased(await callTool(tool, input, host, caller), "wrapper-mutated replay").text).toBe(`${ROUND_1}\n`);
    tamper = false;
    expect(expectReleased(await callTool(tool, input, host, caller), "honest retry after mutation").text).toBe(`${ROUND_1}\n`);
    expect({ uses: modeled.uses(), snapshots: modeled.counts.snapshots, executions: modeled.executions.length }).toEqual({ uses: 1, snapshots: 1, executions: 1 });
  });
  it("a live session changed after the take refresh must be held before spending a use", async () => {
    const {tool, host, caller, modeled} = await ready("codex");
    modeled.hooks.duringTake = () => {
      const live = host.agents.get(AGENT)!;
      live.persistence.sessionId = OTHER_SESSION;
      live.runtimeInfo.sessionId = OTHER_SESSION;
    };
    expectHeld(await callTool(tool, request("read"), host, caller), "live-session-mismatch");
    expect(modeled.uses()).toBe(0);
    expect(modeled.counts.snapshots).toBe(0);
  });
  it.each(["fresh", "replay"] as const)("a live caller changed during %s settle must not receive results", async (mode) => {
    const {tool, host, caller, modeled} = await ready("codex");
    const input=request("read");
    if(mode === "replay") expectReleased(await callTool(tool,input,host,caller), "first call before change");
    modeled.hooks.duringSettle=()=> {
      const live=host.agents.get(AGENT)!;
      live.workspaceId=OTHER_WORKSPACE;
      live.persistence.sessionId=OTHER_SESSION;
      live.runtimeInfo.sessionId=OTHER_SESSION;
    };
    expectHeld(await callTool(tool,input,host,caller), "live-session-mismatch");
  });
});

describe("value-bound authority records and async fences", () => {
  it.each(PROVIDERS)("%s: request and approval aliases never substitute the approved caller or operation", async (provider) => {
    const { w, tool, host, caller, modeled } = await ready(provider, {}, (a) => ({
      ...a,
      take: async (call) => {
        const result = await a.take(call);
        Object.assign(call.request, { operation: "diff", resourceId: "unapproved", operationKey: "op-key-substitute" });
        return result;
      },
    }));
    const approval = consentFor(provider, w);
    modeled.approve(approval);
    Object.assign(approval.caller, { agentId: OTHER_AGENT, generation: 2, cwd: w.other });
    Object.assign(approval.resources.review!, { relativePath: "src/secret.txt" });
    const input = request("read");
    const first = expectReleased(await callTool(tool, input, host, caller), "pinned request and consent");
    expect(first.text).toBe(`${ROUND_1}\n`);
    expect(first.evidence.requestDigest).toBe(goalDigest(input));
    expect(expectReleased(await callTool(tool, input, host, caller), "same immutable request retry").text).toBe(first.text);
    expect(modeled.uses()).toBe(1);
    expect(modeled.counts.snapshots).toBe(1);
  });

  it.each(PROVIDERS)("%s: a mutated settlement reference or replay never alters the protected record", async (provider) => {
    let inject = true;
    const { w, tool, host, caller, modeled } = await ready(provider, {}, (a) => ({
      ...a,
      settle: async (ticket, outcome, signal) => {
        const pending = a.settle(ticket, outcome, signal);
        if (inject && outcome.status === "result") {
          outcome.result.text = "synthetic-changed-during-settle";
          outcome.resultDigest = goalDigest(outcome.result);
        }
        return pending;
      },
    }));
    const input = request("read");
    expect(expectReleased(await callTool(tool, input, host, caller), "detached in-flight settlement").text).toBe(`${ROUND_1}\n`);
    inject = false;
    // The diagnostics are intentionally mutable but must not alias authoritative state.
    const diagnostic = modeled.settled[0]!;
    expect(diagnostic.status).toBe("result");
    if (diagnostic.status !== "result") throw new Error("expected result fixture");
    diagnostic.result.text = "synthetic-diagnostic-alias";
    modeled.hooks.tamperReplay = (replay) => {
      replay.result.text = "synthetic-self-consistent-forgery";
      replay.resultDigest = goalDigest(replay.result);
    };
    expectHeld(await callTool(tool, input, host, caller), "replay-mismatch");
    modeled.hooks.tamperReplay = undefined;
    writeFileSync(w.approved, `${ROUND_2}\n`);
    expect(expectReleased(await callTool(tool, input, host, caller), "honest replay of original record").text).toBe(`${ROUND_1}\n`);
    expect({ uses: modeled.uses(), snapshots: modeled.counts.snapshots, executions: modeled.executions.length }).toEqual({ uses: 1, snapshots: 1, executions: 1 });
  });

  it.each(PROVIDERS)("%s: every late identity field, including the modeled generation, fences spend and release", async (provider) => {
    const changes: [string, (live: Snapshot) => void][] = [
      ["identity", (live) => { live.id = OTHER_AGENT; }],
      ["workspace", (live) => { live.workspaceId = OTHER_WORKSPACE; }],
      ["provider", (live) => { live.provider = "another-provider"; }],
      ["cwd", (live) => { live.cwd = "/fixture/other"; }],
      ["parent", (live) => { live.parentAgentId = OTHER_AGENT; }],
      ["persisted session", (live) => { live.persistence.sessionId = OTHER_SESSION; }],
      ["runtime session", (live) => { live.runtimeInfo.sessionId = OTHER_SESSION; }],
      ["generation", (live) => { live.modeledGeneration += 1; }],
      ["archive", (live) => { live.status = "closed"; }],
    ];
    for (const [label, change] of changes) {
      for (const stage of ["duringTake", "duringSettle", "afterRelease"] as const) {
        const { tool, host, caller, modeled } = await ready(provider);
        modeled.hooks[stage] = async () => { await Promise.resolve(); change(host.agents.get(AGENT)!); };
        expectHeld(await callTool(tool, request("read"), host, caller), "live-session-mismatch", `${label} at ${stage}`);
        if (stage === "duringTake") {
          expect(modeled.uses(), label).toBe(0);
          expect(modeled.counts.snapshots, label).toBe(0);
        }
      }
    }
    const { tool, host, caller, modeled } = await ready(provider);
    const invocation = invocationFor();
    modeled.hooks.duringTake = () => { Object.assign(invocation, { generation: 2 }); };
    expectHeld(await callTool(tool, request("read"), host, caller, { invocation }), "live-session-mismatch", "changed invocation reference");
    expect(modeled.uses()).toBe(0);
    expect(modeled.counts.snapshots).toBe(0);
  });

  it.each(PROVIDERS)("%s: stop, denial, cancellation and grant validity remain checked after awaits", async (provider) => {
    for (const stage of ["duringTake", "duringSettle", "afterRelease"] as const) {
      for (const reason of ["stopped", "explicitly-denied", "cancelled", "consent-revoked", "consent-replaced", "consent-expired"] as const) {
        const { w, tool, host, caller, modeled, clock } = await ready(provider);
        const controller = new AbortController();
        modeled.hooks[stage] = async () => {
          await Promise.resolve();
          if (reason === "stopped") modeled.stop();
          if (reason === "explicitly-denied") modeled.deny("review");
          if (reason === "cancelled") controller.abort();
          if (reason === "consent-revoked") modeled.revoke();
          if (reason === "consent-replaced") modeled.approve(consentFor(provider, w));
          if (reason === "consent-expired") clock.now = Date.parse(EXPIRES);
        };
        expectHeld(await callTool(tool, request("read"), host, caller, { controller }), reason, `${reason} at ${stage}`);
        if (stage === "duringTake") {
          expect(modeled.uses(), reason).toBe(0);
          expect(modeled.counts.snapshots, reason).toBe(0);
        }
      }
    }
  });
});

describe("closed public reason contract", () => {
  const codes = [
    "authority-response-invalid", "approved-resource-invalid", "unsupported-content", "result-too-large",
    "replay-invalid", "cancelled", "authority-unavailable", "release-unconfirmed", "goal-operation-failed",
    "path-not-confined", "worktree-changed", "target-not-a-plain-file", "target-too-large", "target-changed",
    "stopped", "no-active-consent", "consent-replaced", "consent-revoked", "consent-expired",
    "caller-not-authenticated", "invocation-reused", "caller-not-approved", "stale-session",
    "caller-placement-mismatch", "ambiguous-or-substituted-parent", "live-session-mismatch",
    "resource-not-approved", "explicitly-denied", "operation-key-conflict", "outcome-uncertain-reconcile-first",
    "previous-attempt-failed", "previous-attempt-withheld", "budget-exhausted", "unknown-ticket",
    "replay-mismatch", "result-not-bound",
  ];
  it.each(["take", "settle"] as const)("%s preserves fixed codes and rejects unknown strings and prefixes", async (where) => {
    let code = "";
    const { tool, host, caller } = await ready("codex", { maxUses: 64 }, (a) => where === "take"
      ? { ...a, take: async () => ({ status: "held", reason: code }) }
      : { ...a, settle: async () => ({ status: "withheld", reason: code }) });
    for (const known of codes) {
      code = known;
      const call = await callTool(tool, request("read"), host, caller);
      expectHeld(call, known);
      expect(call.raw?.text).toBe(`Held: ${known}. No file content was returned.`);
    }
    for (const unknown of ["previous-attempt-private-marker", "cancelled-private-marker", "synthetic-private-record", "PRIVATE_MARKER /fixture/path"]) {
      code = unknown;
      const call = await callTool(tool, request("read"), host, caller);
      expectHeld(call, "authority-response-invalid");
      expect(call.raw?.text).not.toContain(unknown);
      expect(JSON.stringify(call.raw?.structuredContent)).not.toContain(unknown);
    }
  });
});

describe("immutable operation intent", () => {
  it.each(PROVIDERS)("%s: a parsed request alias cannot change the operation after take", async (provider) => {
    const input = request("read");
    const expected = { ...input };
    let mutate = true;
    const { tool, host, caller, modeled } = await ready(provider, {}, (a) => ({
      ...a,
      take: async (call) => {
        const taken = await a.take(call);
        if (mutate) Object.assign(input, { operation: "diff", resourceId: "other", operationKey: "changed-key" });
        return taken;
      },
    }));
    const raw = await tool.execute(input, toolContext(host, caller, new AbortController().signal, invocationFor()));
    const result = expectReleased({ stage: "returned", raw, host: raw }, "detached parsed request");
    expect(result.text).toBe(`${ROUND_1}\n`);
    expect(result.evidence.requestDigest).toBe(goalDigest(expected));
    mutate = false;
    expect(expectReleased(await callTool(tool, expected, host, caller), "honest retry of original intent").text).toBe(result.text);
    expect(modeled.uses()).toBe(1);
  });

  it.each(PROVIDERS)("%s: release binds result semantics to the full request and snapshots", async (provider) => {
    for (const field of ["operation", "resourceId", "changed"] as const) {
      const { tool, host, caller, modeled } = await ready(provider, {}, (a) => ({
        ...a,
        settle: async (ticket, outcome, signal) => {
          if (outcome.status === "result") {
            Object.assign(outcome.result, { [field]: field === "operation" ? "diff" : field === "resourceId" ? "other" : true });
            outcome.resultDigest = goalDigest(outcome.result);
          }
          return a.settle(ticket, outcome, signal);
        },
      }));
      expectHeld(await callTool(tool, request("read"), host, caller), "result-not-bound", field);
      expect(modeled.executions).toEqual([]);
    }
  });
});

describe("modeled atomic fence", () => {
  it.each(["spend", "release"] as const)("a generation change after the awaited refresh fences actual %s", async (stage) => {
    const { tool, host, caller, modeled } = await ready("codex");
    const change = () => { host.agents.get(AGENT)!.modeledGeneration += 1; };
    if (stage === "spend") {
      let reads = 0;
      host.state.afterRefresh = () => { if (++reads === 2) change(); };
    } else {
      modeled.hooks.afterRelease = () => { host.state.afterRefresh = change; };
    }
    expectHeld(await callTool(tool, request("read"), host, caller), "live-session-mismatch");
    if (stage === "spend") {
      expect(modeled.uses()).toBe(0);
      expect(modeled.counts.snapshots).toBe(0);
    }
    expect(modeled.counts.fences).toBeGreaterThan(0);
  });
});

describe("modeled fence capability", () => {
  it("a valid modeled invocation without its protected caller reader spends nothing", async () => {
    const { tool, host, caller, modeled } = await ready("codex");
    const context = toolContext(host, caller, new AbortController().signal, invocationFor());
    delete (context as unknown as Record<string, unknown>)[MODELED_CALLER_FENCE_FIELD];
    const raw = await tool.execute(request("read"), context);
    expectHeld({ stage: "returned", raw, host: raw }, "caller-not-authenticated");
    expect({ uses: modeled.uses(), snapshots: modeled.counts.snapshots, fences: modeled.counts.fences }).toEqual({ uses: 0, snapshots: 0, fences: 0 });
  });
});

describe("terminal attempt retry codes", () => {
  it("failed and withheld attempts have only their two exact public retry refusals", async () => {
    const failed = await ready("codex");
    const first = request("read");
    failed.modeled.hooks.tamper = (resource) => { resource.current.sha256 = "0".repeat(64); };
    expectHeld(await callTool(failed.tool, first, failed.host, failed.caller), "approved-resource-invalid");
    failed.modeled.hooks.tamper = undefined;
    expectHeld(await callTool(failed.tool, first, failed.host, failed.caller), "previous-attempt-failed");

    const withheld = await ready("codex");
    const second = request("read");
    const controller = new AbortController();
    withheld.modeled.hooks.duringSettle = () => { controller.abort(); };
    expectHeld(await callTool(withheld.tool, second, withheld.host, withheld.caller, { controller }), "cancelled");
    withheld.modeled.hooks.duringSettle = undefined;
    expectHeld(await callTool(withheld.tool, second, withheld.host, withheld.caller), "previous-attempt-withheld");
    expect(failed.modeled.uses()).toBe(1);
    expect(withheld.modeled.uses()).toBe(1);
  });
});


/** Observe actual content-reader/allocation calls in this disposable process, not fixture counters. */
function snapshotIO() {
  const read = vi.spyOn(fs, "readSync");
  const readFile = vi.spyOn(fs, "readFileSync");
  const open = vi.spyOn(fs, "openSync");
  const resolveRoot = vi.spyOn(fs, "realpathSync");
  const alloc = vi.spyOn(Buffer, "alloc");
  syncBuiltinESMExports();
  return {
    read, readFile, open, alloc, resolveRoot,
    expectNoContent() {
      expect(read.mock.calls, "no descriptor content read").toEqual([]);
      expect(readFile.mock.calls, "no unbounded content reader").toEqual([]);
      expect(alloc.mock.calls, "no snapshot allocation").toEqual([]);
    },
    restore() { read.mockRestore(); readFile.mockRestore(); open.mockRestore(); alloc.mockRestore(); resolveRoot.mockRestore(); syncBuiltinESMExports(); },
  };
}

function modelCall(w: World, resourceId = "review") {
  const host = fakeHost("codex", w);
  return { context: toolContext(host, hookAgent("codex", w), new AbortController().signal, invocationFor()),
    request: { ...request("read", resourceId), version: 2 as const } };
}

function expectApprovalRefused(modeled: ReturnType<typeof modeledAuthority>, next: Consent, reason: string) {
  let thrown: unknown;
  try { modeled.approve(next); } catch (error) { thrown = error; }
  expect(thrown, "approval must refuse, rather than accept an unsafe baseline").toBeInstanceOf(Error);
  expect((thrown as Error).message, "only a fixed data-free reason leaves approval").toBe(reason);
  for (const marker of MARKERS) expect(String(thrown)).not.toContain(marker);
  expect(String(thrown)).not.toContain(next.resources.review?.root ?? "/fixture/private");
}

describe("modeled snapshot confinement at approval and use", () => {
  it("a linked ancestor of the configured root is refused before baseline content access", () => {
    const w = world(), modeled = modeledAuthority({ now: () => START }), next = consentFor("codex", w);
    const alias = join(w.root, "root-alias");
    symlinkSync(w.root, alias);
    const root = join(alias, "other-workspace");
    const io = snapshotIO();
    try {
      expectApprovalRefused(modeled, { ...next, resources: { review: { ...next.resources.review!, root } } }, "path-not-confined");
      expect(io.open.mock.calls).toEqual([]);
      io.expectNoContent();
    } finally { io.restore(); }
  });

  it("a substituted root ancestor is refused even when the approved root inode survives", async () => {
    const w = world(), modeled = modeledAuthority({ now: () => START }), next = consentFor("codex", w);
    const root = join(w.worktree, "nested-root");
    mkdirSync(join(root, "src"), { recursive: true });
    writeFileSync(join(root, "src", "review.txt"), `${ROUND_1}\n`);
    modeled.approve({ ...next, resources: { review: { ...next.resources.review!, root } } });
    const original = statSync(root);
    renameSync(w.worktree, `${w.worktree}-moved`);
    symlinkSync(`${w.worktree}-moved`, w.worktree);
    expect({ ino: statSync(root).ino, dev: statSync(root).dev }).toEqual({ ino: original.ino, dev: original.dev });
    const io = snapshotIO();
    try {
      expect(await modeled.authority.take(modelCall(w))).toEqual({ status: "held", reason: "path-not-confined" });
      expect(io.open.mock.calls).toEqual([]);
      io.expectNoContent();
    } finally { io.restore(); }
  });

  it.each(["../other-workspace/src/review.txt", "src/../../other-workspace/src/review.txt", "/src/review.txt", "src//review.txt", "./src/review.txt", "src/./review.txt", "src/review.txt/", "", "src\\review.txt", "C:review.txt", "src/ review.txt", "src/review.txt\u0000", "src/review.txt\n"])(
    "refuses malformed approval path %j before opening or reading content", async (relativePath) => {
      const w = world(), modeled = modeledAuthority({ now: () => START });
      const next = consentFor("codex", w);
      const io = snapshotIO();
      try {
        expectApprovalRefused(modeled, { ...next, resources: { review: { ...next.resources.review!, relativePath } } }, "path-not-confined");
        expect(io.open.mock.calls, "malformed path must fail before any target open").toEqual([]);
        expect(io.resolveRoot.mock.calls, "malformed path must fail before filesystem resolution").toEqual([]);
        io.expectNoContent();
        expect(await modeled.authority.take(modelCall(w))).toEqual({ status: "held", reason: "no-active-consent" });
        expect({ uses: modeled.uses(), snapshots: modeled.counts.snapshots }).toEqual({ uses: 0, snapshots: 0 });
      } finally { io.restore(); }
    },
  );

  it.each([0, -1, 1.5, NaN, Infinity, Number.MAX_SAFE_INTEGER + 1, 64 * 1024 + 1])(
    "refuses invalid configured bound %s before target open or allocation", (maxBytes) => {
      const w = world(), modeled = modeledAuthority({ now: () => START });
      const io = snapshotIO();
      try {
        expectApprovalRefused(modeled, consentFor("codex", w, { maxBytes }), "approved-resource-invalid");
        expect(io.open.mock.calls).toEqual([]);
        io.expectNoContent();
      } finally { io.restore(); }
    },
  );

  it.each([
    ["symlink target", (w: World) => { unlinkSync(w.approved); symlinkSync(w.unrelated, w.approved); }, "target-not-a-plain-file"],
    ["hard-linked target", (w: World) => { unlinkSync(w.approved); linkSync(w.unrelated, w.approved); }, "target-not-a-plain-file"],
    ["non-regular target", (w: World) => { unlinkSync(w.approved); mkdirSync(w.approved); }, "target-not-a-plain-file"],
    ["symlink parent", (w: World) => { renameSync(join(w.worktree, "src"), join(w.worktree, "src-moved")); symlinkSync(join(w.other, "src"), join(w.worktree, "src")); }, "path-not-confined"],
    ["symlink root", (w: World) => { renameSync(w.worktree, `${w.worktree}-moved`); symlinkSync(w.other, w.worktree); }, "path-not-confined"],
    ["non-directory root", (w: World) => { rmSync(w.worktree, { recursive: true }); writeFileSync(w.worktree, UNAPPROVED); }, "path-not-confined"],
    ["oversized target", (w: World) => { writeFileSync(w.approved, UNAPPROVED.repeat(200)); }, "target-too-large"],
  ] as const)("refuses %s at approval without a baseline content read", (_label, change, reason) => {
    const w = world(), modeled = modeledAuthority({ now: () => START });
    change(w);
    const io = snapshotIO();
    try {
      expectApprovalRefused(modeled, consentFor("codex", w), reason);
      io.expectNoContent();
      expect(modeled.operations()).toEqual([]);
      expect(modeled.uses()).toBe(0);
    } finally { io.restore(); }
  });

  it("refuses relative or non-canonical roots before opening content", () => {
    const w = world(), next = consentFor("codex", w), modeled = modeledAuthority({ now: () => START });
    for (const root of ["relative-root", `${w.worktree}/../worktree`, `${w.worktree}//`]) {
      const io = snapshotIO();
      try {
        expectApprovalRefused(modeled, { ...next, resources: { review: { ...next.resources.review!, root } } }, "path-not-confined");
        expect(io.open.mock.calls).toEqual([]);
        expect(io.resolveRoot.mock.calls, "malformed root must fail before filesystem resolution").toEqual([]);
        io.expectNoContent();
      } finally { io.restore(); }
    }
  });

  it("a refused multi-resource replacement preserves the exact earlier grant and budget", async () => {
    const w = world(), modeled = modeledAuthority({ now: () => START });
    modeled.approve(consentFor("codex", w));
    writeFileSync(w.approved, `${ROUND_2}\n`);
    const next = consentFor("codex", w, { id: "replacement", maxUses: 99 });
    const io = snapshotIO();
    try {
      expectApprovalRefused(modeled, { ...next, resources: {
        review: next.resources.review!,
        other: { ...next.resources.review!, relativePath: "../other-workspace/src/review.txt" },
      } }, "path-not-confined");
      expect(io.open.mock.calls.map(([path]) => path), "only the valid first resource was opened").toEqual([w.approved]);
      expect(io.readFile.mock.calls).toEqual([]);
    } finally { io.restore(); }
    const taken = await modeled.authority.take(modelCall(w));
    expect(taken.status).toBe("granted");
    if (taken.status !== "granted") throw new Error("expected the original grant");
    expect(Buffer.from(taken.resource.baseline.bytes).toString()).toBe(`${ROUND_1}\n`);
    expect(Buffer.from(taken.resource.current.bytes).toString()).toBe(`${ROUND_2}\n`);
    expect(modeled.uses()).toBe(1);
    expect(await modeled.authority.take(modelCall(w))).toMatchObject({ status: "granted" });
    expect(await modeled.authority.take(modelCall(w))).toEqual({ status: "held", reason: "budget-exhausted" });
  });

  it("valid nested paths use the same bounded reader for approval/current and preserve approved-file changes", async () => {
    const w = world(), modeled = modeledAuthority({ now: () => START });
    const first = `${ROUND_1}\n`, second = `${ROUND_2}\n`;
    const io = snapshotIO();
    try {
      modeled.approve(consentFor("codex", w, { maxBytes: Buffer.byteLength(first) }));
      expect(io.read.mock.calls.length, "positive control: descriptor reader is observed at approval").toBeGreaterThan(0);
      expect(io.readFile.mock.calls).toEqual([]);
      const reads = io.read.mock.calls.length;
      writeFileSync(w.approved, second);
      const taken = await modeled.authority.take(modelCall(w));
      expect(taken.status).toBe("granted");
      if (taken.status !== "granted") throw new Error("expected a valid snapshot");
      expect(Buffer.from(taken.resource.baseline.bytes).toString()).toBe(first);
      expect(Buffer.from(taken.resource.current.bytes).toString()).toBe(second);
      expect(taken.resource.baseline.sha256).toBe(sha256(first));
      expect(taken.resource.current.sha256).toBe(sha256(second));
      expect(io.read.mock.calls.length).toBeGreaterThan(reads);
      expect(io.alloc.mock.calls.map(([size]) => size)).toEqual([Buffer.byteLength(first), Buffer.byteLength(second)]);
      for (const [, flags] of io.open.mock.calls) {
        expect(Number(flags) & fs.constants.O_NOFOLLOW).toBe(fs.constants.O_NOFOLLOW);
        expect(Number(flags) & fs.constants.O_NONBLOCK).toBe(fs.constants.O_NONBLOCK);
      }
    } finally { io.restore(); }
  });

  it("a current oversized file is actually refused before content read or allocation", async () => {
    const w = world(), modeled = modeledAuthority({ now: () => START });
    modeled.approve(consentFor("codex", w, { maxBytes: Buffer.byteLength(`${ROUND_1}\n`) }));
    writeFileSync(w.approved, UNRELATED.repeat(200));
    const io = snapshotIO();
    try {
      expect(await modeled.authority.take(modelCall(w))).toEqual({ status: "held", reason: "target-too-large" });
      io.expectNoContent();
      expect(modeled.operations()).toEqual([{ state: "failed", resourceId: "review", reason: "target-too-large" }]);
      expect({ uses: modeled.uses(), snapshots: modeled.counts.snapshots, executions: modeled.executions }).toEqual({ uses: 0, snapshots: 1, executions: [] });
    } finally { io.restore(); }
  });

  it("an empty file works with the smallest valid positive bound", async () => {
    const w = world(), modeled = modeledAuthority({ now: () => START });
    writeFileSync(w.approved, "");
    modeled.approve(consentFor("codex", w, { maxBytes: 1 }));
    const taken = await modeled.authority.take(modelCall(w));
    expect(taken.status).toBe("granted");
    if (taken.status !== "granted") throw new Error("expected the empty snapshot");
    expect([...taken.resource.baseline.bytes]).toEqual([]);
    expect([...taken.resource.current.bytes]).toEqual([]);
    expect(taken.resource.current.sha256).toBe(sha256(""));
  });

  it.each(["approval", "use"])("an early EOF at %s refuses a partial snapshot", async (phase) => {
    const w = world(), modeled = modeledAuthority({ now: () => START });
    if (phase === "use") modeled.approve(consentFor("codex", w));
    const io = snapshotIO();
    io.read.mockReturnValue(0);
    try {
      if (phase === "approval") expectApprovalRefused(modeled, consentFor("codex", w), "target-changed");
      else expect(await modeled.authority.take(modelCall(w))).toEqual({ status: "held", reason: "target-changed" });
      expect(io.read.mock.calls.length, "the deterministic short read was exercised").toBeGreaterThan(0);
      expect(io.readFile.mock.calls).toEqual([]);
      expect(modeled.executions).toEqual([]);
    } finally { io.restore(); }
  });

  it.each(["target", "directory"])("a deterministic changed %s metadata observation is refused before content read", async (changed) => {
    const w = world(), modeled = modeledAuthority({ now: () => START });
    modeled.approve(consentFor("codex", w));
    const original = fs.lstatSync.bind(fs);
    let rootReads = 0;
    vi.spyOn(fs, "lstatSync").mockImplementation(((path: string) => {
      const info = original(path);
      const mismatch = changed === "target" ? path === w.approved : path === w.worktree && ++rootReads === 2;
      return mismatch ? Object.assign(Object.create(info), { ino: info.ino + 1 }) : info;
    }) as typeof fs.lstatSync);
    syncBuiltinESMExports();
    const io = snapshotIO();
    try {
      expect(await modeled.authority.take(modelCall(w))).toEqual({ status: "held", reason: "target-changed" });
      io.expectNoContent();
      expect(modeled.executions).toEqual([]);
    } finally { io.restore(); }
  });

  it("absent consent, an unknown ticket and a mismatched resource ID refuse without file access", async () => {
    const w = world(), modeled = modeledAuthority({ now: () => START });
    const failed = { status: "failed" as const, reason: "cancelled" };
    let io = snapshotIO();
    try {
      expect(await modeled.authority.take(modelCall(w))).toEqual({ status: "held", reason: "no-active-consent" });
      expect(await modeled.authority.settle("unknown-ticket", failed, new AbortController().signal)).toEqual({ status: "withheld", reason: "unknown-ticket" });
      expect(io.open.mock.calls).toEqual([]);
      io.expectNoContent();
    } finally { io.restore(); }
    modeled.approve(consentFor("codex", w));
    io = snapshotIO();
    try {
      expect(await modeled.authority.take(modelCall(w, "other-resource"))).toEqual({ status: "held", reason: "resource-not-approved" });
      expect(io.open.mock.calls).toEqual([]);
      io.expectNoContent();
      expect({ uses: modeled.uses(), snapshots: modeled.counts.snapshots, operations: modeled.operations() }).toEqual({ uses: 0, snapshots: 0, operations: [] });
    } finally { io.restore(); }
  });
});


describe("pre-admission budget", () => {
  it.each(PROVIDERS)("%s: snapshot refusal preserves the sole use, failed key and a fresh valid admission", async (provider) => {
    const { w, modeled, tool, host, caller } = await ready(provider, { maxUses: 1, maxBytes: Buffer.byteLength(`${ROUND_1}\n`) });
    writeFileSync(w.approved, UNRELATED.repeat(200));
    const failed = request("read");
    let io = snapshotIO();
    try {
      expectHeld(await callTool(tool, failed, host, caller), "target-too-large");
      expect(modeled.uses(), "a refused snapshot cannot consume the only approved use").toBe(0);
      io.expectNoContent();
      expect(modeled.operations()).toEqual([{ state: "failed", resourceId: "review", reason: "target-too-large" }]);
    } finally { io.restore(); }
    writeFileSync(w.approved, `${ROUND_1}\n`);
    io = snapshotIO();
    try {
      expectHeld(await callTool(tool, failed, host, caller), "previous-attempt-failed");
      expectHeld(await callTool(tool, { ...failed, operation: "diff" }, host, caller), "operation-key-conflict");
      expect(io.open.mock.calls).toEqual([]);
      io.expectNoContent();
      expect({ uses: modeled.uses(), attemptedSnapshots: modeled.counts.snapshots, releases: modeled.executions }).toEqual({ uses: 0, attemptedSnapshots: 1, releases: [] });
    } finally { io.restore(); }
    const fresh = request("read");
    const released = expectReleased(await callTool(tool, fresh, host, caller), "the sole use remains available");
    expect(released.text).toBe(`${ROUND_1}\n`);
    writeFileSync(w.approved, UNRELATED.repeat(200));
    io = snapshotIO();
    try {
      expect(expectReleased(await callTool(tool, fresh, host, caller), "replay needs no second use or file read")).toEqual(released);
      expectHeld(await callTool(tool, request("read"), host, caller), "budget-exhausted");
      expect(io.open.mock.calls).toEqual([]);
      io.expectNoContent();
    } finally { io.restore(); }
    expect({ uses: modeled.uses(), attemptedSnapshots: modeled.counts.snapshots, releases: modeled.executions.length }).toEqual({ uses: 1, attemptedSnapshots: 2, releases: 1 });
  });
});


/** Finish a real descriptor read, then synchronously inject one deterministic boundary event. */
function atCompleteSnapshot(action: () => void) {
  const original = fs.readSync;
  const io = snapshotIO();
  let completed = false;
  io.read.mockImplementation(((...args: unknown[]) => {
    const length: number = Reflect.apply(original, fs, args);
    if (!completed && Number(args[2]) + length === (args[1] as Uint8Array).byteLength) {
      completed = true;
      action();
    }
    return length;
  }) as typeof fs.readSync);
  return { ...io, completed: () => completed };
}

describe("snapshot admission boundary", () => {
  it("records intent and key ownership before IO, with zero debits throughout snapshot reads", async () => {
    const { w, modeled, tool, host, caller } = await ready("codex", { maxUses: 1 });
    const observations: { point: string; uses: number; states: string[]; attempts: number }[] = [];
    const observe = (point: string) => observations.push({ point, uses: modeled.uses(), states: modeled.operations().map((op) => op.state), attempts: modeled.counts.snapshots });
    const original = fs.openSync;
    const io = atCompleteSnapshot(() => observe("snapshot-complete"));
    io.open.mockImplementation(((...args: unknown[]) => { observe("open"); return Reflect.apply(original, fs, args); }) as typeof fs.openSync);
    modeled.hooks.afterTake = () => { observe("granted"); };
    try {
      expect(expectReleased(await callTool(tool, request("read"), host, caller), "bounded admission").text).toBe(`${ROUND_1}\n`);
      expect(io.completed()).toBe(true);
      expect(observations).toEqual([
        { point: "open", uses: 0, states: ["taken"], attempts: 1 },
        { point: "snapshot-complete", uses: 0, states: ["taken"], attempts: 1 },
        { point: "granted", uses: 1, states: ["taken"], attempts: 1 },
      ]);
      expect(io.open.mock.calls.map(([path]) => path)).toEqual([w.approved]);
      expect(modeled.executions).toHaveLength(1);
    } finally { io.restore(); }
  });

  it("no async gap separates snapshot verification and spend; a later denial never refunds admission", async () => {
    const { modeled, tool, host, caller } = await ready("codex", { maxUses: 1 });
    let microtaskUses = -1;
    const io = atCompleteSnapshot(() => queueMicrotask(() => { microtaskUses = modeled.uses(); modeled.deny("review"); }));
    try {
      expectHeld(await callTool(tool, request("read"), host, caller), "explicitly-denied");
      expect(io.completed()).toBe(true);
      expect(microtaskUses, "snapshot-to-spend section must finish before the queued event").toBe(1);
      expect({ uses: modeled.uses(), attempts: modeled.counts.snapshots, releases: modeled.executions.length }).toEqual({ uses: 1, attempts: 1, releases: 0 });
    } finally { io.restore(); }
  });

  it.each(["link", "identity", "oversized", "incomplete"])("%s snapshot refusal records failure without a debit or same-key retry", async (failure) => {
    const { w, modeled, tool, host, caller } = await ready("codex", { maxUses: 1 });
    const key = request("read");
    const reason = failure === "link" ? "target-not-a-plain-file" : failure === "oversized" ? "target-too-large" : "target-changed";
    let restoreTarget = () => {};
    if (failure === "link") { unlinkSync(w.approved); symlinkSync(w.unrelated, w.approved); restoreTarget = () => { unlinkSync(w.approved); writeFileSync(w.approved, `${ROUND_1}\n`); }; }
    if (failure === "oversized") { writeFileSync(w.approved, UNRELATED.repeat(200)); restoreTarget = () => { writeFileSync(w.approved, `${ROUND_1}\n`); }; }
    if (failure === "identity") {
      const original = fs.lstatSync.bind(fs);
      const mismatch = vi.spyOn(fs, "lstatSync").mockImplementation(((path: string) => {
        const info = original(path); return path === w.approved ? Object.assign(Object.create(info), { ino: info.ino + 1 }) : info;
      }) as typeof fs.lstatSync);
      syncBuiltinESMExports();
      restoreTarget = () => { mismatch.mockRestore(); syncBuiltinESMExports(); };
    }
    const io = snapshotIO();
    if (failure === "incomplete") io.read.mockReturnValue(0);
    try {
      expectHeld(await callTool(tool, key, host, caller), reason);
      expect(modeled.uses()).toBe(0);
      expect(modeled.operations()).toEqual([{ state: "failed", resourceId: "review", reason }]);
      const opened = io.open.mock.calls.length, reads = io.read.mock.calls.length;
      expectHeld(await callTool(tool, key, host, caller), "previous-attempt-failed");
      expect(io.open.mock.calls).toHaveLength(opened);
      expect(io.read.mock.calls).toHaveLength(reads);
      expect({ uses: modeled.uses(), attempts: modeled.counts.snapshots, releases: modeled.executions.length }).toEqual({ uses: 0, attempts: 1, releases: 0 });
    } finally { io.restore(); restoreTarget(); }
    expect(expectReleased(await callTool(tool, request("read"), host, caller), "bounded admission").text).toBe(`${ROUND_1}\n`);
    expect({ uses: modeled.uses(), attempts: modeled.counts.snapshots, releases: modeled.executions.length }).toEqual({ uses: 1, attempts: 2, releases: 1 });
  });

  it.each(["caller", "context", "revoke", "replace", "expiry", "cancel", "denial", "stop"])("late %s invalidation after valid bytes refuses admission without charging", async (change) => {
    const { w, modeled, tool, host, caller, clock } = await ready("codex", { maxUses: 1 });
    const controller = new AbortController();
    const expected: Record<string, string> = { caller: "live-session-mismatch", context: "live-session-mismatch", revoke: "consent-revoked", replace: "consent-replaced", expiry: "consent-expired", cancel: "cancelled", denial: "explicitly-denied", stop: "stopped" };
    let grants = 0;
    modeled.hooks.afterTake = () => { grants += 1; };
    const io = atCompleteSnapshot(() => {
      if (change === "caller") host.agents.get(AGENT)!.modeledGeneration += 1;
      if (change === "context") caller.cwd = w.other;
      if (change === "revoke") modeled.revoke();
      if (change === "replace") modeled.approve(consentFor("codex", w, { id: "replacement", maxUses: 1 }));
      if (change === "expiry") clock.now = Date.parse(EXPIRES);
      if (change === "cancel") controller.abort();
      if (change === "denial") modeled.deny("review");
      if (change === "stop") modeled.stop();
    });
    try {
      expectHeld(await callTool(tool, request("read"), host, caller, { controller }), expected[change]!);
      expect(io.completed(), "the invalidation ran only after a complete real read").toBe(true);
      expect(modeled.uses()).toBe(0);
      expect(grants, "no ticket was granted").toBe(0);
      expect(modeled.settled, "no admitted outcome reached settlement").toEqual([]);
      expect(modeled.operations()).toEqual([{ state: "failed", resourceId: "review", reason: expected[change] }]);
      expect(modeled.executions).toEqual([]);
    } finally { io.restore(); }
  });

  it.each(PROVIDERS)("%s: exactly 65536 bytes can be verified, charged once and released intact", async (provider) => {
    const { w, modeled, tool, host, caller } = await ready(provider, { maxUses: 1, maxBytes: 65_536 });
    const text = "x".repeat(65_536);
    writeFileSync(w.approved, text);
    const result = expectReleased(await callTool(tool, request("read"), host, caller), "bounded admission");
    expect(Buffer.byteLength(result.text)).toBe(65_536);
    expect(result.text).toBe(text);
    expect(result.evidence.currentSha256).toBe(sha256(text));
    expect({ uses: modeled.uses(), attempts: modeled.counts.snapshots, releases: modeled.executions.length }).toEqual({ uses: 1, attempts: 1, releases: 1 });
  });

  it.each(PROVIDERS)("%s: two competing fresh calls share only one admission and one snapshot", async (provider) => {
    const { w, modeled, tool, host, caller } = await ready(provider, { maxUses: 1 });
    const io = snapshotIO();
    try {
      const results = await Promise.all([callTool(tool, request("read"), host, caller), callTool(tool, request("read"), host, caller)]);
      const released = results.filter((call) => !call.raw?.isError), held = results.filter((call) => call.raw?.isError);
      expect(released).toHaveLength(1);expect(held).toHaveLength(1);
      expect(expectReleased(released[0]!, "the admitted contender").text).toBe(`${ROUND_1}\n`);
      expectHeld(held[0]!, "budget-exhausted");
      expect(io.open.mock.calls.map(([path]) => path)).toEqual([w.approved]);
      expect({ uses: modeled.uses(), attempts: modeled.counts.snapshots, releases: modeled.executions.length }).toEqual({ uses: 1, attempts: 1, releases: 1 });
    } finally { io.restore(); }
  });

  it("an admitted content failure has no refund and its retry cannot execute again", async () => {
    const { w, modeled, tool, host, caller } = await ready("codex", { maxUses: 1 });
    writeFileSync(w.approved, Buffer.from([0xff]));
    const key = request("read");
    expectHeld(await callTool(tool, key, host, caller), "unsupported-content");
    expect({ uses: modeled.uses(), attempts: modeled.counts.snapshots, releases: modeled.executions.length }).toEqual({ uses: 1, attempts: 1, releases: 0 });
    const io = snapshotIO();
    try {
      expectHeld(await callTool(tool, key, host, caller), "previous-attempt-failed");
      expectHeld(await callTool(tool, request("read"), host, caller), "budget-exhausted");
      expect(io.open.mock.calls).toEqual([]);io.expectNoContent();
    } finally { io.restore(); }
  });

  it.each(["afterTake", "duringSettle"] as const)("a denial at %s after admission withholds data without a refund", async (phase) => {
    const { modeled, tool, host, caller } = await ready("codex", { maxUses: 1 });
    modeled.hooks[phase] = () => { modeled.deny("review"); };
    expectHeld(await callTool(tool, request("read"), host, caller), "explicitly-denied");
    expect({ uses: modeled.uses(), attempts: modeled.counts.snapshots, releases: modeled.executions.length }).toEqual({ uses: 1, attempts: 1, releases: 0 });
  });
});

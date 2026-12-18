import type { PluginHookContext, PluginServerContext } from "@getpaseo/plugin/server";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, renameSync, rmSync, symlinkSync, unlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { afterEach, describe, expect, it, vi } from "vitest";
import plugin from "../index.server";
import {
  PINNED_DISPOSITION_EVENT,
  SCOPED_GOAL_MODE_EVENT,
  contributePinnedPermissionDisposition,
  readPinnedDispositions,
  type PermissionObservation,
} from "../server/pinned-permission-disposition";
import {
  ROUTE_HANDOFF_MESSAGE,
  ROUTE_HANDOFF_REASON,
  ROUTE_POLICY_HOLD_MESSAGE,
  explainPermissionDecision,
  parseGoalRequest,
  readScopedGoalPolicies,
  readScopedGoalPoliciesAtHome,
  type ScopedGoal,
  type ScopedGoalRead,
} from "../server/scoped-permission-goals";
import { contributeSessionQuestions, createSessionQuestionsService, pendingQuestionItems } from "../server/session-questions";
import { acceptPendingQuestions, questionRequestHash, readPendingQuestions, type AcceptQuestionsInput, type PendingQuestions, type PermissionAction, type SessionQuestionResult } from "../shared/session-questions";

const NOW = Date.parse("2030-01-01T00:00:00.000Z");
const EXPIRES = "2030-01-01T00:15:00.000Z";
const SERVER = "srv-fixture";
const PROJECT = "prj-fixture";
const WORKSPACE = "wks-fixture";
const AGENT = "agt-fixture";
const SESSION = "ses-fixture";
const CWD = "/fixture/worktree";
const EXECUTOR_AGENT = "agt-executor";
const EXECUTOR_WORKSPACE = "wks-executor";
const EXECUTOR_SESSION = "ses-executor";
const EXECUTOR_CWD = "/fixture/executor-worktree";

const ACTOR = {
  serverId: SERVER, projectId: PROJECT, workspaceId: WORKSPACE, agentId: AGENT,
  provider: "opencode", sessionId: SESSION, cwd: CWD, parentAgentId: null,
};
const EXECUTOR = {
  serverId: SERVER, projectId: PROJECT, workspaceId: EXECUTOR_WORKSPACE, agentId: EXECUTOR_AGENT,
  provider: "opencode", sessionId: EXECUTOR_SESSION, cwd: EXECUTOR_CWD, parentAgentId: null,
};
const ALLOW_ONCE = { behavior: "allow", selectedActionId: "allow_once" };
const DENY = { behavior: "deny", selectedActionId: "deny" };
const denyAction: PermissionAction = { id: "deny", label: "Deny", behavior: "deny", variant: "danger", intent: "dismiss" };
const alwaysAction: PermissionAction = { id: "allow_always", label: "Allow always", behavior: "allow", variant: "secondary" };
const onceAction: PermissionAction = { id: "allow_once", label: "Allow once", behavior: "allow", variant: "primary" };

const cleanup: (() => void)[] = [];
afterEach(() => {
  for (const dispose of cleanup.splice(0).reverse()) dispose();
  vi.unstubAllEnvs();
  vi.restoreAllMocks();
});

type ProviderRequest = {
  id: string;
  provider: string;
  kind: string;
  name: string;
  title: string;
  description?: string;
  input: Record<string, unknown>;
  detail?: Record<string, unknown>;
  actions: { id: string; label: string; behavior: "allow" | "deny"; variant?: "primary" | "secondary" | "danger"; intent?: string }[];
  [key: string]: unknown;
};

/**
 * The real Paseo 0.21.5 OpenCode v1 read projection: input.patterns carries the
 * exact resource, detail.input repeats the typed tool input, and only
 * allow_once is one-shot. The request id/message/call ids are fresh each round.
 */
function providerRead(resource: string, id = "req-example", options: {
  title?: string; metadata?: Record<string, unknown>; tool?: { messageID: string; callID: string };
} = {}): ProviderRequest {
  const tool = options.tool ?? { messageID: `m-${id}`, callID: `c-${id}` };
  const metadata = options.metadata ?? {};
  return {
    id, provider: "opencode", name: "read", kind: "tool",
    title: options.title ?? "Read files",
    description: `Scope: ${resource}`,
    input: { patterns: [resource], metadata, tool },
    detail: { type: "unknown", input: { permission: "read", patterns: [resource], metadata, tool }, output: null },
    actions: [denyAction, alwaysAction, onceAction],
  };
}

function v2Request(resource: string, id = "req-v2"): ProviderRequest {
  return {
    id, provider: "opencode", name: "read", kind: "tool", title: "Read files",
    input: { patterns: [resource], metadata: {}, tool: { messageID: "m-v2", callID: "c-v2" } },
    detail: { type: "unknown", input: { permission: "read", patterns: [resource], metadata: {}, tool: { messageID: "m-v2", callID: "c-v2" } }, output: null },
    actions: [
      { id: "once", label: "Once", behavior: "allow" },
      { id: "always", label: "Always", behavior: "allow" },
      { id: "reject", label: "Reject", behavior: "deny" },
    ],
  };
}

function writeRequest(path = "/workspace/notes.md", secret = "SECRET_COMMAND_VALUE"): ProviderRequest {
  return {
    id: "req-write", provider: "opencode", name: "write", kind: "tool", title: `Overwrite ${secret}`,
    description: `Command text ${secret}`,
    input: { filePath: path, content: secret },
    detail: { type: "write", filePath: path, content: secret },
    actions: [denyAction, alwaysAction, onceAction],
  };
}

function shellRequest(secret = "SECRET_SHELL_VALUE"): ProviderRequest {
  return {
    id: "req-shell", provider: "opencode", name: "bash", kind: "tool", title: `Run ${secret}`,
    description: secret,
    input: { command: `rm -rf ${secret}`, patterns: ["/workspace/secret-command-name.txt"] },
    detail: { type: "shell", command: `rm -rf ${secret}` },
    actions: [denyAction, alwaysAction, onceAction],
  };
}

function agentSnapshot(
  id: string,
  workspaceId: string,
  sessionId: string,
  cwd: string,
  pendingPermissions: ProviderRequest[] = [],
  parentAgentId: string | null | undefined = null,
  labels?: Record<string, string>,
) {
  return {
    id, workspaceId, provider: "opencode", cwd, title: "Fixture session", status: "running", archivedAt: null,
    ...(parentAgentId !== undefined ? { parentAgentId } : {}),
    ...(labels !== undefined ? { labels } : {}),
    persistence: { provider: "opencode", sessionId },
    runtimeInfo: { provider: "opencode", sessionId },
    pendingPermissions,
  };
}

function storage() {
  const home = realpathSync(mkdtempSync(join(tmpdir(), "scoped-goal-")));
  cleanup.push(() => rmSync(home, { recursive: true, force: true }));
  const config = join(home, "plugin-config", "kontor");
  const goalFile = join(config, "scoped-permission-goals.json");
  const pinFile = join(config, "pinned-permission-dispositions.json");
  const claims = join(home, "plugin-state", "kontor", "pinned-permission-dispositions-v1", "claims.sqlite");
  const inert = join(home, "review.txt");
  mkdirSync(config, { recursive: true });
  writeFileSync(inert, "inert fixture; no test acts on this file\n", { mode: 0o600 });
  const write = (file: string, value: unknown) => {
    const next = file + ".next";
    writeFileSync(next, typeof value === "string" ? value : JSON.stringify(value), { mode: 0o600 });
    renameSync(next, file);
  };
  const rows = (query: string) => {
    if (!existsSync(claims)) return [] as Record<string, unknown>[];
    const db = new DatabaseSync(claims, { readOnly: true });
    try {
      return db.prepare(query).all().map((row) => ({ ...row })) as Record<string, unknown>[];
    } finally {
      db.close();
    }
  };
  return {
    home, config, goalFile, pinFile, claims, inert,
    writeGoal: (value: unknown) => write(goalFile, value),
    writePins: (value: unknown) => write(pinFile, value),
    goalClaims: () => rows("SELECT request_key, goal_id, revision, rule_id, step_key, action, executor_agent_id, message_id, state, outcome, confirmed_at FROM goal_claims ORDER BY rowid"),
    evidence: () => rows("SELECT request_key, goal_id, revision, executor_agent_id, event, outcome, detail FROM goal_evidence ORDER BY rowid"),
    unresolved: () => rows("SELECT request_key, goal_id, reason FROM permission_unresolved ORDER BY rowid"),
    pinClaims: () => rows("SELECT pin_id, state FROM permission_claims ORDER BY rowid"),
  };
}

function goalDocument(resource: string, patch: {
  enabled?: boolean;
  goal?: Record<string, unknown>;
  steps?: Record<string, unknown>[];
  maxSteps?: number;
  route?: Record<string, unknown>;
} = {}) {
  const goal: Record<string, unknown> = {
    id: "goal-review", revision: "rev-1", state: "active", summary: "Prepare the quarterly report.",
    actor: ACTOR, expiresAt: EXPIRES, maxSteps: patch.maxSteps ?? 3,
    steps: patch.steps ?? [{ operation: "read", resource: { kind: "file", path: resource }, action: "allow_once", maxUses: 2 }],
    ...(patch.route ? { route: patch.route } : {}),
    ...patch.goal,
  };
  return { version: 1, enabled: patch.enabled ?? true, goals: [goal] };
}

type FakeOptions = {
  respondError?: Error;
  sendError?: Error;
  neverClearPending?: boolean;
  onRefresh?: (agentId: string, count: number, state: HostState) => void;
  onWorkspaceRefresh?: (workspaceId: string, count: number, state: HostState) => void;
  hosts?: { list: () => Promise<unknown> } | null;
  workspaces?: boolean;
  executor?: boolean;
  workspacesData?: Record<string, { id: string; projectId: string; archivingAt?: unknown }>;
  snapshotParentAgentId?: string | null;
  snapshotLabels?: Record<string, string>;
  executorEnvelope?: { topParent?: string | null; labels?: Record<string, string> };
};

type HostState = {
  agents: Map<string, { snapshot: ReturnType<typeof agentSnapshot>; serverId: string }>;
  refreshCounts: Record<string, number>;
};

function fakeHost(request: ProviderRequest, options: FakeOptions = {}) {
  const state: HostState = { agents: new Map(), refreshCounts: {} };
  const callerParent = "snapshotParentAgentId" in options ? options.snapshotParentAgentId : null;
  state.agents.set(AGENT, {
    snapshot: agentSnapshot(AGENT, WORKSPACE, SESSION, CWD, [request], callerParent, options.snapshotLabels),
    serverId: SERVER,
  });
  if (options.executor) {
    const envelope = options.executorEnvelope ?? { topParent: null };
    state.agents.set(EXECUTOR_AGENT, {
      snapshot: agentSnapshot(EXECUTOR_AGENT, EXECUTOR_WORKSPACE, EXECUTOR_SESSION, EXECUTOR_CWD, [], envelope.topParent, envelope.labels),
      serverId: SERVER,
    });
  }
  const workspacesData = options.workspacesData ?? {
    [WORKSPACE]: { id: WORKSPACE, projectId: PROJECT, archivingAt: null },
    [EXECUTOR_WORKSPACE]: { id: EXECUTOR_WORKSPACE, projectId: PROJECT, archivingAt: null },
  };
  const refreshCalls: string[] = [];
  const respondCalls: { agentId: string; input: { requestId: string; response: unknown } }[] = [];
  const sendCalls: { agentId: string; text: string; options: unknown }[] = [];
  const workspaceCalls: string[] = [];
  const workspaceRefreshCounts: Record<string, number> = {};
  const hostsList = vi.fn(async () => options.hosts === null ? null : options.hosts?.list() ?? { self: { serverId: SERVER, label: "Fixture host" }, hosts: [] });
  const workspacesRef = vi.fn((workspaceId: string) => ({
    refresh: vi.fn(async () => {
      workspaceCalls.push(workspaceId);
      const count = (workspaceRefreshCounts[workspaceId] = (workspaceRefreshCounts[workspaceId] ?? 0) + 1);
      options.onWorkspaceRefresh?.(workspaceId, count, state);
      const row = workspacesData[workspaceId];
      return row ? { ...row } : null;
    }),
  }));
  const agentsRef = vi.fn((agentId: string) => {
    const entry = state.agents.get(agentId);
    if (!entry) {
      return {
        address: { serverId: SERVER, agentId }, refresh: vi.fn(async () => null),
        respondToPermission: vi.fn(async () => {}), send: vi.fn(async () => {}),
      };
    }
    return {
      address: { serverId: entry.serverId, agentId },
      refresh: vi.fn(async () => {
        refreshCalls.push(agentId);
        const count = (state.refreshCounts[agentId] = (state.refreshCounts[agentId] ?? 0) + 1);
        options.onRefresh?.(agentId, count, state);
        const current = state.agents.get(agentId)!.snapshot;
        return { agent: { ...current, pendingPermissions: current.pendingPermissions.map((item) => ({ ...item })) } };
      }),
      respondToPermission: vi.fn(async (input: { requestId: string; response: unknown }) => {
        respondCalls.push({ agentId, input });
        if (options.respondError) throw options.respondError;
        if (!options.neverClearPending) {
          const current = state.agents.get(agentId)!.snapshot;
          current.pendingPermissions = current.pendingPermissions.filter((item) => item.id !== input.requestId);
        }
      }),
      send: vi.fn(async (text: string, sendOptions?: unknown) => {
        sendCalls.push({ agentId, text, options: sendOptions });
        if (options.sendError) throw options.sendError;
      }),
    };
  });
  const paseo: Record<string, unknown> = { agents: { ref: agentsRef }, hosts: { list: hostsList } };
  if (options.workspaces !== false) paseo.workspaces = { ref: workspacesRef };
  const abortController = new AbortController();
  const context = { paseo, signal: abortController.signal } as unknown as PluginHookContext;
  const setPending = (next: ProviderRequest | null) => {
    state.agents.get(AGENT)!.snapshot.pendingPermissions = next ? [next] : [];
  };
  return {
    context, state, refreshCalls, respondCalls, sendCalls, workspaceCalls, workspaceRefreshCounts, hostsList, workspacesRef, agentsRef, setPending,
    abort: () => abortController.abort(), signal: abortController.signal,
  };
}

type Hook = (event: PermissionObservation, context: PluginHookContext) => Promise<void>;
function start(home: string, clock = () => NOW, confirmMs = 0) {
  const lines: Record<string, unknown>[] = [];
  const remove = vi.fn();
  const addHook = vi.fn((_name: string, _hook: Hook) => remove);
  const server = { addHook } as unknown as PluginServerContext;
  const stop = contributePinnedPermissionDisposition(server, { home, now: clock, confirmMs, log: (line) => lines.push(JSON.parse(line)) });
  let closed = false;
  const close = () => { if (!closed) stop(); closed = true; };
  cleanup.push(close);
  const hook = addHook.mock.calls[0]?.[1];
  const goalResults = () => lines.filter((line) => line.event === PINNED_DISPOSITION_EVENT);
  return { addHook, lines, stop, close, remove, hook, goalResults };
}

function observationFor(request: ProviderRequest, patch: {
  agentId?: string; workspaceId?: string; provider?: string; parentAgentId?: string | null; labels?: Record<string, string>;
} = {}): PermissionObservation {
  return {
    agent: {
      id: patch.agentId ?? AGENT, workspaceId: patch.workspaceId ?? WORKSPACE,
      provider: patch.provider ?? "opencode", parentAgentId: patch.parentAgentId ?? null,
      ...(patch.labels !== undefined ? { labels: patch.labels } : {}),
    },
    request,
  } as unknown as PermissionObservation;
}

function runWith(worker: { hook?: Hook }, observation: PermissionObservation, context: PluginHookContext) {
  return worker.hook?.(observation, context);
}

describe("scoped goal policy, root provenance and provider surface", () => {
  it("reads only an owner-private valid v1 policy and rejects malformed, relative, wildcard, symlink and root-ambiguous scopes", () => {
    const { home, config, goalFile, inert, writeGoal } = storage();
    expect(readScopedGoalPolicies(goalFile, NOW)).toEqual({ status: "absent", goals: [] });
    writeGoal(goalDocument(inert));
    expect(readScopedGoalPolicies(goalFile, NOW)).toMatchObject({
      status: "enabled",
      goals: [{ id: "goal-review", revision: "rev-1", summary: "Prepare the quarterly report.", state: "active" }],
    });
    expect(readScopedGoalPoliciesAtHome(home, NOW)).toMatchObject({ status: "enabled" });

    const conflicting = goalDocument(inert);
    const goal = conflicting.goals[0]!;
    for (const invalid of [
      "",
      "{",
      JSON.stringify(goalDocument(inert)).replace('"version":1', '"version":2'),
      { ...goalDocument(inert), version: 2 },
      { ...goalDocument(inert), enabled: "true" },
      { ...goalDocument(inert), extra: true },
      { ...goalDocument(inert), goals: [{ ...goal, state: "paused" }] },
      { ...goalDocument(inert), goals: [{ ...goal, expiresAt: "2030-02-30T00:00:00.000Z" }] },
      { ...goalDocument(inert), goals: [{ ...goal, summary: "One two three four five six seven eight nine ten." }] },
      { ...goalDocument(inert), goals: [{ ...goal, actor: { ...ACTOR, cwd: "relative/path" } }] },
      { ...goalDocument(inert), goals: [{ ...goal, actor: { ...ACTOR, cwd: "/fixture/../other" } }] },
      goalDocument(inert, { steps: [{ operation: "write", resource: { kind: "file", path: inert }, action: "allow_once", maxUses: 1 }] }),
      goalDocument(inert, { steps: [{ operation: "read", resource: { kind: "file", path: "review.txt" }, action: "allow_once", maxUses: 1 }] }),
      goalDocument(inert, { steps: [{ operation: "read", resource: { kind: "file", path: `${dirname(inert)}/../review.txt` }, action: "allow_once", maxUses: 1 }] }),
      goalDocument(inert, { steps: [{ operation: "read", resource: { kind: "file", path: `${dirname(inert)}/*.txt` }, action: "allow_once", maxUses: 1 }] }),
      goalDocument(inert, { steps: [{ operation: "read", resource: { kind: "file", path: inert }, action: "allow_always", maxUses: 1 }] }),
      goalDocument(inert, { maxSteps: 2, steps: [{ operation: "read", resource: { kind: "file", path: inert }, action: "allow_once", maxUses: 3 }] }),
      { ...goalDocument(inert), goals: [{ ...goal, id: "bad id" }] },
      { ...goalDocument(inert), goals: [goal, goal] },
      { ...goalDocument(inert), goals: [goal, { ...goal, revision: "rev-2" }] },
      JSON.stringify(goalDocument(inert)).replace('"enabled":true', '"enabled":false,"enabled":true'),
      JSON.stringify(goalDocument(inert)) + " ".repeat(65_536),
    ]) {
      writeGoal(invalid);
      expect(readScopedGoalPolicies(goalFile, NOW), JSON.stringify(invalid).slice(0, 120)).toEqual({ status: "invalid", goals: [] });
    }

    writeGoal({ ...goalDocument(inert), enabled: false });
    expect(readScopedGoalPolicies(goalFile, NOW)).toEqual({ status: "disabled", goals: [] });
    writeGoal({ ...goalDocument(inert), goals: [{ ...goal, state: "revoked" }] });
    expect(readScopedGoalPolicies(goalFile, NOW)).toEqual({ status: "ended", goals: [] });
    writeGoal({ ...goalDocument(inert), goals: [{ ...goal, expiresAt: "2029-01-01T00:00:00.000Z" }] });
    expect(readScopedGoalPolicies(goalFile, NOW)).toEqual({ status: "expired", goals: [] });

    // Symlink target and symlink parent ambiguity are rejected.
    const linkFile = join(dirname(inert), "review-link.txt");
    symlinkSync(inert, linkFile);
    writeGoal(goalDocument(linkFile));
    expect(readScopedGoalPolicies(goalFile, NOW)).toEqual({ status: "invalid", goals: [] });
    const realDir = join(dirname(inert), "real-dir");
    const linkDir = join(dirname(inert), "link-dir");
    mkdirSync(realDir);
    const realChild = join(realDir, "review.txt");
    writeFileSync(realChild, "inert\n", { mode: 0o600 });
    symlinkSync(realDir, linkDir);
    writeGoal(goalDocument(join(linkDir, "review.txt")));
    expect(readScopedGoalPolicies(goalFile, NOW)).toEqual({ status: "invalid", goals: [] });

    writeGoal(goalDocument(inert));
    chmodSync(goalFile, 0o666);
    expect(readScopedGoalPolicies(goalFile, NOW).status).toBe("invalid");
    chmodSync(goalFile, 0o600);
    renameSync(goalFile, goalFile + ".original");
    symlinkSync(goalFile + ".original", goalFile);
    expect(readScopedGoalPolicies(goalFile, NOW).status).toBe("invalid");
    writeGoal(goalDocument(inert));

    // Opt-in root provenance: writable/redirected roots and config directories fail closed.
    expect(readScopedGoalPoliciesAtHome(home, NOW).status).toBe("enabled");
    chmodSync(join(home, "plugin-config"), 0o777);
    expect(readScopedGoalPoliciesAtHome(home, NOW)).toEqual({ status: "invalid", goals: [] });
    chmodSync(join(home, "plugin-config"), 0o755);
    chmodSync(config, 0o777);
    expect(readScopedGoalPoliciesAtHome(home, NOW)).toEqual({ status: "invalid", goals: [] });
    chmodSync(config, 0o755);
    const linkHome = join(dirname(home), `${basename(home)}-link`);
    symlinkSync(home, linkHome);
    cleanup.push(() => rmSync(linkHome, { force: true }));
    expect(readScopedGoalPoliciesAtHome(linkHome, NOW)).toMatchObject({ status: "enabled" });
    chmodSync(home, 0o777);
    expect(readScopedGoalPoliciesAtHome(home, NOW)).toEqual({ status: "invalid", goals: [] });
    chmodSync(home, 0o700);
  });

  it("accepts only the whole real OpenCode v1 read projection and refuses V2, metadata/options or alternate targets", () => {
    const resource = "/example/review.txt";
    const request = providerRead(resource);
    const parsed = parseGoalRequest(request);
    expect(parsed).toMatchObject({ resource, shape: "provider-v1" });
    expect(parsed?.fullHash).toMatch(/^[a-f0-9]{64}$/);
    expect(parseGoalRequest({ ...request, title: "Other title" })?.fullHash).not.toBe(parsed?.fullHash);

    const nonEmptyMetadata = { token: "SECRET" };
    for (const rejected of [
      { ...request, provider: "claude" },
      { ...request, kind: "question" },
      { ...request, name: "write" },
      { ...request, description: "Scope: /example/other.txt" },
      { ...request, extra: true },
      { ...request, actions: [denyAction, { ...onceAction, variant: "danger" }] },
      { ...request, actions: [denyAction, { ...onceAction, id: "once" }] },
      { ...request, actions: [denyAction, alwaysAction, onceAction, onceAction] },
      { ...request, actions: [{ ...denyAction, behavior: "allow" }, alwaysAction, onceAction] },
      { ...request, actions: [{ ...onceAction, extra: true }] },
      v2Request(resource),
      { ...request, input: { ...request.input, patterns: [resource, "/example/other.txt"] } },
      { ...request, input: { ...request.input, patterns: ["/example/*.txt"] } },
      { ...request, input: { ...request.input, patterns: ["relative/review.txt"] } },
      { ...request, input: { ...request.input, patterns: [`${resource}`], path: resource } },
      { ...request, input: { ...request.input, options: {} } },
      { ...request, input: { ...request.input, extra: true } },
      { ...request, input: { ...request.input, metadata: nonEmptyMetadata }, detail: { ...request.detail, input: { ...(request.detail!.input as Record<string, unknown>), metadata: nonEmptyMetadata } } },
      { ...request, detail: { ...request.detail, input: { ...(request.detail!.input as Record<string, unknown>), patterns: ["/example/other.txt"] } } },
      { ...request, detail: { ...request.detail, output: "unexpected" } },
      { ...request, detail: undefined },
      { id: "req-synthetic", provider: "opencode", kind: "tool", name: "read", title: "Read", input: { path: resource }, actions: [onceAction] },
    ]) {
      expect(parseGoalRequest(rejected as never), JSON.stringify(rejected).slice(0, 140)).toBeNull();
    }
  });
});

describe("real plugin entry scoped goal recovery", () => {
  it("answers one real provider-shaped v1 read request once, keeps hashes/evidence redacted and reports clearance only", async () => {
    const store = storage();
    const secretTitle = "Read files SECRET_TITLE_VALUE";
    const summarySecret = "Prepare the quarterly report.";
    const request = providerRead(store.inert, "req-plugin", { title: secretTitle });
    store.writeGoal(goalDocument(store.inert));
    vi.stubEnv("PASEO_HOME", store.home);
    const host = fakeHost(request);
    const calls: string[] = [];
    const remove = vi.fn();
    const lines: Record<string, unknown>[] = [];
    let permissionHook: Hook | undefined;
    const server = {
      addHook: (name: string, hook: Hook) => {
        calls.push(name);
        if (name === "agent.permission.before") permissionHook = hook;
        return remove;
      },
      before: () => () => {},
      on: () => () => {},
      handle: (contract: { name: string }) => calls.push(contract.name),
      registerSettings: () => ({ read: async () => ({ status: "ready", revision: "fixture", values: {} }), subscribe: () => () => {} }),
    } as unknown as PluginServerContext;
    const log = vi.spyOn(console, "log").mockImplementation((line) => {
      try { lines.push(JSON.parse(String(line))); } catch { /* unrelated output */ }
    });
    try {
      const stop = plugin(server);
      try {
        expect(calls.filter((name) => name === "agent.permission.before")).toHaveLength(1);
        await permissionHook!(observationFor(request), host.context);
      } finally {
        stop();
      }
    } finally {
      log.mockRestore();
    }
    expect(host.respondCalls).toEqual([{ agentId: AGENT, input: { requestId: request.id, response: ALLOW_ONCE } }]);
    expect(host.refreshCalls.filter((id) => id === AGENT)).toHaveLength(4);
    expect(store.goalClaims()).toMatchObject([{
      goal_id: "goal-review", revision: "rev-1", action: "allow_once", state: "confirmed", outcome: "permission-cleared",
    }]);
    expect(typeof store.goalClaims()[0]!.confirmed_at).toBe("number");
    expect(store.goalClaims()[0]!.step_key).toMatch(/^[a-f0-9]{64}$/);
    expect(store.evidence()).toEqual(expect.arrayContaining([
      expect.objectContaining({ event: "intent", outcome: "claimed", detail: "allow_once:read" }),
      expect.objectContaining({ event: "outcome", outcome: "permission-cleared", detail: "clearance-request-no-longer-pending:operation-outcome-unverified" }),
    ]));
    const result = lines.find((line) => line.event === PINNED_DISPOSITION_EVENT && line.requestId === request.id);
    expect(result).toMatchObject({
      outcome: "answered", goalId: "goal-review", revision: "rev-1",
      clearance: "request-no-longer-pending", operationOutcome: "unverified",
    });
    expect(lines.find((line) => line.event === SCOPED_GOAL_MODE_EVENT)).toMatchObject({ status: "enabled", goals: 1, registered: true });
    const serialized = JSON.stringify([lines, store.goalClaims(), store.evidence(), store.unresolved()]);
    for (const secret of [secretTitle, summarySecret, store.inert, "Read files", "review.txt"]) {
      expect(serialized).not.toContain(secret);
    }
    expect(readFileSync(store.inert, "utf8")).toBe("inert fixture; no test acts on this file\n");
  });

  it("covers bounded fresh rounds under one approval, then stops at step and goal limits", async () => {
    const { home, inert, goalClaims, writeGoal, unresolved } = storage();
    writeGoal(goalDocument(inert, { maxSteps: 3, steps: [{ operation: "read", resource: { kind: "file", path: inert }, action: "allow_once", maxUses: 2 }] }));
    const worker = start(home);
    const host = fakeHost(providerRead(inert, "req-1"));
    for (const id of ["req-1", "req-2"]) {
      const request = providerRead(inert, id);
      host.setPending(request);
      await runWith(worker, observationFor(request), host.context);
      expect(worker.goalResults().at(-1)).toMatchObject({ outcome: "answered", clearance: "request-no-longer-pending", operationOutcome: "unverified" });
    }
    expect(host.respondCalls).toHaveLength(2);
    const claims = goalClaims();
    expect(claims).toHaveLength(2);
    expect(claims.map((claim) => claim.step_key)).toEqual([claims[0]!.step_key, claims[0]!.step_key]);
    expect(new Set(claims.map((claim) => claim.request_key)).size).toBe(2);
    const third = providerRead(inert, "req-3");
    host.setPending(third);
    await runWith(worker, observationFor(third), host.context);
    await runWith(worker, observationFor(third), host.context);
    expect(host.respondCalls).toHaveLength(2);
    expect(host.state.agents.get(AGENT)!.snapshot.pendingPermissions.map((item) => item.id)).toEqual(["req-3"]);
    expect(worker.goalResults().at(-1)).toMatchObject({ outcome: "exhausted", reason: "exhausted-step" });
    expect(worker.goalResults().filter((line) => line.outcome === "exhausted")).toHaveLength(1);
    expect(goalClaims()).toHaveLength(2);
    expect(unresolved()).toMatchObject([{ reason: "exhausted-step" }]);

    rmSync(join(home, "plugin-state"), { recursive: true, force: true });
    const other = join(dirname(inert), "second-review.txt");
    writeFileSync(other, "inert second resource\n", { mode: 0o600 });
    writeGoal(goalDocument(inert, {
      maxSteps: 3,
      steps: [
        { operation: "read", resource: { kind: "file", path: inert }, action: "allow_once", maxUses: 2 },
        { operation: "read", resource: { kind: "file", path: other }, action: "allow_once", maxUses: 2 },
      ],
    }));
    const bounded = start(home);
    const host2 = fakeHost(providerRead(inert, "goal-1"));
    for (const [id, resource] of [["goal-1", inert], ["goal-2", other], ["goal-3", inert], ["goal-4", other]] as const) {
      const request = providerRead(resource, id);
      host2.setPending(request);
      await runWith(bounded, observationFor(request), host2.context);
    }
    expect(host2.respondCalls).toHaveLength(3);
    expect(host2.state.agents.get(AGENT)!.snapshot.pendingPermissions.map((item) => item.id)).toEqual(["goal-4"]);
    expect(bounded.goalResults().at(-1)).toMatchObject({ outcome: "exhausted", reason: "exhausted-goal" });
  });

  it("holds destructive and unsupported requests pending, surfaces once, and explains without untrusted content", async () => {
    const { home, inert, writeGoal, unresolved } = storage();
    writeGoal(goalDocument(inert));
    const worker = start(home);
    const destructive = writeRequest("/workspace/SECRET_FILE_NAME.md", "SECRET_COMMAND_VALUE");
    const host = fakeHost(destructive);
    await runWith(worker, observationFor(destructive), host.context);
    await runWith(worker, observationFor(destructive), host.context);
    expect(host.respondCalls).toHaveLength(0);
    expect(host.state.agents.get(AGENT)!.snapshot.pendingPermissions).toHaveLength(1);
    expect(worker.goalResults().filter((line) => line.outcome === "unresolved")).toHaveLength(1);
    expect(unresolved()).toMatchObject([{ goal_id: "goal-review", reason: "unsupported-provider-or-request-surface" }]);

    const explanation = explainPermissionDecision(destructive, {
      activeGoal: true, goalSummary: "Prepare the quarterly report.", trustedPaths: [inert],
    });
    expect(explanation?.message).toContain("Goal: Prepare the quarterly report.");
    expect(explanation?.message).toContain("review.txt");
    expect(explanation?.message).toContain("It is paused because the approved steps only allow reading review.txt.");
    expect(explanation?.message).toContain("Approving could overwrite or permanently lose any current contents.");
    expect(explanation?.message).toContain("I cannot confirm whether it is still needed or whether a backup exists.");
    expect(explanation?.message).toContain("I recommend keeping it unchanged and preparing a safer alternative first.");
    expect(explanation?.message).toContain("If you wait, the safe default is to leave the file unchanged.");
    expect(explanation?.message.endsWith("Should I change this file?")).toBe(true);
    expect(explanation!.message.split("?").length - 1).toBe(1);
    for (const secret of ["SECRET_COMMAND_VALUE", "SECRET_FILE_NAME", "/workspace", "Overwrite", "Command text", "Allow", "Safe default:"]) {
      expect(explanation?.message).not.toContain(secret);
    }
    for (const unverified of ["workspace", "owner", "others", "other work", "continues", "background"]) {
      expect(explanation?.message.toLowerCase()).not.toContain(unverified);
    }
    let words = explanation!.message.trim().split(/\s+/).length;
    expect(words).toBeGreaterThanOrEqual(45);
    expect(words).toBeLessThanOrEqual(85);

    // Plain read-only shell and web lookups stay pending through the native host with no second alarm.
    for (const plain of [
      shellRequest(),
      { ...shellRequest(), name: "webfetch", input: { url: "https://example.invalid/status" } },
      { ...shellRequest(), name: "websearch", input: { query: "release notes" } },
      { ...shellRequest(), kind: "other", name: "unknown-tool" },
    ] as ProviderRequest[]) {
      expect(explainPermissionDecision(plain, { goalSummary: "Review the notes." })).toBeNull();
    }

    // A deletion names the item only when its structured target exactly matches a trusted declared path.
    const trustedDelete: ProviderRequest = {
      id: "req-delete", provider: "opencode", name: "delete", kind: "tool", title: "Delete SECRET_TITLE",
      input: { filePath: inert }, detail: { type: "write", filePath: inert }, actions: [denyAction, alwaysAction, onceAction],
    };
    const matchedDelete = explainPermissionDecision(trustedDelete, {
      activeGoal: true, goalSummary: "Prepare the quarterly report.", trustedPaths: [inert],
    })!;
    expect(matchedDelete.message).toContain('remove the file "review.txt"');
    expect(matchedDelete.message).toContain("It is paused because the approved steps only allow reading review.txt.");
    expect(matchedDelete.message).toContain("If you wait, the safe default is to leave it in place.");
    expect(matchedDelete.message.endsWith('Should I remove the file "review.txt"?')).toBe(true);
    expect(matchedDelete.message).not.toContain(inert);
    expect(matchedDelete.message).not.toContain("SECRET_TITLE");
    expect(matchedDelete.message.split("?").length - 1).toBe(1);
    words = matchedDelete.message.trim().split(/\s+/).length;
    expect(words).toBeGreaterThanOrEqual(45);
    expect(words).toBeLessThanOrEqual(85);
    const patternDeleteRequest: ProviderRequest = {
      id: "req-delete-pattern", provider: "opencode", name: "delete", kind: "tool", title: "Delete",
      input: { patterns: [inert] }, detail: { type: "unknown", input: { patterns: [inert] } },
      actions: [denyAction, alwaysAction, onceAction],
    };
    const patternDelete = explainPermissionDecision(patternDeleteRequest, { activeGoal: true, goalSummary: "Prepare the quarterly report.", trustedPaths: [inert] });
    expect(patternDelete?.message).toContain('remove the file "review.txt"');
    const ambiguousPatternRequest: ProviderRequest = {
      ...patternDeleteRequest, input: { patterns: [inert, "/workspace/other.txt"] }, detail: undefined,
    };
    const ambiguousPatternDelete = explainPermissionDecision(ambiguousPatternRequest, {
      activeGoal: true, goalSummary: "Prepare the quarterly report.", trustedPaths: [inert],
    });
    expect(ambiguousPatternDelete?.message).toContain("permanently remove an item whose identity cannot be confirmed");

    for (const target of [
      { input: { filePath: "/workspace/other.txt" }, detail: { type: "write", filePath: "/workspace/other.txt" } },
      { input: { filePath: inert, path: "/workspace/other.txt" }, detail: { type: "write", filePath: inert } },
      { input: { filePath: "review.txt" }, detail: { type: "write", filePath: "review.txt" } },
    ]) {
      const unknownDelete = explainPermissionDecision({ ...trustedDelete, ...target }, {
        activeGoal: true, goalSummary: "Prepare the quarterly report.", trustedPaths: [inert],
      })!;
      expect(unknownDelete.message).toContain("permanently remove an item whose identity cannot be confirmed");
      expect(unknownDelete.message).not.toContain('remove the file "review.txt"');
      expect(unknownDelete.message).not.toContain("other.txt");
      expect(unknownDelete.message).not.toContain("SECRET_TITLE");
      expect(unknownDelete.message.split("?").length - 1).toBe(1);
    }

    // No trusted context still gives an honest generic explanation, never invented facts.
    const generic = explainPermissionDecision(writeRequest());
    expect(generic?.message).toContain("No approved goal note covers this request.");
    expect(generic?.message).toContain("It is paused because no approved read-only step covers it.");
    expect(generic?.message.endsWith("Should I change this file?")).toBe(true);
    expect(generic!.message.trim().split(/\s+/).length).toBeGreaterThanOrEqual(45);
    expect(generic!.message.trim().split(/\s+/).length).toBeLessThanOrEqual(85);
    expect(generic?.message.toLowerCase()).not.toContain("workspace");
    expect(explainPermissionDecision(providerRead(inert), { goalSummary: "Review the notes." })).toBeNull();
    expect(explainPermissionDecision(destructive, {
      goalSummary: "Prepare the quarterly report.", trustedPaths: [inert],
    })?.message).toBe(explanation?.message);

    // The owner path shows one decision message for the consequential item, and none for a routine read.
    const shell = shellRequest();
    const items = pendingQuestionItems([{
      id: AGENT, provider: "opencode", workspaceId: WORKSPACE, cwd: CWD,
      model: "fixture", title: "Fixture", status: "running",
      capabilities: {} as never, currentModeId: null, availableModes: [],
      pendingPermissions: [destructive, shell, providerRead(inert, "req-read")],
      persistence: { provider: "opencode", sessionId: SESSION },
      runtimeInfo: { provider: "opencode", sessionId: SESSION },
    } as never], {
      goals: [{
        id: "goal-review", revision: "rev-1", state: "active", summary: "Prepare the quarterly report.",
        actor: ACTOR, expiresAt: EXPIRES, maxSteps: 3,
        steps: [{ operation: "read", resource: { kind: "file", path: inert }, action: "allow_once", maxUses: 2 }],
        read: true, ruleId: "r".repeat(64), stepKeys: ["s".repeat(64)],
      } as ScopedGoal],
    });
    const destructiveItem = items.find((item) => item.requestId === destructive.id)!;
    expect(destructiveItem.decision?.message).toBe(explanation!.message);
    expect(destructiveItem.supported).toBe(false);
    expect(destructiveItem.title).toBe("A permission request that needs your decision");
    expect(destructiveItem.title).not.toContain("SECRET");
    const shellItem = items.find((item) => item.requestId === shell.id)!;
    expect(shellItem.supported).toBe(false);
    expect(shellItem.decision).toBeUndefined();
    expect(shellItem.reason).toBe("We cannot verify what this command could change. Leave it paused unless its effect is understood.");
    expect(shellItem.reason).not.toMatch(/[?]/);
    expect(shellItem.title).toBe("A permission request that needs your decision");
    expect(shellItem.title).not.toContain("SECRET");
    expect(JSON.stringify(shellItem)).not.toContain("SECRET_SHELL_VALUE");
    expect(JSON.stringify(shellItem)).not.toContain("/workspace/secret-command-name.txt");
    expect(items.find((item) => item.requestId === "req-read")?.decision).toBeUndefined();
  });

  it.each([
    ["wrong server", { goal: { actor: { ...ACTOR, serverId: "srv-other" } } }],
    ["wrong project", { goal: { actor: { ...ACTOR, projectId: "prj-other" } } }],
    ["wrong workspace", { goal: { actor: { ...ACTOR, workspaceId: "wks-other" } } }],
    ["wrong agent", { goal: { actor: { ...ACTOR, agentId: "agt-other" } } }],
    ["wrong session", { goal: { actor: { ...ACTOR, sessionId: "ses-other" } } }],
    ["wrong cwd", { goal: { actor: { ...ACTOR, cwd: "/fixture/other" } } }],
    ["wrong parent envelope", { goal: { actor: { ...ACTOR, parentAgentId: "agt-parent" } } }],
  ] as const)("refuses a goal bound to the %s without a host response", async (_name, patch) => {
    const { home, inert, writeGoal } = storage();
    writeGoal(goalDocument(inert, patch));
    const worker = start(home);
    const request = providerRead(inert, "req-actor");
    const host = fakeHost(request);
    await runWith(worker, observationFor(request), host.context);
    expect(host.respondCalls).toHaveLength(0);
    expect(host.state.agents.get(AGENT)!.snapshot.pendingPermissions).toHaveLength(1);
  });

  it("declines a goal from another provider or session observation without a host response", async () => {
    const { home, inert, writeGoal } = storage();
    writeGoal(goalDocument(inert));
    const request = providerRead(inert, "req-other-provider");
    for (const patch of [{ provider: "codex" }, { workspaceId: "wks-other" }]) {
      rmSync(join(home, "plugin-state"), { recursive: true, force: true });
      const worker = start(home);
      const host = fakeHost(request);
      await runWith(worker, observationFor(request, patch), host.context);
      expect(host.respondCalls).toHaveLength(0);
      expect(host.state.agents.get(AGENT)!.snapshot.pendingPermissions).toHaveLength(1);
    }
  });

  it("binds child Paseo envelopes from top-level or label-only parent evidence and rejects conflict and drift", async () => {
    const fresh = () => {
      const store = storage();
      store.writeGoal(goalDocument(store.inert, { goal: { actor: { ...ACTOR, parentAgentId: "agt-parent" } } }));
      return { ...store, worker: start(store.home) };
    };

    // Top-level parent on the refreshed snapshot.
    const topCase = fresh();
    const topRequest = providerRead(topCase.inert, "req-child-top");
    const topLevel = fakeHost(topRequest, { snapshotParentAgentId: "agt-parent" });
    await runWith(topCase.worker, observationFor(topRequest, { parentAgentId: "agt-parent" }), topLevel.context);
    expect(topLevel.respondCalls).toHaveLength(1);

    // Real Paseo assigned-seat snapshot: only the label, no top-level parentAgentId.
    const labelCase = fresh();
    const labelRequest = providerRead(labelCase.inert, "req-child-label");
    const labelOnly = fakeHost(labelRequest, { snapshotParentAgentId: undefined, snapshotLabels: { "paseo.parent-agent-id": "agt-parent" } });
    await runWith(labelCase.worker, observationFor(labelRequest, { parentAgentId: "agt-parent" }), labelOnly.context);
    expect(labelOnly.respondCalls).toHaveLength(1);

    // Conflicting representations and drift are refused.
    for (const [name, options, reason] of [
      ["conflict", { snapshotParentAgentId: "agt-parent", snapshotLabels: { "paseo.parent-agent-id": "agt-other" } }, "conflicting-parent-representations"],
      ["label drift", { snapshotParentAgentId: undefined, snapshotLabels: { "paseo.parent-agent-id": "agt-other" } }, "actor-parent-envelope-mismatch"],
      ["top-level drift", { snapshotParentAgentId: "agt-other-parent" }, "actor-parent-envelope-mismatch"],
    ] as const) {
      const badCase = fresh();
      const request = providerRead(badCase.inert, `req-child-${name}`);
      const bad = fakeHost(request, options);
      await runWith(badCase.worker, observationFor(request, { parentAgentId: "agt-parent" }), bad.context);
      expect(bad.respondCalls).toHaveLength(0);
      expect(badCase.worker.goalResults().at(-1)).toMatchObject({ outcome: "mismatched", reason });
      expect(bad.state.agents.get(AGENT)!.snapshot.pendingPermissions).toHaveLength(1);
    }

    // Conflicting event representations are also refused before use.
    const eventCase = fresh();
    const eventRequest = providerRead(eventCase.inert, "req-child-event-conflict");
    const conflictingEvent = fakeHost(eventRequest);
    await runWith(eventCase.worker, observationFor(eventRequest, {
      parentAgentId: "agt-parent", labels: { "paseo.parent-agent-id": "agt-other" },
    }), conflictingEvent.context);
    expect(conflictingEvent.respondCalls).toHaveLength(0);
    expect(eventCase.worker.goalResults().at(-1)).toMatchObject({ outcome: "unresolved", reason: "conflicting-parent-representations" });
  });

  it("binds label-only executor parents and rejects executor parent conflict or drift without sending", async () => {
    const executor = { ...EXECUTOR, parentAgentId: "agt-exec-parent" };
    for (const [envelope, eligible, reason] of [
      [{ labels: { "paseo.parent-agent-id": "agt-exec-parent" } }, true, null],
      [{ topParent: "agt-exec-parent", labels: { "paseo.parent-agent-id": "agt-other" } }, false, "conflicting-parent-representations"],
      [{ labels: { "paseo.parent-agent-id": "agt-other" } }, false, "executor-parent-envelope-mismatch"],
    ] as const) {
      const { home, inert, writeGoal, goalClaims } = storage();
      writeGoal(goalDocument(inert, { route: { executor, reference: "goal-review-rev-1" } }));
      const worker = start(home);
      const request = providerRead(inert, "req-executor-parent");
      const host = fakeHost(request, { executor: true, executorEnvelope: envelope });
      await runWith(worker, observationFor(request), host.context);
      expect(host.sendCalls).toHaveLength(0);
      expect(host.respondCalls).toHaveLength(0);
      expect(host.state.agents.get(AGENT)!.snapshot.pendingPermissions).toHaveLength(1);
      expect(goalClaims()).toEqual([]);
      if (eligible) {
        expect(worker.goalResults().at(-1)).toMatchObject({ outcome: "unresolved", reason: ROUTE_HANDOFF_REASON, message: ROUTE_HANDOFF_MESSAGE });
      } else {
        expect(worker.goalResults().at(-1)).toMatchObject({ outcome: "mismatched", reason });
      }
    }
  });

  it("blocks logical tool messageID/callID replay under a fresh request id but permits a fresh round with fresh tool ids", async () => {
    const { home, inert, writeGoal, goalClaims } = storage();
    writeGoal(goalDocument(inert, { maxSteps: 3, steps: [{ operation: "read", resource: { kind: "file", path: inert }, action: "allow_once", maxUses: 2 }] }));
    const worker = start(home);
    const sharedTool = { messageID: "m-shared", callID: "c-shared" };
    const first = providerRead(inert, "req-logical-1", { tool: sharedTool });
    const host = fakeHost(first);
    await runWith(worker, observationFor(first), host.context);
    expect(host.respondCalls).toHaveLength(1);
    const replay = providerRead(inert, "req-logical-2", { tool: sharedTool });
    host.setPending(replay);
    await runWith(worker, observationFor(replay), host.context);
    expect(host.respondCalls).toHaveLength(1);
    expect(worker.goalResults().at(-1)?.outcome).toBe("stale");
    expect(goalClaims()).toHaveLength(1);
    const freshRound = providerRead(inert, "req-fresh-round", { tool: { messageID: "m-fresh", callID: "c-fresh" } });
    host.setPending(freshRound);
    await runWith(worker, observationFor(freshRound), host.context);
    expect(host.respondCalls).toHaveLength(2);
    expect(goalClaims()).toHaveLength(2);

    // An uncertain logical invocation is also not retried under a fresh request id.
    const uncertainStore = storage();
    uncertainStore.writeGoal(goalDocument(uncertainStore.inert));
    const uncertainWorker = start(uncertainStore.home);
    const uncertainFirst = providerRead(uncertainStore.inert, "req-uncertain-1", { tool: sharedTool });
    const uncertainHost = fakeHost(uncertainFirst, { respondError: new Error("ambiguous transport") });
    await runWith(uncertainWorker, observationFor(uncertainFirst), uncertainHost.context);
    expect(uncertainHost.respondCalls).toHaveLength(1);
    const uncertainReplay = providerRead(uncertainStore.inert, "req-uncertain-2", { tool: sharedTool });
    uncertainHost.setPending(uncertainReplay);
    await runWith(uncertainWorker, observationFor(uncertainReplay), uncertainHost.context);
    expect(uncertainHost.respondCalls).toHaveLength(1);
    expect(uncertainWorker.goalResults().at(-1)?.outcome).toBe("uncertain");
    expect(uncertainStore.goalClaims()).toHaveLength(1);

    // Exact pin claims share the logical guard across a fresh request id as well.
    const pinStore = storage();
    const pinRequest = providerRead(pinStore.inert, "req-pin-logical-1", { tool: sharedTool });
    pinStore.writePins({ version: 1, enabled: true, rules: [{
      scope: { serverId: SERVER, workspaceId: WORKSPACE, agentId: AGENT, provider: "opencode", sessionId: SESSION },
      requestHash: questionRequestHash(pinRequest), expiresAt: EXPIRES, response: ALLOW_ONCE,
    }] });
    const pinWorker = start(pinStore.home);
    const pinHost = fakeHost(pinRequest);
    await runWith(pinWorker, observationFor(pinRequest), pinHost.context);
    expect(pinHost.respondCalls).toHaveLength(1);
    const pinReplay = providerRead(pinStore.inert, "req-pin-logical-2", { tool: sharedTool });
    pinHost.setPending(pinReplay);
    await runWith(pinWorker, observationFor(pinReplay), pinHost.context);
    expect(pinHost.respondCalls).toHaveLength(1);
    expect(pinWorker.goalResults().at(-1)?.outcome).toBe("stale");
    expect(pinStore.pinClaims()).toHaveLength(1);
  });

  it("declines ambiguous/unsupported requests, capability gaps, conflicts and wrong resource targets", async () => {
    const { home, inert, writeGoal } = storage();
    writeGoal(goalDocument(inert));
    for (const request of [
      { ...providerRead(inert, "req-extra"), extra: true },
      v2Request(inert),
      providerRead("/example/other.txt", "req-other"),
      { ...providerRead(inert, "req-meta"), input: { ...providerRead(inert, "req-meta").input, metadata: { token: "SECRET" } } },
    ]) {
      rmSync(join(home, "plugin-state"), { recursive: true, force: true });
      const worker = start(home);
      const host = fakeHost(request as ProviderRequest);
      await runWith(worker, observationFor(request as ProviderRequest), host.context);
      expect(host.respondCalls).toHaveLength(0);
      expect(host.state.agents.get(AGENT)!.snapshot.pendingPermissions).toHaveLength(1);
    }

    const request = providerRead(inert, "req-gap");
    for (const options of [
      { workspaces: false }, { hosts: null },
      { workspacesData: { [WORKSPACE]: { id: WORKSPACE, projectId: "prj-other", archivingAt: null } } },
      { workspacesData: { [WORKSPACE]: { id: WORKSPACE, projectId: PROJECT, archivingAt: "2030-01-01T00:00:00.000Z" } } },
    ] as FakeOptions[]) {
      rmSync(join(home, "plugin-state"), { recursive: true, force: true });
      const worker = start(home);
      const host = fakeHost(request, options);
      await runWith(worker, observationFor(request), host.context);
      expect(host.respondCalls).toHaveLength(0);
      expect(host.state.agents.get(AGENT)!.snapshot.pendingPermissions).toHaveLength(1);
    }

    rmSync(join(home, "plugin-state"), { recursive: true, force: true });
    const document = goalDocument(inert);
    writeGoal({ ...document, goals: [document.goals[0], { ...document.goals[0], id: "goal-second", summary: "Second conflicting goal." }] });
    const worker = start(home);
    const host = fakeHost(request);
    await runWith(worker, observationFor(request), host.context);
    expect(host.respondCalls).toHaveLength(0);
    expect(worker.goalResults().at(-1)).toMatchObject({ outcome: "unresolved", reason: "conflicting-goal-matches" });
  });

  it.each(["revoke", "complete", "expire"] as const)("rechecks policy %s after the durable claim and before dispatch", async (change) => {
    const { home, inert, writeGoal, goalClaims } = storage();
    writeGoal(goalDocument(inert));
    let clock = NOW;
    const worker = start(home, () => clock);
    const request = providerRead(inert, "req-recheck");
    const host = fakeHost(request, {
      onRefresh: (agentId, count) => {
        if (agentId === AGENT && count === 2) {
          if (change === "revoke") writeGoal({ ...goalDocument(inert), goals: [{ ...goalDocument(inert).goals[0], state: "revoked" }] });
          else if (change === "complete") writeGoal({ ...goalDocument(inert), goals: [{ ...goalDocument(inert).goals[0], state: "completed" }] });
          else clock = Date.parse(EXPIRES);
        }
      },
    });
    await runWith(worker, observationFor(request), host.context);
    expect(host.respondCalls).toHaveLength(0);
    expect(host.state.agents.get(AGENT)!.snapshot.pendingPermissions).toHaveLength(1);
    expect(worker.goalResults().at(-1)).toMatchObject({
      outcome: "stale",
      reason: change === "expire" ? "goal-expired" : change === "revoke" ? "goal-revoked-or-completed" : "goal-revoked-or-completed",
    });
    expect(goalClaims()).toMatchObject([{ state: "uncertain", outcome: "stale" }]);
  });

  it("refuses an operator deny pin conflicting with an active goal before use", async () => {
    const { home, inert, writeGoal, writePins, goalClaims } = storage();
    writeGoal(goalDocument(inert));
    const request = providerRead(inert, "req-deny-conflict");
    const pin = {
      scope: { serverId: SERVER, workspaceId: WORKSPACE, agentId: AGENT, provider: "opencode", sessionId: SESSION },
      requestHash: questionRequestHash(request), expiresAt: EXPIRES, response: DENY,
    };
    const worker = start(home);
    const host = fakeHost(request, {
      onRefresh: (agentId, count) => {
        if (agentId === AGENT && count === 1) writePins({ version: 1, enabled: true, rules: [pin] });
      },
    });
    await runWith(worker, observationFor(request), host.context);
    expect(host.respondCalls).toHaveLength(0);
    expect(host.state.agents.get(AGENT)!.snapshot.pendingPermissions).toHaveLength(1);
    expect(worker.goalResults().at(-1)).toMatchObject({ outcome: "unresolved", reason: "operator-denial-conflict" });
    expect(goalClaims()).toMatchObject([{ state: "uncertain", outcome: "denied-conflict" }]);

    // An already-known active deny pin is answered by the exact pin owner, never by the goal.
    rmSync(join(home, "plugin-state"), { recursive: true, force: true });
    const host2 = fakeHost(request);
    const restarted = start(home);
    await runWith(restarted, observationFor(request), host2.context);
    expect(host2.respondCalls).toEqual([{ agentId: AGENT, input: { requestId: request.id, response: DENY } }]);
    expect(goalClaims()).toEqual([]);
  });

  it("fails closed on conflicting exact pin authority before use for goal allow and handoff", async () => {
    for (const route of [false, true] as const) {
      const { home, inert, writeGoal, writePins, goalClaims, pinFile } = storage();
      writeGoal(goalDocument(inert, route ? { route: { executor: EXECUTOR, reference: "goal-review-rev-1" } } : {}));
      const request = providerRead(inert, `req-pin-conflict-${route ? "route" : "allow"}`);
      const scope = { serverId: SERVER, workspaceId: WORKSPACE, agentId: AGENT, provider: "opencode", sessionId: SESSION };
      const pin = { scope, requestHash: questionRequestHash(request), expiresAt: EXPIRES };
      writePins({ version: 1, enabled: true, rules: [{ ...pin, response: DENY }, { ...pin, response: ALLOW_ONCE }] });
      expect(readPinnedDispositions(pinFile, NOW)).toEqual({ status: "invalid", pins: [] });
      const worker = start(home);
      const host = fakeHost(request, { executor: route });
      await runWith(worker, observationFor(request), host.context);
      expect(host.respondCalls).toHaveLength(0);
      expect(host.sendCalls).toHaveLength(0);
      expect(worker.goalResults().at(-1)).toMatchObject({ outcome: "unresolved", reason: "pin-policy-invalid" });
      expect(goalClaims()).toEqual([]);
      expect(host.state.agents.get(AGENT)!.snapshot.pendingPermissions).toHaveLength(1);
      worker.close();
    }
  });

  it.each([false, true])("fails closed when exact pin authority becomes untrusted during %s goal verification", async (route) => {
    for (const invalid of ["conflict", "malformed"] as const) {
      const { home, inert, writeGoal, writePins, goalClaims } = storage();
      writeGoal(goalDocument(inert, route ? { route: { executor: EXECUTOR, reference: "goal-review-rev-1" } } : {}));
      const request = providerRead(inert, `req-pin-final-${route ? "route" : "allow"}-${invalid}`);
      const scope = { serverId: SERVER, workspaceId: WORKSPACE, agentId: AGENT, provider: "opencode", sessionId: SESSION };
      const pin = { scope, requestHash: questionRequestHash(request), expiresAt: EXPIRES };
      const writeInvalid = () => writePins(invalid === "conflict"
        ? { version: 1, enabled: true, rules: [{ ...pin, response: DENY }, { ...pin, response: ALLOW_ONCE }] }
        : "{");
      const worker = start(home);
      const host = fakeHost(request, {
        executor: route,
        onRefresh: (agentId, count) => {
          if ((route ? EXECUTOR_AGENT : AGENT) === agentId && count === (route ? 1 : 2)) writeInvalid();
        },
      });
      await runWith(worker, observationFor(request), host.context);
      expect(host.respondCalls).toHaveLength(0);
      expect(host.sendCalls).toHaveLength(0);
      expect(worker.goalResults().at(-1)).toMatchObject({ outcome: "unresolved", reason: "pin-policy-invalid" });
      if (route) expect(goalClaims()).toEqual([]);
      else expect(goalClaims()).toMatchObject([{ state: "uncertain", outcome: "denied-conflict" }]);
      expect(host.state.agents.get(AGENT)!.snapshot.pendingPermissions).toHaveLength(1);
      worker.close();
    }
  });

  it("respects a manual resolution between claim and dispatch with no send", async () => {
    const { home, inert, writeGoal, goalClaims } = storage();
    writeGoal(goalDocument(inert));
    const worker = start(home);
    const request = providerRead(inert, "req-manual");
    const host = fakeHost(request, {
      onRefresh: (agentId, count, state) => {
        if (agentId === AGENT && count === 2) state.agents.get(AGENT)!.snapshot.pendingPermissions = [];
      },
    });
    await runWith(worker, observationFor(request), host.context);
    expect(host.respondCalls).toHaveLength(0);
    expect(worker.goalResults().at(-1)).toMatchObject({ outcome: "already-resolved", reason: "request-no-longer-pending" });
    expect(goalClaims()).toMatchObject([{ state: "uncertain", outcome: "already-resolved" }]);
  });

  it("re-reads actor and pending request after final placement and refuses cleared, changed or denied direct requests", async () => {
    for (const mutation of ["clear", "changed", "denied"] as const) {
      const { home, inert, writeGoal, goalClaims } = storage();
      writeGoal(goalDocument(inert));
      const worker = start(home);
      const request = providerRead(inert, `req-direct-final-${mutation}`);
      const host = fakeHost(request, {
        onWorkspaceRefresh: (workspaceId, count, state) => {
          if (workspaceId !== WORKSPACE || count !== 2) return;
          if (mutation === "clear") state.agents.get(AGENT)!.snapshot.pendingPermissions = [];
          else if (mutation === "changed") state.agents.get(AGENT)!.snapshot.pendingPermissions = [
            providerRead(inert, request.id, { tool: { messageID: "m-changed-final", callID: "c-changed-final" } }),
          ];
          else state.agents.get(AGENT)!.snapshot.pendingPermissions = [
            { ...request, actions: [denyAction, alwaysAction] },
          ];
        },
      });
      await runWith(worker, observationFor(request), host.context);
      expect(host.respondCalls).toHaveLength(0);
      expect(host.sendCalls).toHaveLength(0);
      expect(worker.goalResults().at(-1)).toMatchObject({
        outcome: mutation === "clear" ? "already-resolved" : "mismatched",
        reason: mutation === "clear" ? "request-no-longer-pending" : "pending-request-changed",
      });
      expect(goalClaims()).toMatchObject([{ state: "uncertain", outcome: mutation === "clear" ? "already-resolved" : "mismatched" }]);
      worker.close();
    }
    const control = storage();
    control.writeGoal(goalDocument(control.inert));
    const controlWorker = start(control.home);
    const controlRequest = providerRead(control.inert, "req-direct-final-control");
    const controlHost = fakeHost(controlRequest);
    await runWith(controlWorker, observationFor(controlRequest), controlHost.context);
    expect(controlHost.respondCalls).toHaveLength(1);
    expect(controlHost.respondCalls[0]!.input).toEqual({ requestId: controlRequest.id, response: ALLOW_ONCE });
    controlWorker.close();
  });

  it("does not respond when a direct request is cancelled at the final read, while a positive control responds once", async () => {
    for (const timing of ["during-final-placement", "after-final-actor-read"] as const) {
      const { home, inert, writeGoal, goalClaims } = storage();
      writeGoal(goalDocument(inert));
      const worker = start(home);
      const request = providerRead(inert, `req-direct-cancel-${timing}`);
      let abort = () => {};
      const host = fakeHost(request, {
        onWorkspaceRefresh: (workspaceId, count) => {
          if (timing === "during-final-placement" && workspaceId === WORKSPACE && count === 2) queueMicrotask(() => abort());
        },
        onRefresh: (agentId, count) => {
          if (timing === "after-final-actor-read" && agentId === AGENT && count === 3) {
            queueMicrotask(() => queueMicrotask(() => abort()));
          }
        },
      });
      abort = host.abort;
      await runWith(worker, observationFor(request), host.context);
      expect(host.signal.aborted).toBe(true);
      expect(host.respondCalls).toHaveLength(0);
      expect(host.sendCalls).toHaveLength(0);
      expect(host.state.agents.get(AGENT)!.snapshot.pendingPermissions).toHaveLength(1);
      if (timing === "during-final-placement") {
        expect(worker.goalResults().at(-1)).toMatchObject({ outcome: "uncertain", reason: "workspace-not-read" });
        expect(goalClaims()).toMatchObject([{ state: "uncertain", outcome: "uncertain" }]);
      } else {
        expect(worker.goalResults().at(-1)).toMatchObject({ outcome: "stale", reason: "request-cancelled" });
        expect(goalClaims()).toMatchObject([{ state: "uncertain", outcome: "stale" }]);
      }
      worker.close();
    }

    const control = storage();
    control.writeGoal(goalDocument(control.inert));
    const controlWorker = start(control.home);
    const controlRequest = providerRead(control.inert, "req-direct-cancel-control");
    const controlHost = fakeHost(controlRequest);
    await runWith(controlWorker, observationFor(controlRequest), controlHost.context);
    expect(controlHost.signal.aborted).toBe(false);
    expect(controlHost.respondCalls).toEqual([{ agentId: AGENT, input: { requestId: controlRequest.id, response: ALLOW_ONCE } }]);
    controlWorker.close();
  });

  it("does not resend after an ambiguous send, lost reply or restart", async () => {
    for (const mode of ["throw", "never-clear"] as const) {
      const base = storage();
      base.writeGoal(goalDocument(base.inert));
      const request = providerRead(base.inert, `req-${mode}`);
      const worker = start(base.home);
      const host = fakeHost(request, mode === "throw" ? { respondError: new Error("ambiguous transport") } : { neverClearPending: true });
      await runWith(worker, observationFor(request), host.context);
      expect(host.respondCalls).toHaveLength(1);
      expect(worker.goalResults().at(-1)?.outcome).toBe("uncertain");
      expect(base.goalClaims()).toMatchObject([{ state: "uncertain" }]);
      worker.close();
      const restartedHost = fakeHost(request);
      const restarted = start(base.home);
      await runWith(restarted, observationFor(request), restartedHost.context);
      expect(restartedHost.respondCalls).toHaveLength(0);
      expect(restarted.goalResults().at(-1)?.outcome).toBe("uncertain");
    }
  });

  it("coordinates goal and exact pin owners across restart and overlapping workers so one request is sent once", async () => {
    const { home, inert, writeGoal, writePins } = storage();
    const request = providerRead(inert, "req-shared");
    writePins({ version: 1, enabled: true, rules: [{
      scope: { serverId: SERVER, workspaceId: WORKSPACE, agentId: AGENT, provider: "opencode", sessionId: SESSION },
      requestHash: questionRequestHash(request), expiresAt: EXPIRES, response: ALLOW_ONCE,
    }] });
    writeGoal(goalDocument(inert));
    const host = fakeHost(request);
    const first = start(home);
    await runWith(first, observationFor(request), host.context);
    expect(host.respondCalls).toHaveLength(1);
    first.close();
    host.setPending(request);
    const replay = start(home);
    await runWith(replay, observationFor(request), host.context);
    expect(host.respondCalls).toHaveLength(1);
    replay.close();

    rmSync(join(home, "plugin-state"), { recursive: true, force: true });
    writePins({ version: 1, enabled: false, rules: [] });
    const second = providerRead(inert, "req-goal-then-pin");
    const goalOnly = start(home);
    const host2 = fakeHost(second);
    await runWith(goalOnly, observationFor(second), host2.context);
    expect(host2.respondCalls).toHaveLength(1);
    goalOnly.close();
    writePins({ version: 1, enabled: true, rules: [{
      scope: { serverId: SERVER, workspaceId: WORKSPACE, agentId: AGENT, provider: "opencode", sessionId: SESSION },
      requestHash: questionRequestHash(second), expiresAt: EXPIRES, response: ALLOW_ONCE,
    }] });
    host2.setPending(second);
    const replay2 = start(home);
    await runWith(replay2, observationFor(second), host2.context);
    expect(host2.respondCalls).toHaveLength(1);
    expect(replay2.goalResults().at(-1)?.outcome).toBe("stale");

    // Overlapping workers racing on a fresh goal request: SQLite transaction claims leave one sender.
    rmSync(join(home, "plugin-state"), { recursive: true, force: true });
    writePins({ version: 1, enabled: false, rules: [] });
    const raceRequest = providerRead(inert, "req-race");
    const raceHost = fakeHost(raceRequest);
    const left = start(home);
    const right = start(home);
    await Promise.all([
      runWith(left, observationFor(raceRequest), raceHost.context),
      runWith(right, observationFor(raceRequest), raceHost.context),
    ]);
    expect(raceHost.respondCalls.length).toBeLessThanOrEqual(1);
    expect(raceHost.respondCalls).toHaveLength(1);
  });

  it("keeps old v1 exact pins working when goals are absent, disabled or invalid, and stays inert otherwise", async () => {
    const { home, inert, writePins, goalClaims, writeGoal, goalFile, pinFile } = storage();
    const request = providerRead(inert, "req-pin");
    const pin = {
      scope: { serverId: SERVER, workspaceId: WORKSPACE, agentId: AGENT, provider: "opencode", sessionId: SESSION },
      requestHash: questionRequestHash(request), expiresAt: EXPIRES, response: ALLOW_ONCE,
    };
    writePins({ version: 1, enabled: true, rules: [pin] });
    for (const goal of [undefined, { ...goalDocument(inert), enabled: false }, "not-json"]) {
      if (goal !== undefined) writeGoal(goal);
      const worker = start(home);
      expect(worker.addHook).toHaveBeenCalledTimes(1);
      const host = fakeHost(request);
      await runWith(worker, observationFor(request), host.context);
      expect(host.respondCalls).toHaveLength(1);
      expect(host.respondCalls[0]!.input).toEqual({ requestId: request.id, response: ALLOW_ONCE });
      expect(worker.goalResults().at(-1)?.outcome).toBe("answered");
      expect(goalClaims()).toEqual([]);
      expect(readPinnedDispositions(pinFile, NOW)).toMatchObject({ status: "enabled" });
      worker.close();
      rmSync(join(home, "plugin-state"), { recursive: true, force: true });
    }
    rmSync(goalFile);
    rmSync(pinFile);
    const inactive = start(home);
    expect(inactive.addHook).not.toHaveBeenCalled();
    writeGoal("not-json");
    const invalidGoals = start(home);
    expect(invalidGoals.addHook).not.toHaveBeenCalled();
    expect(invalidGoals.lines.find((line) => line.event === SCOPED_GOAL_MODE_EVENT)).toMatchObject({ status: "invalid", registered: false });
  });
});

describe("verified route eligibility holds for manual handoff without automatic dispatch", () => {
  it("verifies an eligible route, sends nothing, answers nothing, consumes nothing and explains once", async () => {
    const { home, inert, writeGoal, goalClaims, unresolved, evidence } = storage();
    writeGoal(goalDocument(inert, { route: { executor: EXECUTOR, reference: "goal-review-rev-1" } }));
    const worker = start(home);
    const request = providerRead(inert, "req-route");
    const host = fakeHost(request, { executor: true });
    await runWith(worker, observationFor(request), host.context);

    // The declared executor and both project placements are still verified.
    expect(host.agentsRef).toHaveBeenCalledWith(EXECUTOR_AGENT);
    expect(host.refreshCalls.filter((agentId) => agentId === EXECUTOR_AGENT)).toHaveLength(1);
    expect(host.workspaceRefreshCounts[EXECUTOR_WORKSPACE]).toBe(1);
    // Paseo 0.21.5 has no atomic conditional dispatch bound to the caller request and receiver binding.
    expect(host.sendCalls).toHaveLength(0);
    expect(host.respondCalls).toHaveLength(0);
    expect(host.state.agents.get(AGENT)!.snapshot.pendingPermissions).toHaveLength(1);
    expect(goalClaims()).toEqual([]);
    expect(unresolved()).toMatchObject([{ goal_id: "goal-review", reason: ROUTE_HANDOFF_REASON }]);
    expect(evidence()).toEqual([expect.objectContaining({ event: "unresolved", outcome: "pending", detail: ROUTE_HANDOFF_MESSAGE })]);
    expect(worker.goalResults()).toHaveLength(1);
    const result = worker.goalResults()[0]!;
    expect(result).toMatchObject({
      outcome: "unresolved", reason: ROUTE_HANDOFF_REASON, message: ROUTE_HANDOFF_MESSAGE, handoff: "manual-original-session",
    });
    expect(result).not.toHaveProperty("clearance");
    expect(result).not.toHaveProperty("operationOutcome");
    const serialized = JSON.stringify([worker.lines, goalClaims(), evidence(), unresolved()]);
    for (const secret of [inert, "Read files", "goal-review-rev-1"]) {
      expect(serialized).not.toContain(secret);
    }

    // Repeated observation and restart keep the request pending, hold once and never send or consume a use.
    await runWith(worker, observationFor(request), host.context);
    expect(host.sendCalls).toHaveLength(0);
    expect(host.respondCalls).toHaveLength(0);
    expect(worker.goalResults()).toHaveLength(1);
    expect(unresolved()).toHaveLength(1);
    expect(evidence()).toHaveLength(1);
    expect(goalClaims()).toEqual([]);
    worker.close();

    const restartedHost = fakeHost(request, { executor: true });
    const restarted = start(home);
    await runWith(restarted, observationFor(request), restartedHost.context);
    expect(restartedHost.sendCalls).toHaveLength(0);
    expect(restartedHost.respondCalls).toHaveLength(0);
    expect(restartedHost.state.agents.get(AGENT)!.snapshot.pendingPermissions).toHaveLength(1);
    expect(restarted.goalResults()).toEqual([]);
    expect(goalClaims()).toEqual([]);
    expect(unresolved()).toHaveLength(1);
    expect(evidence()).toHaveLength(1);
    restarted.close();
  });

  it("never sends or answers when the approved executor drifts before or after the eligibility read", async () => {
    for (const timing of ["visible-at-read", "after-eligibility-read"] as const) {
      const executor = { ...EXECUTOR, parentAgentId: "agt-exec-parent" };
      const { home, inert, writeGoal, goalClaims } = storage();
      writeGoal(goalDocument(inert, { route: { executor, reference: "goal-review-rev-1" } }));
      const worker = start(home);
      const request = providerRead(inert, `req-route-executor-drift-${timing}`);
      const host = fakeHost(request, {
        executor: true,
        executorEnvelope: { topParent: "agt-exec-parent" },
        onRefresh: (agentId, _count, state) => {
          if (timing === "visible-at-read" && agentId === EXECUTOR_AGENT) {
            state.agents.get(EXECUTOR_AGENT)!.snapshot.parentAgentId = "agt-other-parent";
          }
        },
        onWorkspaceRefresh: (workspaceId, _count, state) => {
          if (timing === "after-eligibility-read" && workspaceId === EXECUTOR_WORKSPACE) {
            state.agents.get(EXECUTOR_AGENT)!.snapshot.parentAgentId = null;
          }
        },
      });
      await runWith(worker, observationFor(request), host.context);
      expect(host.sendCalls).toHaveLength(0);
      expect(host.respondCalls).toHaveLength(0);
      expect(host.state.agents.get(AGENT)!.snapshot.pendingPermissions).toHaveLength(1);
      expect(goalClaims()).toEqual([]);
      const result = worker.goalResults().at(-1)!;
      expect(result.outcome).not.toBe("routed");
      expect(result.outcome).not.toBe("answered");
      if (timing === "visible-at-read") {
        expect(result).toMatchObject({ outcome: "mismatched", reason: "executor-parent-envelope-mismatch" });
      } else {
        expect(result).toMatchObject({ outcome: "unresolved", reason: ROUTE_HANDOFF_REASON, message: ROUTE_HANDOFF_MESSAGE });
      }
      worker.close();
    }
  });

  it("shows the host limit in pending questions and refuses bulk acceptance for a routed goal", async () => {
    const { home, inert, writeGoal } = storage();
    writeGoal(goalDocument(inert, { route: { executor: EXECUTOR, reference: "goal-review-rev-1" } }));
    const request = providerRead(inert, "req-route-question");
    const goalAgent = {
      id: AGENT, provider: "opencode", workspaceId: WORKSPACE, cwd: CWD, title: "Fixture session", status: "running",
      parentAgentId: null, labels: {}, archivedAt: null, pendingPermissions: [request],
      persistence: { provider: "opencode", sessionId: SESSION },
      runtimeInfo: { provider: "opencode", sessionId: SESSION },
    };
    const goals = readScopedGoalPoliciesAtHome(home, NOW).goals;
    const items = pendingQuestionItems([goalAgent as never], { goals });
    expect(items).toEqual([expect.objectContaining({
      requestId: request.id, supported: false, response: null, label: "Needs the operator",
      title: "A permission request that needs your decision", reason: ROUTE_HANDOFF_MESSAGE,
    })]);
    expect(items[0]!.decision).toBeUndefined();

    const respond = vi.fn(async () => {});
    const client = {
      agents: {
        list: async () => ({ entries: [], pageInfo: { hasMore: false, nextCursor: null, prevCursor: null } }),
        ref: () => ({ refresh: async () => ({ agent: goalAgent }), respondToPermission: respond }),
      },
    };
    const service = createSessionQuestionsService(client as never, {
      confirmMs: 0, pollMs: 0, wait: async () => {},
      readGoals: () => readScopedGoalPoliciesAtHome(home, NOW),
    });
    const accepted = await service.accept({ items: [{ agentId: AGENT, requestId: request.id, hash: questionRequestHash(request) }] });
    expect(respond).not.toHaveBeenCalled();
    expect(accepted.results[0]).toMatchObject({ outcome: "unsupported", message: ROUTE_HANDOFF_MESSAGE });
  });

  it("refuses a route when the verified executor is in another project and only for the exact approved target", async () => {
    const otherProject = "prj-other";
    const { home, inert, writeGoal, goalClaims } = storage();
    writeGoal(goalDocument(inert, { route: { executor: { ...EXECUTOR, projectId: otherProject }, reference: "goal-review-rev-1" } }));
    const worker = start(home);
    const request = providerRead(inert, "req-route-cross-project");
    const host = fakeHost(request, {
      executor: true,
      workspacesData: {
        [WORKSPACE]: { id: WORKSPACE, projectId: PROJECT, archivingAt: null },
        [EXECUTOR_WORKSPACE]: { id: EXECUTOR_WORKSPACE, projectId: otherProject, archivingAt: null },
      },
    });
    await runWith(worker, observationFor(request), host.context);
    expect(host.sendCalls).toHaveLength(0);
    expect(host.respondCalls).toHaveLength(0);
    expect(worker.goalResults().at(-1)).toMatchObject({ outcome: "mismatched", reason: "executor-project-mismatch" });
    expect(goalClaims()).toEqual([]);
    expect(host.state.agents.get(AGENT)!.snapshot.pendingPermissions).toHaveLength(1);

    const outside = join(dirname(inert), "outside-route.txt");
    writeFileSync(outside, "inert outside route target\n", { mode: 0o600 });
    const scopeWorker = start(home);
    const outsideRequest = providerRead(outside, "req-route-outside");
    const scopeHost = fakeHost(outsideRequest, { executor: true });
    await runWith(scopeWorker, observationFor(outsideRequest), scopeHost.context);
    expect(scopeHost.sendCalls).toHaveLength(0);
    expect(scopeHost.respondCalls).toHaveLength(0);
    expect(scopeWorker.goalResults().at(-1)).toMatchObject({ outcome: "unresolved", reason: "outside-approved-goal-scope" });
    expect(goalClaims()).toEqual([]);
  });

  it.each([
    ["same actor as executor", { executor: { ...ACTOR } }, "executor-not-independent"],
    ["wrong executor session", { executor: { ...EXECUTOR, sessionId: "ses-other" } }, "executor-session-or-workspace-mismatch"],
    ["wrong executor project", { executor: { ...EXECUTOR } }, "workspace-project-mismatch"],
    ["missing executor host read", { executor: { ...EXECUTOR, agentId: "agt-missing" } }, "executor-snapshot-unread"],
    ["wrong executor parent", { executor: { ...EXECUTOR, parentAgentId: "agt-parent" } }, "executor-parent-envelope-mismatch"],
  ] as const)("refuses route with %s without sending or answering", async (_name, options, reason) => {
    const { home, inert, writeGoal, goalClaims } = storage();
    writeGoal(goalDocument(inert, { route: { executor: options.executor, reference: "goal-review-rev-1" } }));
    const worker = start(home);
    const request = providerRead(inert, "req-route-refuse");
    const host = fakeHost(request, { executor: true });
    if (reason === "workspace-project-mismatch") {
      (host.context.paseo as { workspaces: { ref: (id: string) => { refresh: () => Promise<unknown> } } }).workspaces.ref = (id: string) => ({
        refresh: async () => id === EXECUTOR_WORKSPACE ? { id, projectId: "prj-other", archivingAt: null } : { id, projectId: PROJECT, archivingAt: null },
      });
    }
    await runWith(worker, observationFor(request), host.context);
    expect(host.respondCalls).toHaveLength(0);
    expect(host.sendCalls).toHaveLength(0);
    expect(worker.goalResults().at(-1)).toMatchObject({ outcome: expect.not.stringMatching(/routed|answered/), reason });
    expect(goalClaims()).toEqual([]);
    expect(host.state.agents.get(AGENT)!.snapshot.pendingPermissions).toHaveLength(1);
  });

  it("rechecks route policy and deny conflicts before holding, without consuming or sending", async () => {
    for (const change of ["deny-pin", "revoke"] as const) {
      const { home, inert, writeGoal, writePins, goalClaims, unresolved } = storage();
      const request = providerRead(inert, `req-route-stale-${change}`);
      writeGoal(goalDocument(inert, { route: { executor: EXECUTOR, reference: "goal-review-rev-1" } }));
      const worker = start(home);
      const host = fakeHost(request, {
        executor: true,
        onRefresh: (agentId) => {
          if (agentId !== EXECUTOR_AGENT) return;
          if (change === "deny-pin") {
            writePins({ version: 1, enabled: true, rules: [{
              scope: { serverId: SERVER, workspaceId: WORKSPACE, agentId: AGENT, provider: "opencode", sessionId: SESSION },
              requestHash: questionRequestHash(request), expiresAt: EXPIRES, response: DENY,
            }] });
          } else {
            const routeDocument = goalDocument(inert, { route: { executor: EXECUTOR, reference: "goal-review-rev-1" } });
            writeGoal({ ...routeDocument, goals: [{ ...routeDocument.goals[0], state: "revoked" }] });
          }
        },
      });
      await runWith(worker, observationFor(request), host.context);
      expect(host.sendCalls).toHaveLength(0);
      expect(host.respondCalls).toHaveLength(0);
      expect(host.state.agents.get(AGENT)!.snapshot.pendingPermissions).toHaveLength(1);
      expect(goalClaims()).toEqual([]);
      expect(worker.goalResults().at(-1)).toMatchObject(change === "deny-pin"
        ? { outcome: "unresolved", reason: "operator-denial-conflict" }
        : { outcome: "stale", reason: "goal-revoked-or-completed" });
      expect(unresolved()).toMatchObject([{ reason: change === "deny-pin" ? "operator-denial-conflict" : "goal-revoked-or-completed" }]);
      worker.close();
    }
  });
});

describe("conservative Questions route hold and ordinary controls", () => {
  type QuestionAgent = {
    id: string; provider: string; workspaceId: string; cwd: string; title: string; status: string;
    parentAgentId: string | null; labels: Record<string, string>; archivedAt: null;
    pendingPermissions: ProviderRequest[];
    persistence: { provider: string; sessionId: string };
    runtimeInfo: { provider: string; sessionId: string };
  };
  const routePatch = { route: { executor: EXECUTOR, reference: "goal-review-rev-1" } };
  const questionAgent = (request: ProviderRequest, patch: Partial<QuestionAgent> = {}): QuestionAgent => ({
    id: AGENT, provider: "opencode", workspaceId: WORKSPACE, cwd: CWD, title: "Fixture session", status: "running",
    parentAgentId: null, labels: {}, archivedAt: null, pendingPermissions: [request],
    persistence: { provider: "opencode", sessionId: SESSION },
    runtimeInfo: { provider: "opencode", sessionId: SESSION },
    ...patch,
  });
  const questionsHost = (agent: QuestionAgent, readGoals: () => ScopedGoalRead) => {
    const current = structuredClone(agent);
    const respond = vi.fn(async (input: { requestId: string; response: unknown }) => {
      current.pendingPermissions = current.pendingPermissions.filter((entry) => entry.id !== input.requestId);
    });
    const client = {
      agents: {
        list: async () => ({ entries: [{ agent: current }], pageInfo: { hasMore: false, nextCursor: null, prevCursor: null } }),
        ref: () => ({ refresh: async () => ({ agent: current }), respondToPermission: respond }),
      },
    };
    const service = createSessionQuestionsService(client as never, {
      confirmMs: 0, pollMs: 0, wait: async () => {}, readGoals,
    });
    return { service, respond, current };
  };
  type IncompleteCase = {
    readonly name: string;
    readonly mutate: (request: ProviderRequest, paths: { inert: string; outside: string }) => ProviderRequest;
    readonly agentPatch?: Partial<QuestionAgent>;
  };
  const incompleteCases: readonly IncompleteCase[] = [
    { name: "missing detail", mutate: (request: ProviderRequest) => {
      const next = structuredClone(request);
      delete next.detail;
      return next;
    } },
    { name: "only permanent allowance", mutate: (request: ProviderRequest) => ({
      ...request, actions: request.actions.filter((action) => action.id !== "allow_once"),
    }) },
    { name: "dangerous one-shot variant", mutate: (request: ProviderRequest) => ({
      ...request, actions: request.actions.map((action) => action.id === "allow_once" ? { ...action, variant: "danger" } : action),
    }) },
    { name: "ambiguous target", mutate: (request: ProviderRequest, paths: { inert: string; outside: string }) => {
      const next = structuredClone(request);
      next.input.patterns = [paths.inert, paths.outside];
      next.detail = { ...next.detail!, input: { ...(next.detail!.input as Record<string, unknown>), patterns: [paths.inert, paths.outside] } };
      return next;
    } },
    { name: "no target", mutate: (request: ProviderRequest) => {
      const next = structuredClone(request);
      next.input.patterns = [];
      next.detail = { ...next.detail!, input: { ...(next.detail!.input as Record<string, unknown>), patterns: [] } };
      return next;
    } },
    { name: "new request and tool id", mutate: (request: ProviderRequest) => {
      const next = structuredClone(request);
      next.id = "req-route-shape-new-id";
      next.input.tool = { messageID: "m-new-shape", callID: "c-new-shape" };
      next.detail = { ...next.detail!, input: { ...(next.detail!.input as Record<string, unknown>), tool: next.input.tool } };
      return next;
    } },
    { name: "conflicting session", mutate: (request: ProviderRequest) => request, agentPatch: {
      persistence: { provider: "opencode", sessionId: "ses-drifted" },
      runtimeInfo: { provider: "opencode", sessionId: "ses-other-drifted" },
    } },
    { name: "conflicting parent labels", mutate: (request: ProviderRequest) => request, agentPatch: {
      labels: { "paseo.parent-agent-id": "agt-other-parent" },
    } },
    { name: "workspace drift", mutate: (request: ProviderRequest) => request, agentPatch: { workspaceId: "wks-drifted" } },
  ];

  it.each(incompleteCases)("holds $name in both Questions list and actual accept", async ({ name, mutate, agentPatch }) => {
    const { home, inert, writeGoal } = storage();
    writeGoal(goalDocument(inert, routePatch));
    const outside = join(dirname(inert), "outside-shape.txt");
    const base = providerRead(inert, `req-route-shape-${name.replace(/\W+/g, "-")}`);
    const request = mutate(base, { inert, outside });
    const agent = questionAgent(request, agentPatch);
    const { service, respond, current } = questionsHost(agent, () => readScopedGoalPoliciesAtHome(home, NOW));
    const listing = await service.read();
    expect(listing.items).toEqual([expect.objectContaining({
      requestId: request.id, supported: false, response: null, label: "Needs the operator",
      title: "A permission request that needs your decision", reason: ROUTE_HANDOFF_MESSAGE,
    })]);
    expect(listing.items[0]!.decision).toBeUndefined();
    const accepted = await service.accept({ items: [{ agentId: AGENT, requestId: request.id, hash: questionRequestHash(request) }] });
    expect(respond).not.toHaveBeenCalled();
    expect(accepted.results[0]).toMatchObject({ outcome: "unsupported", message: ROUTE_HANDOFF_MESSAGE });
    expect(current.pendingPermissions).toHaveLength(1);
  });

  it.each(incompleteCases.filter(({ agentPatch }) => agentPatch === undefined))(
    "route hook never auto-answers incomplete routed read ($name)", async ({ name, mutate }) => {
      const { home, inert, writeGoal, goalClaims } = storage();
      writeGoal(goalDocument(inert, routePatch));
      const outside = join(dirname(inert), "outside-hook-shape.txt");
      const request = mutate(providerRead(inert, `req-route-hook-${name.replace(/\W+/g, "-")}`), { inert, outside });
      const worker = start(home);
      const host = fakeHost(request, { executor: true });
      await runWith(worker, observationFor(request), host.context);
      expect(host.respondCalls).toHaveLength(0);
      expect(host.sendCalls).toHaveLength(0);
      expect(host.state.agents.get(AGENT)!.snapshot.pendingPermissions).toHaveLength(1);
      expect(goalClaims()).toEqual([]);
      worker.close();
    },
  );

  it("refuses forged bulk acceptance for an incomplete routed read without a listing", async () => {
    const { home, inert, writeGoal } = storage();
    writeGoal(goalDocument(inert, routePatch));
    const request = { ...providerRead(inert, "req-forged-bulk"), actions: [denyAction, alwaysAction] };
    const { service, respond, current } = questionsHost(questionAgent(request), () => readScopedGoalPoliciesAtHome(home, NOW));
    const accepted = await service.accept({ items: [{ agentId: AGENT, requestId: request.id, hash: questionRequestHash(request) }] });
    expect(respond).not.toHaveBeenCalled();
    expect(accepted.results[0]).toMatchObject({ outcome: "unsupported", message: ROUTE_HANDOFF_MESSAGE });
    expect(current.pendingPermissions).toHaveLength(1);
    const forged = await service.accept({ items: [{ agentId: AGENT, requestId: request.id, hash: "f".repeat(64) }] });
    expect(forged.results[0]).toMatchObject({ outcome: "changed" });
    expect(respond).not.toHaveBeenCalled();
  });

  it("holds reads when the policy read fails or is invalid", async () => {
    const { inert } = storage();
    for (const readGoals of [
      () => ({ status: "invalid" as const, goals: [] }),
      () => { throw new Error("policy unreadable"); },
    ] as (() => ScopedGoalRead)[]) {
      const request = providerRead(inert, "req-invalid-policy");
      const { service, respond, current } = questionsHost(questionAgent(request), readGoals);
      const listing = await service.read();
      expect(listing.items[0]).toMatchObject({
        supported: false, response: null, label: "Needs the operator", reason: ROUTE_POLICY_HOLD_MESSAGE,
      });
      const accepted = await service.accept({ items: [{ agentId: AGENT, requestId: request.id, hash: questionRequestHash(request) }] });
      expect(respond).not.toHaveBeenCalled();
      expect(accepted.results[0]).toMatchObject({ outcome: "unsupported", message: ROUTE_POLICY_HOLD_MESSAGE });
      expect(current.pendingPermissions).toHaveLength(1);
    }
  });

  it("preserves ordinary reads and questions without an active route on their caller", async () => {
    const controls = [
      { name: "absent policy", prepare: (_store: ReturnType<typeof storage>) => {} },
      { name: "direct goal without route", prepare: (store: ReturnType<typeof storage>) => store.writeGoal(goalDocument(store.inert)) },
      { name: "route for another caller", prepare: (store: ReturnType<typeof storage>) => store.writeGoal(
        goalDocument(store.inert, { route: routePatch.route, goal: { actor: { ...ACTOR, agentId: "agt-other" } } }),
      ) },
    ] as const;
    for (const control of controls) {
      const store = storage();
      control.prepare(store);
      const request = providerRead(store.inert, `req-control-${control.name.replace(/\W+/g, "-")}`);
      const { service, respond, current } = questionsHost(questionAgent(request), () => readScopedGoalPoliciesAtHome(store.home, NOW));
      const listing = await service.read();
      expect(listing.items[0], control.name).toMatchObject({ supported: true, response: ALLOW_ONCE, reason: null });
      expect(listing.items[0]!.decision, control.name).toBeUndefined();
      const accepted = await service.accept({ items: [{ agentId: AGENT, requestId: request.id, hash: questionRequestHash(request) }] });
      expect(respond, control.name).toHaveBeenCalledExactlyOnceWith({ requestId: request.id, response: ALLOW_ONCE });
      expect(accepted.results[0], control.name).toMatchObject({ outcome: "answered" });
      expect(current.pendingPermissions, control.name).toEqual([]);
    }

    const routed = storage();
    routed.writeGoal(goalDocument(routed.inert, routePatch));
    const question: ProviderRequest = {
      id: "req-ordinary-question", provider: "opencode", kind: "question", name: "AskUserQuestion", title: "Choose",
      input: { questions: [{ header: "Choice", question: "Which?", options: [{ label: "Wait (Recommended)" }] }] },
      actions: [{ id: "answer", label: "Answer", behavior: "allow", variant: "primary" }],
    };
    const { service, respond } = questionsHost(questionAgent(question), () => readScopedGoalPoliciesAtHome(routed.home, NOW));
    const listing = await service.read();
    expect(listing.items[0]).toMatchObject({ supported: true, reason: null });
    const accepted = await service.accept({ items: [{ agentId: AGENT, requestId: question.id, hash: questionRequestHash(question) }] });
    expect(respond).toHaveBeenCalledOnce();
    expect(accepted.results[0]).toMatchObject({ outcome: "answered" });
  });
});

describe("trusted Paseo home alias compatibility", () => {
  type HomeKind = "normal" | "alias";
  const kinds: readonly HomeKind[] = ["normal", "alias"];

  function privateRoot(prefix = "asma-9560-home-") {
    const root = realpathSync(mkdtempSync(join(tmpdir(), prefix)));
    cleanup.push(() => rmSync(root, { recursive: true, force: true }));
    return root;
  }

  function homeFixture(kind: HomeKind) {
    const root = privateRoot();
    const physical = join(root, "paseo-home");
    mkdirSync(physical, { mode: 0o700 });
    const alias = join(root, "paseo-home-link");
    if (kind === "alias") symlinkSync(physical, alias);
    const home = kind === "alias" ? alias : physical;
    const inert = join(root, "review.txt");
    writeFileSync(inert, "inert fixture; no test acts on this file\n", { mode: 0o600 });
    const config = join(physical, "plugin-config", "kontor");
    const goalFile = join(config, "scoped-permission-goals.json");
    const pinFile = join(config, "pinned-permission-dispositions.json");
    const claims = join(physical, "plugin-state", "kontor", "pinned-permission-dispositions-v1", "claims.sqlite");
    const write = (file: string, value: unknown) => {
      mkdirSync(dirname(file), { recursive: true });
      const next = file + ".next";
      writeFileSync(next, typeof value === "string" ? value : JSON.stringify(value), { mode: 0o600 });
      renameSync(next, file);
    };
    const rows = (query: string) => {
      if (!existsSync(claims)) return [] as Record<string, unknown>[];
      const db = new DatabaseSync(claims, { readOnly: true });
      try {
        return db.prepare(query).all().map((row) => ({ ...row })) as Record<string, unknown>[];
      } finally {
        db.close();
      }
    };
    return {
      root, physical, alias, home, config, goalFile, pinFile, claims, inert,
      writeGoal: (value: unknown) => write(goalFile, value),
      writePins: (value: unknown) => write(pinFile, value),
      goalClaims: () => rows("SELECT request_key, goal_id, revision, rule_id, step_key, action, executor_agent_id, message_id, state, outcome, confirmed_at FROM goal_claims ORDER BY rowid"),
      pinClaims: () => rows("SELECT pin_id, state FROM permission_claims ORDER BY rowid"),
    };
  }

  type ContributorAgent = ReturnType<typeof agentSnapshot> & {
    parentAgentId?: unknown;
    labels?: Record<string, string>;
    pendingPermissions: ProviderRequest[];
  };
  const questionAgentFor = (request: ProviderRequest, patch: Partial<ContributorAgent> = {}): ContributorAgent => ({
    ...agentSnapshot(AGENT, WORKSPACE, SESSION, CWD, [request], null, {}),
    ...patch,
  });

  function contributorQuestions(home: string, agent: ContributorAgent) {
    vi.stubEnv("PASEO_HOME", home);
    vi.stubEnv("KONTOR_PLUGIN_PASEO_HOME", "");
    const current = agent;
    const respond = vi.fn(async (input: { requestId: string; response: unknown }) => {
      current.pendingPermissions = current.pendingPermissions.filter((entry) => entry.id !== input.requestId);
    });
    const paseo = {
      agents: {
        list: async () => ({ requestId: "fixture", entries: [{ agent: current }], pageInfo: { hasMore: false, nextCursor: null, prevCursor: null } }),
        ref: () => ({ refresh: async () => ({ agent: current }), respondToPermission: respond }),
      },
    };
    type Handler = (input: unknown, context: { paseo: unknown }) => Promise<unknown>;
    const handlers = new Map<string, Handler>();
    const server = {
      handle: (contract: { name: string }, handler: Handler) => { handlers.set(contract.name, handler); },
    } as unknown as PluginServerContext;
    contributeSessionQuestions(server);
    const read = () => handlers.get("sessions.pending-questions")!(undefined, { paseo }) as Promise<PendingQuestions>;
    const accept = (input: AcceptQuestionsInput) =>
      handlers.get("sessions.accept-questions")!(input, { paseo }) as Promise<{ results: SessionQuestionResult[] }>;
    return { read, accept, respond, current };
  }

  function entryWorker(home: string, request: ProviderRequest, options: { betweenRegistrations?: () => void; kontrolPaseoHome?: string } = {}) {
    vi.stubEnv("PASEO_HOME", home);
    vi.stubEnv("KONTOR_PLUGIN_PASEO_HOME", options.kontrolPaseoHome ?? "");
    vi.spyOn(console, "log").mockImplementation(() => {});
    type EntryHandler = (input: unknown, context: { paseo: unknown }) => Promise<unknown>;
    const handlers = new Map<string, EntryHandler>();
    const handlerNames: string[] = [];
    const permissionHooks: Hook[] = [];
    const stop = plugin({
      addHook: (name: string, hook: Hook) => {
        if (name === "agent.permission.before") permissionHooks.push(hook);
        return () => {};
      },
      before: () => () => {},
      on: () => () => {},
      handle: (contract: { name: string }, handler: EntryHandler) => {
        handlerNames.push(contract.name);
        handlers.set(contract.name, handler);
        if (contract.name === "sessions.accept-questions") options.betweenRegistrations?.();
      },
      registerSettings: () => ({ read: async () => ({ status: "ready", revision: "fixture", values: {} }), subscribe: () => () => {} }),
    } as unknown as PluginServerContext);
    cleanup.push(() => stop());
    let pending: ProviderRequest[] = [request];
    const snapshot = (agentId: string) => {
      const receiver = agentId === EXECUTOR_AGENT;
      return agentSnapshot(
        agentId,
        receiver ? EXECUTOR_WORKSPACE : WORKSPACE,
        receiver ? EXECUTOR_SESSION : SESSION,
        receiver ? EXECUTOR_CWD : CWD,
        receiver ? [] : pending,
        null,
      );
    };
    const respond = vi.fn(async (input: { requestId: string; response: unknown }) => {
      pending = pending.filter((entry) => entry.id !== input.requestId);
    });
    const send = vi.fn(async () => {});
    const paseo = {
      hosts: { list: async () => ({ self: { serverId: SERVER } }) },
      workspaces: { ref: (workspaceId: string) => ({ refresh: async () => ({ id: workspaceId, projectId: PROJECT, archivingAt: null }) }) },
      agents: {
        list: async () => ({
          requestId: "fixture",
          entries: [{ agent: snapshot(AGENT) }],
          pageInfo: { hasMore: false, nextCursor: null, prevCursor: null },
        }),
        ref: (agentId: string) => ({
          address: { serverId: SERVER, agentId },
          refresh: async () => ({ agent: snapshot(agentId) }),
          respondToPermission: respond,
          send,
        }),
      },
    };
    const read = () =>
      handlers.get(readPendingQuestions.name)!(undefined, { paseo }) as Promise<PendingQuestions>;
    const accept = (item: ProviderRequest = request) =>
      handlers.get(acceptPendingQuestions.name)!({
        items: [{ agentId: AGENT, requestId: item.id, hash: questionRequestHash(item) }],
      }, { paseo }) as Promise<{ results: SessionQuestionResult[] }>;
    const run = async (item: ProviderRequest = request) => {
      pending = [item];
      for (const hook of permissionHooks) {
        await hook(observationFor(item), { paseo, signal: new AbortController().signal } as unknown as PluginHookContext);
      }
    };
    return { stop, handlerNames, registered: permissionHooks.length > 0, run, read, accept, respond, send, pending: () => pending };
  }

  const expectRejectedHome = (home: string, request: ProviderRequest) => {
    expect(readScopedGoalPoliciesAtHome(home, NOW)).toEqual({ status: "invalid", goals: [] });
    const worker = start(home);
    expect(worker.addHook).not.toHaveBeenCalled();
    worker.close();
    const q = contributorQuestions(home, questionAgentFor(request));
    return q.read().then(async (listing) => {
      expect(listing.items[0]).toMatchObject({
        supported: false, response: null, label: "Needs the operator", reason: ROUTE_POLICY_HOLD_MESSAGE,
      });
      const accepted = await q.accept({ items: [{ agentId: AGENT, requestId: request.id, hash: questionRequestHash(request) }] });
      expect(accepted.results[0]).toMatchObject({ outcome: "unsupported", message: ROUTE_POLICY_HOLD_MESSAGE });
      expect(q.respond).not.toHaveBeenCalled();
      expect(q.current.pendingPermissions).toHaveLength(1);
    });
  };

  const routePatch = { route: { executor: EXECUTOR, reference: "goal-review-rev-1" } };
  const pinFor = (request: ProviderRequest) => ({
    scope: { serverId: SERVER, workspaceId: WORKSPACE, agentId: AGENT, provider: "opencode", sessionId: SESSION },
    requestHash: questionRequestHash(request), expiresAt: EXPIRES, response: ALLOW_ONCE,
  });

  it.each(kinds)("keeps no-file ordinary bulk reads and inert startup working via %s home", async (kind) => {
    const fx = homeFixture(kind);
    expect(readScopedGoalPoliciesAtHome(fx.home, NOW)).toEqual({ status: "absent", goals: [] });
    const request = providerRead(fx.inert, `req-home-absent-${kind}`);
    const q = contributorQuestions(fx.home, questionAgentFor(request));
    const listing = await q.read();
    expect(listing.items[0]).toMatchObject({ supported: true, response: ALLOW_ONCE, reason: null });
    const accepted = await q.accept({ items: [{ agentId: AGENT, requestId: request.id, hash: questionRequestHash(request) }] });
    expect(accepted.results[0]).toMatchObject({ outcome: "answered" });
    expect(q.respond).toHaveBeenCalledExactlyOnceWith({ requestId: request.id, response: ALLOW_ONCE });
    expect(q.current.pendingPermissions).toEqual([]);
    const worker = start(fx.home);
    expect(worker.addHook).not.toHaveBeenCalled();
    expect(worker.lines).toEqual([]);
  });

  it.each(kinds)("answers a valid direct goal once per fresh round via %s home", async (kind) => {
    const fx = homeFixture(kind);
    fx.writeGoal(goalDocument(fx.inert, {
      maxSteps: 3,
      steps: [{ operation: "read", resource: { kind: "file", path: fx.inert }, action: "allow_once", maxUses: 2 }],
    }));
    expect(readScopedGoalPoliciesAtHome(fx.home, NOW)).toMatchObject({ status: "enabled" });
    const worker = start(fx.home);
    expect(worker.addHook).toHaveBeenCalledExactlyOnceWith("agent.permission.before", expect.any(Function));
    for (const id of [`req-home-direct-${kind}-1`, `req-home-direct-${kind}-2`]) {
      const request = providerRead(fx.inert, id);
      const host = fakeHost(request);
      await runWith(worker, observationFor(request), host.context);
      expect(host.respondCalls).toHaveLength(1);
      expect(host.respondCalls[0]!.input).toEqual({ requestId: request.id, response: ALLOW_ONCE });
      expect(worker.goalResults().at(-1)?.outcome).toBe("answered");
    }
    expect(fx.goalClaims()).toHaveLength(2);
    expect(fx.goalClaims().every((row) => row.state === "confirmed")).toBe(true);
    worker.close();
  });

  it.each(kinds)("answers an exact v1 pin once via %s home", async (kind) => {
    const fx = homeFixture(kind);
    const request = providerRead(fx.inert, `req-home-pin-${kind}`);
    fx.writePins({ version: 1, enabled: true, rules: [pinFor(request)] });
    const worker = start(fx.home);
    expect(worker.addHook).toHaveBeenCalledExactlyOnceWith("agent.permission.before", expect.any(Function));
    const host = fakeHost(request);
    await runWith(worker, observationFor(request), host.context);
    expect(host.respondCalls).toEqual([{ agentId: AGENT, input: { requestId: request.id, response: ALLOW_ONCE } }]);
    expect(worker.goalResults().at(-1)?.outcome).toBe("answered");
    expect(fx.pinClaims()).toMatchObject([{ state: "confirmed" }]);
    expect(fx.goalClaims()).toEqual([]);
    worker.close();
  });

  it.each(kinds)("holds invalid policy files as invalid and not absent via %s home", async (kind) => {
    const fx = homeFixture(kind);
    fx.writeGoal("{ not valid json");
    expect(readScopedGoalPoliciesAtHome(fx.home, NOW)).toEqual({ status: "invalid", goals: [] });
    const request = providerRead(fx.inert, `req-home-invalid-${kind}`);
    const q = contributorQuestions(fx.home, questionAgentFor(request));
    const listing = await q.read();
    expect(listing.items[0]).toMatchObject({
      supported: false, response: null, label: "Needs the operator", reason: ROUTE_POLICY_HOLD_MESSAGE,
    });
    const accepted = await q.accept({ items: [{ agentId: AGENT, requestId: request.id, hash: questionRequestHash(request) }] });
    expect(accepted.results[0]).toMatchObject({ outcome: "unsupported", message: ROUTE_POLICY_HOLD_MESSAGE });
    expect(q.respond).not.toHaveBeenCalled();
    expect(q.current.pendingPermissions).toHaveLength(1);
    const worker = start(fx.home);
    expect(worker.addHook).not.toHaveBeenCalled();
    expect(worker.lines.find((line) => line.event === SCOPED_GOAL_MODE_EVENT)).toMatchObject({ status: "invalid", registered: false });
  });

  it.each(kinds)("holds complete and incomplete routed reads in Questions list and accept via %s home", async (kind) => {
    const fx = homeFixture(kind);
    fx.writeGoal(goalDocument(fx.inert, routePatch));
    expect(readScopedGoalPoliciesAtHome(fx.home, NOW)).toMatchObject({ status: "enabled" });
    const variants: { name: string; mutate: (request: ProviderRequest) => ProviderRequest; agentPatch?: Partial<ContributorAgent> }[] = [
      { name: "complete", mutate: (request) => request },
      { name: "missing detail", mutate: (request) => {
        const next = structuredClone(request);
        delete next.detail;
        return next;
      } },
      { name: "permanent allowance only", mutate: (request) => ({
        ...request, actions: request.actions.filter((action) => action.id !== "allow_once"),
      }) },
      { name: "ambiguous target", mutate: (request) => {
        const next = structuredClone(request);
        const targets = [fx.inert, join(fx.root, "outside.txt")];
        next.input.patterns = targets;
        next.detail = { ...next.detail!, input: { ...(next.detail!.input as Record<string, unknown>), patterns: targets } };
        return next;
      } },
      { name: "session drift", mutate: (request) => request, agentPatch: {
        persistence: { provider: "opencode", sessionId: "ses-drifted" },
        runtimeInfo: { provider: "opencode", sessionId: "ses-other-drifted" },
      } },
    ];
    for (const variant of variants) {
      const request = variant.mutate(providerRead(fx.inert, `req-home-route-${kind}-${variant.name.replace(/\W+/g, "-")}`));
      const q = contributorQuestions(fx.home, questionAgentFor(request, variant.agentPatch));
      const listing = await q.read();
      expect(listing.items[0], `${kind} ${variant.name}`).toMatchObject({
        supported: false, response: null, label: "Needs the operator", reason: ROUTE_HANDOFF_MESSAGE,
      });
      const accepted = await q.accept({ items: [{ agentId: AGENT, requestId: request.id, hash: questionRequestHash(request) }] });
      expect(accepted.results[0], `${kind} ${variant.name}`).toMatchObject({ outcome: "unsupported", message: ROUTE_HANDOFF_MESSAGE });
      expect(q.respond, `${kind} ${variant.name}`).not.toHaveBeenCalled();
      expect(q.current.pendingPermissions, `${kind} ${variant.name}`).toHaveLength(1);
    }
  });

  it.each(kinds)("fails closed on startup home identity drift for the hook and Questions via %s home", async (kind) => {
    const fx = homeFixture(kind);
    const request = providerRead(fx.inert, `req-home-drift-hook-${kind}`);
    fx.writePins({ version: 1, enabled: true, rules: [pinFor(request)] });
    fx.writeGoal(goalDocument(fx.inert));
    const worker = start(fx.home);
    expect(worker.addHook).toHaveBeenCalledOnce();
    const host = fakeHost(request);
    await runWith(worker, observationFor(request), host.context);
    expect(host.respondCalls).toHaveLength(1);
    const next = providerRead(fx.inert, `req-home-drift-hook-${kind}-after`);
    const after = fakeHost(next);
    const replacement = join(fx.root, "replacement-home");
    mkdirSync(replacement, { mode: 0o700 });
    const writeReplacement = (name: string, value: unknown) => {
      const file = join(replacement, "plugin-config", "kontor", name);
      mkdirSync(dirname(file), { recursive: true });
      writeFileSync(file, JSON.stringify(value), { mode: 0o600 });
    };
    writeReplacement("scoped-permission-goals.json", goalDocument(fx.inert));
    writeReplacement("pinned-permission-dispositions.json", { version: 1, enabled: true, rules: [pinFor(next)] });
    if (kind === "alias") {
      unlinkSync(fx.alias);
      symlinkSync(replacement, fx.alias);
    } else {
      rmSync(fx.physical, { recursive: true, force: true });
      mkdirSync(fx.physical, { mode: 0o700 });
      const file = join(fx.physical, "plugin-config", "kontor", "scoped-permission-goals.json");
      mkdirSync(dirname(file), { recursive: true });
      writeFileSync(file, JSON.stringify(goalDocument(fx.inert)), { mode: 0o600 });
      const pinFile = join(fx.physical, "plugin-config", "kontor", "pinned-permission-dispositions.json");
      writeFileSync(pinFile, JSON.stringify({ version: 1, enabled: true, rules: [pinFor(next)] }), { mode: 0o600 });
    }
    await runWith(worker, observationFor(next), after.context);
    expect(after.respondCalls).toHaveLength(0);
    expect(after.state.agents.get(AGENT)!.snapshot.pendingPermissions).toHaveLength(1);
    worker.close();

    const absent = homeFixture(kind);
    const ordinary = providerRead(absent.inert, `req-home-drift-questions-${kind}`);
    const q = contributorQuestions(absent.home, questionAgentFor(ordinary));
    expect((await q.read()).items[0]).toMatchObject({ supported: true, response: ALLOW_ONCE });
    const replacement2 = join(absent.root, "replacement-home-2");
    mkdirSync(replacement2, { mode: 0o700 });
    const writeReplacement2 = (file: string, value: unknown) => {
      mkdirSync(dirname(file), { recursive: true });
      writeFileSync(file, JSON.stringify(value), { mode: 0o600 });
    };
    writeReplacement2(join(replacement2, "plugin-config", "kontor", "scoped-permission-goals.json"), goalDocument(absent.inert));
    if (kind === "alias") {
      unlinkSync(absent.alias);
      symlinkSync(replacement2, absent.alias);
    } else {
      rmSync(absent.physical, { recursive: true, force: true });
      mkdirSync(absent.physical, { mode: 0o700 });
      writeReplacement2(join(absent.physical, "plugin-config", "kontor", "scoped-permission-goals.json"), goalDocument(absent.inert));
    }
    const listing = await q.read();
    expect(listing.items[0]).toMatchObject({
      supported: false, response: null, label: "Needs the operator", reason: ROUTE_POLICY_HOLD_MESSAGE,
    });
    const accepted = await q.accept({ items: [{ agentId: AGENT, requestId: ordinary.id, hash: questionRequestHash(ordinary) }] });
    expect(accepted.results[0]).toMatchObject({ outcome: "unsupported", message: ROUTE_POLICY_HOLD_MESSAGE });
    expect(q.respond).not.toHaveBeenCalled();
  });

  it("accepts only a trusted protected home alias and rejects chain, relative, broken, file and writable-parent aliases", async () => {
    const makeAliasHome = () => {
      const root = privateRoot();
      const physical = join(root, "physical");
      mkdirSync(physical, { mode: 0o700 });
      const inert = join(root, "inert.txt");
      writeFileSync(inert, "inert\n", { mode: 0o600 });
      const config = join(physical, "plugin-config", "kontor");
      mkdirSync(config, { recursive: true });
      writeFileSync(join(config, "scoped-permission-goals.json"), JSON.stringify(goalDocument(inert)), { mode: 0o600 });
      return { root, physical, inert };
    };
    let sequence = 0;
    const rejectRequest = (inert: string) => providerRead(inert, `req-reject-alias-${++sequence}`);

    const relative = makeAliasHome();
    const relativeAlias = join(relative.root, "relative-alias");
    symlinkSync("physical", relativeAlias);
    await expectRejectedHome(relativeAlias, rejectRequest(relative.inert));

    const broken = makeAliasHome();
    const brokenAlias = join(broken.root, "broken-alias");
    symlinkSync(join(broken.root, "missing-target"), brokenAlias);
    await expectRejectedHome(brokenAlias, rejectRequest(broken.inert));

    const notDirectory = makeAliasHome();
    const fileAlias = join(notDirectory.root, "file-alias");
    symlinkSync(join(notDirectory.root, "inert.txt"), fileAlias);
    await expectRejectedHome(fileAlias, rejectRequest(notDirectory.inert));

    const chain = makeAliasHome();
    const intermediate = join(chain.root, "intermediate");
    symlinkSync(chain.physical, intermediate);
    const chainAlias = join(chain.root, "chain-alias");
    symlinkSync(intermediate, chainAlias);
    await expectRejectedHome(chainAlias, rejectRequest(chain.inert));

    const traversal = makeAliasHome();
    const traversalAlias = join(traversal.root, "traversal-alias");
    symlinkSync(`${traversal.root}/inner-link/../physical`, traversalAlias);
    symlinkSync(traversal.physical, join(traversal.root, "inner-link"));
    await expectRejectedHome(traversalAlias, rejectRequest(traversal.inert));

    const writableParent = makeAliasHome();
    const shared = join(writableParent.root, "shared");
    mkdirSync(shared, { mode: 0o700 });
    chmodSync(shared, 0o777);
    const aliasInWritable = join(shared, "alias");
    symlinkSync(writableParent.physical, aliasInWritable);
    await expectRejectedHome(aliasInWritable, rejectRequest(writableParent.inert));

    const writableTargetParent = makeAliasHome();
    const shared2 = join(writableTargetParent.root, "shared-target");
    mkdirSync(shared2, { mode: 0o700 });
    chmodSync(shared2, 0o777);
    const target = join(shared2, "target");
    mkdirSync(target, { mode: 0o700 });
    const config = join(target, "plugin-config", "kontor");
    mkdirSync(config, { recursive: true });
    writeFileSync(join(config, "scoped-permission-goals.json"), JSON.stringify(goalDocument(writableTargetParent.inert)), { mode: 0o600 });
    const safeAlias = join(writableTargetParent.root, "safe-alias");
    symlinkSync(target, safeAlias);
    await expectRejectedHome(safeAlias, rejectRequest(writableTargetParent.inert));

    const trustedRoot = privateRoot();
    const trustedPhysical = join(trustedRoot, "physical");
    mkdirSync(trustedPhysical, { mode: 0o700 });
    const trustedAlias = join(trustedRoot, "alias");
    symlinkSync(trustedPhysical, trustedAlias);
    expect(readScopedGoalPoliciesAtHome(trustedAlias, NOW)).toEqual({ status: "absent", goals: [] });

    // A root-owned system symlink such as macOS /var is not a user-owned untrusted chain.
    const rawRoot = mkdtempSync(join(tmpdir(), "asma-9560-raw-"));
    cleanup.push(() => rmSync(rawRoot, { recursive: true, force: true }));
    const rawPhysical = join(rawRoot, "physical");
    mkdirSync(rawPhysical, { mode: 0o700 });
    const rawAlias = join(rawRoot, "alias");
    symlinkSync(rawPhysical, rawAlias);
    expect(readScopedGoalPoliciesAtHome(rawAlias, NOW)).toEqual({ status: "absent", goals: [] });

    // A private user subdirectory below a root-owned sticky temp ancestor works; an alias directly in it does not.
    const stickyRoot = realpathSync("/tmp");
    const privateSubdir = mkdtempSync(join(stickyRoot, "asma-9560-sticky-"));
    cleanup.push(() => rmSync(privateSubdir, { recursive: true, force: true }));
    const stickyPhysical = join(privateSubdir, "physical");
    mkdirSync(stickyPhysical, { mode: 0o700 });
    const stickyAlias = join(privateSubdir, "alias");
    symlinkSync(stickyPhysical, stickyAlias);
    expect(readScopedGoalPoliciesAtHome(stickyAlias, NOW)).toEqual({ status: "absent", goals: [] });
    const directAlias = join(stickyRoot, `asma-9560-direct-${process.pid}-${Date.now()}`);
    cleanup.push(() => rmSync(directAlias, { force: true }));
    symlinkSync(stickyPhysical, directAlias);
    expect(readScopedGoalPoliciesAtHome(directAlias, NOW)).toEqual({ status: "invalid", goals: [] });
    const rawTmpSubdir = mkdtempSync(join("/tmp", "asma-9560-rawtmp-"));
    cleanup.push(() => rmSync(rawTmpSubdir, { recursive: true, force: true }));
    const rawTmpPhysical = join(rawTmpSubdir, "physical");
    mkdirSync(rawTmpPhysical, { mode: 0o700 });
    const rawTmpAlias = join(rawTmpSubdir, "alias");
    symlinkSync(rawTmpPhysical, rawTmpAlias);
    expect(readScopedGoalPoliciesAtHome(rawTmpAlias, NOW)).toEqual({ status: "absent", goals: [] });
  });

  it("rejects raw home traversal through the real plugin entry without hook, response, ledger or bulk read", async () => {
    const fx = homeFixture("normal");
    const nested = join(fx.root, "substitute", "nested");
    mkdirSync(nested, { recursive: true, mode: 0o700 });
    const middle = join(fx.root, "middle");
    symlinkSync(nested, middle);
    const configured = `${fx.root}/middle/../paseo-home`;
    const request = providerRead(fx.inert, "req-entry-traversal");
    fx.writeGoal(goalDocument(fx.inert));
    const worker = entryWorker(configured, request, {
      kontrolPaseoHome: fx.home,
      betweenRegistrations: () => {
        vi.stubEnv("PASEO_HOME", fx.home);
        vi.stubEnv("KONTOR_PLUGIN_PASEO_HOME", fx.home);
      },
    });
    const review = await worker.read();
    const accepted = await worker.accept(request);
    await worker.run(request);
    expect({
      registered: worker.registered,
      offered: review.items[0]!.supported,
      response: review.items[0]!.response,
      reason: review.items[0]!.reason,
      bulk: accepted.results[0]!.outcome,
      message: accepted.results[0]!.message,
      permissionResponses: worker.respond.mock.calls.length,
      createdLedger: existsSync(fx.claims),
      pending: worker.pending().length,
      handlers: ["sessions.pending-questions", "sessions.accept-questions", "sessions.rename"].every((name) => worker.handlerNames.includes(name)),
    }).toEqual({
      registered: false,
      offered: false,
      response: null,
      reason: ROUTE_POLICY_HOLD_MESSAGE,
      bulk: "unsupported",
      message: ROUTE_POLICY_HOLD_MESSAGE,
      permissionResponses: 0,
      createdLedger: false,
      pending: 1,
      handlers: true,
    });
  });

  it("shares one startup authority between Questions and hook when the alias retargets during registration", async () => {
    const fx = homeFixture("alias");
    const substitute = join(fx.root, "substitute");
    mkdirSync(substitute, { mode: 0o700 });
    const config = join(substitute, "plugin-config", "kontor");
    mkdirSync(config, { recursive: true, mode: 0o700 });
    const request = providerRead(fx.inert, "req-entry-retarget");
    fx.writeGoal(goalDocument(fx.inert));
    writeFileSync(join(config, "scoped-permission-goals.json"), JSON.stringify(goalDocument(fx.inert)), { mode: 0o600 });
    const substituteClaims = join(substitute, "plugin-state", "kontor", "pinned-permission-dispositions-v1", "claims.sqlite");
    const worker = entryWorker(fx.home, request, {
      betweenRegistrations: () => {
        unlinkSync(fx.alias);
        symlinkSync(substitute, fx.alias);
      },
    });
    const review = await worker.read();
    const accepted = await worker.accept(request);
    await worker.run(request);
    expect({
      registered: worker.registered,
      offered: review.items[0]!.supported,
      reason: review.items[0]!.reason,
      bulk: accepted.results[0]!.outcome,
      permissionResponses: worker.respond.mock.calls.length,
      oldLedger: existsSync(fx.claims),
      newLedger: existsSync(substituteClaims),
      pending: worker.pending().length,
    }).toEqual({
      registered: false,
      offered: false,
      reason: ROUTE_POLICY_HOLD_MESSAGE,
      bulk: "unsupported",
      permissionResponses: 0,
      oldLedger: false,
      newLedger: false,
      pending: 1,
    });
  });

  it("fails closed for unsafe, writable, missing and user-symlink-ancestor normal homes", async () => {
    const root = privateRoot();
    const physical = join(root, "physical");
    mkdirSync(physical, { mode: 0o700 });
    const inert = join(root, "inert.txt");
    writeFileSync(inert, "inert\n", { mode: 0o600 });
    const writePolicy = (home: string) => {
      const config = join(home, "plugin-config", "kontor");
      mkdirSync(config, { recursive: true });
      writeFileSync(join(config, "scoped-permission-goals.json"), JSON.stringify(goalDocument(inert)), { mode: 0o600 });
    };
    writePolicy(physical);
    expect(readScopedGoalPoliciesAtHome(physical, NOW)).toMatchObject({ status: "enabled" });
    let sequence = 0;
    const rejectRequest = () => providerRead(inert, `req-reject-normal-${++sequence}`);
    chmodSync(physical, 0o775);
    await expectRejectedHome(physical, rejectRequest());
    chmodSync(physical, 0o777);
    await expectRejectedHome(physical, rejectRequest());
    chmodSync(physical, 0o700);
    await expectRejectedHome(join(root, "missing-home"), rejectRequest());

    const writableRoot = join(root, "writable-root");
    mkdirSync(writableRoot, { mode: 0o700 });
    const insideWritable = join(writableRoot, "home");
    mkdirSync(insideWritable, { mode: 0o700 });
    writePolicy(insideWritable);
    chmodSync(writableRoot, 0o777);
    await expectRejectedHome(insideWritable, rejectRequest());

    const linkDir = join(root, "link-dir");
    symlinkSync(physical, linkDir);
    await expectRejectedHome(join(linkDir, "nothing"), rejectRequest());

    const nested = join(physical, "nested-home");
    mkdirSync(nested, { mode: 0o700 });
    writePolicy(nested);
    await expectRejectedHome(join(linkDir, "nested-home"), rejectRequest());
  });
});

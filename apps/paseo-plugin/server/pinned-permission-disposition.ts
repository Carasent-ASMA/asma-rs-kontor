import type { PaseoAgent, PaseoApi } from "@getpaseo/client";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { createHash, randomUUID } from "node:crypto";
import { closeSync, constants, fstatSync, lstatSync, mkdirSync, openSync, readSync, realpathSync } from "node:fs";
import { dirname, isAbsolute, join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { parseDocument } from "yaml";
import { z } from "zod";
import { bounded } from "./agent-labels";
import { DEFAULT_LABEL_READ_TIMEOUT_MS, readConfig } from "./config";
import { parentBinding } from "./labels";
import { QUESTION_CONFIRM_MS, QUESTION_POLL_MS } from "./session-questions";
import {
  goalStepKey, parseGoalRequest, readScopedGoalPoliciesAtHome, requestMatchesGoalStep, type ScopedGoal, type ScopedGoalRead,
  type ScopedGoalStep,
} from "./scoped-permission-goals";
import { questionRequestHash, stableJson, type PermissionRequestLike } from "../shared/session-questions";

const MAX_PIN_BYTES = 64 * 1024;
const MAX_PINS = 64;
const MAX_CLAIMS = 4096;
const MAX_GOAL_CLAIMS = 4096;
const PROVIDER = "opencode";
const key = z.string().min(1).max(400);
const digest = z.string().regex(/^[a-f0-9]{64}$/);
const scopeSchema = z.object({
  serverId: key,
  workspaceId: key,
  agentId: key,
  provider: z.literal(PROVIDER),
  sessionId: key,
}).strict();
// OpenCode's v1 actions bind a one-shot response. Its v2 projection omits request resources from the digest fields.
const responseSchema = z.discriminatedUnion("behavior", [
  z.object({ behavior: z.literal("allow"), selectedActionId: z.literal("allow_once") }).strict(),
  z.object({ behavior: z.literal("deny"), selectedActionId: z.literal("deny"), message: z.string().min(1).max(500).optional() }).strict(),
]);
const ruleSchema = z.object({
  scope: scopeSchema,
  requestHash: digest,
  expiresAt: z.iso.datetime(),
  response: responseSchema,
}).strict();
const documentSchema = z.object({
  version: z.literal(1),
  enabled: z.boolean(),
  rules: z.array(ruleSchema).max(MAX_PINS),
}).strict();

type Scope = z.infer<typeof scopeSchema>;
type Rule = z.infer<typeof ruleSchema>;
type Pin = Rule & { id: string };
type PinRead = { status: "absent" | "disabled" | "invalid" | "expired" | "enabled"; pins: readonly Pin[] };
type Request = PermissionRequestLike & { id: string; provider: string };
type AgentReadback = Pick<PaseoAgent, "id" | "workspaceId" | "provider" | "persistence" | "runtimeInfo" | "archivedAt" | "pendingPermissions" | "status" | "cwd" | "labels"> & {
  readonly parentAgentId?: unknown;
};
export type PermissionObservation = {
  agent: {
    id: string;
    workspaceId: string | null;
    provider: string;
    parentAgentId?: string | null;
    labels?: Record<string, string> | null;
  };
  request: Request;
};

const hash = (value: unknown) => createHash("sha256").update(stableJson(value)).digest("hex");
const expired = (pin: Pin, now: number) => Date.parse(pin.expiresAt) <= now;
const owner = (info: ReturnType<typeof fstatSync>, mask: number) =>
  info.uid === process.getuid?.() && (Number(info.mode) & mask) === 0;

/** The host reads one operator-owned file. It accepts JSON with unique keys and an explicit opt-in. */
export function readPinnedDispositions(file: string, now = Date.now()): PinRead {
  const empty = (status: PinRead["status"]): PinRead => ({ status, pins: [] });
  let fd: number;
  try {
    fd = openSync(file, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
  } catch (error) {
    return empty((error as NodeJS.ErrnoException).code === "ENOENT" ? "absent" : "invalid");
  }
  try {
    let raw: string;
    try {
      const info = fstatSync(fd);
      if (!info.isFile() || !owner(info, 0o022) || info.size > MAX_PIN_BYTES) return empty("invalid");
      const bytes = Buffer.alloc(MAX_PIN_BYTES + 1);
      let length = 0;
      while (length < bytes.length) {
        const read = readSync(fd, bytes, length, bytes.length - length, null);
        if (read === 0) break;
        length += read;
      }
      if (length !== info.size || length > MAX_PIN_BYTES) return empty("invalid");
      raw = new TextDecoder("utf-8", { fatal: true }).decode(bytes.subarray(0, length));
    } finally {
      closeSync(fd);
    }
    const document = documentSchema.parse(JSON.parse(raw));
    if (parseDocument(raw).errors.length) return empty("invalid");
    if (!document.enabled || document.rules.length === 0) return empty("disabled");

    const unique = new Map<string, Pin>();
    for (const rule of document.rules) {
      const id = hash(rule);
      const binding = hash([rule.scope, rule.requestHash]);
      const prior = unique.get(binding);
      if (prior && prior.id !== id) return empty("invalid");
      unique.set(binding, { ...rule, id });
    }
    const pins = [...unique.values()].filter((pin) => !expired(pin, now));
    return pins.length ? { status: "enabled", pins } : empty("expired");
  } catch {
    return empty("invalid");
  }
}

function openClaims(home: string): DatabaseSync {
  let directory = home;
  for (const part of ["plugin-state", "kontor", "pinned-permission-dispositions-v1"]) {
    directory = join(directory, part);
    try {
      mkdirSync(directory, { mode: 0o700 });
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== "EEXIST") throw error;
    }
    const folder = lstatSync(directory);
    if (!folder.isDirectory() || !owner(folder, part === "pinned-permission-dispositions-v1" ? 0o077 : 0o022)) {
      throw new Error("The permission claim directory is not private.");
    }
  }
  const file = join(directory, "claims.sqlite");
  const fd = openSync(file, constants.O_RDWR | constants.O_CREAT | constants.O_NOFOLLOW | constants.O_NONBLOCK, 0o600);
  try {
    const info = fstatSync(fd);
    if (!info.isFile() || info.nlink !== 1 || !owner(info, 0o077)) throw new Error("The permission claim store is not private.");
  } finally {
    closeSync(fd);
  }
  const db = new DatabaseSync(file, { timeout: 100 });
  try {
    db.exec(`
      PRAGMA synchronous = FULL;
      CREATE TABLE IF NOT EXISTS permission_claims (
        request_key TEXT PRIMARY KEY,
        pin_id TEXT NOT NULL,
        claimed_at INTEGER NOT NULL,
        state TEXT NOT NULL CHECK (state IN ('uncertain', 'confirmed'))
      ) STRICT;
      CREATE TABLE IF NOT EXISTS goal_claims (
        request_key TEXT PRIMARY KEY,
        goal_id TEXT NOT NULL,
        revision TEXT NOT NULL,
        rule_id TEXT NOT NULL,
        step_key TEXT NOT NULL,
        action TEXT NOT NULL CHECK (action IN ('allow_once', 'route')),
        executor_agent_id TEXT,
        message_id TEXT,
        claimed_at INTEGER NOT NULL,
        expires_at INTEGER NOT NULL,
        state TEXT NOT NULL CHECK (state IN ('uncertain', 'confirmed')),
        outcome TEXT NOT NULL,
        confirmed_at INTEGER
      ) STRICT;
      CREATE INDEX IF NOT EXISTS goal_claims_goal ON goal_claims(goal_id, rule_id);
      CREATE INDEX IF NOT EXISTS goal_claims_step ON goal_claims(goal_id, rule_id, step_key);
      CREATE TABLE IF NOT EXISTS goal_evidence (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        request_key TEXT NOT NULL,
        goal_id TEXT,
        revision TEXT,
        executor_agent_id TEXT,
        event TEXT NOT NULL,
        outcome TEXT,
        detail TEXT,
        created_at INTEGER NOT NULL
      ) STRICT;
      CREATE TABLE IF NOT EXISTS permission_unresolved (
        request_key TEXT PRIMARY KEY,
        goal_id TEXT,
        reason TEXT NOT NULL,
        notified_at INTEGER NOT NULL
      ) STRICT;
      CREATE TABLE IF NOT EXISTS logical_claims (
        logical_key TEXT PRIMARY KEY,
        request_key TEXT NOT NULL,
        owner TEXT NOT NULL CHECK (owner IN ('pin', 'goal')),
        claimed_at INTEGER NOT NULL,
        state TEXT NOT NULL CHECK (state IN ('uncertain', 'confirmed'))
      ) STRICT;
      CREATE INDEX IF NOT EXISTS logical_claims_request ON logical_claims(request_key);
    `);
    return db;
  } catch (error) {
    db.close();
    throw error;
  }
}

type ToolIds = { readonly messageID: string; readonly callID: string };

function toolIdsOf(request: Request): ToolIds | null {
  const parse = (value: unknown): ToolIds | null => {
    if (!value || typeof value !== "object" || Array.isArray(value)) return null;
    const record = value as Record<string, unknown>;
    if (Object.keys(record).length !== 2) return null;
    const { messageID, callID } = record;
    if (typeof messageID !== "string" || !messageID || typeof callID !== "string" || !callID) return null;
    return { messageID, callID };
  };
  const input = request.input as { tool?: unknown } | undefined;
  const detail = (request as { detail?: unknown }).detail as { input?: { tool?: unknown } } | undefined;
  const inputTool = parse(input?.tool);
  const detailTool = parse(detail?.input?.tool);
  if (!inputTool || !detailTool || inputTool.messageID !== detailTool.messageID || inputTool.callID !== detailTool.callID) return null;
  return inputTool;
}

/** The logical provider tool invocation, independent of a fresh Paseo request id. */
function logicalToolKey(serverId: string, provider: string, sessionId: string, request: Request): string | null {
  const tool = toolIdsOf(request);
  return tool ? hash([serverId, provider, sessionId, "tool", tool.messageID, tool.callID]) : null;
}

function claimPin(db: DatabaseSync, requestKey: string, pinId: string, logicalKey: string | null, now: number): "claimed" | "stale" | "uncertain" | "full" {
  db.exec("BEGIN IMMEDIATE");
  try {
    const existing = priorClaimState(db, requestKey);
    if (existing) {
      db.exec("COMMIT");
      return existing === "confirmed" ? "stale" : "uncertain";
    }
    if (logicalKey) {
      const logical = db.prepare("SELECT state FROM logical_claims WHERE logical_key = ?").get(logicalKey) as { state?: string } | undefined;
      if (logical) {
        db.exec("COMMIT");
        return logical.state === "confirmed" ? "stale" : "uncertain";
      }
    }
    const total = (db.prepare("SELECT count(*) AS count FROM permission_claims").get() as { count: number }).count;
    if (Number(total) >= MAX_CLAIMS) {
      db.exec("ROLLBACK");
      return "full";
    }
    db.prepare("INSERT INTO permission_claims (request_key, pin_id, claimed_at, state) VALUES (?, ?, ?, 'uncertain')")
      .run(requestKey, pinId, now);
    if (logicalKey) {
      db.prepare("INSERT INTO logical_claims (logical_key, request_key, owner, claimed_at, state) VALUES (?, ?, 'pin', ?, 'uncertain')")
        .run(logicalKey, requestKey, now);
    }
    db.exec("COMMIT");
    return "claimed";
  } catch (error) {
    try { db.exec("ROLLBACK"); } catch { /* transaction already closed */ }
    throw error;
  }
}

function priorClaimState(db: DatabaseSync, requestKey: string): string | undefined {
  const pin = db.prepare("SELECT state FROM permission_claims WHERE request_key = ?").get(requestKey) as { state?: string } | undefined;
  if (pin) return pin.state;
  const goal = db.prepare("SELECT state FROM goal_claims WHERE request_key = ?").get(requestKey) as { state?: string } | undefined;
  return goal?.state;
}

function evidence(db: DatabaseSync, row: {
  readonly requestKey: string;
  readonly goalId?: string | null;
  readonly revision?: string | null;
  readonly executorAgentId?: string | null;
  readonly event: string;
  readonly outcome?: string | null;
  readonly detail?: string | null;
  readonly at: number;
}): void {
  db.prepare(`
    INSERT INTO goal_evidence (request_key, goal_id, revision, executor_agent_id, event, outcome, detail, created_at)
    VALUES (?, ?, ?, ?, ?, ?, ?, ?)
  `).run(
    row.requestKey, row.goalId ?? null, row.revision ?? null, row.executorAgentId ?? null,
    row.event, row.outcome ?? null, row.detail ?? null, row.at,
  );
}

type GoalClaimResult =
  | { readonly status: "claimed" }
  | { readonly status: "stale" | "uncertain" | "full" | "exhausted-goal" | "exhausted-step" };

function claimGoal(db: DatabaseSync, input: {
  readonly requestKey: string;
  readonly logicalKey: string | null;
  readonly goal: ScopedGoal;
  readonly step: ScopedGoalStep;
  readonly stepKey: string;
  readonly action: "allow_once" | "route";
  readonly executorAgentId: string | null;
  readonly messageId: string | null;
  readonly expiresAt: number;
  readonly now: number;
}): GoalClaimResult {
  db.exec("BEGIN IMMEDIATE");
  try {
    const existing = priorClaimState(db, input.requestKey);
    if (existing) {
      db.exec("COMMIT");
      return { status: existing === "confirmed" ? "stale" : "uncertain" };
    }
    if (input.logicalKey) {
      const logical = db.prepare("SELECT state FROM logical_claims WHERE logical_key = ?").get(input.logicalKey) as { state?: string } | undefined;
      if (logical) {
        db.exec("COMMIT");
        return { status: logical.state === "confirmed" ? "stale" : "uncertain" };
      }
    }
    const total = (db.prepare("SELECT count(*) AS count FROM goal_claims").get() as { count: number }).count;
    if (Number(total) >= MAX_GOAL_CLAIMS) {
      db.exec("ROLLBACK");
      return { status: "full" };
    }
    const goalCount = (db.prepare("SELECT count(*) AS count FROM goal_claims WHERE goal_id = ? AND rule_id = ?")
      .get(input.goal.id, input.goal.ruleId) as { count: number }).count;
    if (Number(goalCount) >= input.goal.maxSteps) {
      db.exec("ROLLBACK");
      return { status: "exhausted-goal" };
    }
    const stepCount = (db.prepare("SELECT count(*) AS count FROM goal_claims WHERE goal_id = ? AND rule_id = ? AND step_key = ?")
      .get(input.goal.id, input.goal.ruleId, input.stepKey) as { count: number }).count;
    if (Number(stepCount) >= input.step.maxUses) {
      db.exec("ROLLBACK");
      return { status: "exhausted-step" };
    }
    db.prepare(`
      INSERT INTO goal_claims
        (request_key, goal_id, revision, rule_id, step_key, action, executor_agent_id, message_id, claimed_at, expires_at, state, outcome)
      VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'uncertain', 'intent')
    `).run(
      input.requestKey, input.goal.id, input.goal.revision, input.goal.ruleId, input.stepKey, input.action,
      input.executorAgentId, input.messageId, input.now, input.expiresAt,
    );
    if (input.logicalKey) {
      db.prepare("INSERT INTO logical_claims (logical_key, request_key, owner, claimed_at, state) VALUES (?, ?, 'goal', ?, 'uncertain')")
        .run(input.logicalKey, input.requestKey, input.now);
    }
    evidence(db, {
      requestKey: input.requestKey, goalId: input.goal.id, revision: input.goal.revision,
      executorAgentId: input.executorAgentId, event: "intent", outcome: "claimed",
      detail: `${input.action}:${input.step.operation}`, at: input.now,
    });
    db.exec("COMMIT");
    return { status: "claimed" };
  } catch (error) {
    try { db.exec("ROLLBACK"); } catch { /* transaction already closed */ }
    throw error;
  }
}

function finishGoal(
  db: DatabaseSync,
  input: {
    readonly requestKey: string;
    readonly goal: ScopedGoal;
    readonly executorAgentId?: string | null;
    readonly state: "uncertain" | "confirmed";
    readonly outcome: string;
    readonly detail: string;
    readonly now: number;
  },
): void {
  db.prepare(`
    UPDATE goal_claims
    SET state = ?, outcome = ?, confirmed_at = CASE WHEN ? = 'confirmed' THEN ? ELSE confirmed_at END
    WHERE request_key = ?
  `).run(input.state, input.outcome, input.state, input.now, input.requestKey);
  db.prepare("UPDATE logical_claims SET state = ? WHERE request_key = ?").run(input.state, input.requestKey);
  evidence(db, {
    requestKey: input.requestKey, goalId: input.goal.id, revision: input.goal.revision,
    executorAgentId: input.executorAgentId, event: "outcome", outcome: input.outcome,
    detail: input.detail, at: input.now,
  });
}

function surfaceUnresolvedOnce(
  db: DatabaseSync,
  input: { requestKey: string; goalId?: string | null; reason: string; now: number },
): boolean {
  try {
    const inserted = db.prepare(`
      INSERT INTO permission_unresolved (request_key, goal_id, reason, notified_at)
      VALUES (?, ?, ?, ?) ON CONFLICT (request_key) DO NOTHING
    `).run(input.requestKey, input.goalId ?? null, input.reason, input.now).changes === 1;
    if (inserted) {
      evidence(db, {
        requestKey: input.requestKey, goalId: input.goalId, event: "unresolved",
        outcome: "pending", detail: input.reason, at: input.now,
      });
    }
    return inserted;
  } catch {
    return false;
  }
}

function exactSession(agent: AgentReadback, scope: Scope): boolean {
  return agent.id === scope.agentId && agent.workspaceId === scope.workspaceId &&
    agent.archivedAt == null && agent.status !== "closed" && agent.status !== "error" &&
    agent.provider === scope.provider && agent.persistence?.provider === scope.provider &&
    agent.persistence.sessionId === scope.sessionId && agent.runtimeInfo?.provider === scope.provider &&
    agent.runtimeInfo.sessionId === scope.sessionId;
}

function exactAction(request: Request, response: Rule["response"]): boolean {
  if (request.kind !== "tool" || request.provider !== PROVIDER) return false;
  const matches = request.actions?.filter((action) => action.id === response.selectedActionId) ?? [];
  if (matches.length !== 1 || matches[0]!.behavior !== response.behavior) return false;
  const action = matches[0]!;
  return response.behavior === "deny" || (action.variant !== "danger" && action.intent === undefined);
}

export const PINNED_DISPOSITION_MODE_EVENT = "kontor.pinned-disposition.mode";
export const PINNED_DISPOSITION_EVENT = "kontor.pinned-disposition.result";
export const SCOPED_GOAL_MODE_EVENT = "kontor.scoped-goal.mode";

type Options = {
  /** Defaults to the daemon's existing Paseo home. Test callers use a disposable directory. */
  home?: string;
  now?: () => number;
  confirmMs?: number;
  log?: (line: string) => void;
};

type Outcome = "unknown" | "missing" | "mismatched" | "ineligible" | "uncertain" | "stale" | "answered" |
  "unresolved" | "exhausted" | "already-resolved" | "routed" | "unverified";
type ApplierResult = { outcome: string; pinId?: string | null; silent?: boolean; [key: string]: unknown };
type GoalClient = Pick<PaseoApi, "agents"> & Partial<Pick<PaseoApi, "workspaces" | "hosts">>;
type GoalMatch = { readonly goal: ScopedGoal; readonly step: ScopedGoalStep; readonly stepKey: string };
const ALLOW_ONCE = { behavior: "allow" as const, selectedActionId: "allow_once" as const };

function createApplier(
  client: GoalClient,
  db: DatabaseSync,
  readPins: () => PinRead,
  readGoals: () => ScopedGoalRead,
  now: () => number,
  confirmMs: number,
) {
  return async ({ agent, request }: PermissionObservation, signal: AbortSignal): Promise<ApplierResult> => {
    if (signal.aborted || request.kind !== "tool" || request.provider !== PROVIDER ||
        agent.provider !== PROVIDER || !key.safeParse(request.id).success) {
      return { outcome: "ineligible", pinId: null };
    }
    const requestHash = questionRequestHash(request);
    const observed = readPins().pins.filter((pin) =>
      pin.scope.agentId === agent.id && pin.scope.workspaceId === agent.workspaceId && pin.requestHash === requestHash,
    );
    if (observed.length > 0) {
      const handle = client.agents.ref(agent.id);
      const refresh = (ms: number) => bounded(handle.refresh(), ms, signal);
      const snapshot = await refresh(DEFAULT_LABEL_READ_TIMEOUT_MS);
      if (!snapshot) return { outcome: "uncertain", pinId: null };
      const current = snapshot.agent;
      const pin = observed.find((candidate) =>
        handle.address.serverId === candidate.scope.serverId && handle.address.agentId === candidate.scope.agentId &&
        exactSession(current, candidate.scope),
      );
      if (!pin) return { outcome: "mismatched", pinId: null };
      const result = (outcome: Outcome) => ({ outcome, pinId: pin.id });
      if (!Array.isArray(current.pendingPermissions)) return result("uncertain");
      const matching = current.pendingPermissions.filter((entry) => entry.id === request.id);
      if (matching.length === 0) return result("missing");
      if (matching.length !== 1 || questionRequestHash(matching[0]!) !== requestHash ||
          matching[0]!.provider !== request.provider) return result("mismatched");
      if (!exactAction(matching[0]!, pin.response)) return result("ineligible");

      // Key by the provider session and request, even if the operator later edits the rule or the workspace moves.
      const requestKey = hash([pin.scope.serverId, pin.scope.provider, pin.scope.sessionId, request.id]);
      const logical = logicalToolKey(pin.scope.serverId, pin.scope.provider, pin.scope.sessionId, matching[0]!);
      if (signal.aborted || expired(pin, now())) return result("stale");
      const claimed = claimPin(db, requestKey, pin.id, logical, now());
      if (claimed !== "claimed") return result(claimed === "stale" ? "stale" : "uncertain");
      const latestPinAuthority = readPins();
      if (latestPinAuthority.status === "invalid" || !latestPinAuthority.pins.some((latest) => latest.id === pin.id) ||
          signal.aborted || expired(pin, now())) {
        return result("stale");
      }

      const sent = await bounded(
        handle.respondToPermission({ requestId: request.id, response: pin.response }).then(() => true),
        DEFAULT_LABEL_READ_TIMEOUT_MS,
        signal,
      );
      if (!sent) return result("uncertain");

      const deadline = performance.now() + confirmMs;
      do {
        if (signal.aborted) break;
        const after = await refresh(Math.max(1, Math.min(DEFAULT_LABEL_READ_TIMEOUT_MS, deadline - performance.now())));
        if (!signal.aborted && after && exactSession(after.agent, pin.scope) &&
            Array.isArray(after.agent.pendingPermissions) &&
            !after.agent.pendingPermissions.some((entry) => entry.id === request.id)) {
          db.prepare("UPDATE permission_claims SET state = 'confirmed' WHERE request_key = ?").run(requestKey);
          db.prepare("UPDATE logical_claims SET state = 'confirmed' WHERE request_key = ? AND owner = 'pin'").run(requestKey);
          return result("answered");
        }
        const remaining = deadline - performance.now();
        if (remaining <= 0) break;
        await new Promise<void>((resolve) => setTimeout(resolve, Math.min(QUESTION_POLL_MS, remaining)));
      } while (performance.now() < deadline);
      return result("uncertain");
    }

    return applyGoal(client, db, readPins, readGoals, now, confirmMs, agent, request, signal);
  };
}

async function applyGoal(
  client: GoalClient,
  db: DatabaseSync,
  readPins: () => PinRead,
  readGoals: () => ScopedGoalRead,
  now: () => number,
  confirmMs: number,
  agent: PermissionObservation["agent"],
  request: Request,
  signal: AbortSignal,
): Promise<ApplierResult> {
  const goalsRead = readGoals();
  if (goalsRead.status !== "enabled") return { outcome: "unknown", pinId: null };
  const candidateGoals = goalsRead.goals.filter((goal) =>
    goal.actor.agentId === agent.id && goal.actor.workspaceId === agent.workspaceId && goal.actor.provider === PROVIDER);
  if (candidateGoals.length === 0) return { outcome: "unknown", pinId: null };
  const unresolvedKey = hash(["goal-unresolved", agent.id, agent.workspaceId, request.provider, request.id]);
  const unresolved = (reason: string, goalId: string | null = null): ApplierResult => {
    const first = surfaceUnresolvedOnce(db, { requestKey: unresolvedKey, goalId, reason, now: now() });
    return { outcome: "unresolved", goalId, reason, silent: !first };
  };
  const observedParent = parentBinding(agent);
  if (observedParent.status === "conflict") return unresolved("conflicting-parent-representations", candidateGoals[0]!.id);
  const actorGoals = candidateGoals.filter((goal) => goal.actor.parentAgentId === observedParent.parent);
  if (actorGoals.length === 0) return { outcome: "unknown", pinId: null };
  const observedRequestHash = questionRequestHash(request);
  const pinConflict = (goal: ScopedGoal): "operator-denial-conflict" | "pin-policy-invalid" | null => {
    const pinsRead = readPins();
    // An invalid or contradictory pin policy cannot authorize goals or prove the absence of a denial.
    if (pinsRead.status === "invalid") return "pin-policy-invalid";
    const denied = pinsRead.pins.some((pin) =>
      pin.response.behavior === "deny" && pin.requestHash === observedRequestHash &&
      pin.scope.serverId === goal.actor.serverId && pin.scope.agentId === goal.actor.agentId &&
      pin.scope.workspaceId === goal.actor.workspaceId && pin.scope.provider === goal.actor.provider &&
      pin.scope.sessionId === goal.actor.sessionId);
    return denied ? "operator-denial-conflict" : null;
  };

  const parsed = parseGoalRequest(request as Request & { id?: unknown });
  if (!parsed) return unresolved("unsupported-provider-or-request-surface", actorGoals[0]!.id);
  const matches: GoalMatch[] = [];
  for (const goal of actorGoals) {
    for (const [index, step] of goal.steps.entries()) {
      if (requestMatchesGoalStep(goal, step, parsed)) matches.push({ goal, step, stepKey: goal.stepKeys[index]! });
    }
  }
  if (matches.length === 0) return unresolved("outside-approved-goal-scope", actorGoals[0]!.id);
  if (matches.length > 1) return unresolved("conflicting-goal-matches", matches[0]!.goal.id);
  const match = matches[0]!;
  const { goal, step, stepKey } = match;
  const base = { goalId: goal.id, revision: goal.revision, stepKey };
  const fin = (outcome: string, extra: Record<string, unknown> = {}) => ({ outcome, ...base, ...extra });
  const recheckPolicy = (): { ok: true; goal: ScopedGoal; step: ScopedGoalStep } | { ok: false; reason: string } => {
    const latest = readGoals();
    if (latest.status !== "enabled") {
      return {
        ok: false,
        reason: latest.status === "expired" ? "goal-expired"
          : latest.status === "ended" ? "goal-revoked-or-completed"
            : "goal-revoked-or-disabled",
      };
    }
    const current = latest.goals.find((candidate) => candidate.id === goal.id);
    if (!current || current.ruleId !== goal.ruleId || current.revision !== goal.revision) return { ok: false, reason: "goal-revoked-or-replaced" };
    if (Date.parse(current.expiresAt) <= now()) return { ok: false, reason: "goal-expired" };
    const index = current.steps.findIndex((candidate) => goalStepKey(current, candidate) === stepKey);
    if (index < 0 || !requestMatchesGoalStep(current, current.steps[index]!, parsed)) return { ok: false, reason: "goal-scope-changed" };
    return { ok: true, goal: current, step: current.steps[index]! };
  };
  const verifyPlacement = async (actor: ScopedGoal["actor"]): Promise<{ ok: true; projectId: string } | { ok: false; outcome: string; reason: string }> => {
    if (!client.hosts || typeof client.hosts.list !== "function") return { ok: false, outcome: "unverified", reason: "host-capability-missing" };
    const directory = await bounded(client.hosts.list(), DEFAULT_LABEL_READ_TIMEOUT_MS, signal);
    if (!directory) return { ok: false, outcome: "uncertain", reason: "host-identity-unread" };
    if (!directory.self || directory.self.serverId !== actor.serverId) return { ok: false, outcome: "mismatched", reason: "host-identity-mismatch" };
    if (!client.workspaces || typeof client.workspaces.ref !== "function") return { ok: false, outcome: "unverified", reason: "workspace-capability-missing" };
    let workspace: Awaited<ReturnType<ReturnType<NonNullable<GoalClient["workspaces"]>["ref"]>["refresh"]>>;
    try {
      workspace = await bounded(client.workspaces.ref(actor.workspaceId).refresh(), DEFAULT_LABEL_READ_TIMEOUT_MS, signal);
    } catch {
      return { ok: false, outcome: "uncertain", reason: "workspace-read-failed" };
    }
    if (!workspace) return { ok: false, outcome: "uncertain", reason: "workspace-not-read" };
    if (workspace.id !== actor.workspaceId || workspace.projectId !== actor.projectId || (workspace as { archivingAt?: unknown }).archivingAt) {
      return { ok: false, outcome: "mismatched", reason: "workspace-project-mismatch" };
    }
    return { ok: true, projectId: workspace.projectId };
  };
  const verifyActor = async (): Promise<
    { ok: true; handle: ReturnType<GoalClient["agents"]["ref"]> } |
    { ok: false; outcome: string; reason: string }
  > => {
    const observed = parentBinding(agent);
    if (observed.status !== "ok" || observed.parent !== goal.actor.parentAgentId) {
      return { ok: false, outcome: "mismatched", reason: "actor-parent-envelope-mismatch" };
    }
    const handle = client.agents.ref(agent.id);
    if (handle.address.serverId !== goal.actor.serverId || handle.address.agentId !== goal.actor.agentId) {
      return { ok: false, outcome: "mismatched", reason: "agent-address-mismatch" };
    }
    const snapshot = await bounded(handle.refresh(), DEFAULT_LABEL_READ_TIMEOUT_MS, signal);
    if (!snapshot) return { ok: false, outcome: "uncertain", reason: "agent-snapshot-unread" };
    const current = snapshot.agent;
    if (!exactSession(current, goal.actor) || (current as { cwd?: unknown }).cwd !== goal.actor.cwd) {
      return { ok: false, outcome: "mismatched", reason: "actor-session-or-workspace-mismatch" };
    }
    const currentParent = parentBinding(current);
    if (currentParent.status === "conflict") {
      return { ok: false, outcome: "mismatched", reason: "conflicting-parent-representations" };
    }
    if (currentParent.parent !== goal.actor.parentAgentId) {
      return { ok: false, outcome: "mismatched", reason: "actor-parent-envelope-mismatch" };
    }
    if (!Array.isArray(current.pendingPermissions)) return { ok: false, outcome: "uncertain", reason: "pending-permissions-unread" };
    const matching = current.pendingPermissions.filter((entry) => entry.id === request.id);
    if (matching.length === 0) return { ok: false, outcome: "already-resolved", reason: "request-no-longer-pending" };
    if (matching.length !== 1) return { ok: false, outcome: "mismatched", reason: "pending-request-not-unique" };
    const pendingParsed = parseGoalRequest(matching[0]!);
    if (!pendingParsed || pendingParsed.fullHash !== parsed.fullHash ||
        pendingParsed.resource !== parsed.resource || !exactAction(matching[0]!, ALLOW_ONCE)) {
      return { ok: false, outcome: "mismatched", reason: "pending-request-changed" };
    }
    return { ok: true, handle };
  };
  const verifyExecutor = async (executor: ScopedGoal["actor"]): Promise<
    { ok: true; handle: ReturnType<GoalClient["agents"]["ref"]> } |
    { ok: false; outcome: string; reason: string }
  > => {
    if (executor.agentId === goal.actor.agentId || executor.sessionId === goal.actor.sessionId ||
        executor.serverId !== goal.actor.serverId) {
      return { ok: false, outcome: "mismatched", reason: "executor-not-independent" };
    }
    const handle = client.agents.ref(executor.agentId);
    if (handle.address.serverId !== executor.serverId || handle.address.agentId !== executor.agentId) {
      return { ok: false, outcome: "mismatched", reason: "executor-address-mismatch" };
    }
    const snapshot = await bounded(handle.refresh(), DEFAULT_LABEL_READ_TIMEOUT_MS, signal);
    if (!snapshot) return { ok: false, outcome: "uncertain", reason: "executor-snapshot-unread" };
    const current = snapshot.agent;
    if (!exactSession(current, executor) || (current as { cwd?: unknown }).cwd !== executor.cwd) {
      return { ok: false, outcome: "mismatched", reason: "executor-session-or-workspace-mismatch" };
    }
    const currentParent = parentBinding(current);
    if (currentParent.status === "conflict") {
      return { ok: false, outcome: "mismatched", reason: "conflicting-parent-representations" };
    }
    if (currentParent.parent !== executor.parentAgentId) {
      return { ok: false, outcome: "mismatched", reason: "executor-parent-envelope-mismatch" };
    }
    return { ok: true, handle };
  };
  const verifyRoute = async (executor: ScopedGoal["actor"]): Promise<
    { ok: true; handle: ReturnType<GoalClient["agents"]["ref"]> } |
    { ok: false; outcome: string; reason: string }
  > => {
    const verified = await verifyExecutor(executor);
    if (!verified.ok) return verified;
    const actorPlacement = await verifyPlacement(goal.actor);
    if (!actorPlacement.ok) return actorPlacement;
    const executorPlacement = await verifyPlacement(executor);
    if (!executorPlacement.ok) return executorPlacement;
    if (actorPlacement.projectId !== executorPlacement.projectId) {
      return { ok: false, outcome: "mismatched", reason: "executor-project-mismatch" };
    }
    return verified;
  };

  const dispatchPolicy = () => {
    const check = recheckPolicy();
    return check.ok ? null : check;
  };
  const declinePinConflict = (): ApplierResult | null => {
    const reason = pinConflict(goal);
    if (!reason) return null;
    const first = surfaceUnresolvedOnce(db, { requestKey: unresolvedKey, goalId: goal.id, reason, now: now() });
    return fin("unresolved", { reason, silent: !first });
  };

  const denyBefore = declinePinConflict();
  if (denyBefore) return denyBefore;
  const policyBefore = dispatchPolicy();
  if (policyBefore) {
    const first = surfaceUnresolvedOnce(db, { requestKey: unresolvedKey, goalId: goal.id, reason: policyBefore.reason, now: now() });
    return fin("stale", { reason: policyBefore.reason, silent: !first });
  }
  const actorBefore = await verifyActor();
  if (!actorBefore.ok) {
    const first = surfaceUnresolvedOnce(db, { requestKey: unresolvedKey, goalId: goal.id, reason: actorBefore.reason, now: now() });
    return fin(actorBefore.outcome, { reason: actorBefore.reason, silent: !first });
  }
  const placementBefore = await verifyPlacement(goal.actor);
  if (!placementBefore.ok) {
    const first = surfaceUnresolvedOnce(db, { requestKey: unresolvedKey, goalId: goal.id, reason: placementBefore.reason, now: now() });
    return fin(placementBefore.outcome, { reason: placementBefore.reason, silent: !first });
  }
  const routeConfig = goal.route;
  const route = routeConfig ? await verifyRoute(routeConfig.executor) : null;
  if (route && !route.ok) {
    const first = surfaceUnresolvedOnce(db, { requestKey: unresolvedKey, goalId: goal.id, reason: route.reason, now: now() });
    return fin(route.outcome, { reason: route.reason, silent: !first });
  }

  const requestKey = hash([goal.actor.serverId, goal.actor.provider, goal.actor.sessionId, request.id]);
  const logicalKey = logicalToolKey(goal.actor.serverId, goal.actor.provider, goal.actor.sessionId, parsed.request);
  const messageId = routeConfig ? randomUUID() : null;
  const claimed = claimGoal(db, {
    requestKey, logicalKey, goal, step, stepKey,
    action: routeConfig ? "route" : "allow_once",
    executorAgentId: routeConfig?.executor.agentId ?? null,
    messageId, expiresAt: Date.parse(goal.expiresAt), now: now(),
  });
  if (claimed.status !== "claimed") {
    const outcome = claimed.status === "stale" ? "stale" : claimed.status === "full" || claimed.status.startsWith("exhausted") ? "exhausted" : "uncertain";
    if (outcome === "exhausted") {
      const first = surfaceUnresolvedOnce(db, { requestKey: unresolvedKey, goalId: goal.id, reason: claimed.status, now: now() });
      return fin(outcome, { reason: claimed.status, silent: !first });
    }
    return fin(outcome, { reason: claimed.status });
  }

  const policyAfter = recheckPolicy();
  if (!policyAfter.ok) {
    finishGoal(db, { requestKey, goal, state: "uncertain", outcome: "stale", detail: policyAfter.reason, now: now() });
    return fin("stale", { reason: policyAfter.reason });
  }
  const actorAfter = await verifyActor();
  if (!actorAfter.ok) {
    finishGoal(db, { requestKey, goal, state: "uncertain", outcome: actorAfter.outcome, detail: actorAfter.reason, now: now() });
    return fin(actorAfter.outcome, { reason: actorAfter.reason });
  }
  const placementAfter = await verifyPlacement(goal.actor);
  if (!placementAfter.ok) {
    finishGoal(db, { requestKey, goal, state: "uncertain", outcome: placementAfter.outcome, detail: placementAfter.reason, now: now() });
    return fin(placementAfter.outcome, { reason: placementAfter.reason });
  }
  const conflictAfterClaim = pinConflict(goal);
  if (conflictAfterClaim) {
    finishGoal(db, { requestKey, goal, state: "uncertain", outcome: "denied-conflict", detail: conflictAfterClaim, now: now() });
    const first = surfaceUnresolvedOnce(db, { requestKey: unresolvedKey, goalId: goal.id, reason: conflictAfterClaim, now: now() });
    return fin("unresolved", { reason: conflictAfterClaim, silent: !first });
  }

  if (routeConfig) {
    const executorAfter = await verifyRoute(routeConfig.executor);
    if (!executorAfter.ok) {
      finishGoal(db, { requestKey, goal, state: "uncertain", outcome: executorAfter.outcome, detail: executorAfter.reason, now: now() });
      return fin(executorAfter.outcome, { reason: executorAfter.reason, executorAgentId: routeConfig.executor.agentId });
    }
    // The last awaited call re-reads the exact caller and pending request before dispatch.
    const actorAtDispatch = await verifyActor();
    if (!actorAtDispatch.ok) {
      finishGoal(db, { requestKey, goal, executorAgentId: routeConfig.executor.agentId, state: "uncertain", outcome: actorAtDispatch.outcome, detail: actorAtDispatch.reason, now: now() });
      return fin(actorAtDispatch.outcome, { reason: actorAtDispatch.reason, executorAgentId: routeConfig.executor.agentId });
    }
    if (signal.aborted) {
      finishGoal(db, { requestKey, goal, executorAgentId: routeConfig.executor.agentId, state: "uncertain", outcome: "stale", detail: "request-cancelled", now: now() });
      return fin("stale", { reason: "request-cancelled", executorAgentId: routeConfig.executor.agentId });
    }
    const policyAtDispatch = recheckPolicy();
    if (!policyAtDispatch.ok) {
      finishGoal(db, { requestKey, goal, executorAgentId: routeConfig.executor.agentId, state: "uncertain", outcome: "stale", detail: policyAtDispatch.reason, now: now() });
      return fin("stale", { reason: policyAtDispatch.reason, executorAgentId: routeConfig.executor.agentId });
    }
    const conflictAtDispatch = pinConflict(goal);
    if (conflictAtDispatch) {
      finishGoal(db, { requestKey, goal, executorAgentId: routeConfig.executor.agentId, state: "uncertain", outcome: "denied-conflict", detail: conflictAtDispatch, now: now() });
      const first = surfaceUnresolvedOnce(db, { requestKey: unresolvedKey, goalId: goal.id, reason: conflictAtDispatch, now: now() });
      return fin("unresolved", { reason: conflictAtDispatch, executorAgentId: routeConfig.executor.agentId, silent: !first });
    }
    const sent = await bounded(
      executorAfter.handle.send(routeConfig.reference, { messageId: messageId! }).then(() => true),
      DEFAULT_LABEL_READ_TIMEOUT_MS,
      signal,
    );
    if (!sent) {
      finishGoal(db, { requestKey, goal, executorAgentId: routeConfig.executor.agentId, state: "uncertain", outcome: "route-uncertain", detail: "dispatch-unconfirmed", now: now() });
      return fin("uncertain", { reason: "route-dispatch-unconfirmed", executorAgentId: routeConfig.executor.agentId });
    }
    finishGoal(db, { requestKey, goal, executorAgentId: routeConfig.executor.agentId, state: "confirmed", outcome: "routed", detail: "dispatch-accepted:operation-outcome-unverified", now: now() });
    return fin("routed", { executorAgentId: routeConfig.executor.agentId, clearance: "dispatch-accepted", operationOutcome: "unverified" });
  }

  // The last awaited call re-reads the exact caller and pending request before dispatch.
  const actorAtDispatch = await verifyActor();
  if (!actorAtDispatch.ok) {
    finishGoal(db, { requestKey, goal, state: "uncertain", outcome: actorAtDispatch.outcome, detail: actorAtDispatch.reason, now: now() });
    return fin(actorAtDispatch.outcome, { reason: actorAtDispatch.reason });
  }
  if (signal.aborted) {
    finishGoal(db, { requestKey, goal, state: "uncertain", outcome: "stale", detail: "request-cancelled", now: now() });
    return fin("stale", { reason: "request-cancelled" });
  }
  const policyBeforeSend = dispatchPolicy();
  if (policyBeforeSend) {
    finishGoal(db, { requestKey, goal, state: "uncertain", outcome: "stale", detail: policyBeforeSend.reason, now: now() });
    return fin("stale", { reason: policyBeforeSend.reason });
  }
  const conflictBeforeSend = pinConflict(goal);
  if (conflictBeforeSend) {
    finishGoal(db, { requestKey, goal, state: "uncertain", outcome: "denied-conflict", detail: conflictBeforeSend, now: now() });
    const first = surfaceUnresolvedOnce(db, { requestKey: unresolvedKey, goalId: goal.id, reason: conflictBeforeSend, now: now() });
    return fin("unresolved", { reason: conflictBeforeSend, silent: !first });
  }
  const sent = await bounded(
    actorAtDispatch.handle.respondToPermission({ requestId: request.id, response: ALLOW_ONCE }).then(() => true),
    DEFAULT_LABEL_READ_TIMEOUT_MS,
    signal,
  );
  if (!sent) {
    finishGoal(db, { requestKey, goal, state: "uncertain", outcome: "uncertain", detail: "send-unconfirmed", now: now() });
    return fin("uncertain", { reason: "send-unconfirmed" });
  }
  const deadline = performance.now() + confirmMs;
  do {
    if (signal.aborted) break;
    const remaining = deadline - performance.now();
    const after = await bounded(actorAtDispatch.handle.refresh(), Math.max(1, Math.min(DEFAULT_LABEL_READ_TIMEOUT_MS, remaining)), signal);
    if (!signal.aborted && after && exactSession(after.agent, goal.actor) &&
        (after.agent as { cwd?: unknown }).cwd === goal.actor.cwd &&
        Array.isArray(after.agent.pendingPermissions) &&
        !after.agent.pendingPermissions.some((entry) => entry.id === request.id)) {
      finishGoal(db, { requestKey, goal, state: "confirmed", outcome: "permission-cleared", detail: "clearance-request-no-longer-pending:operation-outcome-unverified", now: now() });
      return fin("answered", { clearance: "request-no-longer-pending", operationOutcome: "unverified" });
    }
    const left = deadline - performance.now();
    if (left <= 0) break;
    await new Promise<void>((resolve) => setTimeout(resolve, Math.min(QUESTION_POLL_MS, left)));
  } while (performance.now() < deadline);
  finishGoal(db, { requestKey, goal, state: "uncertain", outcome: "uncertain", detail: "clearance-unconfirmed", now: now() });
  return fin("uncertain", { reason: "clearance-unconfirmed" });
}

/** A valid initial pin or scoped goal policy opts in to the hook. Each observation and dispatch reads the operator file again. */
export function contributePinnedPermissionDisposition(server: PluginServerContext, options: Options = {}): () => void {
  const { home = dirname(readConfig().paseoWorktreesRoot), now = Date.now, confirmMs = QUESTION_CONFIRM_MS, log = console.log } = options;
  const mode = (status: PinRead["status"] | "storage-unavailable", pins = 0) =>
    log(JSON.stringify({ event: PINNED_DISPOSITION_MODE_EVENT, status, pins, registered: status === "enabled" }));
  const goalMode = (status: ScopedGoalRead["status"], goals = 0) =>
    log(JSON.stringify({ event: SCOPED_GOAL_MODE_EVENT, status, goals, registered: status === "enabled" }));
  const inactive = () => {};
  let db: DatabaseSync | undefined;
  try {
    if (!isAbsolute(home)) throw new Error("An absolute Paseo home is required.");
    const homeInfo = lstatSync(home);
    if (!homeInfo.isDirectory() || homeInfo.isSymbolicLink() || !owner(homeInfo, 0o022)) {
      throw new Error("The Paseo home is not a private directory.");
    }
    const root = realpathSync(home);
    const rootInfo = lstatSync(root);
    if (!rootInfo.isDirectory() || rootInfo.isSymbolicLink() || !owner(rootInfo, 0o022)) {
      throw new Error("The resolved Paseo home is not a private directory.");
    }
    const file = join(root, "plugin-config", "kontor", "pinned-permission-dispositions.json");
    const readPins = (): PinRead => {
      const directory = dirname(file);
      try {
        for (const path of [dirname(directory), directory]) {
          const info = lstatSync(path);
          if (!info.isDirectory() || !owner(info, 0o022)) return { status: "invalid", pins: [] };
        }
      } catch (error) {
        return { status: (error as NodeJS.ErrnoException).code === "ENOENT" ? "absent" : "invalid", pins: [] };
      }
      return readPinnedDispositions(file, now());
    };
    const readGoals = (): ScopedGoalRead => readScopedGoalPoliciesAtHome(root, now());
    const initial = readPins();
    const initialGoals = readGoals();
    if (initial.status !== "enabled") {
      if (initial.status !== "absent") mode(initial.status);
    }
    if (initialGoals.status !== "absent") goalMode(initialGoals.status, initialGoals.goals.length);
    if (initial.status !== "enabled" && initialGoals.status !== "enabled") return inactive;
    const ledger = openClaims(root);
    db = ledger;
    const stop = server.addHook("agent.permission.before", async (event, context) => {
      const outcome: ApplierResult = await createApplier(context.paseo, ledger, readPins, readGoals, now, confirmMs)(event, context.signal)
        .catch(() => ({ outcome: "uncertain", pinId: null }));
      if (outcome.outcome !== "unknown" && !outcome.silent) {
        const { silent: _silent, ...logged } = outcome;
        log(JSON.stringify({ event: PINNED_DISPOSITION_EVENT, agentId: event.agent.id, requestId: event.request.id, ...logged }));
      }
    });
    if (initial.status === "enabled") mode("enabled", initial.pins.length);
    return () => { stop(); ledger.close(); };
  } catch {
    db?.close();
    mode("storage-unavailable");
    return inactive;
  }
}

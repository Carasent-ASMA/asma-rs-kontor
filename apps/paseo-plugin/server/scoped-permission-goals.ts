import { createHash } from "node:crypto";
import { closeSync, constants, fstatSync, lstatSync, openSync, readSync, readlinkSync, realpathSync, type Stats } from "node:fs";
import { basename, dirname, isAbsolute, join, posix, resolve } from "node:path";
import { parseDocument } from "yaml";
import { z } from "zod";
import { rawPaseoHome } from "./config";
import { parentBinding } from "./labels";
import {
  requiresConsequentialDecisionText, stableJson, type DecisionExplanation, type PermissionRequestLike,
} from "../shared/session-questions";


const MAX_GOAL_BYTES = 64 * 1024;
const MAX_GOALS = 16;
const MAX_STEPS = 24;
const MAX_USES = 32;
const PROVIDER = "opencode";

const key = z.string().min(1).max(400);
const goalId = z.string().regex(/^[A-Za-z0-9][A-Za-z0-9._-]{0,79}$/);
const revision = z.string().regex(/^[A-Za-z0-9][A-Za-z0-9._-]{0,79}$/);
const reference = z.string().regex(/^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$/);
const summary = z.string().min(1).max(240).refine(
  (value) => !/[\u0000-\u001f\u007f]/.test(value),
  "summary must be one line",
).refine(
  (value) => value.trim().split(/\s+/).length <= 8,
  "summary must be a short sentence of at most eight words",
);

/** Future scopes accept only canonical absolute paths without wildcard or ambiguous segments. */
function canonicalAbsolutePath(value: string): boolean {
  if (!isAbsolute(value) || value.startsWith("//") || value.length < 2 || value.endsWith("/")) return false;
  if (/[\u0000-\u001f\u007f*?[\]{}<>|"`\\]/.test(value)) return false;
  const parts = value.split("/").slice(1);
  if (parts.some((part) => part.length === 0 || part === "." || part === "..")) return false;
  return posix.normalize(value) === value;
}

/** The exact read target must exist as a regular file and resolve to its own declared path. */
function trustedScopeFile(path: string): boolean {
  if (!canonicalAbsolutePath(path)) return false;
  try {
    const info = lstatSync(path);
    if (!info.isFile() || info.isSymbolicLink()) return false;
    return realpathSync(path) === path;
  } catch {
    return false;
  }
}

const filePath = z.string().min(1).max(1000).refine(canonicalAbsolutePath, "resource path must be an exact canonical absolute path");
const cwd = z.string().min(1).max(1000).refine(canonicalAbsolutePath, "cwd must be a canonical absolute path");
const parentAgentId = z.string().min(1).max(400).nullable();

const actorSchema = z.object({
  serverId: key,
  projectId: key,
  workspaceId: key,
  agentId: key,
  provider: z.literal(PROVIDER),
  sessionId: key,
  cwd,
  parentAgentId,
}).strict();

const stepSchema = z.object({
  operation: z.literal("read"),
  resource: z.object({ kind: z.literal("file"), path: filePath }).strict(),
  action: z.literal("allow_once"),
  maxUses: z.number().int().min(1).max(MAX_USES),
}).strict();

const routeSchema = z.object({
  executor: actorSchema,
  reference,
}).strict();

const goalSchema = z.object({
  id: goalId,
  revision,
  state: z.enum(["active", "completed", "revoked"]),
  summary,
  actor: actorSchema,
  expiresAt: z.iso.datetime(),
  maxSteps: z.number().int().min(1).max(MAX_STEPS),
  steps: z.array(stepSchema).min(1).max(MAX_STEPS),
  route: routeSchema.optional(),
}).strict();

const documentSchema = z.object({
  version: z.literal(1),
  enabled: z.boolean(),
  goals: z.array(goalSchema).max(MAX_GOALS),
}).strict();

export type ScopedGoalActor = z.infer<typeof actorSchema>;
export type ScopedGoalStep = z.infer<typeof stepSchema>;
export type ScopedGoalPolicy = z.infer<typeof goalSchema>;
export type ScopedGoal = ScopedGoalPolicy & { read: true; ruleId: string; stepKeys: readonly string[] };
export type ScopedGoalRead = {
  readonly status: "absent" | "disabled" | "invalid" | "expired" | "ended" | "enabled";
  readonly goals: readonly ScopedGoal[];
};

/** The operator-owned scoped goal policy file beside the exact pin file. */
export function scopedGoalPolicyFile(home: string): string {
  return join(resolveTrustedPaseoHome(home).root, "plugin-config", "kontor", "scoped-permission-goals.json");
}

const owner = (info: ReturnType<typeof fstatSync>, mask: number) =>
  info.uid === process.getuid?.() && (Number(info.mode) & mask) === 0;

export type TrustedPaseoHome = {
  readonly home: string;
  readonly root: string;
  readonly homeDev: number;
  readonly homeIno: number;
  readonly rootDev: number;
  readonly rootIno: number;
  readonly linkTarget: string | null;
};

const pathPrefixes = (path: string): string[] => {
  const parts = path.split("/").filter((part) => part.length > 0);
  const prefixes: string[] = [];
  let prefix = "";
  for (const part of parts) {
    prefix = `${prefix}/${part}`;
    prefixes.push(prefix);
  }
  return prefixes;
};

/** A directory that other users cannot replace or redirect: owner is the current user or root, no world write, and group write only for root:root. */
const protectedDirectory = (info: Stats): boolean => {
  const uid = process.getuid?.();
  if (uid === undefined || !info.isDirectory() || info.isSymbolicLink()) return false;
  if (info.uid !== uid && info.uid !== 0) return false;
  const mode = Number(info.mode);
  if ((mode & 0o002) !== 0) return false;
  return (mode & 0o020) === 0 || (info.uid === 0 && info.gid === 0);
};

/** Ancestors may also pass through a root-owned sticky temporary directory; the private user subtree below remains protected. */
const protectedAncestor = (info: Stats): boolean => {
  if (protectedDirectory(info)) return true;
  const mode = Number(info.mode);
  if (!info.isDirectory() || info.isSymbolicLink() || info.uid !== 0 || (mode & 0o1000) === 0) return false;
  return (mode & 0o020) === 0 || info.gid === 0;
};

/** The physical home itself must be an owner-only directory, not a link. */
const privateOwnedDirectory = (info: Stats): boolean =>
  process.getuid?.() !== undefined && info.isDirectory() && !info.isSymbolicLink() && owner(info, 0o022);

/** Reject lexical traversal before resolving, so a link/.. cannot hide an untrusted component. */
const assertNoTraversal = (path: string): void => {
  if (!isAbsolute(path) || path.startsWith("//") || path.split("/").some((part) => part === "." || part === "..")) {
    throw new Error("The Paseo home path must be canonical absolute without traversal.");
  }
};

/** Only root-owned system links may appear in a path before the trusted home alias itself. */
const assertProtectedSystemPrefixes = (path: string): void => {
  for (const prefix of pathPrefixes(path)) {
    const info = lstatSync(prefix);
    if (!info.isSymbolicLink()) continue;
    if (info.uid !== 0) throw new Error("The Paseo home path resolves through an untrusted link.");
    const parent = dirname(prefix);
    if (parent === prefix || !protectedDirectory(lstatSync(parent))) {
      throw new Error("The Paseo home path resolves through a writable intermediary.");
    }
  }
};

const assertProtectedAncestors = (directory: string): void => {
  for (const prefix of pathPrefixes(directory)) {
    const info = lstatSync(prefix);
    if (!protectedAncestor(info)) throw new Error("The Paseo home directory path is not protected.");
  }
};

export type PaseoHomeAuthority =
  | { readonly status: "trusted"; readonly home: TrustedPaseoHome }
  | { readonly status: "invalid" };

/** Resolve the startup authority once from the raw home source; an invalid result is explicit and never falls back. */
export function resolvePaseoHomeAuthority(home: string = rawPaseoHome()): PaseoHomeAuthority {
  try {
    return { status: "trusted", home: resolveTrustedPaseoHome(home) };
  } catch {
    return { status: "invalid" };
  }
}

/**
 * Resolve a normal private Paseo home, or one direct absolute symlink alias
 * owned by the current user in a safe containing directory. The resolved
 * physical directory is validated once by the caller and passed through all
 * reads, claims and rechecks; nested config and state files keep their own
 * no-symlink, owner-only checks under that root.
 */
export function resolveTrustedPaseoHome(home: string): TrustedPaseoHome {
  assertNoTraversal(home);
  const logical = resolve(home);
  const initial = lstatSync(logical);
  let linkTarget: string | null = null;
  if (initial.isSymbolicLink()) {
    const uid = process.getuid?.();
    if (uid === undefined || initial.uid !== uid) {
      throw new Error("The Paseo home alias is not owned by the current user.");
    }
    const rawTarget = readlinkSync(logical);
    assertNoTraversal(rawTarget);
    const parent = dirname(logical);
    assertProtectedSystemPrefixes(parent);
    const parentInfo = lstatSync(parent);
    if (!protectedDirectory(parentInfo)) throw new Error("The Paseo home alias containing directory is not safe.");
    assertProtectedAncestors(realpathSync(parent));
    assertProtectedSystemPrefixes(resolve(rawTarget));
    linkTarget = rawTarget;
  } else if (initial.isDirectory()) {
    if (!owner(initial, 0o022)) throw new Error("The Paseo home is not a private directory.");
    assertProtectedSystemPrefixes(dirname(logical));
  } else {
    throw new Error("The Paseo home is not a directory.");
  }
  const root = realpathSync(logical);
  if (!isAbsolute(root)) throw new Error("The resolved Paseo home is not absolute.");
  const rootInfo = lstatSync(root);
  if (!privateOwnedDirectory(rootInfo)) throw new Error("The resolved Paseo home is not a private owned directory.");
  const rootParent = dirname(root);
  const rootParentInfo = lstatSync(rootParent);
  if (!protectedDirectory(rootParentInfo)) throw new Error("The Paseo home parent directory is not safe.");
  assertProtectedAncestors(rootParent);
  if (realpathSync(logical) !== root) throw new Error("The Paseo home resolution changed.");
  const finalHome = lstatSync(logical);
  if (finalHome.dev !== initial.dev || finalHome.ino !== initial.ino || finalHome.uid !== initial.uid) {
    throw new Error("The Paseo home changed during validation.");
  }
  if (initial.isSymbolicLink() && readlinkSync(logical) !== linkTarget) {
    throw new Error("The Paseo home alias changed during validation.");
  }
  return {
    home: logical,
    root,
    homeDev: initial.dev,
    homeIno: initial.ino,
    rootDev: rootInfo.dev,
    rootIno: rootInfo.ino,
    linkTarget,
  };
}

/** Revalidate the startup home and reject identity drift instead of following a retargeted alias or replaced root. */
export function verifyTrustedPaseoHome(home: TrustedPaseoHome): boolean {
  try {
    const current = resolveTrustedPaseoHome(home.home);
    return current.root === home.root &&
      current.homeDev === home.homeDev && current.homeIno === home.homeIno &&
      current.rootDev === home.rootDev && current.rootIno === home.rootIno &&
      current.linkTarget === home.linkTarget;
  } catch {
    return false;
  }
}

const hash = (value: unknown) => createHash("sha256").update(stableJson(value)).digest("hex");

export function goalRuleId(goal: ScopedGoalPolicy): string {
  return hash(goal);
}

export function goalStepKey(goal: ScopedGoalPolicy, step: ScopedGoalStep): string {
  return hash([goal.id, goal.revision, step.operation, step.resource, step.action]);
}

/** The exact typed request surface this recovery understands; every other shape is declined. */
const supportedActionSchema = z.object({
  id: key,
  label: z.string(),
  behavior: z.enum(["allow", "deny"]),
  variant: z.enum(["primary", "secondary", "danger"]).optional(),
  intent: z.string().optional(),
}).strict();

const toolContextSchema = z.object({ messageID: key, callID: key }).strict();
const emptyMetadataSchema = z.object({}).strict();

// Paseo's live v1 OpenCode read projection carries the exact resource in input.patterns
// and repeats it, with the tool provenance, in detail.input. Both are checked together.
// Arbitrary metadata/options and alternate target fields are not accepted.
const providerReadInputSchema = z.object({
  patterns: z.array(filePath).length(1),
  metadata: emptyMetadataSchema,
  tool: toolContextSchema,
}).strict();
const providerReadDetailSchema = z.object({
  type: z.literal("unknown"),
  input: z.object({
    permission: z.literal("read"),
    patterns: z.array(filePath).length(1),
    metadata: emptyMetadataSchema,
    tool: toolContextSchema,
  }).strict(),
  output: z.null(),
}).strict();
const providerReadRequestSchema = z.object({
  id: key,
  provider: z.literal(PROVIDER),
  kind: z.literal("tool"),
  name: z.literal("read"),
  title: z.string().optional(),
  description: z.string().optional(),
  input: providerReadInputSchema,
  detail: providerReadDetailSchema,
  actions: z.array(supportedActionSchema).min(1).max(32),
}).strict();

export type ParsedGoalRequest = {
  readonly request: PermissionRequestLike & { readonly id: string; readonly provider: string };
  readonly resource: string;
  readonly fullHash: string;
  readonly shape: "provider-v1";
};

function validActions(actions: readonly z.infer<typeof supportedActionSchema>[]): boolean {
  const seen = new Set<string>();
  for (const action of actions) {
    if (seen.has(action.id)) return false;
    seen.add(action.id);
    if (action.id === "allow_once") {
      if (action.behavior !== "allow" || action.variant === "danger" || action.intent !== undefined) return false;
    } else if (action.id === "allow_always") {
      if (action.behavior !== "allow") return false;
    } else if (action.id === "deny") {
      if (action.behavior !== "deny") return false;
    } else {
      return false;
    }
  }
  return actions.filter((action) => action.id === "allow_once").length === 1;
}

/**
 * Validate the whole provider request surface, not only the v1 pin digest.
 * Unknown fields, another provider, a non-read tool, a V2 action vocabulary,
 * arbitrary metadata/options, alternate targets, or a lossy/mismatched
 * resource are declined for goal recovery. Existing exact operator pins keep
 * their v1 rule.
 */
export function parseGoalRequest(request: PermissionRequestLike & { id?: unknown; provider?: unknown }): ParsedGoalRequest | null {
  const parsed = providerReadRequestSchema.safeParse(request);
  if (!parsed.success) return null;
  const data = parsed.data;
  const resource = data.input.patterns[0]!;
  if (stableJson(data.detail.input.patterns) !== stableJson(data.input.patterns) ||
      stableJson(data.detail.input.metadata) !== stableJson(data.input.metadata) ||
      stableJson(data.detail.input.tool) !== stableJson(data.input.tool)) return null;
  if (data.description !== undefined && data.description !== `Scope: ${resource}`) return null;
  if (!validActions(data.actions)) return null;
  // V2's once/always/reject ids never reach here. The whole typed surface is pinned.
  const fullHash = hash(data);
  return { request: data as ParsedGoalRequest["request"], resource, fullHash, shape: "provider-v1" };
}

export function requestMatchesGoalStep(goal: ScopedGoalPolicy, step: ScopedGoalStep, parsed: ParsedGoalRequest): boolean {
  return step.operation === "read" && step.action === "allow_once" &&
    step.resource.kind === "file" && step.resource.path === parsed.resource &&
    parsed.request.name === step.operation;
}

/** Read the operator-owned goal policy with the same private-file discipline as the pin file. */
export function readScopedGoalPolicies(file: string, now = Date.now()): ScopedGoalRead {
  const empty = (status: ScopedGoalRead["status"]): ScopedGoalRead => ({ status, goals: [] });
  if (!isAbsolute(file)) return empty("invalid");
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
      if (!info.isFile() || info.nlink !== 1 || !owner(info, 0o077) || info.size > MAX_GOAL_BYTES) return empty("invalid");
      const bytes = Buffer.alloc(MAX_GOAL_BYTES + 1);
      let length = 0;
      while (length < bytes.length) {
        const read = readSync(fd, bytes, length, bytes.length - length, null);
        if (read === 0) break;
        length += read;
      }
      if (length !== info.size || length > MAX_GOAL_BYTES) return empty("invalid");
      raw = new TextDecoder("utf-8", { fatal: true }).decode(bytes.subarray(0, length));
    } finally {
      closeSync(fd);
    }
    const document = documentSchema.parse(JSON.parse(raw));
    if (parseDocument(raw).errors.length) return empty("invalid");
    if (!document.enabled || document.goals.length === 0) return empty("disabled");

    const unique = new Map<string, ScopedGoal>();
    for (const goal of document.goals) {
      if (!Number.isFinite(Date.parse(goal.expiresAt))) return empty("invalid");
      if (goal.steps.some((step) => step.maxUses > goal.maxSteps)) return empty("invalid");
      if (goal.steps.some((step) => !trustedScopeFile(step.resource.path))) return empty("invalid");
      const stepKeys = new Set<string>();
      for (const step of goal.steps) {
        const stepKey = goalStepKey(goal, step);
        if (stepKeys.has(stepKey)) return empty("invalid");
        stepKeys.add(stepKey);
      }
      if (unique.has(goal.id)) return empty("invalid");
      const ruleId = goalRuleId(goal);
      unique.set(goal.id, { ...goal, read: true, ruleId, stepKeys: [...stepKeys] });
    }
    const all = [...unique.values()];
    const active = all.filter((goal) => goal.state === "active" && Date.parse(goal.expiresAt) > now);
    if (active.length) return { status: "enabled", goals: active };
    if (all.some((goal) => goal.state === "revoked" || goal.state === "completed")) return empty("ended");
    return empty("expired");
  } catch {
    return empty("invalid");
  }
}

function readScopedGoalPoliciesAtRoot(root: string, now: number): ScopedGoalRead {
  const invalid = { status: "invalid" as const, goals: [] };
  try {
    const file = join(root, "plugin-config", "kontor", "scoped-permission-goals.json");
    for (const path of [join(root, "plugin-config"), dirname(file)]) {
      try {
        const info = lstatSync(path);
        if (!info.isDirectory() || info.isSymbolicLink() || !owner(info, 0o022)) return invalid;
      } catch (error) {
        return { status: (error as NodeJS.ErrnoException).code === "ENOENT" ? "absent" : "invalid", goals: [] };
      }
    }
    return readScopedGoalPolicies(file, now);
  } catch {
    return invalid;
  }
}

/** Read from the private plugin config folder using a startup-validated physical home and failing closed on identity drift. */
export function readScopedGoalPoliciesAtTrustedHome(home: TrustedPaseoHome, now = Date.now()): ScopedGoalRead {
  if (!verifyTrustedPaseoHome(home)) return { status: "invalid", goals: [] };
  return readScopedGoalPoliciesAtRoot(home.root, now);
}

/** Read from a normal private home or a trusted protected home alias; invalid home authority is invalid, never absent. */
export function readScopedGoalPoliciesAtHome(home: string, now = Date.now()): ScopedGoalRead {
  const invalid = { status: "invalid" as const, goals: [] };
  try {
    return readScopedGoalPoliciesAtRoot(resolveTrustedPaseoHome(home).root, now);
  } catch {
    return invalid;
  }
}

export type TrustedDecisionContext = {
  readonly activeGoal?: boolean;
  readonly goalSummary?: string | null;
  /** Full canonical paths declared by the operator in the active goal policy. */
  readonly trustedPaths?: readonly string[] | null;
};

function cleanGoalSummary(value: string | null | undefined): string | null {
  if (!value) return null;
  const cleaned = value.replace(/[\u0000-\u001f\u007f]+/g, " ").replace(/\s+/g, " ").trim();
  if (!cleaned) return null;
  const words = cleaned.split(" ");
  const clipped = words.slice(0, 8).join(" ");
  return `${clipped.replace(/[.!?]+$/, "")}.`;
}

function trustedFileLabel(path: string): string | null {
  if (!canonicalAbsolutePath(path)) return null;
  const leaf = basename(path);
  return /^[A-Za-z0-9][A-Za-z0-9._ -]{0,63}$/.test(leaf) && !/^\.+$/.test(leaf) ? leaf : null;
}

function structuredDeleteTarget(request: PermissionRequestLike): string | null {
  if (request.kind !== "tool") return null;
  const input = request.input as { filePath?: unknown; path?: unknown; patterns?: unknown } | undefined;
  const detail = (request as { detail?: unknown }).detail as {
    filePath?: unknown; path?: unknown; input?: { patterns?: unknown };
  } | undefined;
  const candidates: string[] = [];
  let ambiguous = false;
  const addPatterns = (value: unknown) => {
    if (value === undefined) return;
    if (!Array.isArray(value) || value.length !== 1 || typeof value[0] !== "string") {
      ambiguous = true;
      return;
    }
    candidates.push(value[0]);
  };
  addPatterns(input?.patterns);
  addPatterns(detail?.input?.patterns);
  for (const value of [input?.filePath, input?.path, detail?.filePath, detail?.path]) {
    if (value !== undefined) {
      if (typeof value === "string") candidates.push(value);
      else ambiguous = true;
    }
  }
  if (ambiguous || candidates.length === 0) return null;
  const unique = new Set(candidates);
  if (unique.size !== 1) return null;
  const target = candidates[0]!;
  return canonicalAbsolutePath(target) ? target : null;
}

function decisionShape(request: PermissionRequestLike, trustedPaths: readonly string[]): {
  readonly act: string;
  readonly loss: string;
  readonly safeDefault: string;
  readonly question: string;
} {
  if (request.name === "delete" || request.name === "remove") {
    const target = structuredDeleteTarget(request);
    const matched = target === null ? undefined : trustedPaths.find((path) => path === target);
    const label = matched === undefined ? null : trustedFileLabel(matched);
    if (label) {
      const named = `the file "${label}"`;
      return {
        act: `permanently remove ${named}`,
        loss: `Approving could permanently remove ${named} and its contents.`,
        safeDefault: "If you wait, the safe default is to leave it in place.",
        question: `Should I remove ${named}?`,
      };
    }
    return {
      act: "permanently remove an item whose identity cannot be confirmed",
      loss: "Approving could permanently remove existing data.",
      safeDefault: "If you wait, the safe default is to leave it in place.",
      question: "Should I remove this item?",
    };
  }
  return {
    act: "write to or change a file",
    loss: "Approving could overwrite or permanently lose any current contents.",
    safeDefault: "If you wait, the safe default is to leave the file unchanged.",
    question: "Should I change this file?",
  };
}

/**
 * Build one short plain-language explanation for a genuinely consequential
 * file change or deletion. It uses only the trusted operation category, an
 * exact deletion target when it matches an operator-declared path, and
 * operator-owned goal evidence; it never repeats provider command text,
 * request input, or untrusted title/label prose, and never claims facts about
 * workspace placement, ownership or other activity.
 */
export function explainPermissionDecision(
  request: PermissionRequestLike,
  options: TrustedDecisionContext = {},
): DecisionExplanation | null {
  if (!requiresConsequentialDecisionText(request)) return null;
  const trustedPaths = [...new Set((options.trustedPaths ?? [])
    .filter((path) => canonicalAbsolutePath(path)))].slice(0, 4);
  const files = [...new Set(trustedPaths
    .map((path) => trustedFileLabel(path))
    .filter((value): value is string => value !== null))].slice(0, 2);
  const shape = decisionShape(request, trustedPaths);
  const goal = cleanGoalSummary(options.goalSummary);
  const activeGoal = options.activeGoal ?? (goal !== null || files.length > 0);
  const goalSentence = goal
    ? `Goal: ${goal}`
    : activeGoal ? "A goal applies to this session, but not to this step." : "No approved goal note covers this request.";
  const reading = files.length === 1 ? files[0] : files.length > 1 ? `${files[0]} and ${files[1]}` : null;
  const pause = activeGoal
    ? reading ? `It is paused because the approved steps only allow reading ${reading}.` : "It is paused because the active goal does not cover this step."
    : "It is paused because no approved read-only step covers it.";
  const message = [
    goalSentence,
    `This step would ${shape.act}.`,
    pause,
    shape.loss,
    "I cannot confirm whether it is still needed or whether a backup exists.",
    "I recommend keeping it unchanged and preparing a safer alternative first.",
    shape.safeDefault,
    shape.question,
  ].join(" ");
  return { message };
}

export type AgentGoalEvidence = {
  readonly activeGoal: boolean;
  readonly goalSummary: string | null;
  readonly trustedPaths: readonly string[];
};

type GoalAgentLike = {
  readonly id: string;
  readonly workspaceId?: string | null;
  readonly provider?: string;
  readonly parentAgentId?: unknown;
  readonly labels?: Record<string, string> | null;
  readonly persistence?: { readonly provider?: string; readonly sessionId?: string | null } | null;
  readonly runtimeInfo?: { readonly provider?: string; readonly sessionId?: string | null } | null;
};

function goalsBoundToAgent(goals: readonly ScopedGoal[], agent: GoalAgentLike): ScopedGoal[] {
  const persistenceSession = agent.persistence?.provider === PROVIDER ? agent.persistence.sessionId : null;
  const runtimeSession = agent.runtimeInfo?.provider === PROVIDER ? agent.runtimeInfo.sessionId : null;
  const sessionId = persistenceSession ?? runtimeSession;
  if (agent.provider !== PROVIDER || !sessionId) return [];
  const binding = parentBinding(agent);
  if (binding.status === "conflict") return [];
  return goals.filter((goal) =>
    goal.actor.agentId === agent.id && goal.actor.workspaceId === agent.workspaceId &&
    goal.actor.provider === PROVIDER && goal.actor.sessionId === sessionId &&
    goal.actor.parentAgentId === binding.parent);
}

/** Trusted goal summary and approved read targets for the exact native session, if any. */
export function goalEvidenceForAgent(goals: readonly ScopedGoal[], agent: GoalAgentLike): AgentGoalEvidence {
  const matches = goalsBoundToAgent(goals, agent);
  if (matches.length === 0) return { activeGoal: false, goalSummary: null, trustedPaths: [] };
  const summaries = [...new Set(matches.map((goal) => goal.summary))];
  const paths = [...new Set(matches.flatMap((goal) => goal.steps.map((step) => step.resource.path)))].slice(0, 4);
  return {
    activeGoal: true,
    goalSummary: summaries.length === 1 ? summaries[0]! : null,
    trustedPaths: paths,
  };
}

/** Conservative bulk-hold classification, independent from strict grant eligibility. */
export type RouteHoldDecision = {
  readonly reason: string;
  readonly message: string;
};

/** A read-like tool request cannot be bulk-accepted when a route may govern it. */
function isReadToolRequest(request: PermissionRequestLike): boolean {
  if (request.kind !== "tool") return false;
  const name = typeof request.name === "string" ? request.name.trim().toLowerCase() : "";
  if (name === "read") return true;
  const detail = (request as { detail?: unknown }).detail as {
    type?: unknown; input?: { permission?: unknown };
  } | undefined;
  return detail?.type === "read" || detail?.input?.permission === "read";
}

/**
 * A conservative hold for Questions bulk actions, not a permission grant and not
 * a route match. Any active routed goal on this caller holds bulk reads even when
 * the full grant projection, action eligibility, target or session evidence is
 * missing, conflicting or drifted. An unreadable or invalid policy cannot prove
 * that no route applies, so reads stay held for individual review. Ordinary
 * reads without an active route remain under their normal rules.
 */
export function routeHoldForRequest(
  policy: ScopedGoalRead | null | undefined,
  agent: GoalAgentLike,
  request: PermissionRequestLike,
): RouteHoldDecision | null {
  if (!isReadToolRequest(request) || !policy) return null;
  if (policy.status === "invalid") {
    return { reason: ROUTE_POLICY_HOLD_REASON, message: ROUTE_POLICY_HOLD_MESSAGE };
  }
  if (policy.status !== "enabled") return null;
  const routeActiveForCaller = policy.goals.some((goal) =>
    goal.route !== undefined && goal.actor.agentId === agent.id);
  return routeActiveForCaller
    ? { reason: ROUTE_HANDOFF_REASON, message: ROUTE_HANDOFF_MESSAGE }
    : null;
}

/** Paseo 0.21.5 sends by agent id and has no atomic condition on both the pending caller request and receiver binding. */
export const ROUTE_HANDOFF_REASON = "route-host-atomic-dispatch-unavailable";
export const ROUTE_HANDOFF_MESSAGE = "Paseo cannot confirm who would receive this request at the moment it is sent. The request is still waiting. Use the original session to review it.";
export const ROUTE_POLICY_HOLD_REASON = "goal-policy-unreadable-or-invalid";
export const ROUTE_POLICY_HOLD_MESSAGE = "The operator permission policy cannot be read safely, so this read stays pending for individual review. Use the original session to review it.";

export const GOAL_POLICY_PATH = "plugin-config/kontor/scoped-permission-goals.json";
export const GOAL_POLICY_VERSION = 1;
export const GOAL_POLICY_PROVIDER = PROVIDER;

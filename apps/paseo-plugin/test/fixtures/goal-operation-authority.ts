/**
 * Trusted test dependency for ASMA-9594. It MODELS contracts that the installed Paseo 0.21.6
 * host and Kontor do not provide, so production never imports it:
 * - a host-authenticated invocation (origin, native session generation, invocation ID) on each
 *   plugin tool call, which `AgentToolContext` lacks;
 * - a protected operator consent path outside the requester's reach;
 * - a protected executor that takes a confined, bounded, immutable snapshot of real files.
 * Every use of a modeled contract is counted, so tests can assert that they depended on it.
 * Model limits: in-memory and single-process (no durable intent, restart reconciliation or
 * cross-process locking); the invocation is trusted because the test constructs it, not because a
 * host signed it; a grant is identified by object identity; the executor checks the path chain
 * by name and inode with lstat (there is no openat or descriptor-relative walk), so a race between
 * those checks and the open remains possible; consent and denial come from test calls, not from an
 * operator surface. Live identity/generation reads below are synthetic. Real use requires a
 * protected host generation fence atomic with spend/release; repeated SDK refreshes are not that fence.
 */
import type { AgentToolContext } from "@getpaseo/plugin/server";
import { createHash, randomUUID } from "node:crypto";
import { closeSync, constants, fstatSync, lstatSync, openSync, readSync, realpathSync, type Stats } from "node:fs";
import { isAbsolute, join, normalize } from "node:path";
import {
  GOAL_OPERATION_AUTHORITY_KIND, goalDigest,
  type GoalOpenFacts, type GoalOperationAuthority, type GoalOperationRequest, type GoalOperationResult, type GoalOutcome, type GoalRelease, type GoalTake,
} from "../../server/goal-operations";

export const MODELED_INVOCATION_FIELD = "modeledInvocation";
export const MODELED_CALLER_FENCE_FIELD = "modeledCallerFence";
export type ModeledInvocation = {
  readonly origin: "host-authenticated";
  readonly agentId: string;
  readonly sessionId: string;
  readonly generation: number;
  readonly invocationId: string;
};

export type ConsentResource = { readonly root: string; readonly relativePath: string; readonly maxBytes: number };
export type Consent = {
  readonly id: string;
  readonly revision: string;
  readonly caller: {
    readonly agentId: string; readonly workspaceId: string; readonly provider: string; readonly cwd: string;
    readonly sessionId: string; readonly generation: number; readonly parentAgentId: string | null;
  };
  readonly resources: Readonly<Record<string, ConsentResource>>;
  readonly maxUses: number;
  readonly expiresAt: number;
};

type BoundResource = ConsentResource & { readonly rootDev: number; readonly rootIno: number; readonly baseline: Uint8Array };
/** One approval. Replacing consent creates a new grant, even with the same ID and revision. */
type Grant = Consent & { state: "active" | "revoked"; uses: number; readonly bound: Readonly<Record<string, BoundResource>> };
type Operation = {
  readonly grant: Grant;
  readonly resourceId: string;
  state: "taken" | "released" | "withheld" | "failed";
  result?: GoalOperationResult;
  resultDigest?: string;
  reason?: string;
};
type Ticket = {
  readonly key: string; readonly replay: boolean; readonly grant: Grant; readonly resourceId: string;
  readonly requestDigest: string; readonly baselineSha256: string; readonly currentSha256: string;
  readonly request: Readonly<GoalOperationRequest>;
  readonly readLive: () => Promise<unknown>;
  readonly readCurrent: () => unknown;
  readonly contextUnchanged: () => boolean;
};
type LiveCaller = {
  id?: string; workspaceId?: string; provider?: string; cwd?: string; parentAgentId?: string | null;
  status?: string; archivedAt?: string | null; modeledGeneration?: number;
  persistence?: { sessionId?: string }; runtimeInfo?: { sessionId?: string };
};
const liveMatches = (value: unknown, caller: Consent["caller"]): boolean => {
  const live = value as LiveCaller | undefined;
  return !!live && live.id === caller.agentId && live.workspaceId === caller.workspaceId && live.provider === caller.provider &&
    live.cwd === caller.cwd && live.parentAgentId === caller.parentAgentId && live.status !== "closed" && live.archivedAt === null &&
    live.persistence?.sessionId === caller.sessionId && live.runtimeInfo?.sessionId === caller.sessionId && live.modeledGeneration === caller.generation;
};
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
const nonEmpty = (value: unknown): value is string => typeof value === "string" && value.length > 0 && value.length <= 128;

const sha256 = (bytes: Uint8Array) => createHash("sha256").update(bytes).digest("hex");
const same = (a: Stats, b: Stats) => a.dev === b.dev && a.ino === b.ino;

/** Approval and use share this boundary; a failed approval never installs a partial grant.
 * Paths are canonical POSIX components, without alternate separators, drive syntax or controls.
 * Name/inode checks still have the documented open race; this is not a descriptor-relative walk.
 */
function confinedSnapshot(resource: ConsentResource & { rootDev?: number; rootIno?: number }):
  { bytes: Uint8Array; rootDev: number; rootIno: number } | { reason: string } {
  try {
    if (!Number.isSafeInteger(resource.maxBytes) || resource.maxBytes <= 0 || resource.maxBytes > 64 * 1024) return { reason: "approved-resource-invalid" };
    if (typeof resource.root !== "string" || !isAbsolute(resource.root) || normalize(resource.root) !== resource.root ||
      typeof resource.relativePath !== "string" || /[\\:\u0000-\u001f\u007f]/.test(resource.relativePath)) return { reason: "path-not-confined" };
    const parts = resource.relativePath.split("/");
    if (parts.some((part) => !part || part === "." || part === ".." || part.trim() !== part)) return { reason: "path-not-confined" };
    if (realpathSync(resource.root) !== resource.root) return { reason: "path-not-confined" };
    const directories = [resource.root];
    for (const part of parts.slice(0, -1)) directories.push(join(directories.at(-1)!, part));
    const file = join(directories.at(-1)!, parts.at(-1)!);
    const chain = () => directories.map((path) => lstatSync(path));
    const before: Stats[] = [];
    for (const path of directories) {
      const info = lstatSync(path);
      if (!info.isDirectory() || info.isSymbolicLink()) return { reason: "path-not-confined" };
      before.push(info);
    }
    if (resource.rootDev !== undefined && (before[0]!.dev !== resource.rootDev || before[0]!.ino !== resource.rootIno)) return { reason: "worktree-changed" };
    const fd = openSync(file, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
    try {
      const opened = fstatSync(fd);
      if (!opened.isFile() || opened.nlink !== 1) return { reason: "target-not-a-plain-file" };
      if (opened.size > resource.maxBytes) return { reason: "target-too-large" };
      const after = chain();
      if (!same(lstatSync(file), opened) || after.some((info, index) => !same(info, before[index]!))) return { reason: "target-changed" };
      const bytes = Buffer.alloc(opened.size);
      let length = 0;
      while (length < bytes.length) {
        const read = readSync(fd, bytes, length, bytes.length - length, null);
        if (read === 0) break;
        length += read;
      }
      return length === opened.size ? { bytes: Uint8Array.from(bytes), rootDev: before[0]!.dev, rootIno: before[0]!.ino } : { reason: "target-changed" };
    } finally {
      closeSync(fd);
    }
  } catch {
    return { reason: "target-not-a-plain-file" };
  }
}

export type ModeledAuthorityHooks = {
  /** Runs inside take after authentication reads and before any use is spent. */
  duringTake?: () => void | Promise<void>;
  /** Runs at the end of a granted or replayed take, after any use is spent and the snapshot taken. */
  afterTake?: () => void | Promise<void>;
  /** Runs at the start of settle, before revalidation. */
  duringSettle?: () => void | Promise<void>;
  /** Runs after settle recorded a release and before its promise resolves. */
  afterRelease?: () => void | Promise<void>;
  /** Tamper with what the executor hands to the plugin. */
  tamper?: (resource: { baseline: { sha256: string; bytes: Uint8Array }; current: { sha256: string; bytes: Uint8Array }; maxBytes: number }) => void;
  /** Tamper with a replay the authority hands to the plugin. */
  tamperReplay?: (replay: { result: GoalOperationResult; resultDigest: string }) => void;
};

export function modeledAuthority(options: { now?: () => number } = {}) {
  const now = options.now ?? (() => Date.now());
  let consent: Grant | null = null;
  let stopped = false;
  const denied = new Set<string>();
  // Idempotency, key ownership and invocation bindings belong to the authority, not to one grant.
  const operations = new Map<string, Operation>();
  const keys = new Map<string, string>();
  const invocations = new Map<string, string>();
  const tickets = new Map<string, Ticket>();
  // Verified release digests recorded at settlement, not snapshot attempts or returned deliveries.
  const executions: string[] = [];
  const settled: GoalOutcome[] = [];
  // snapshots counts attempts; grant.uses counts admitted work, including later failed/withheld work.
  const counts = { authenticated: 0, snapshots: 0, takes: 0, fences: 0 };
  const hooks: ModeledAuthorityHooks = {};
  let failNextSettle: "lost-reply" | "before-record" | null = null;

  /** Why this exact grant may not be used now; a replacement is not the grant a call started with. */
  const inactive = (grant: Grant | null): string | null => {
    if (stopped) return "stopped";
    if (!grant || !consent) return "no-active-consent";
    if (consent !== grant) return "consent-replaced";
    if (grant.state !== "active") return "consent-revoked";
    if (now() >= grant.expiresAt) return "consent-expired";
    return null;
  };

  const authority: GoalOperationAuthority = {
    kind: GOAL_OPERATION_AUTHORITY_KIND,

    async offer(open: GoalOpenFacts) {
      const caller = consent?.caller;
      return inactive(consent) === null && !!caller && open.agentId === caller.agentId && open.workspaceId === caller.workspaceId &&
        open.provider === caller.provider && open.cwd === caller.cwd;
    },

    async take({ context, request }: { context: AgentToolContext; request: GoalOperationRequest }): Promise<GoalTake> {
      counts.takes += 1;
      const held = (reason: string): GoalTake => ({ status: "held", reason });
      request = Object.freeze({ ...request });
      const requestDigest = goalDigest(request);
      const invocation = { ...(context as unknown as Record<string, Partial<ModeledInvocation> | undefined>)[MODELED_INVOCATION_FIELD] };
      if (invocation?.origin !== "host-authenticated" || typeof invocation.invocationId !== "string" || !UUID.test(invocation.invocationId) ||
        !nonEmpty(invocation.agentId) || !nonEmpty(invocation.sessionId) || !Number.isSafeInteger(invocation.generation) || invocation.generation! < 1) {
        return held("caller-not-authenticated");
      }
      counts.authenticated += 1;
      // One host invocation answers one caller and one exact request; a retry of that request may reuse it.
      const binding = goalDigest([invocation.agentId, invocation.sessionId, invocation.generation, context.agent.id, requestDigest]);
      if ((invocations.get(invocation.invocationId) ?? binding) !== binding) return held("invocation-reused");
      invocations.set(invocation.invocationId, binding);
      const grant = consent;
      const stop = inactive(grant);
      if (stop) return held(stop);
      const caller = grant!.caller;
      const agent = Object.freeze({ ...context.agent });
      if (invocation.agentId !== agent.id || agent.id !== caller.agentId) return held("caller-not-approved");
      if (invocation.sessionId !== caller.sessionId || invocation.generation !== caller.generation) return held("stale-session");
      if (agent.workspaceId !== caller.workspaceId || agent.provider !== caller.provider || agent.cwd !== caller.cwd) return held("caller-placement-mismatch");
      if (agent.parentAgentId !== caller.parentAgentId) return held("ambiguous-or-substituted-parent");
      // Trusted test-only host contract: a current generation read in the same synchronous
      // section as spend/release. SDK snapshots alone cannot close a microtask or process race.
      const fence = (context as unknown as Record<string, unknown>)[MODELED_CALLER_FENCE_FIELD];
      if (typeof fence !== "function") return held("caller-not-authenticated");
      const readCurrent = () => { counts.fences += 1; return structuredClone(fence()); };
      const ref = context.paseo.agents.ref(agent.id);
      const readLive = async () => (await ref.refresh())?.agent;
      const contextBinding = () => goalDigest([
        context.agent.id, context.agent.workspaceId, context.agent.provider, context.agent.cwd, context.agent.parentAgentId,
        (context as unknown as Record<string, unknown>)[MODELED_INVOCATION_FIELD],
      ]);
      const pinnedContext = contextBinding();
      const contextUnchanged = () => contextBinding() === pinnedContext;
      if (!liveMatches(await readLive(), caller)) return held("live-session-mismatch");
      await hooks.duringTake?.();
      // The final async read precedes the synchronous intent, snapshot and admission section.
      await readLive();
      const live = readCurrent();
      const after = inactive(grant);
      if (after) return held(after);
      if (context.signal.aborted) return held("cancelled");
      if (!contextUnchanged() || !liveMatches(live, caller)) return held("live-session-mismatch");
      const resource = grant!.bound[request.resourceId];
      if (!resource) return held("resource-not-approved");
      if (denied.has(request.resourceId)) return held("explicitly-denied");
      const scope = [caller.agentId, caller.sessionId, caller.generation];
      const keyOwner = goalDigest([...scope, request.operationKey]);
      const priorDigest = keys.get(keyOwner);
      if (priorDigest !== undefined && priorDigest !== requestDigest) return held("operation-key-conflict");
      const key = goalDigest([...scope, requestDigest]);
      const prior = operations.get(key);
      if (prior) {
        // Neither replay a result approved under a replaced grant nor run it again under the new one.
        if (prior.grant !== grant) return held("consent-replaced");
        if (prior.state === "taken") return held("outcome-uncertain-reconcile-first");
        if (prior.state === "failed") return held("previous-attempt-failed");
        if (prior.state === "withheld") return held("previous-attempt-withheld");
        const ticket = randomUUID();
        tickets.set(ticket, { key, replay: true, grant: grant!, resourceId: request.resourceId, requestDigest, request,
          baselineSha256: prior.result!.baselineSha256, currentSha256: prior.result!.currentSha256, readLive, readCurrent, contextUnchanged });
        const replay = { result: structuredClone(prior.result!), resultDigest: prior.resultDigest! };
        hooks.tamperReplay?.(replay);
        await hooks.afterTake?.();
        return { status: "replayed", ticket, ...replay };
      }
      if (grant!.uses >= grant!.maxUses) return held("budget-exhausted");
      keys.set(keyOwner, requestDigest);
      const operation: Operation = { grant: grant!, resourceId: request.resourceId, state: "taken" };
      operations.set(key, operation);
      const refuseSnapshot = (reason: string): GoalTake => {
        operation.state = "failed";
        operation.reason = reason;
        return held(reason);
      };
      counts.snapshots += 1;
      const snapshot = confinedSnapshot(resource);
      if ("reason" in snapshot) return refuseSnapshot(snapshot.reason);
      // No use was charged for verification. Revalidate at spend without an intervening await.
      const admittedCaller = readCurrent();
      const admissionStop = inactive(grant);
      if (admissionStop) return refuseSnapshot(admissionStop);
      if (context.signal.aborted) return refuseSnapshot("cancelled");
      if (!contextUnchanged() || !liveMatches(admittedCaller, caller)) return refuseSnapshot("live-session-mismatch");
      if (denied.has(request.resourceId)) return refuseSnapshot("explicitly-denied");
      if (grant!.uses >= grant!.maxUses) return refuseSnapshot("budget-exhausted");
      // Admission spends exactly once; later failure, cancellation or withholding never refunds it.
      grant!.uses += 1;
      const ticket = randomUUID();
      tickets.set(ticket, { key, replay: false, grant: grant!, resourceId: request.resourceId, requestDigest, request,
        baselineSha256: sha256(resource.baseline), currentSha256: sha256(snapshot.bytes), readLive, readCurrent, contextUnchanged });
      const handed = {
        maxBytes: resource.maxBytes,
        baseline: { sha256: sha256(resource.baseline), bytes: Uint8Array.from(resource.baseline) },
        current: { sha256: sha256(snapshot.bytes), bytes: snapshot.bytes },
      };
      hooks.tamper?.(handed);
      await hooks.afterTake?.();
      return { status: "granted", ticket, resource: { id: request.resourceId, ...handed } };
    },

    async settle(ticketId: string, outcome: GoalOutcome, signal: AbortSignal): Promise<GoalRelease> {
      // Neither an authority wrapper nor the public test diagnostics may alias the verified record.
      outcome = structuredClone(outcome);
      const ticket = tickets.get(ticketId);
      if (!ticket) return { status: "withheld", reason: "unknown-ticket" };
      tickets.delete(ticketId);
      await hooks.duringSettle?.();
      if (failNextSettle === "before-record") {
        failNextSettle = null;
        throw new Error("modeled lost settle before the outcome was recorded");
      }
      settled.push(structuredClone(outcome));
      const operation = operations.get(ticket.key)!;
      const withhold = (reason: string): GoalRelease => {
        if (!ticket.replay && operation.state === "taken") {
          operation.state = outcome.status === "failed" ? "failed" : "withheld";
          operation.reason = reason;
        }
        return { status: "withheld", reason };
      };
      const releaseBlock = (live: unknown): string | null => inactive(ticket.grant) ??
        (denied.has(ticket.resourceId) ? "explicitly-denied" : signal.aborted ? "cancelled" :
          !ticket.contextUnchanged() || !liveMatches(live, ticket.grant.caller) ? "live-session-mismatch" : null);
      await ticket.readLive();
      const stop = releaseBlock(ticket.readCurrent());
      if (stop) return withhold(stop);
      if (outcome.status === "failed") return withhold(outcome.reason);
      if (operation.grant !== ticket.grant || outcome.result.requestDigest !== ticket.requestDigest ||
        outcome.result.operation !== ticket.request.operation || outcome.result.resourceId !== ticket.request.resourceId ||
        outcome.result.baselineSha256 !== ticket.baselineSha256 || outcome.result.currentSha256 !== ticket.currentSha256 ||
        outcome.result.changed !== (ticket.baselineSha256 !== ticket.currentSha256) ||
        goalDigest(outcome.result) !== outcome.resultDigest) return withhold("result-not-bound");
      if (ticket.replay) {
        if (outcome.resultDigest !== operation.resultDigest) return { status: "withheld", reason: "replay-mismatch" };
      } else {
        // Keep an immutable value; returned replays and diagnostics are detached copies.
        operation.state = "released";
        operation.result = Object.freeze({ ...outcome.result });
        operation.resultDigest = outcome.resultDigest;
        executions.push(outcome.resultDigest);
      }
      if (failNextSettle === "lost-reply") {
        failNextSettle = null;
        throw new Error("modeled lost settle reply after the release was recorded");
      }
      await hooks.afterRelease?.();
      await ticket.readLive();
      const lateStop = releaseBlock(ticket.readCurrent());
      if (lateStop) return withhold(lateStop);
      return { status: "released" };
    },
  };

  return {
    authority,
    hooks,
    counts,
    executions,
    settled,
    /** Uses spent from the current grant only. */
    uses: () => consent?.uses ?? 0,
    operations: () => [...operations.values()].map(({ state, reason, resourceId }) => ({ state, reason, resourceId })),
    /** Models the protected operator consent path; each call is a new grant bound to each root's identity and baseline. */
    approve(next: Consent): void {
      next = structuredClone(next);
      const bound: Record<string, BoundResource> = {};
      for (const [id, resource] of Object.entries(next.resources)) {
        const snapshot = confinedSnapshot(resource);
        if ("reason" in snapshot) throw new Error(snapshot.reason);
        bound[id] = { ...resource, rootDev: snapshot.rootDev, rootIno: snapshot.rootIno, baseline: snapshot.bytes };
      }
      consent = { ...next, state: "active", uses: 0, bound };
    },
    revoke(): void { if (consent) consent.state = "revoked"; },
    stop(): void { stopped = true; },
    deny(resourceId: string): void { denied.add(resourceId); },
    failNextSettle(mode: "lost-reply" | "before-record"): void { failNextSettle = mode; },
  };
}
export type ModeledAuthority = ReturnType<typeof modeledAuthority>;

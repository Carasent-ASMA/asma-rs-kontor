/**
 * ASMA-9594 first goal operation: a bounded read or diff of one operator-approved resource.
 * The plugin is only the narrow interface. A protected authority, supplied by trusted composition
 * (never a file, label, environment value or request), owns caller identity, consent, budget,
 * idempotency, cancellation, the confined file snapshot and the release decision. The plugin
 * validates what it is handed, computes the result and passes every result, fresh or replayed,
 * back through that release decision. It never touches the file system itself.
 * Without an authority nothing is registered.
 */
import { createHash } from "node:crypto";
import { defineAgentTool, type AgentToolContext, type AgentToolResult, type PluginServerContext } from "@getpaseo/plugin/server";
import { z } from "zod";
import { stableJson } from "../shared/session-questions";

export const GOAL_OPERATION_TOOL = "kontor_goal_inspect";
export const GOAL_OPERATION_AUTHORITY_KIND = "kontor.goal-operation-authority.v1";
const MAX_RESULT_BYTES = 64 * 1024;
// ponytail: O(n·m) line LCS, capped per side; switch to Myers if larger approved resources are needed.
const MAX_DIFF_LINES = 2000;
// Public, data-free codes only. A shape check or an open prefix could disclose private data.
const PUBLIC_REASONS = new Set([
  "authority-response-invalid", "approved-resource-invalid", "unsupported-content", "result-too-large",
  "replay-invalid", "cancelled", "authority-unavailable", "release-unconfirmed", "goal-operation-failed",
  "path-not-confined", "worktree-changed", "target-not-a-plain-file", "target-too-large", "target-changed",
  "stopped", "no-active-consent", "consent-replaced", "consent-revoked", "consent-expired",
  "caller-not-authenticated", "invocation-reused", "caller-not-approved", "stale-session",
  "caller-placement-mismatch", "ambiguous-or-substituted-parent", "live-session-mismatch",
  "resource-not-approved", "explicitly-denied", "operation-key-conflict", "outcome-uncertain-reconcile-first",
  "previous-attempt-failed", "previous-attempt-withheld", "budget-exhausted", "unknown-ticket",
  "replay-mismatch", "result-not-bound",
]);

const resourceId = z.string().regex(/^[a-z0-9][a-z0-9._-]{0,63}$/);
const operation = z.enum(["read", "diff"]);
const digest = z.string().regex(/^[0-9a-f]{64}$/);
export const goalOperationRequest = z.object({
  version: z.literal(2),
  operation,
  resourceId,
  operationKey: z.string().regex(/^[A-Za-z0-9][A-Za-z0-9._-]{7,63}$/),
}).strict();
export type GoalOperationRequest = z.output<typeof goalOperationRequest>;

/** A result is bound to the digest of the full request that produced it, including its operation key. */
const goalOperationResult = z.object({
  operation, resourceId, requestDigest: digest, baselineSha256: digest, currentSha256: digest, changed: z.boolean(), text: z.string(),
}).strict();
export type GoalOperationResult = z.output<typeof goalOperationResult>;
export type GoalOpenFacts = { agentId: string; workspaceId: string | null; provider: string; cwd: string; reason: string };
export type GoalSnapshot = { sha256: string; bytes: Uint8Array };
export type GoalTake =
  | { status: "granted"; ticket: string; resource: { id: string; maxBytes: number; baseline: GoalSnapshot; current: GoalSnapshot } }
  | { status: "replayed"; ticket: string; result: GoalOperationResult; resultDigest: string }
  | { status: "held"; reason: string };
export type GoalOutcome = { status: "result"; result: GoalOperationResult; resultDigest: string } | { status: "failed"; reason: string };
export type GoalRelease = { status: "released" } | { status: "withheld"; reason: string };

/** The protected boundary. Every method must fail closed; a throw is treated as a hold. */
export interface GoalOperationAuthority {
  readonly kind: typeof GOAL_OPERATION_AUTHORITY_KIND;
  /** Whether this open may be offered the tool at all. Offering grants nothing. */
  offer(open: GoalOpenFacts, signal: AbortSignal): Promise<boolean>;
  /** Check authority and budget before I/O; verify the bounded snapshot, recheck authority and spend once on admission, or replay/hold. */
  take(call: { context: AgentToolContext; request: GoalOperationRequest }): Promise<GoalTake>;
  /** Record the outcome and decide, at release time, whether the result may leave. */
  settle(ticket: string, outcome: GoalOutcome, signal: AbortSignal): Promise<GoalRelease>;
}

export const goalDigest = (value: unknown) => createHash("sha256").update(stableJson(value)).digest("hex");
const sha256 = (bytes: Uint8Array) => createHash("sha256").update(bytes).digest("hex");
// ignoreBOM keeps a byte-order mark in the text, so different bytes never decode to the same text.
const utf8 = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });
const failed = (reason: string): GoalOutcome => ({ status: "failed", reason });

/** Only a member of the public vocabulary leaves; authority-provided data never becomes a code. */
function held(reason: unknown): AgentToolResult {
  const code = typeof reason === "string" && PUBLIC_REASONS.has(reason) ? reason : "authority-response-invalid";
  return { isError: true, text: `Held: ${code}. No file content was returned.`, structuredContent: { status: "held", reason: code } };
}

const validSnapshot = (snapshot: GoalSnapshot | undefined, maxBytes: number) =>
  snapshot?.bytes instanceof Uint8Array && snapshot.bytes.byteLength <= maxBytes && /^[0-9a-f]{64}$/.test(snapshot.sha256) && sha256(snapshot.bytes) === snapshot.sha256;

function lineDiff(before: string, after: string): string | null {
  const a = before.split("\n"), b = after.split("\n");
  if (a.length > MAX_DIFF_LINES || b.length > MAX_DIFF_LINES) return null;
  const width = b.length + 1;
  const lcs = new Uint16Array((a.length + 1) * width);
  for (let i = a.length - 1; i >= 0; i -= 1) {
    for (let j = b.length - 1; j >= 0; j -= 1) {
      lcs[i * width + j] = a[i] === b[j] ? lcs[(i + 1) * width + j + 1]! + 1 : Math.max(lcs[(i + 1) * width + j]!, lcs[i * width + j + 1]!);
    }
  }
  const lines: string[] = [];
  let i = 0, j = 0;
  while (i < a.length || j < b.length) {
    if (i < a.length && j < b.length && a[i] === b[j]) { i += 1; j += 1; }
    else if (i < a.length && (j === b.length || lcs[(i + 1) * width + j]! >= lcs[i * width + j + 1]!)) { lines.push(`-${i + 1}: ${a[i]}`); i += 1; }
    else { lines.push(`+${j + 1}: ${b[j]}`); j += 1; }
  }
  return lines.length ? lines.join("\n") : "No differences.";
}

/** Validate both handed snapshots and their bounds before decoding, then read or diff them. */
function perform(request: GoalOperationRequest, resource: Extract<GoalTake, { status: "granted" }>["resource"]): GoalOutcome {
  const { maxBytes, baseline, current } = resource ?? {};
  if (resource?.id !== request.resourceId || !Number.isSafeInteger(maxBytes) || maxBytes <= 0 || maxBytes > MAX_RESULT_BYTES ||
    !validSnapshot(baseline, maxBytes) || !validSnapshot(current, maxBytes)) return failed("approved-resource-invalid");
  let before: string, after: string;
  try {
    before = utf8.decode(baseline.bytes);
    after = utf8.decode(current.bytes);
  } catch {
    return failed("unsupported-content");
  }
  const text = request.operation === "read" ? after : lineDiff(before, after);
  if (text === null || Buffer.byteLength(text) > MAX_RESULT_BYTES) return failed("result-too-large");
  const result: GoalOperationResult = {
    operation: request.operation, resourceId: request.resourceId, requestDigest: goalDigest(request),
    baselineSha256: baseline.sha256, currentSha256: current.sha256, changed: baseline.sha256 !== current.sha256, text,
  };
  return { status: "result", result, resultDigest: goalDigest(result) };
}

/** A replayed result must have the closed shape, answer this exact request, be bounded and match its digest. */
function replayed(request: GoalOperationRequest, take: Extract<GoalTake, { status: "replayed" }>): GoalOutcome {
  const parsed = goalOperationResult.safeParse(take.result);
  if (!parsed.success) return failed("replay-invalid");
  const result = parsed.data;
  return result.requestDigest === goalDigest(request) && result.operation === request.operation && result.resourceId === request.resourceId &&
    result.changed === (result.baselineSha256 !== result.currentSha256) && Buffer.byteLength(result.text) <= MAX_RESULT_BYTES &&
    typeof take.resultDigest === "string" && goalDigest(result) === take.resultDigest
    ? { status: "result", result, resultDigest: take.resultDigest }
    : failed("replay-invalid");
}

async function run(authority: GoalOperationAuthority, request: GoalOperationRequest, context: AgentToolContext): Promise<AgentToolResult> {
  // Keep our request and delivery separate from every reference passed across the authority boundary.
  const pinnedRequest = Object.freeze({ ...request });
  if (context.signal.aborted) return held("cancelled");
  let take: GoalTake;
  try {
    take = await authority.take({ context, request: { ...pinnedRequest } });
  } catch {
    return held("authority-unavailable");
  }
  if (take?.status === "held") return held(take.reason);
  if ((take?.status !== "granted" && take?.status !== "replayed") || typeof take.ticket !== "string") return held("authority-response-invalid");
  const outcome = context.signal.aborted ? failed("cancelled")
    : take.status === "replayed" ? replayed(pinnedRequest, take)
      : perform(pinnedRequest, take.resource);
  const delivery = outcome.status === "result"
    ? Object.freeze({ ...outcome, result: Object.freeze({ ...outcome.result }) })
    : Object.freeze({ ...outcome });
  let release: GoalRelease;
  try {
    release = await authority.settle(take.ticket, structuredClone(delivery), context.signal);
  } catch {
    return held("release-unconfirmed");
  }
  // A cancellation after the authority recorded the release still returns nothing; the recorded outcome stays for a retry.
  if (context.signal.aborted) return held("cancelled");
  if (release?.status === "withheld") return held(release.reason);
  if (release?.status !== "released") return held("authority-response-invalid");
  if (delivery.status === "failed") return held(delivery.reason);
  const { result, resultDigest } = delivery;
  return {
    text: result.text,
    structuredContent: {
      status: "released", operation: result.operation, resourceId: result.resourceId, requestDigest: result.requestDigest,
      baselineSha256: result.baselineSha256, currentSha256: result.currentSha256, changed: result.changed, resultDigest,
    },
  };
}

/** Attach the bounded tool only to an interactive session the authority offers it to. */
export function contributeGoalOperations(server: PluginServerContext, authority?: GoalOperationAuthority): () => void {
  if (authority?.kind !== GOAL_OPERATION_AUTHORITY_KIND) return () => {};
  return server.addHook("agent.open.before", async ({ request }, { signal }) => {
    // `capabilities` is on the 0.21.6 open request; the pinned 0.19.1 SDK types do not declare it yet.
    const capabilities = (request as { capabilities?: { tools?: unknown; disabledTools?: unknown } }).capabilities;
    if (request.background || request.purpose !== "interactive" || capabilities?.tools !== true || !Array.isArray(capabilities.disabledTools) ||
      capabilities.disabledTools.includes(GOAL_OPERATION_TOOL) || request.tools.some((tool) => tool.name === GOAL_OPERATION_TOOL)) return;
    const facts: GoalOpenFacts = { agentId: request.agentId, workspaceId: request.workspaceId, provider: request.provider, cwd: request.cwd, reason: request.reason };
    let offered: unknown = false;
    try {
      offered = await authority.offer(facts, signal);
    } catch {
      return;
    }
    if (offered !== true) return;
    return {
      ...request,
      tools: [...request.tools, defineAgentTool({
        name: GOAL_OPERATION_TOOL,
        description: "Read or diff one resource the operator approved for this goal, by its resource ID. A fresh operation key spends one approved use only after its bounded snapshot is verified and admitted; refusals before admission spend none. Repeat the same key to retry the recorded outcome.",
        input: goalOperationRequest,
        execute: (input, context) => run(authority, input, context).catch(() => held("goal-operation-failed")),
      })],
    };
  });
}

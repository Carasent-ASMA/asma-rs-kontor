export type AgentLabels = Record<string, string> | null | undefined;

export const KONTOR_LABEL_PREFIX = "kontor.";
export const PASEO_DIRECT_ORCHESTRATION = "paseo-direct";

/**
 * The labels a real Kontor launch writes for the seat identity.
 *
 * `kontor.seat_binding_id` is the persistent hosted seat. A delivery seat
 * carries `kontor.role_slot_id`; `kontor.agent-run` is the run correlation and
 * stays readable as the last fallback. There is no `kontor.seat` label in the
 * writer (`crates/kontor-runtime-paseo/src/wire.rs`).
 */
const SEAT_LABEL_KEYS = [
  "kontor.seat_binding_id",
  "kontor.role_slot_id",
  "kontor.agent-run",
] as const;

export interface SeatBinding {
  readonly seat: string | null;
}

/**
 * Whether the labels carry a Kontor-owned label (`kontor.*`).
 *
 * Only these labels name a native project and canonical worktree the guard can
 * enforce. A Paseo-direct delivery seat carries `orchestration=paseo-direct`
 * alone, is still guarded, and has no binding of its own.
 */
export function hasKontorLabels(labels: AgentLabels): boolean {
  if (!labels) {
    return false;
  }
  return Object.keys(labels).some((key) => key.startsWith(KONTOR_LABEL_PREFIX));
}

/**
 * Whether the labels mark a Kontor-managed seat.
 *
 * `kontor.*` is the runtime-owned namespace. Paseo-direct delivery seats carry
 * `orchestration=paseo-direct` instead, so both mark a seat the workspace
 * guard owns. An unlabelled session is interactive and stays untouched.
 */
export function isKontorSeat(labels: AgentLabels): boolean {
  if (!labels) {
    return false;
  }
  if (hasKontorLabels(labels)) {
    return true;
  }
  return labels["orchestration"] === PASEO_DIRECT_ORCHESTRATION;
}

/** A managed assignment must move through its own resolver with its exclusions intact. */
export function hasRouteOwner(labels: AgentLabels): boolean {
  return Boolean(labels?.fleet?.trim() || hasKontorLabels(labels) || claimsWorkflow(labels)
    || (labels?.pr?.trim() && labels.head?.trim()) || labels?.["review-desk"] === "probe");
}

/** Orchestration values that mark workflow work: the plan's current `paseo|kontor` and the retained spellings. */
const WORKFLOW_ORCHESTRATIONS = new Set(["paseo", PASEO_DIRECT_ORCHESTRATION, "kontor", "kontor-governed"]);

/**
 * Whether the labels claim Kontor workflow work, for the workspace guard.
 *
 * A claim only adds enforcement; it never grants placement. `kontor.summary.*`
 * marks a stock summary helper, which is not a workflow seat. `workflow=free`
 * claims nothing on its own; a workflow orchestration value claims whatever the
 * workflow, so a `free/paseo` session is guarded.
 */
export function claimsWorkflow(labels: AgentLabels): boolean {
  if (!labels) {
    return false;
  }
  return (
    Object.keys(labels).some((key) => key.startsWith(KONTOR_LABEL_PREFIX) && !key.startsWith("kontor.summary.")) ||
    WORKFLOW_ORCHESTRATIONS.has(labels["orchestration"] ?? "") ||
    labels["workflow"] === "kontor"
  );
}

/**
 * The seat identity carried by the labels.
 *
 * Only keys the Kontor writer actually plants are read. A labelled seat without
 * any of them stays unresolved so the pull path can settle it.
 */
export function seatBinding(labels: AgentLabels): SeatBinding {
  if (!labels) {
    return { seat: null };
  }
  const seat = SEAT_LABEL_KEYS.map((key) => labels[key])
    .map((value) => value?.trim())
    .find((value) => value !== undefined && value.length > 0);
  return { seat: seat ?? null };
}

export type AgentParentBinding =
  | { readonly status: "ok"; readonly parent: string | null }
  | { readonly status: "conflict" };

/**
 * The session's parent from both representations, rejecting conflict or malformed values.
 * Paseo 0.21.5 derives the lifecycle event's parentAgentId from the
 * `paseo.parent-agent-id` label while the refreshed snapshot carries only the
 * label, so both forms are accepted only when they agree when both are present.
 */
export function parentBinding(agent: { readonly labels?: AgentLabels; readonly parentAgentId?: unknown }): AgentParentBinding {
  const topRaw = agent.parentAgentId;
  const labelRaw = agent.labels?.["paseo.parent-agent-id"];
  if ((topRaw !== undefined && topRaw !== null && typeof topRaw !== "string") || (labelRaw !== undefined && typeof labelRaw !== "string")) {
    return { status: "conflict" };
  }
  const top = typeof topRaw === "string" ? topRaw.trim() : null;
  const label = typeof labelRaw === "string" ? labelRaw.trim() : null;
  if ((typeof topRaw === "string" && !top) || (typeof labelRaw === "string" && !label)) return { status: "conflict" };
  if (top !== null && label !== null && top !== label) return { status: "conflict" };
  return { status: "ok", parent: top ?? label };
}

/** The session's native parent, else its Paseo-direct owner label; null when neither names one. */
export function parent(agent: { readonly labels?: AgentLabels; readonly parentAgentId?: unknown }): string | null {
  return (typeof agent.parentAgentId === "string" ? agent.parentAgentId : null) ?? agent.labels?.["paseo.parent-agent-id"] ?? null;
}

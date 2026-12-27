import { SEPARATE_WORK_AGENT_ID, SEPARATE_WORK_HANDOFF, SEPARATE_WORK_KEY, SEPARATE_WORK_OFFER_ID,
  SEPARATE_WORK_TOPIC, separateWorkReply, type SeparateWorkState } from "../fixtures/separate-work";

/** Page-memory state for the separate-work scenario; buttons only change this store and the host log. */
let current: SeparateWorkState = "offer-time";
const listeners = new Set<() => void>();
export const SEPARATE_WORK_DUE_AT = new Date(Date.now() + 10 * 60_000).toISOString();

export function separateWorkSnapshot(): SeparateWorkState { return current; }
export function subscribeSeparateWork(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}
export function setSeparateWorkState(next: SeparateWorkState): void {
  if (next === current) return;
  current = next;
  for (const listener of listeners) listener();
}

export function separateWorkOffer(state = current) {
  return { id: SEPARATE_WORK_OFFER_ID, topic: SEPARATE_WORK_TOPIC, handoff: SEPARATE_WORK_HANDOFF,
    key: SEPARATE_WORK_KEY, dueAt: state === "offer-time" ? SEPARATE_WORK_DUE_AT : null };
}

export function separateWorkRpc(method: string, input: unknown): unknown {
  if (method !== "sessions.topic-choice") return undefined;
  const action = (input as { action?: unknown } | null)?.action;
  if (action !== "read" && action !== "stay" && action !== "start" && action !== "check" && action !== "bringback") {
    throw new Error("Unknown separate-work action.");
  }
  const transition = separateWorkReply(current, action, SEPARATE_WORK_DUE_AT);
  if (transition.state !== current) setSeparateWorkState(transition.state);
  return transition.reply;
}

export { SEPARATE_WORK_AGENT_ID };

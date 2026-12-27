import type { CreateOutcome } from "../shared/session-create";

/** Aligns with the plugin server's create answer window (120 s). */
export const CREATE_CHECK_MAX_WAIT_MS = 120_000;
export const CREATE_CHECK_INITIAL_MS = 2_000;
export const CREATE_CHECK_MAX_DELAY_MS = 30_000;
/** One read-only check must not hold a creation pending longer than a host RPC budget. */
export const CREATE_CHECK_RPC_MS = 30_000;

export type CreateRecoveryState = {
  readonly requestId: string;
  readonly title: string;
  readonly startedAt: number;
  readonly quickChat: boolean;
  /** A lost RPC reply; the first automated check waits briefly before reading. */
  readonly transportNote?: string;
  /** Host execute reply already received for an unknown outcome. */
  readonly unknownReceipt?: CreateOutcome;
};

export function isCreateTransportFailure(message: string): boolean {
  return /timed out|timeout|transport|connection|socket|\bRPC\b|network|reply lost|did not answer/i.test(message);
}

export function createCheckDelayMs(attempt: number): number {
  return Math.min(CREATE_CHECK_MAX_DELAY_MS, CREATE_CHECK_INITIAL_MS * 2 ** attempt);
}

export function createCheckWaitExceeded(startedAt: number, now = Date.now()): boolean {
  return now - startedAt >= CREATE_CHECK_MAX_WAIT_MS;
}

export function createCheckRemainingMs(startedAt: number, now = Date.now()): number {
  return Math.max(0, CREATE_CHECK_MAX_WAIT_MS - (now - startedAt));
}

/** Prevents a scheduled retry from running past the overall create-check window. */
export function capCreateCheckDelayMs(startedAt: number, delayMs: number, now = Date.now()): number {
  const remaining = createCheckRemainingMs(startedAt, now);
  if (remaining === 0) return 0;
  return Math.min(delayMs, remaining);
}

export function shouldAutoRecoverCreate(state: CreateOutcome["state"]): boolean {
  return state === "unknown";
}

export function firstCreateCheckDelay(transportNote?: string): number {
  return transportNote ? CREATE_CHECK_INITIAL_MS : 0;
}
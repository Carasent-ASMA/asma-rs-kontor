import { describe, expect, it } from "vitest";
import { CREATE_CHECK_INITIAL_MS, CREATE_CHECK_MAX_DELAY_MS, CREATE_CHECK_MAX_WAIT_MS, CREATE_CHECK_RPC_MS, capCreateCheckDelayMs, createCheckDelayMs, createCheckRemainingMs, createCheckWaitExceeded, firstCreateCheckDelay, isCreateTransportFailure, shouldAutoRecoverCreate } from "../client/create-recovery";

describe("create recovery helpers", () => {
  it.each([
    "RPC timed out",
    "reply lost",
    "network error",
    "The Kontor server did not answer (transport failure).",
  ])("treats %s as transport-shaped", (message) => {
    expect(isCreateTransportFailure(message)).toBe(true);
  });

  it("does not treat validation failures as transport-shaped", () => {
    expect(isCreateTransportFailure("Topic must be at least 3 characters.")).toBe(false);
  });

  it("backs off exponentially and caps delay", () => {
    expect(createCheckDelayMs(0)).toBe(CREATE_CHECK_INITIAL_MS);
    expect(createCheckDelayMs(1)).toBe(CREATE_CHECK_INITIAL_MS * 2);
    expect(createCheckDelayMs(10)).toBe(CREATE_CHECK_MAX_DELAY_MS);
  });

  it("waits briefly before the first automated check after a lost reply", () => {
    expect(firstCreateCheckDelay("lost")).toBe(CREATE_CHECK_INITIAL_MS);
    expect(firstCreateCheckDelay()).toBe(0);
  });

  it("bounds each check RPC inside the host deadline", () => {
    expect(CREATE_CHECK_RPC_MS).toBe(30_000);
  });

  it("auto-recovers only unknown outcomes until the server answer window", () => {
    expect(shouldAutoRecoverCreate("unknown")).toBe(true);
    expect(shouldAutoRecoverCreate("verified")).toBe(false);
    const started = 1_000;
    expect(createCheckWaitExceeded(started, started + CREATE_CHECK_MAX_WAIT_MS)).toBe(true);
    expect(createCheckWaitExceeded(started, started + CREATE_CHECK_MAX_WAIT_MS - 1)).toBe(false);
  });

  it("caps retry spacing to the remaining answer window", () => {
    const started = 10_000;
    expect(createCheckRemainingMs(started, started + 1_000)).toBe(CREATE_CHECK_MAX_WAIT_MS - 1_000);
    expect(capCreateCheckDelayMs(started, CREATE_CHECK_INITIAL_MS, started + 1_000)).toBe(CREATE_CHECK_INITIAL_MS);
    const nearEnd = started + CREATE_CHECK_MAX_WAIT_MS - 500;
    expect(createCheckRemainingMs(started, nearEnd)).toBe(500);
    expect(capCreateCheckDelayMs(started, CREATE_CHECK_MAX_DELAY_MS, nearEnd)).toBe(500);
    expect(capCreateCheckDelayMs(started, CREATE_CHECK_MAX_DELAY_MS, started + CREATE_CHECK_MAX_WAIT_MS)).toBe(0);
  });
});
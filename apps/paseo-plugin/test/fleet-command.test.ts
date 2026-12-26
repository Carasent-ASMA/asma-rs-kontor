import { EventEmitter } from "node:events";
import { afterEach, describe, expect, it, vi } from "vitest";

const { spawnMock } = vi.hoisted(() => ({ spawnMock: vi.fn() }));
vi.mock("node:child_process", async (importOriginal) => ({
  ...(await importOriginal<typeof import("node:child_process")>()), spawn: spawnMock,
}));
import { FLEET_CHECK_BUDGET_MS, FLEET_COMMAND_KILL_MS, FLEET_READ_BUDGET_MS, runEditCommand } from "../server/fleet";

function fakeChild(kill: (signal: string) => void = () => {}) {
  const child = new EventEmitter() as EventEmitter & {
    stdout: EventEmitter; stderr: EventEmitter; stdin: { on(): void; end(): void }; kill: ReturnType<typeof vi.fn>;
  };
  child.stdout = new EventEmitter();
  child.stderr = new EventEmitter();
  child.stdin = { on() {}, end() {} };
  child.kill = vi.fn((signal: string) => { kill(signal); return true; });
  return child;
}

afterEach(() => { vi.useRealTimers(); spawnMock.mockReset(); });

describe("fleet command timeout", () => {
  it("point14 stops a hanging read with SIGTERM first and SIGKILL a few seconds later", async () => {
    vi.useFakeTimers();
    const child = fakeChild((signal) => { if (signal === "SIGKILL") child.emit("close", null); });
    spawnMock.mockReturnValue(child);
    const pending = runEditCommand("/opt/kontor-fleet", ["edit"], "");
    await vi.advanceTimersByTimeAsync(FLEET_READ_BUDGET_MS);
    expect(child.kill).toHaveBeenCalledTimes(1);
    expect(child.kill).toHaveBeenCalledWith("SIGTERM");
    expect(child.kill).not.toHaveBeenCalledWith("SIGKILL");
    await vi.advanceTimersByTimeAsync(FLEET_COMMAND_KILL_MS - 1);
    expect(child.kill).not.toHaveBeenCalledWith("SIGKILL");
    await vi.advanceTimersByTimeAsync(1);
    expect(child.kill).toHaveBeenCalledWith("SIGKILL");
    await expect(pending).resolves.toMatchObject({ failure: "timeout" });
  });

  it("point14 lets a stopped read finish cleanup before any SIGKILL", async () => {
    vi.useFakeTimers();
    const child = fakeChild((signal) => {
      if (signal === "SIGTERM") setTimeout(() => child.emit("close", 1), 100);
    });
    spawnMock.mockReturnValue(child);
    const pending = runEditCommand("/opt/kontor-fleet", ["edit"], "");
    await vi.advanceTimersByTimeAsync(FLEET_READ_BUDGET_MS);
    expect(child.kill).toHaveBeenCalledWith("SIGTERM");
    await vi.advanceTimersByTimeAsync(100);
    await expect(pending).resolves.toMatchObject({ failure: "timeout", code: 1 });
    await vi.advanceTimersByTimeAsync(FLEET_COMMAND_KILL_MS);
    expect(child.kill).not.toHaveBeenCalledWith("SIGKILL");
  });

  it("round2 point1 gives a read 20 seconds and a check 90 seconds before stopping", async () => {
    vi.useFakeTimers();
    const read = fakeChild((signal) => { if (signal === "SIGKILL") read.emit("close", null); });
    spawnMock.mockReturnValueOnce(read);
    const readPending = runEditCommand("/opt/kontor-fleet", ["edit"], "");
    await vi.advanceTimersByTimeAsync(FLEET_READ_BUDGET_MS - 1);
    expect(read.kill).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1);
    expect(read.kill).toHaveBeenCalledWith("SIGTERM");
    await vi.advanceTimersByTimeAsync(FLEET_COMMAND_KILL_MS);
    expect(read.kill).toHaveBeenCalledWith("SIGKILL");
    await expect(readPending).resolves.toMatchObject({ failure: "timeout" });

    const check = fakeChild((signal) => { if (signal === "SIGKILL") check.emit("close", null); });
    spawnMock.mockReturnValueOnce(check);
    const checkPending = runEditCommand("/opt/kontor-fleet", ["edit", "--draft", "-"], "{}");
    await vi.advanceTimersByTimeAsync(FLEET_CHECK_BUDGET_MS - 1);
    expect(check.kill).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1);
    expect(check.kill).toHaveBeenCalledWith("SIGTERM");
    await vi.advanceTimersByTimeAsync(FLEET_COMMAND_KILL_MS);
    expect(check.kill).toHaveBeenCalledWith("SIGKILL");
    await expect(checkPending).resolves.toMatchObject({ failure: "timeout" });
  });
});

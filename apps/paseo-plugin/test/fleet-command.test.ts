import { EventEmitter } from "node:events";
import { afterEach, describe, expect, it, vi } from "vitest";

const { spawnMock } = vi.hoisted(() => ({ spawnMock: vi.fn() }));
vi.mock("node:child_process", async (importOriginal) => ({
  ...(await importOriginal<typeof import("node:child_process")>()), spawn: spawnMock,
}));
import { FLEET_COMMAND_BUDGET_MS, FLEET_COMMAND_KILL_MS, runEditCommand } from "../server/fleet";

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
  it("point14 stops a hanging check with SIGTERM first and SIGKILL a few seconds later", async () => {
    vi.useFakeTimers();
    const child = fakeChild((signal) => { if (signal === "SIGKILL") child.emit("close", null); });
    spawnMock.mockReturnValue(child);
    const pending = runEditCommand("/opt/kontor-fleet", ["edit", "--draft", "-"], "{}");
    await vi.advanceTimersByTimeAsync(FLEET_COMMAND_BUDGET_MS);
    expect(child.kill).toHaveBeenCalledTimes(1);
    expect(child.kill).toHaveBeenCalledWith("SIGTERM");
    expect(child.kill).not.toHaveBeenCalledWith("SIGKILL");
    await vi.advanceTimersByTimeAsync(FLEET_COMMAND_KILL_MS - 1);
    expect(child.kill).not.toHaveBeenCalledWith("SIGKILL");
    await vi.advanceTimersByTimeAsync(1);
    expect(child.kill).toHaveBeenCalledWith("SIGKILL");
    await expect(pending).resolves.toMatchObject({ failure: "timeout" });
  });

  it("point14 lets a stopped check finish cleanup before any SIGKILL", async () => {
    vi.useFakeTimers();
    const child = fakeChild((signal) => {
      if (signal === "SIGTERM") setTimeout(() => child.emit("close", 1), 100);
    });
    spawnMock.mockReturnValue(child);
    const pending = runEditCommand("/opt/kontor-fleet", ["edit", "--draft", "-"], "{}");
    await vi.advanceTimersByTimeAsync(FLEET_COMMAND_BUDGET_MS);
    expect(child.kill).toHaveBeenCalledWith("SIGTERM");
    await vi.advanceTimersByTimeAsync(100);
    await expect(pending).resolves.toMatchObject({ failure: "timeout", code: 1 });
    await vi.advanceTimersByTimeAsync(FLEET_COMMAND_KILL_MS);
    expect(child.kill).not.toHaveBeenCalledWith("SIGKILL");
  });
});

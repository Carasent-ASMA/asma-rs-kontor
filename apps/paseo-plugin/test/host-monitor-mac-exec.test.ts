import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

type SpawnOutput = { stdout?: string; stderr?: string; code?: number | null; signal?: string | null; error?: Error; hang?: boolean };
type SpawnRecord = {
  file: string;
  args: readonly string[];
  options: Record<string, unknown>;
  stdin: Array<string | Buffer | undefined>;
  kill: ReturnType<typeof vi.fn>;
};

const commands = vi.hoisted(() => ({
  spawn: vi.fn(),
  records: [] as SpawnRecord[],
  outputs: [] as SpawnOutput[],
}));

vi.mock("node:child_process", () => ({ spawn: commands.spawn }));

import {
  MAC_COMMAND_TIMEOUT_MS,
  plistCommand,
  readIoregBlockStats,
  readMacPressure,
  readVmStat,
  runMacCommand,
} from "../server/host-monitor/mac-exec";

beforeEach(() => {
  commands.records.length = 0;
  commands.outputs.length = 0;
  commands.spawn.mockReset();
  commands.spawn.mockImplementation((file: string, args: readonly string[], options: Record<string, unknown>) => {
    const output = commands.outputs.shift() ?? {};
    const record: SpawnRecord = {
      file,
      args,
      options,
      stdin: [],
      kill: vi.fn(),
    };
    commands.records.push(record);
    const stdoutHandlers: Array<(chunk: Buffer) => void> = [];
    const stderrHandlers: Array<(chunk: Buffer) => void> = [];
    const errorHandlers: Array<(error: Error) => void> = [];
    const closeHandlers: Array<(code: number | null, signal: string | null) => void> = [];
    const child = {
      stdout: {
        on: (event: string, handler: (chunk: Buffer) => void) => {
          if (event === "data") stdoutHandlers.push(handler);
          return child.stdout;
        },
      },
      stderr: {
        on: (event: string, handler: (chunk: Buffer) => void) => {
          if (event === "data") stderrHandlers.push(handler);
          return child.stderr;
        },
      },
      stdin: {
        on: (_event: string, _handler: (error: Error) => void) => child.stdin,
        end: (input?: string | Buffer) => {
          record.stdin.push(input);
          if (output.hang) return;
          queueMicrotask(() => {
            if (output.stdout) for (const handler of stdoutHandlers) handler(Buffer.from(output.stdout));
            if (output.stderr) for (const handler of stderrHandlers) handler(Buffer.from(output.stderr));
            if (output.error) for (const handler of errorHandlers) handler(output.error);
            else for (const handler of closeHandlers) handler(output.code ?? 0, output.signal ?? null);
          });
        },
      },
      on: (event: string, handler: (...values: any[]) => void) => {
        if (event === "error") errorHandlers.push(handler as (error: Error) => void);
        else if (event === "close") closeHandlers.push(handler as (code: number | null, signal: string | null) => void);
        return child;
      },
      kill: record.kill,
    };
    return child;
  });
});

afterEach(() => {
  vi.useRealTimers();
});

describe("bounded macOS host-monitor command boundary", () => {
  it("runs the fixed absolute executables and argv with no shell", async () => {
    commands.outputs.push(
      { stdout: "<diskutil-plist>" },
      { stdout: '{"AllDisksAndPartitions":[]}' },
      { stdout: "<ioreg-plist>" },
      { stdout: '{"IOClass":"IOBlockStorageDriver"}' },
      { stdout: "Mach Virtual Memory Statistics: (page size of 16384 bytes)\n" },
      { stdout: "2\n" },
    );

    await expect(plistCommand(["list", "-plist", "external"])).resolves.toEqual({ AllDisksAndPartitions: [] });
    await expect(readIoregBlockStats()).resolves.toEqual({ IOClass: "IOBlockStorageDriver" });
    await expect(readVmStat()).resolves.toContain("page size of 16384 bytes");
    await expect(readMacPressure()).resolves.toBe("warning");

    expect(commands.records.map(({ file, args, options }) => ({ file, args, options }))).toEqual([
      { file: "/usr/sbin/diskutil", args: ["list", "-plist", "external"], options: { stdio: ["pipe", "pipe", "pipe"] } },
      { file: "/usr/bin/plutil", args: ["-convert", "json", "-o", "-", "-"], options: { stdio: ["pipe", "pipe", "pipe"] } },
      { file: "/usr/sbin/ioreg", args: ["-r", "-c", "IOBlockStorageDriver", "-a", "-l", "-d", "3"], options: { stdio: ["pipe", "pipe", "pipe"] } },
      { file: "/usr/bin/plutil", args: ["-convert", "json", "-o", "-", "-"], options: { stdio: ["pipe", "pipe", "pipe"] } },
      { file: "/usr/bin/vm_stat", args: [], options: { stdio: ["pipe", "pipe", "pipe"] } },
      { file: "/usr/sbin/sysctl", args: ["-n", "kern.memorystatus_vm_pressure_level"], options: { stdio: ["pipe", "pipe", "pipe"] } },
    ]);
    expect(commands.records.every((record) => !("shell" in record.options))).toBe(true);
    expect(commands.records[0]?.stdin).toEqual([undefined]);
    expect(commands.records[1]?.stdin).toEqual(["<diskutil-plist>"]);
    expect(commands.records[3]?.stdin).toEqual(["<ioreg-plist>"]);
  });

  it("kills a command at the bounded timeout", async () => {
    vi.useFakeTimers();
    commands.outputs.push({ hang: true });
    const pending = runMacCommand("/usr/bin/vm_stat", [], { timeoutMs: 25 });
    const rejected = expect(pending).rejects.toThrow("timed out after 25 ms");
    await vi.advanceTimersByTimeAsync(25);
    await rejected;
    expect(commands.records[0]?.kill).toHaveBeenCalledWith("SIGKILL");
    expect(commands.records[0]?.options).toEqual({ stdio: ["pipe", "pipe", "pipe"] });
    expect(MAC_COMMAND_TIMEOUT_MS).toBe(5000);
  });

  it("kills a command that exceeds the bounded output buffer", async () => {
    commands.outputs.push({ stdout: "123456789" });
    await expect(runMacCommand("/usr/bin/vm_stat", [], { maxBuffer: 4 })).rejects.toThrow("output exceeded 4 bytes");
    expect(commands.records[0]?.kill).toHaveBeenCalledWith("SIGKILL");
  });
});

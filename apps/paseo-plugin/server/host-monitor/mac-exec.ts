import { spawn } from "node:child_process";

export const MAC_COMMAND_TIMEOUT_MS = 5000;
const DEFAULT_MAX_BUFFER = 8 * 1024 * 1024;

export type PlistValue = null | boolean | number | string | PlistValue[] | { [key: string]: PlistValue };

export interface MacCommandOptions {
  /** Total time allowed for the command, including writing stdin and reading stdout. */
  timeoutMs?: number;
  maxBuffer?: number;
  stdin?: string | Buffer;
}

/**
 * Runs one command asynchronously with bounded output, a real stdin stream and a
 * hard timeout. Node's callback `execFile` has no `input` option; plutil needs stdin.
 */
export function runMacCommand(
  file: string,
  args: readonly string[],
  options: MacCommandOptions = {},
): Promise<string> {
  const timeoutMs = options.timeoutMs ?? MAC_COMMAND_TIMEOUT_MS;
  const maxBuffer = options.maxBuffer ?? DEFAULT_MAX_BUFFER;
  return new Promise((resolve, reject) => {
    let settled = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const child = spawn(file, args, { stdio: ["pipe", "pipe", "pipe"] });
    const chunks: Buffer[] = [];
    let size = 0;
    let stderr = "";
    const finish = (error: Error | null, stdout = "") => {
      if (settled) return;
      settled = true;
      if (timer) clearTimeout(timer);
      if (error) reject(error);
      else resolve(stdout);
    };
    timer = setTimeout(() => {
      child.kill("SIGKILL");
      finish(new Error(`${file} timed out after ${timeoutMs} ms`));
    }, timeoutMs);
    child.on("error", (error) => finish(error));
    child.stdout.on("data", (chunk: Buffer) => {
      size += chunk.length;
      if (size > maxBuffer) {
        child.kill("SIGKILL");
        finish(new Error(`${file} output exceeded ${maxBuffer} bytes`));
        return;
      }
      chunks.push(chunk);
    });
    child.stderr.on("data", (chunk: Buffer) => {
      if (stderr.length < 2048) stderr += chunk.toString("utf8");
    });
    child.on("close", (code, signal) => {
      if (code !== 0) {
        const detail = stderr.trim().slice(0, 200);
        finish(new Error(`${file} exited with ${code ?? signal ?? "no status"}${detail ? `: ${detail}` : ""}`));
        return;
      }
      finish(null, Buffer.concat(chunks).toString("utf8"));
    });
    // The child may exit before it consumes stdin (for example a timeout or an
    // immediate usage error); that EPIPE is expected and must not escape.
    child.stdin.on("error", () => {});
    if (options.stdin !== undefined) child.stdin.end(options.stdin);
    else child.stdin.end();
  });
}

async function plutilJson(stdout: string, deadline: number, maxBuffer: number): Promise<PlistValue> {
  const remaining = deadline - Date.now();
  if (remaining <= 0) throw new Error("plist conversion timed out");
  const json = await runMacCommand(
    "/usr/bin/plutil",
    ["-convert", "json", "-o", "-", "-"],
    { timeoutMs: remaining, maxBuffer, stdin: stdout },
  );
  return JSON.parse(json) as PlistValue;
}

/** Runs diskutil for a plist and converts it to JSON using plutil's stdin. */
export async function plistCommand(args: string[]): Promise<PlistValue | null> {
  const deadline = Date.now() + MAC_COMMAND_TIMEOUT_MS;
  const maxBuffer = 8 * 1024 * 1024;
  try {
    const stdout = await runMacCommand("/usr/sbin/diskutil", args, {
      timeoutMs: MAC_COMMAND_TIMEOUT_MS,
      maxBuffer,
    });
    return await plutilJson(stdout, deadline, maxBuffer);
  } catch {
    return null;
  }
}

const IOREG_ARGS = ["-r", "-c", "IOBlockStorageDriver", "-a", "-l", "-d", "3"] as const;
const IOREG_MAX_BUFFER = 16 * 1024 * 1024;

/** Reads IOBlockStorageDriver blocks and converts the binary plist to JSON. */
export async function readIoregBlockStats(): Promise<PlistValue | null> {
  const deadline = Date.now() + MAC_COMMAND_TIMEOUT_MS;
  try {
    const stdout = await runMacCommand("/usr/sbin/ioreg", IOREG_ARGS, {
      timeoutMs: MAC_COMMAND_TIMEOUT_MS,
      maxBuffer: IOREG_MAX_BUFFER,
    });
    return await plutilJson(stdout, deadline, IOREG_MAX_BUFFER);
  } catch {
    return null;
  }
}

export async function readVmStat(): Promise<string | null> {
  try {
    return await runMacCommand("/usr/bin/vm_stat", [], { timeoutMs: MAC_COMMAND_TIMEOUT_MS });
  } catch {
    return null;
  }
}

const MAC_PRESSURE_LEVELS = { "1": "normal", "2": "warning", "4": "critical" } as const;

export async function readMacPressure(): Promise<"normal" | "warning" | "critical" | null> {
  try {
    const stdout = await runMacCommand(
      "/usr/sbin/sysctl",
      ["-n", "kern.memorystatus_vm_pressure_level"],
      { timeoutMs: MAC_COMMAND_TIMEOUT_MS },
    );
    return MAC_PRESSURE_LEVELS[stdout.trim() as keyof typeof MAC_PRESSURE_LEVELS] ?? null;
  } catch {
    return null;
  }
}

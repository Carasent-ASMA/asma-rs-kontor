import { mkdir, readFile, rename, writeFile } from "node:fs/promises";
import { randomBytes } from "node:crypto";
import { dirname, join } from "node:path";
import { readConfig } from "./config";
import { createWorkstreamResolutionSchema, type CreateWorkstreamResolution } from "../shared/workstream-assignment";

/** Beside the strict creation records, never inside them: workstream data has its own sidecar. */
export function createWorkstreamResolutionRoot(): string {
  return join(dirname(readConfig().paseoWorktreesRoot), "plugin-state", "kontor", "workstream-resolutions-v1");
}

/** Resolve the sidecar beside an explicitly supplied session-create state root (tests and injected roots). */
export function createWorkstreamResolutionRootForState(stateRoot: string): string {
  return join(dirname(stateRoot), "workstream-resolutions-v1");
}

function fileFor(requestId: string): string {
  if (!/^[0-9a-f-]{36}$/i.test(requestId)) throw new Error("Invalid creation request ID for a workstream resolution.");
  return join(createWorkstreamResolutionRoot(), `${requestId}.json`);
}

export async function writeCreateWorkstreamResolution(root: string, resolution: CreateWorkstreamResolution): Promise<void> {
  const parsed = createWorkstreamResolutionSchema.parse(resolution);
  const directory = root;
  await mkdir(directory, { recursive: true, mode: 0o700 });
  const target = join(directory, `${parsed.requestId}.json`);
  const temporary = `${target}.${process.pid}.${randomBytes(6).toString("hex")}.tmp`;
  await writeFile(temporary, JSON.stringify(parsed), { mode: 0o600 });
  await rename(temporary, target);
}

export async function readCreateWorkstreamResolution(root: string, requestId: string): Promise<CreateWorkstreamResolution | null> {
  try {
    const raw = await readFile(join(root, `${requestId}.json`), "utf8");
    return createWorkstreamResolutionSchema.parse(JSON.parse(raw));
  } catch {
    return null;
  }
}

export { fileFor as createWorkstreamResolutionFile };

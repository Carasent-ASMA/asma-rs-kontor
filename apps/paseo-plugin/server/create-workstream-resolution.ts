import { mkdir, readFile, rename, writeFile } from "node:fs/promises";
import { randomBytes } from "node:crypto";
import { dirname, join } from "node:path";
import { readConfig } from "./config";
import { createWorkstreamResolutionSchema, type CreateWorkstreamResolution, type WorkstreamMatch } from "../shared/workstream-assignment";

/** Build the bounded advisory sidecar from one resolver answer; never adds a session label. */
export function createWorkstreamResolution(input: {
  readonly requestId: string;
  readonly rootKey: string;
  readonly rootKind: "epic" | "issue";
  readonly parentKey?: string | null;
  readonly createdAt?: string;
}, match: WorkstreamMatch): CreateWorkstreamResolution {
  const base = {
    schema: 1 as const, requestId: input.requestId, rootKey: input.rootKey, rootKind: input.rootKind,
    parentKey: input.parentKey ?? null, createdAt: input.createdAt ?? new Date().toISOString(),
  };
  if (match.status === "matched") {
    return { ...base, status: "matched", workstream: match.workstream, name: match.name, source: match.source, candidates: [], suggestion: null, message: null };
  }
  if (match.status === "inherit") {
    return { ...base, status: "inherit", workstream: match.workstream, name: null, source: "parent", candidates: [], suggestion: null, message: null };
  }
  if (match.status === "conflict") {
    return { ...base, status: "conflict", workstream: null, name: null, source: null, candidates: match.candidates.map((candidate) => ({ ...candidate })), suggestion: null, message: match.message };
  }
  return { ...base, status: "unmatched", workstream: null, name: null, source: null, candidates: [], suggestion: match.suggestion ? { ...match.suggestion } : null, message: match.reason };
}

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

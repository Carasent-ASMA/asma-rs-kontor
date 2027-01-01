// Shared read-only Node adapter for the offline `kontor config resolve` JSON interface.
//
// Explicit `--config-dir` and `KONTOR_CONFIG_DIR` remain the caller's first two
// selection steps. This module supplies the third step, the verified private
// project registration, without writing state, reading credentials or using the
// network. Only the Rust resolver decides precedence and refusal wording.
import { spawnSync } from "node:child_process";
import { lstatSync } from "node:fs";
import { isAbsolute, join } from "node:path";

export const UNREGISTERED_PREFIX = "no registered project config folder";

type ResolveAnswer = {
  schema_version: number;
  origin: "flag" | "environment" | "registered";
  config_dir: string;
  project: { key: string; name: string | null; identity: string };
  registration: { record: string; schema_version: number; source: string } | null;
};

const commandOf = (env: NodeJS.ProcessEnv = process.env) =>
  env.KONTOR_PLUGIN_CLI_COMMAND?.trim() || "kontor";

function pathPresent(path: string): boolean {
  try {
    lstatSync(path);
    return true;
  } catch (error) {
    return (error as NodeJS.ErrnoException).code !== "ENOENT";
  }
}

/**
 * Whether any registration location can exist for this process environment.
 * A missing projects directory holds no registrations; explicit relative roots
 * still go to the resolver so it refuses them by name.
 */
export function hasRegistrationState(env: NodeJS.ProcessEnv = process.env): boolean {
  const xdg = env.XDG_STATE_HOME;
  if (xdg !== undefined && xdg !== "") {
    if (!isAbsolute(xdg)) return true;
    return pathPresent(join(xdg, "kontor", "projects"));
  }
  const home = env.HOME;
  if (!home || !isAbsolute(home)) return true;
  return pathPresent(join(home, ".local", "state", "kontor", "projects"));
}

function firstLine(text: string): string {
  const line = text.trim().split(/\r?\n/, 1)[0]?.trim() ?? "";
  return line.startsWith("kontor: ") ? line.slice("kontor: ".length) : line;
}

/** Read the one resolver answer, refusing malformed or failed output. */
export function resolveRegisteredConfig(
  env: NodeJS.ProcessEnv = process.env,
): { configDir: string; origin: ResolveAnswer["origin"]; projectKey: string; projectName: string | null } | null {
  const result = spawnSync(commandOf(env), ["config", "resolve"], {
    encoding: "utf8",
    env,
    timeout: 5_000,
    maxBuffer: 64 * 1024,
    windowsHide: true,
  });
  if (result.error) {
    const error = result.error as NodeJS.ErrnoException;
    if (error.code === "ENOENT") {
      throw new Error("Project config selection failed: `kontor config resolve` is not installed.");
    }
    throw new Error("Project config selection failed: `kontor config resolve` could not run.");
  }
  if (result.status === 2) {
    const reason = firstLine(result.stderr ?? "");
    if (reason.startsWith(UNREGISTERED_PREFIX)) return null;
    throw new Error(`Project config selection failed: ${reason || "no config folder selected"}`);
  }
  if (result.status !== 0) {
    throw new Error("Project config selection failed: `kontor config resolve` exited without a selection.");
  }
  let value: unknown;
  try {
    value = JSON.parse(result.stdout);
  } catch {
    throw new Error("Project config selection failed: `kontor config resolve` returned invalid JSON.");
  }
  const answer = value as Partial<ResolveAnswer> | null;
  if (
    !answer || answer.schema_version !== 1
    || (answer.origin !== "flag" && answer.origin !== "environment" && answer.origin !== "registered")
    || typeof answer.config_dir !== "string" || !isAbsolute(answer.config_dir)
    || !answer.project || typeof answer.project.key !== "string" || typeof answer.project.identity !== "string"
    || !/^[0-9a-f]{64}$/.test(answer.project.identity)
    || (answer.project.name !== null && typeof answer.project.name !== "string")
    || (answer.registration !== null && (
      typeof answer.registration !== "object" || typeof answer.registration.record !== "string"
      || (answer.registration.schema_version !== 0 && answer.registration.schema_version !== 1)
      || (answer.registration.source !== "local" && answer.registration.source !== "tracked")
    ))
  ) {
    throw new Error("Project config selection failed: `kontor config resolve` returned an invalid selection.");
  }
  return {
    configDir: answer.config_dir,
    origin: answer.origin,
    projectKey: answer.project.key,
    projectName: answer.project.name,
  };
}

export type SelectedConfig = { configDir: string; projectKey: string | null };

/**
 * The configured or registered folder, or undefined for a legacy host with no
 * registration at all. A broken registration is refused, never treated as
 * absent, so a configured project can never fall back to the legacy ASMA map.
 */
export function selectedConfig(
  env: NodeJS.ProcessEnv = process.env,
): SelectedConfig | undefined {
  const explicit = env.KONTOR_CONFIG_DIR;
  if (explicit !== undefined && explicit.trim() !== "") {
    return { configDir: explicit, projectKey: null };
  }
  if (!hasRegistrationState(env)) return undefined;
  const resolved = resolveRegisteredConfig(env);
  return resolved ? { configDir: resolved.configDir, projectKey: resolved.projectKey } : undefined;
}

/** Backwards-friendly folder-only shape for callers that need only the path. */
export function selectedConfigRoot(env: NodeJS.ProcessEnv = process.env): string | undefined {
  return selectedConfig(env)?.configDir;
}

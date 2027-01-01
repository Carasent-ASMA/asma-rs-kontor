// Process-scoped trial isolation shared by the plugin configuration reader.
//
// `KONTOR_TRIAL_ROOT` names one private directory owning every writable home,
// state, Paseo home, temporary location and configuration copy. Every path the
// plugin reads or writes must resolve inside it; a symlink or alias escaping
// the root, or a missing, linked or group-writable root, refuses.

import { lstatSync, realpathSync } from "node:fs";
import { userInfo } from "node:os";
import { basename, dirname, isAbsolute, join, resolve, sep } from "node:path";

const overlaps = (left: string, right: string) =>
  left === right || left.startsWith(`${right}${sep}`) || right.startsWith(`${left}${sep}`);

function resolvedMaybe(path: string): string {
  try { return physicalPath(path); } catch { return resolve(path); }
}

/** Refuse a trial root that is or overlaps a live home, state, config or Paseo location. */
function refuseLiveRoot(root: string, env: NodeJS.ProcessEnv): void {
  const accountHome = resolvedMaybe(userInfo().homedir);
  if (overlaps(root, accountHome)) {
    throw new Error("Trial mode refused: KONTOR_TRIAL_ROOT must not alias or overlap the live home.");
  }
  const envHome = env.HOME?.trim();
  const home = envHome && isAbsolute(envHome) ? resolvedMaybe(envHome) : null;
  if (home === root) throw new Error("Trial mode refused: KONTOR_TRIAL_ROOT must not equal the live home.");
  const isolated = home === join(root, "home");
  if (!isolated && home && home.startsWith(`${root}${sep}`)) {
    throw new Error("Trial mode refused: KONTOR_TRIAL_ROOT must not equal or contain the live home.");
  }
  if (isolated) return;
  const liveLocations: [string, string | null][] = [
    ["state", env.XDG_STATE_HOME?.trim() || (home ? join(home, ".local", "state") : null)],
    ["config", env.XDG_CONFIG_HOME?.trim() || (home ? join(home, ".config") : null)],
    ["data", env.XDG_DATA_HOME?.trim() || (home ? join(home, ".local", "share") : null)],
    ["cache", env.XDG_CACHE_HOME?.trim() || (home ? join(home, ".cache") : null)],
    ["paseo", env.PASEO_HOME?.trim() || (home ? join(home, ".paseo") : null)],
    ["config folder", env.KONTOR_CONFIG_DIR?.trim() || null],
  ];
  for (const [name, location] of liveLocations) {
    if (!location || !isAbsolute(location)) continue;
    if (overlaps(root, resolvedMaybe(location))) {
      throw new Error(`Trial mode refused: KONTOR_TRIAL_ROOT must not alias or overlap the live ${name} location.`);
    }
  }
}

/** Return the physical trial root, or null when trial mode is not enabled. */
export function trialRoot(env: NodeJS.ProcessEnv = process.env): string | null {
  const raw = env.KONTOR_TRIAL_ROOT?.trim();
  if (!raw) return null;
  if (!isAbsolute(raw)) throw new Error("Trial mode refused: KONTOR_TRIAL_ROOT must be an absolute path.");
  let info;
  try { info = lstatSync(raw); } catch { throw new Error("Trial mode refused: KONTOR_TRIAL_ROOT must name an existing directory."); }
  if (info.isSymbolicLink() || !info.isDirectory()) throw new Error("Trial mode refused: KONTOR_TRIAL_ROOT must name a real directory.");
  if ((info.mode & 0o022) !== 0) throw new Error("Trial mode refused: KONTOR_TRIAL_ROOT must not be writable by group or others.");
  const root = realpathSync(raw);
  refuseLiveRoot(root, env);
  return root;
}

/** Resolve one path physically, refusing a final symlink even when its target is inside the root. */
export function physicalPath(path: string): string {
  let current = resolve(path);
  const tail: string[] = [];
  for (;;) {
    try {
      const info = lstatSync(current);
      if (tail.length === 0 && info.isSymbolicLink()) throw new Error("Trial mode refused: a linked path is not accepted.");
      const real = realpathSync(current);
      return tail.reduceRight((base, part) => join(base, part), real);
    } catch (error) {
      if ((error as Error).message.startsWith("Trial mode refused:")) throw error;
      if ((error as NodeJS.ErrnoException).code !== "ENOENT") {
        throw new Error("Trial mode refused: a path cannot be resolved.");
      }
      const parent = dirname(current);
      if (parent === current) throw new Error("Trial mode refused: a path cannot be resolved.");
      tail.push(basename(current));
      current = parent;
    }
  }
}

/** Require one explicit path to resolve inside the trial root and below it. */
export function insideTrial(root: string, path: string, setting: string): string {
  if (!path || !isAbsolute(path)) throw new Error(`Trial mode refused: ${setting} must be an absolute path inside KONTOR_TRIAL_ROOT.`);
  const real = physicalPath(path);
  const prefix = root.endsWith(sep) ? root : `${root}${sep}`;
  if (real !== root && !real.startsWith(prefix)) throw new Error(`Trial mode refused: ${setting} must stay inside KONTOR_TRIAL_ROOT.`);
  if (real === root) throw new Error(`Trial mode refused: ${setting} must name a separate folder inside KONTOR_TRIAL_ROOT.`);
  return real;
}

/** Validate the process locations the plugin configuration and activation use. */
export function checkTrialPaths(env: NodeJS.ProcessEnv, paths: { home: string; stateRoot: string; paseoHome: string | null; worktrees: string; placementRoots: readonly string[]; configDir?: string }): void {
  const root = trialRoot(env);
  if (!root) return;
  insideTrial(root, paths.home, "HOME");
  insideTrial(root, paths.stateRoot, "state root");
  if (paths.paseoHome) insideTrial(root, paths.paseoHome, "PASEO_HOME");
  insideTrial(root, paths.worktrees, "Paseo worktrees root");
  if (paths.configDir?.trim()) insideTrial(root, paths.configDir.trim(), "KONTOR_CONFIG_DIR");
  for (const name of [
    "XDG_CONFIG_HOME",
    "XDG_STATE_HOME",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
    "PASEO_HOME",
    "KONTOR_PLUGIN_PASEO_HOME",
    "KONTOR_PLUGIN_STATE_ROOT",
    "KONTOR_CONFIG_DIR",
  ]) {
    const value = env[name]?.trim();
    if (value) insideTrial(root, value, name);
  }
  const tmp = env.TMPDIR?.trim();
  if (!tmp) throw new Error("Trial mode refused: TMPDIR must name a folder inside KONTOR_TRIAL_ROOT.");
  insideTrial(root, tmp, "TMPDIR");
  for (const placement of paths.placementRoots) insideTrial(root, placement, "placement root");
}

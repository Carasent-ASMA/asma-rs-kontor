// Process-scoped trial isolation for the installation and prompt scripts.
// Mirrors server/trial.ts for plain Node ESM entry points.
import { lstatSync, realpathSync } from "node:fs";
import { userInfo } from "node:os";
import { basename, dirname, isAbsolute, join, resolve, sep } from "node:path";

const overlaps = (left, right) =>
  left === right || left.startsWith(`${right}${sep}`) || right.startsWith(`${left}${sep}`);

function resolvedMaybe(path) {
  try { return physicalPath(path); } catch { return resolve(path); }
}

function refuseLiveRoot(root, env) {
  const accountHome = resolvedMaybe(userInfo().homedir);
  if (overlaps(root, accountHome)) throw new Error("KONTOR_TRIAL_ROOT must not alias or overlap the live home.");
  const envHome = env.HOME?.trim();
  const home = envHome && isAbsolute(envHome) ? resolvedMaybe(envHome) : null;
  if (home === root) throw new Error("KONTOR_TRIAL_ROOT must not equal the live home.");
  const isolated = home === join(root, "home");
  if (!isolated && home && home.startsWith(`${root}${sep}`)) {
    throw new Error("KONTOR_TRIAL_ROOT must not equal or contain the live home.");
  }
  if (isolated) return;
  const liveLocations = [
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
      throw new Error(`KONTOR_TRIAL_ROOT must not alias or overlap the live ${name} location.`);
    }
  }
}

export function trialRoot(env) {
  const raw = env.KONTOR_TRIAL_ROOT?.trim();
  if (!raw) return null;
  if (!isAbsolute(raw)) throw new Error("Trial mode refused: KONTOR_TRIAL_ROOT must be an absolute path.");
  let info;
  try { info = lstatSync(raw); } catch { throw new Error("Trial mode refused: KONTOR_TRIAL_ROOT must name an existing directory."); }
  if (info.isSymbolicLink() || !info.isDirectory()) throw new Error("Trial mode refused: KONTOR_TRIAL_ROOT must name a real directory.");
  if ((info.mode & 0o022) !== 0) throw new Error("Trial mode refused: KONTOR_TRIAL_ROOT must not be writable by group or others.");
  const root = realpathSync(raw);
  try { refuseLiveRoot(root, env); } catch (error) {
    throw new Error(`Trial mode refused: ${error instanceof Error ? error.message : String(error)}`);
  }
  return root;
}

export function physicalPath(path) {
  let current = resolve(path);
  const tail = [];
  for (;;) {
    try {
      const info = lstatSync(current);
      if (tail.length === 0 && info.isSymbolicLink()) throw new Error("a linked path is not accepted.");
      const real = realpathSync(current);
      return tail.reduceRight((base, part) => join(base, part), real);
    } catch (error) {
      if ((error?.message ?? "").startsWith("Trial mode refused:")) throw error;
      if (error?.code !== "ENOENT") throw new Error("a path cannot be resolved.");
      const parent = dirname(current);
      if (parent === current) throw new Error("a path cannot be resolved.");
      tail.push(basename(current));
      current = parent;
    }
  }
}

export function insideTrial(root, path, setting) {
  if (!path || !isAbsolute(path)) throw new Error(`${setting} must be an absolute path inside KONTOR_TRIAL_ROOT.`);
  const real = physicalPath(path);
  const prefix = root.endsWith(sep) ? root : `${root}${sep}`;
  if (real !== root && !real.startsWith(prefix)) throw new Error(`${setting} must stay inside KONTOR_TRIAL_ROOT.`);
  if (real === root) throw new Error(`${setting} must name a separate folder inside KONTOR_TRIAL_ROOT.`);
  return real;
}

export function checkScriptTrial(env, { paseoHome, configDir }) {
  const root = trialRoot(env);
  if (!root) return;
  try {
    insideTrial(root, paseoHome, "PASEO_HOME");
    if (configDir) insideTrial(root, configDir, "--config-dir");
    if (env.KONTOR_CONFIG_DIR?.trim()) insideTrial(root, env.KONTOR_CONFIG_DIR.trim(), "KONTOR_CONFIG_DIR");
    if (env.HOME?.trim()) insideTrial(root, env.HOME, "HOME");
    for (const name of [
      "XDG_CONFIG_HOME",
      "XDG_STATE_HOME",
      "XDG_DATA_HOME",
      "XDG_CACHE_HOME",
      "PASEO_HOME",
      "KONTOR_PLUGIN_PASEO_HOME",
      "KONTOR_PLUGIN_STATE_ROOT",
    ]) {
      const value = env[name]?.trim();
      if (value) insideTrial(root, value, name);
    }
    if (!env.TMPDIR?.trim()) throw new Error("TMPDIR must name a folder inside KONTOR_TRIAL_ROOT.");
    insideTrial(root, env.TMPDIR.trim(), "TMPDIR");
  } catch (error) {
    throw new Error(`Trial mode refused: ${error instanceof Error ? error.message : String(error)}`);
  }
}

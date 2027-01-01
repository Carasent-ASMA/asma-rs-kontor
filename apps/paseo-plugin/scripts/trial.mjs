// Process-scoped trial isolation for the installation and prompt scripts.
// Mirrors server/trial.ts for plain Node ESM entry points.
import { lstatSync, realpathSync } from "node:fs";
import { basename, dirname, isAbsolute, join, resolve, sep } from "node:path";

export function trialRoot(env) {
  const raw = env.KONTOR_TRIAL_ROOT?.trim();
  if (!raw) return null;
  if (!isAbsolute(raw)) throw new Error("KONTOR_TRIAL_ROOT must be an absolute path.");
  const info = lstatSync(raw);
  if (info.isSymbolicLink() || !info.isDirectory()) throw new Error("KONTOR_TRIAL_ROOT must name a real directory.");
  if ((info.mode & 0o022) !== 0) throw new Error("KONTOR_TRIAL_ROOT must not be writable by group or others.");
  return realpathSync(raw);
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
  } catch (error) {
    throw new Error(`Trial mode refused: ${error instanceof Error ? error.message : String(error)}`);
  }
}

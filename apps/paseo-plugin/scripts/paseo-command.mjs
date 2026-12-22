// How install.mjs starts the Paseo CLI and reads its answer.
import { existsSync } from "node:fs";
import { join } from "node:path";

/** On Windows `paseo` is only a `.cmd`/`.ps1` shim, which a shell-free `execFile` cannot start; the desktop app can be. */
export function defaultPaseoCommand(env = process.env, platform = process.platform) {
  const desktop = env.LOCALAPPDATA?.trim() && join(env.LOCALAPPDATA.trim(), "Programs", "Paseo", "Paseo.exe");
  return platform === "win32" && desktop && existsSync(desktop) ? desktop : "paseo";
}

/** The CLI's JSON answer. The desktop executable prints a startup log line first; the document then starts its own line. */
export function parseAnswer(stdout) {
  try { return JSON.parse(stdout); } catch (error) {
    const start = stdout.search(/^[[{]/m);
    if (start < 1) throw error;
    return JSON.parse(stdout.slice(start));
  }
}

#!/usr/bin/env node
// The one installation and upgrade entry point for the Kontor Paseo plugin and one explicitly selected project.
// 1. Plan the project's session prompts, writing nothing: classify packs/session-prompts.yml (absent, the shipped
//    default, an unchanged earlier default or custom content), validate what would be activated, verify the retained
//    activation and check the Paseo project bindings. Any refusal stops here: nothing is installed or changed.
// 2. Install the plugin through the supported path, `paseo plugin install <this plugin> --json --home <home>`. Paseo
//    refuses a second install of a configured id, so a kontor plugin already configured from this same directory is
//    upgraded with `paseo plugin reload kontor`, and one configured from another directory refuses in step 1. Either
//    answer counts only when it reports the kontor plugin running without an error: Paseo can return a plugin that did
//    not start in otherwise successful JSON.
// 3. Apply the plan: create the file, or refresh an unchanged earlier default; activate shipped content, or custom
//    content only at the --revision its preview printed; bind the Paseo projects. Custom files are never rewritten.
// Repeat it on every upgrade. Prints one JSON document; exit 0 done, 1 refused or failed, 2 usage.
import { execFile } from "node:child_process";
import { realpathSync } from "node:fs";
import { realpath } from "node:fs/promises";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { parseArgs, promisify } from "node:util";
import { defaultPaseoCommand, parseAnswer } from "./paseo-command.mjs";
import { checkScriptTrial } from "./trial.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const PLUGIN_ID = "kontor";
const USAGE = `usage: install.mjs --config-dir DIR --paseo-project ID... [--revision SHA] [--paseo-home DIR] [--paseo-command CMD]
  Installs or upgrades the Kontor Paseo plugin and sets up the selected folder's session prompts for its project.
  --config-dir     the project's selected config folder (default $KONTOR_CONFIG_DIR, then the registered project folder)
  --paseo-project  each Paseo project whose new sessions use this project's prompts (projectId in paseo workspace ls --json)
  --revision       activate custom content: the revision session-prompts.mjs preview printed after your review
  --paseo-home     the Paseo home to install into (default $PASEO_HOME or ~/.paseo)
  --paseo-command  the Paseo CLI (default paseo; on Windows the installed desktop Paseo.exe)`;

export async function main(argv, env = process.env, platform = process.platform) {
  let values;
  try {
    ({ values } = parseArgs({ args: argv, strict: true, options: {
      "config-dir": { type: "string" }, "paseo-project": { type: "string", multiple: true }, revision: { type: "string" },
      "paseo-home": { type: "string" }, "paseo-command": { type: "string" },
    } }));
  } catch { return { code: 2, document: { ok: false, problem: USAGE } }; }
  const selected = values["config-dir"] ?? env.KONTOR_CONFIG_DIR;
  if (!values["paseo-project"]?.length) return { code: 2, document: { ok: false, problem: USAGE } };
  const prompts = await import(pathToFileURL(join(here, "../server/session-prompts.ts")).href);
  const defaults = await import(pathToFileURL(join(here, "../server/session-prompts-default.ts")).href);
  const paseoHome = resolve(values["paseo-home"] ?? (env.PASEO_HOME?.trim() || join(homedir(), ".paseo")));
  const root = prompts.promptsRoot(paseoHome);
  const chosenConfigDir = selected?.trim() ? resolve(process.cwd(), selected) : undefined;
  try {
    checkScriptTrial(env, { paseoHome, configDir: chosenConfigDir });
  } catch (error) {
    return { code: 1, document: { ok: false, stage: "plan", problem: text(error), note: "Nothing was installed or changed." } };
  }
  const input = { configDir: chosenConfigDir, revision: values.revision, paseoProjects: values["paseo-project"] };
  let plan;
  try { plan = await prompts.planSetup(root, defaults.DEFAULT_SESSION_PROMPTS_YAML, input, defaults.PREVIOUS_DEFAULT_REVISIONS); }
  catch (error) {
    // No explicit folder and no registered project is still a usage refusal.
    if (!chosenConfigDir && error?.message?.includes("no config folder selected")) return { code: 2, document: { ok: false, problem: USAGE } };
    return failed("plan", error, prompts, "Nothing was installed or changed.");
  }
  const { text: _text, ...planned } = plan;
  const command = values["paseo-command"] ?? defaultPaseoCommand(env, platform), pluginDir = resolve(here, "..");
  // An inherited ELECTRON_RUN_AS_NODE would make the desktop executable run `plugin` as a script instead of the CLI.
  const options = { timeout: 300_000, maxBuffer: 4 << 20, env: { ...process.env, ELECTRON_RUN_AS_NODE: undefined } };
  const paseo = async (args) => parseAnswer((await promisify(execFile)(command, [...args, "--json", "--home", paseoHome], options)).stdout);
  let configured;
  try {
    const listed = await paseo(["plugin", "ls"]);
    if (!Array.isArray(listed)) throw new Error("it did not return a list");
    configured = listed.find((plugin) => plugin?.id === PLUGIN_ID) ?? null;
  } catch (error) {
    return { code: 1, document: { ok: false, stage: "plan", problem: `${command} plugin ls failed: ${text(error)}`, note: "Nothing was installed or changed." } };
  }
  if (configured && !(await samePath(configured.path, pluginDir)))
    return { code: 1, document: { ok: false, stage: "plan", problem: `the ${PLUGIN_ID} plugin is configured from ${configured.path}, not ${pluginDir}; run the installer of that directory, or remove that plugin first`,
      note: "Nothing was installed or changed." } };
  if (env.PASEO_AGENT_ID) {
    try {
      const result = await promisify(execFile)("kontor-fleet", ["--config-dir", plan.folder, "goal", "publication", "--plugin", pluginDir], { ...options, env, timeout: 60000 });
      const gate = JSON.parse(result.stdout);
      if (gate.status !== "verified" || gate.destination !== "this Mac" || !/^[a-f0-9]{40}$/.test(gate.revision)) {
        throw new Error("The plugin needs a verified release to this Mac.");
      }
    } catch (error) {
      return { code: 1, document: { ok: false, stage: "publication", problem: text(error),
        note: "Check the reviewed source and KONTOR_RELEASE_CHECKS. Nothing was installed or changed." } };
    }
  }
  const step = configured ? ["plugin", "reload", PLUGIN_ID] : ["plugin", "install", pluginDir];
  let installed;
  try { installed = await paseo(step); } catch (error) {
    return { code: 1, document: { ok: false, stage: "plugin-install", problem: `${command} ${step.slice(0, 2).join(" ")} failed: ${text(error)}`,
      note: "The session prompts were not changed.", plan: planned } };
  }
  if (installed?.id !== PLUGIN_ID || installed.status !== "running" || installed.error)
    return { code: 1, document: { ok: false, stage: "plugin-install", problem: `${command} ${step.slice(0, 2).join(" ")} reported the ${PLUGIN_ID} plugin as ${installed?.status ?? "missing"}${installed?.error ? `: ${installed.error}` : ""}, not running`,
      note: "The session prompts were not changed.", plugin: installed, plan: planned } };
  try {
    return { code: 0, document: { ok: true, plugin: installed, session_prompts: await prompts.applySetup(root, plan) } };
  } catch (error) {
    return failed("session-prompts", error, prompts, "The plugin is installed; the project's session prompts were not changed past the step named. Rerun install.mjs.", { plugin: installed });
  }
}

const text = (error) => error instanceof Error ? error.message : String(error);
const samePath = async (left, right) => typeof left === "string" && (await realpath(left).catch(() => resolve(left))) === (await realpath(right).catch(() => resolve(right)));

function failed(stage, error, prompts, note, extra = {}) {
  if (!(error instanceof prompts.SessionPromptsError) && !(error && typeof error === "object" && "code" in error)) throw error;
  return { code: 1, document: { ok: false, stage, problem: error.message, note, ...extra } };
}

// Run only as the invoked entry, compared by real path: Node runs the main module from its real path, so a
// symlinked checkout or ancestor must still match, and an import (or a path that does not exist) never runs it.
const invoked = (() => { try { return realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url)); } catch { return false; } })();
if (process.argv[1] && invoked) {
  main(process.argv.slice(2)).then(({ code, document }) => {
    process.stdout.write(`${JSON.stringify(document, null, 2)}\n`);
    process.exitCode = code;
  }, (error) => {
    process.stderr.write(`${error instanceof Error ? error.message : String(error)}\n`);
    process.exitCode = 1;
  });
}

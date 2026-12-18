#!/usr/bin/env node
// The one installation and upgrade entry point for the Kontor Paseo plugin and one explicitly selected project.
// 1. Plan the project's session prompts, writing nothing: classify packs/session-prompts.yml (absent, the shipped
//    default, an unchanged earlier default or custom content), validate what would be activated, verify the retained
//    activation and check the Paseo project bindings. Any refusal stops here: nothing is installed or changed.
// 2. Install the plugin through the supported path, `paseo plugin install <this plugin> --json --home <home>`.
// 3. Apply the plan: create the file, or refresh an unchanged earlier default; activate shipped content, or custom
//    content only at the --revision its preview printed; bind the Paseo projects. Custom files are never rewritten.
// Repeat it on every upgrade. Prints one JSON document; exit 0 done, 1 refused or failed, 2 usage.
import { execFile } from "node:child_process";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { parseArgs, promisify } from "node:util";

const here = dirname(fileURLToPath(import.meta.url));
const USAGE = `usage: install.mjs --config-dir DIR --paseo-project ID... [--revision SHA] [--paseo-home DIR] [--paseo-command CMD]
  Installs or upgrades the Kontor Paseo plugin and sets up the selected folder's session prompts for its project.
  --config-dir     the project's selected config folder (default $KONTOR_CONFIG_DIR)
  --paseo-project  each Paseo project whose new sessions use this project's prompts (projectId in paseo workspace ls --json)
  --revision       activate custom content: the revision session-prompts.mjs preview printed after your review
  --paseo-home     the Paseo home to install into (default $PASEO_HOME or ~/.paseo)
  --paseo-command  the Paseo CLI (default paseo)`;

export async function main(argv, env = process.env) {
  let values;
  try {
    ({ values } = parseArgs({ args: argv, strict: true, options: {
      "config-dir": { type: "string" }, "paseo-project": { type: "string", multiple: true }, revision: { type: "string" },
      "paseo-home": { type: "string" }, "paseo-command": { type: "string" },
    } }));
  } catch { return { code: 2, document: { ok: false, problem: USAGE } }; }
  const selected = values["config-dir"] ?? env.KONTOR_CONFIG_DIR;
  if (!selected || !values["paseo-project"]?.length) return { code: 2, document: { ok: false, problem: USAGE } };
  const prompts = await import(pathToFileURL(join(here, "../server/session-prompts.ts")).href);
  const defaults = await import(pathToFileURL(join(here, "../server/session-prompts-default.ts")).href);
  const paseoHome = resolve(values["paseo-home"] ?? (env.PASEO_HOME?.trim() || join(homedir(), ".paseo")));
  const root = prompts.promptsRoot(paseoHome);
  const input = { configDir: resolve(process.cwd(), selected), revision: values.revision, paseoProjects: values["paseo-project"] };
  let plan;
  try { plan = await prompts.planSetup(root, defaults.DEFAULT_SESSION_PROMPTS_YAML, input, defaults.PREVIOUS_DEFAULT_REVISIONS); }
  catch (error) { return failed("plan", error, prompts, "Nothing was installed or changed."); }
  const { text: _text, ...planned } = plan;
  const command = values["paseo-command"] ?? "paseo";
  let installed;
  try {
    const { stdout } = await promisify(execFile)(command, ["plugin", "install", resolve(here, ".."), "--json", "--home", paseoHome], { timeout: 300_000, maxBuffer: 4 << 20 });
    try { installed = JSON.parse(stdout); } catch { installed = stdout.trim(); }
  } catch (error) {
    return { code: 1, document: { ok: false, stage: "plugin-install", problem: `${command} plugin install failed: ${error instanceof Error ? error.message : String(error)}`,
      note: "The session prompts were not changed.", plan: planned } };
  }
  try {
    return { code: 0, document: { ok: true, plugin: installed, session_prompts: await prompts.applySetup(root, plan) } };
  } catch (error) {
    return failed("session-prompts", error, prompts, "The plugin is installed; the project's session prompts were not changed past the step named. Rerun install.mjs.", { plugin: installed });
  }
}

function failed(stage, error, prompts, note, extra = {}) {
  if (!(error instanceof prompts.SessionPromptsError) && !(error && typeof error === "object" && "code" in error)) throw error;
  return { code: 1, document: { ok: false, stage, problem: error.message, note, ...extra } };
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main(process.argv.slice(2)).then(({ code, document }) => {
    process.stdout.write(`${JSON.stringify(document, null, 2)}\n`);
    process.exitCode = code;
  }, (error) => {
    process.stderr.write(`${error instanceof Error ? error.message : String(error)}\n`);
    process.exitCode = 1;
  });
}

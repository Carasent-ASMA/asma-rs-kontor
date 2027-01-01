#!/usr/bin/env node
// Session prompts for one explicitly selected config folder and its project: preview, activate, rollback, unbind,
// status and the governed projection. Installation and upgrade (seeding, validation and binding with the plugin
// install) is scripts/install.mjs. It runs without kontord and loads the plugin's own resolver (Node type stripping), so the command and the plugin cannot
// disagree about what a revision means. Prints one JSON document.
import { readFileSync, realpathSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { parseArgs } from "node:util";
import { checkScriptTrial } from "./trial.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const USAGE = `usage: session-prompts.mjs <command> [options]
  preview           --config-dir DIR                      validate and print the revision; writes nothing
  activate          --config-dir DIR --revision SHA --expected-active SHA|none [--paseo-project ID]...
                                                          activate for the folder's project.key and bind Paseo projects to it
  rollback          --config-dir DIR --revision SHA|builtin --expected-active SHA|none
  unbind            --config-dir DIR --paseo-project ID   that Paseo project's new sessions use the built-in default again
  status            [--config-dir DIR] [--paseo-project ID]...
                                                          the project's pointer, bindings and pending edit; what a Paseo project uses
  project-governed  --config-dir DIR --revision SHA       write governed prompts into the domain's role_prompts
Options: --paseo-home DIR (default $PASEO_HOME or ~/.paseo). --config-dir defaults to $KONTOR_CONFIG_DIR, then the registered project folder.
Install or upgrade the plugin, and seed and bind a project's prompts, with scripts/install.mjs; this command does neither.`;

async function main(argv) {
  const { positionals, values } = parseArgs({ args: argv, allowPositionals: true, strict: true, options: {
    "config-dir": { type: "string" }, "paseo-home": { type: "string" }, revision: { type: "string" }, "expected-active": { type: "string" },
    "paseo-project": { type: "string", multiple: true },
  } });
  const [command, ...rest] = positionals;
  if (!command || rest.length) return { code: 2, document: { ok: false, problem: USAGE } };
  const prompts = await import(pathToFileURL(join(here, "../server/session-prompts.ts")).href);
  const { DEFAULT_SESSION_PROMPTS_YAML: builtin, PREVIOUS_DEFAULT_REVISIONS: previous, RETIRED_TEMPLATES: history } = await import(pathToFileURL(join(here, "../server/session-prompts-default.ts")).href);
  const selected = values["config-dir"] ?? process.env.KONTOR_CONFIG_DIR;
  // A relative selection resolves once, against this invocation's directory, and is recorded absolute.
  const configDir = selected ? resolve(process.cwd(), selected) : undefined;
  const paseoHome = values["paseo-home"] ?? (process.env.PASEO_HOME?.trim() || join(homedir(), ".paseo"));
  const root = prompts.promptsRoot(resolve(paseoHome));
  try {
    checkScriptTrial(process.env, { paseoHome: resolve(paseoHome), configDir });
  } catch (error) {
    return { code: 1, document: { command, ok: false, problem: error instanceof Error ? error.message : String(error) } };
  }
  const input = { configDir, revision: values.revision, expectedActive: values["expected-active"], paseoProjects: values["paseo-project"] ?? [] };
  const run = {
    preview: () => prompts.preview(input),
    activate: () => prompts.activate(root, input),
    rollback: () => prompts.rollback(root, builtin, input),
    unbind: () => prompts.unbind(root, input),
    status: () => prompts.status(root, builtin, input),
    "project-governed": () => prompts.projectGoverned(input),
    // Development only: regenerate the compiled-in default from the checked-in example.
    "sync-default": () => {
      const source = readFileSync(join(here, "../../../config/examples/packs/session-prompts.yml"), "utf8");
      const { leadDefault } = prompts.resolveSessionPrompts(source);
      if (!leadDefault) throw new Error("The shipped prompt pack must specify lead_default");
      writeFileSync(join(here, "../shared/lead-default.ts"),
        "// Generated from config/examples/packs/session-prompts.yml by scripts/session-prompts.mjs sync-default.\n"
        + `export const SHIPPED_LEAD: { provider: string; model: string | null } = ${JSON.stringify(leadDefault)};\n`);
      // The default being replaced stays recognisable, so an unchanged copy of it is refreshed rather than kept as custom.
      const retired = { ...history };
      if (source !== builtin) {
        const { templates } = prompts.resolveSessionPrompts(builtin);
        retired[prompts.sha256(builtin)] = Object.fromEntries(
          prompts.KINDS.filter((kind) => kind !== "lsa-project" && templates[kind] !== null)
            .map((kind) => [kind, prompts.sha256(templates[kind]).slice(0, 12)]),
        );
        delete retired[prompts.sha256(source)];
      }
      writeFileSync(join(here, "../server/session-prompts-default.ts"), defaultModule(source, retired));
      return { revision: prompts.sha256(source) };
    },
  }[command];
  if (!run) return { code: 2, document: { ok: false, problem: USAGE } };
  try {
    return { code: 0, document: { command, ok: true, result: await run() } };
  } catch (error) {
    if (!(error instanceof prompts.SessionPromptsError) && !(error && typeof error === "object" && "code" in error)) throw error;
    return { code: 1, document: { command, ok: false, problem: error.message } };
  }
}

export function defaultModule(source, retired = {}) {
  return "// Generated from config/examples/packs/session-prompts.yml by `node scripts/session-prompts.mjs sync-default`.\n"
    + "// Do not edit: change the example and regenerate. test/session-prompts.test.ts fails when they differ.\n"
    + `export const DEFAULT_SESSION_PROMPTS_YAML = ${JSON.stringify(source)};\n`
    + "// Earlier shipped defaults by sha256: install.mjs refreshes an unchanged copy of one instead of keeping it as custom.\n"
    + "export const RETIRED_TEMPLATES = " + JSON.stringify(retired, null, 2) + " as const;\n"
    + "export const PREVIOUS_DEFAULT_REVISIONS: readonly string[] = Object.keys(RETIRED_TEMPLATES);\n";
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

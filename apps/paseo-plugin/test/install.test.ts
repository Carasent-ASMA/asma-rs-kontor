import { execFile } from "node:child_process";
import { chmod, cp, mkdir, mkdtemp, readFile, realpath, rm, symlink, writeFile } from "node:fs/promises";
import { existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, relative, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { promisify } from "node:util";
import { afterEach, describe, expect, it, vi } from "vitest";
// @ts-expect-error The installer is a plain ES module script without declarations.
import { main } from "../scripts/install.mjs";
// @ts-expect-error A plain ES module without declarations.
import { defaultPaseoCommand, parseAnswer } from "../scripts/paseo-command.mjs";
import { DEFAULT_SESSION_PROMPTS_YAML } from "../server/session-prompts-default";
import { activate, loadPromptCatalog, preview, promptsRoot } from "../server/session-prompts";

const PLUGIN = resolve(__dirname, "..");
const EXAMPLES = join(PLUGIN, "..", "..", "config", "examples");
const dirs: string[] = [];
afterEach(async () => { vi.unstubAllEnvs(); for (const path of dirs.splice(0)) await rm(path, { recursive: true, force: true }); });

type Outcome = { code: number; document: Record<string, unknown> & { ok: boolean } };
/**
 * A temporary Paseo home, a config folder copied from the examples, and a fake Paseo CLI that records each call and
 * keeps its configured plugins like Paseo 0.21.6: `ls` lists them, `install` refuses a configured id, `reload` restarts
 * it, and both answer the plugin record with the status the scene sets, `failed` included, in successful JSON.
 */
async function scene({ installerExit = 0, status = "running", error = null as string | null, configuredAt = null as string | null, startupLine = "" } = {}) {
  const root = await mkdtemp(join(tmpdir(), "kontor-install-")); dirs.push(root);
  const config = join(root, "config"), home = join(root, "paseo"), log = join(root, "installer.log"), installer = join(root, "fake-paseo");
  const plugins = join(root, "fake-plugins.json");
  await cp(EXAMPLES, config, { recursive: true });
  if (configuredAt) await writeFile(plugins, JSON.stringify([{ id: "kontor", path: configuredAt, status: "running", error: null }]));
  await writeFile(installer, `#!/usr/bin/env node
const fs = require("node:fs"), args = process.argv.slice(2), state = ${JSON.stringify(plugins)};
fs.appendFileSync(${JSON.stringify(log)}, JSON.stringify(args) + "\\n");
if (process.env.ELECTRON_RUN_AS_NODE) { process.stderr.write("Cannot find module plugin\\n"); process.exit(1); }
const list = fs.existsSync(state) ? JSON.parse(fs.readFileSync(state, "utf8")) : [];
const answer = (value) => process.stdout.write(${JSON.stringify(startupLine)} + JSON.stringify(value));
if (args[1] === "ls") return answer(list);
if (${installerExit}) { process.stderr.write("fake install refused\\n"); process.exit(${installerExit}); }
if (args[1] === "install" && list.some((plugin) => plugin.id === "kontor")) { process.stderr.write("Plugin ID kontor is already configured\\n"); process.exit(1); }
const record = { id: "kontor", path: args[1] === "install" ? args[2] : list[0].path, enabled: true, status: ${JSON.stringify(status)}, error: ${JSON.stringify(error)} };
fs.writeFileSync(state, JSON.stringify([...list.filter((plugin) => plugin.id !== "kontor"), record]));
answer(record);
`);
  await chmod(installer, 0o755);
  const source = join(config, "packs", "session-prompts.yml"), state = promptsRoot(home);
  const run = (...extra: string[]): Promise<Outcome> => main(["--config-dir", config, "--paseo-project", "prj-exm", "--paseo-home", home, "--paseo-command", installer, ...extra], {});
  const calls = async () => existsSync(log) ? (await readFile(log, "utf8")).trim().split("\n").map((line) => JSON.parse(line) as string[]) : [];
  return { root, config, home, source, state, installer, run, calls };
}
const listed = (home: string) => ["plugin", "ls", "--json", "--home", home];
const supported = (home: string) => ["plugin", "install", PLUGIN, "--json", "--home", home];
const reloaded = (home: string) => ["plugin", "reload", "kontor", "--json", "--home", home];

describe("plugin installation entry point", () => {
  it("refuses a trial run whose Paseo home or config escapes KONTOR_TRIAL_ROOT before any change", async () => {
    const s = await scene();
    const trial = await mkdtemp(join(tmpdir(), "kontor-install-trial-"));
    dirs.push(trial);
    await chmod(trial, 0o700);
    const escaped = await main(["--config-dir", s.config, "--paseo-project", "prj-exm", "--paseo-home", s.home, "--paseo-command", s.installer], {
      HOME: join(trial, "home"), PASEO_HOME: s.home, KONTOR_TRIAL_ROOT: trial, TMPDIR: join(trial, "tmp"), PATH: process.env.PATH ?? "",
    });
    expect(escaped.code).toBe(1);
    expect(escaped.document.stage).toBe("plan");
    expect(String(escaped.document.problem)).toMatch(/Trial mode refused/);
    expect(await s.calls()).toEqual([]);
  });
  it("blocks a lead before install on an inconclusive release check", async () => {
    const s = await scene();
    const gate = join(s.root, "kontor-fleet");
    await writeFile(gate, "#!/bin/sh\necho '{\"status\":\"held\"}'\n");
    await chmod(gate, 0o755);
    const result = await main(["--config-dir", s.config, "--paseo-project", "prj-exm", "--paseo-home", s.home,
      "--paseo-command", s.installer], { PASEO_AGENT_ID: "lead", PATH: s.root });
    expect(result).toMatchObject({ code: 1, document: { stage: "publication" } });
    expect(await s.calls()).toEqual([listed(s.home)]);
  });

  it("defaults to the installed desktop executable on Windows only, and to paseo when it is absent", async () => {
    // Beside the installed packages, so a relative path to it also exists when the temporary folder is on another drive.
    const local = await mkdtemp(join(PLUGIN, "node_modules", ".kontor-install-")); dirs.push(local);
    expect(defaultPaseoCommand({ LOCALAPPDATA: local }, "win32")).toBe("paseo");
    const app = join(local, "Programs", "Paseo");
    await mkdir(app, { recursive: true });
    await writeFile(join(app, "Paseo.exe"), "");
    expect(defaultPaseoCommand({ LOCALAPPDATA: local }, "win32")).toBe(join(app, "Paseo.exe"));
    expect(defaultPaseoCommand({ LOCALAPPDATA: local }, "darwin")).toBe("paseo");
    expect(defaultPaseoCommand({}, "win32")).toBe("paseo");
    expect(existsSync(join(relative(process.cwd(), app), "Paseo.exe"))).toBe(true);
    expect(defaultPaseoCommand({ LOCALAPPDATA: relative(process.cwd(), local) }, "win32")).toBe("paseo");
  });

  // A simulation for macOS and Linux: like the other cases with the fake CLI, it needs a script the system can start.
  it("installs on Windows through the desktop executable without --paseo-command, past its startup line and an inherited ELECTRON_RUN_AS_NODE", async () => {
    const s = await scene({ startupLine: "\r\n12:00:00.000 > [desktop] app startup { version: '0.22.3' }\n" });
    const app = join(s.root, "Programs", "Paseo");
    await mkdir(app, { recursive: true });
    await cp(s.installer, join(app, "Paseo.exe"));
    vi.stubEnv("ELECTRON_RUN_AS_NODE", "1");
    const argv = ["--config-dir", s.config, "--paseo-project", "prj-exm", "--paseo-home", s.home];
    expect(await main(argv, { LOCALAPPDATA: s.root }, "win32")).toMatchObject({ code: 0, document: { ok: true, plugin: { id: "kontor", status: "running" } } });
    expect(await s.calls()).toEqual([listed(s.home), supported(s.home)]);
  });

  it("reads the JSON answer after the desktop executable's startup log line, and still refuses other output", () => {
    const line = "\r\n12:00:00.000 > [desktop] app startup { version: '0.22.3', platform: 'win32', isPackaged: true }\n";
    expect(parseAnswer('[{"id":"kontor"}]')).toEqual([{ id: "kontor" }]);
    expect(parseAnswer(`${line}[\n  {\n    "id": "kontor"\n  }\n]\n`)).toEqual([{ id: "kontor" }]);
    expect(parseAnswer(`${line}{\n  "id": "kontor"\n}\n`)).toEqual({ id: "kontor" });
    expect(() => parseAnswer(line)).toThrow(SyntaxError);
    expect(() => parseAnswer(`${line}{ "id": `)).toThrow(SyntaxError);
  });

  it("installs through the supported path, seeds the neutral default for a fresh folder, activates and binds; a rerun upgrades by reload without changing it", async () => {
    const s = await scene();
    await rm(s.source);
    const first = await s.run();
    expect(first).toMatchObject({ code: 0, document: { ok: true, plugin: { id: "kontor", status: "running" },
      session_prompts: { project_key: "EXM", source: "absent", written: "create", activated: true, paseo_projects: ["prj-exm"] } } });
    expect(await s.calls()).toEqual([listed(s.home), supported(s.home)]);
    expect(await readFile(s.source, "utf8")).toBe(DEFAULT_SESSION_PROMPTS_YAML);
    const revision = (await preview({ configDir: s.config })).revision;
    expect((await loadPromptCatalog(s.state, DEFAULT_SESSION_PROMPTS_YAML, "prj-exm")).current!.revision).toBe(revision);
    expect(await s.run()).toMatchObject({ code: 0, document: { session_prompts: { source: "default", written: null, activated: false, pending: null, active: { revision } } } });
    expect(await s.calls()).toEqual([listed(s.home), supported(s.home), listed(s.home), reloaded(s.home)]);
  });

  it("activates a copied neutral sample without review, but custom content only at its reviewed revision, never rewriting it", async () => {
    const sample = await scene();
    expect(await sample.run()).toMatchObject({ code: 0, document: { session_prompts: { source: "default", written: null, activated: true } } });
    const custom = await scene();
    const edited = (await readFile(custom.source, "utf8")).replace("for this ticket. Keep its plan", "for this ticket only. Keep its plan");
    await writeFile(custom.source, edited);
    const refused = await custom.run();
    expect(refused).toMatchObject({ code: 1, document: { ok: false, stage: "plan", problem: expect.stringContaining("has custom content"), note: "Nothing was installed or changed." } });
    expect(await custom.calls()).toEqual([]);
    expect(existsSync(custom.state)).toBe(false);
    const revision = (await preview({ configDir: custom.config })).revision;
    expect(await custom.run("--revision", revision)).toMatchObject({ code: 0, document: { session_prompts: { source: "custom", activated: true, revision } } });
    expect(await readFile(custom.source, "utf8")).toBe(edited);
  });

  it("fails safe: a failed install or a Paseo project bound elsewhere changes no prompts", async () => {
    const failing = await scene({ installerExit: 3 });
    await rm(failing.source);
    expect(await failing.run()).toMatchObject({ code: 1, document: { ok: false, stage: "plugin-install", note: "The session prompts were not changed." } });
    expect(await failing.calls()).toEqual([listed(failing.home), supported(failing.home)]);
    expect(existsSync(failing.source)).toBe(false);
    expect(existsSync(failing.state)).toBe(false);
    const other = await scene();
    const elsewhere = join(other.root, "elsewhere");
    await cp(EXAMPLES, elsewhere, { recursive: true });
    const entry = join(elsewhere, "orchestration", "orchestration.yml");
    await writeFile(entry, (await readFile(entry, "utf8")).replace("  key: EXM\n", "  key: OTH\n"));
    await activate(other.state, { configDir: elsewhere, revision: (await preview({ configDir: elsewhere })).revision, expectedActive: "none", paseoProjects: ["prj-exm"] });
    expect(await other.run()).toMatchObject({ code: 1, document: { stage: "plan", problem: expect.stringContaining("is bound to project OTH") } });
    expect(await other.calls()).toEqual([]);
  });

  it("does not count a plugin Paseo reports as failed in successful JSON, on install or reload", async () => {
    const failed = await scene({ status: "failed", error: "Plugin kontor did not initialize" });
    await rm(failed.source);
    expect(await failed.run()).toMatchObject({ code: 1, document: { ok: false, stage: "plugin-install", plugin: { status: "failed" },
      problem: expect.stringContaining("as failed: Plugin kontor did not initialize, not running"), note: "The session prompts were not changed." } });
    expect(existsSync(failed.source)).toBe(false);
    expect(existsSync(failed.state)).toBe(false);
    const reload = await scene({ status: "failed", error: "Plugin kontor did not initialize", configuredAt: PLUGIN });
    expect(await reload.run()).toMatchObject({ code: 1, document: { stage: "plugin-install", problem: expect.stringContaining("plugin reload reported") } });
    expect(await reload.calls()).toEqual([listed(reload.home), reloaded(reload.home)]);
    expect(existsSync(reload.state)).toBe(false);
  });

  it("refuses before any change when the kontor plugin is configured from another directory", async () => {
    const s = await scene({ configuredAt: join(tmpdir(), "another-release", "apps", "paseo-plugin") });
    expect(await s.run()).toMatchObject({ code: 1, document: { ok: false, stage: "plan", problem: expect.stringContaining("is configured from"), note: "Nothing was installed or changed." } });
    expect(await s.calls()).toEqual([listed(s.home)]);
    expect(existsSync(s.state)).toBe(false);
  });

  it("installs for the registered project folder when --config-dir and KONTOR_CONFIG_DIR are absent", async () => {
    const s = await scene();
    const stateRoot = join(s.root, "state");
    await mkdir(join(stateRoot, "kontor", "projects", "placeholder"), { recursive: true });
    const command = join(s.root, "fake-kontor");
    const real = await realpath(s.config);
    await writeFile(command, `#!/usr/bin/env node
if (process.argv.slice(2).join(" ") !== "config resolve") process.exit(9);
process.stdout.write(JSON.stringify({ schema_version: 1, origin: "registered", config_dir: ${JSON.stringify(real)},
  project: { key: "EXM", name: "Example Project", identity: "a".repeat(64) },
  registration: { record: ${JSON.stringify(join(stateRoot, "kontor", "projects", "placeholder", "source.json"))}, schema_version: 1, source: "local" } }));
`);
    await chmod(command, 0o755);
    vi.stubEnv("XDG_STATE_HOME", stateRoot);
    vi.stubEnv("KONTOR_PLUGIN_CLI_COMMAND", command);
    vi.stubEnv("KONTOR_CONFIG_DIR", "");
    const result = await main(["--paseo-project", "prj-exm", "--paseo-home", s.home, "--paseo-command", s.installer], {});
    expect(result).toMatchObject({ code: 0, document: { ok: true, plugin: { id: "kontor", status: "running" },
      session_prompts: { project_key: "EXM", source: "default", activated: true, paseo_projects: ["prj-exm"] } } });
    expect(await s.calls()).toEqual([listed(s.home), supported(s.home)]);
  });

  it("refuses without an explicit folder and Paseo project", async () => {
    const s = await scene();
    expect(await main(["--paseo-project", "prj-exm", "--paseo-command", s.installer], {})).toMatchObject({ code: 2, document: { ok: false } });
    expect(await main(["--config-dir", s.config, "--paseo-command", s.installer], {})).toMatchObject({ code: 2 });
    expect(await s.calls()).toEqual([]);
  });

  it("runs as a Node command outside the test runner", async () => {
    const s = await scene();
    const { stdout } = await promisify(execFile)(process.execPath, [join(PLUGIN, "scripts", "install.mjs"), "--config-dir", s.config, "--paseo-project", "prj-exm",
      "--paseo-home", s.home, "--paseo-command", s.installer], { env: { PATH: process.env.PATH ?? "" } });
    expect(JSON.parse(stdout)).toMatchObject({ ok: true, session_prompts: { source: "default", activated: true } });
    expect(await s.calls()).toEqual([listed(s.home), supported(s.home)]);
  });
});

describe("command entry through a symlinked ancestor", () => {
  /** The plugin reached through a directory symlink above it, as a release or checkout link does. Node runs a main module from its real path. */
  async function linked() {
    const root = await mkdtemp(join(tmpdir(), "kontor-entry-")); dirs.push(root);
    await symlink(PLUGIN, join(root, "linked"), "dir");
    return join(root, "linked", "scripts");
  }
  const node = (args: string[], cwd?: string) => new Promise<{ code: number; stdout: string; stderr: string }>((done) => {
    execFile(process.execPath, args, { cwd, env: { PATH: process.env.PATH ?? "" } }, (error, stdout, stderr) => done({ code: error ? Number(error.code) : 0, stdout, stderr }));
  });

  it("install.mjs prints its JSON with exit 0 on success, 1 on a refusal and 2 on usage", async () => {
    const scripts = await linked();
    const args = (s: { config: string; home: string; installer: string }, ...extra: string[]) =>
      [join(scripts, "install.mjs"), "--config-dir", s.config, "--paseo-home", s.home, "--paseo-command", s.installer, ...extra];
    const ok = await scene();
    const done = await node(args(ok, "--paseo-project", "prj-exm"));
    expect(done).toMatchObject({ code: 0, stderr: "" });
    expect(JSON.parse(done.stdout)).toMatchObject({ ok: true, plugin: { status: "running" }, session_prompts: { source: "default", activated: true, paseo_projects: ["prj-exm"] } });
    expect(await ok.calls()).toEqual([listed(ok.home), supported(ok.home)]);
    const failing = await scene({ installerExit: 3 });
    const refused = await node(args(failing, "--paseo-project", "prj-exm"));
    expect(refused.code).toBe(1);
    expect(JSON.parse(refused.stdout)).toMatchObject({ ok: false, stage: "plugin-install", note: "The session prompts were not changed." });
    expect(existsSync(failing.state)).toBe(false);
    const usage = await node(args(failing));
    expect(usage.code).toBe(2);
    expect(JSON.parse(usage.stdout)).toMatchObject({ ok: false, problem: expect.stringContaining("usage: install.mjs") });
  });

  it("session-prompts.mjs prints its JSON with exit 0 on success, 1 on a refusal and 2 on usage, also invoked by a relative path", async () => {
    const scripts = await linked(), s = await scene();
    const { revision } = await preview({ configDir: s.config });
    for (const [entry, cwd] of [[join(scripts, "session-prompts.mjs"), undefined], ["session-prompts.mjs", scripts]] as const) {
      const done = await node([entry, "preview", "--config-dir", s.config], cwd);
      expect(done).toMatchObject({ code: 0, stderr: "" });
      expect(JSON.parse(done.stdout)).toEqual({ command: "preview", ok: true, result: expect.objectContaining({ revision }) });
    }
    const refused = await node([join(scripts, "session-prompts.mjs"), "preview", "--config-dir", join(s.root, "missing")]);
    expect(refused.code).toBe(1);
    expect(JSON.parse(refused.stdout)).toMatchObject({ command: "preview", ok: false, problem: expect.any(String) });
    const usage = await node([join(scripts, "session-prompts.mjs")]);
    expect(usage.code).toBe(2);
    expect(JSON.parse(usage.stdout)).toMatchObject({ ok: false, problem: expect.stringContaining("usage: session-prompts.mjs") });
    expect(existsSync(s.state)).toBe(false);
  });

  it("session-prompts.mjs preview uses the verified registered folder without --config-dir", async () => {
    const scripts = await linked(), s = await scene();
    const stateRoot = join(s.root, "state");
    await mkdir(join(stateRoot, "kontor", "projects", "placeholder"), { recursive: true });
    const command = join(s.root, "fake-kontor");
    const real = await realpath(s.config);
    await writeFile(command, `#!/usr/bin/env node
if (process.argv.slice(2).join(" ") !== "config resolve") process.exit(9);
process.stdout.write(JSON.stringify({ schema_version: 1, origin: "registered", config_dir: ${JSON.stringify(real)},
  project: { key: "EXM", name: "Example Project", identity: "a".repeat(64) },
  registration: { record: ${JSON.stringify(join(stateRoot, "kontor", "projects", "placeholder", "source.json"))}, schema_version: 1, source: "local" } }));
`);
    await chmod(command, 0o755);
    const { revision } = await preview({ configDir: real });
    const done = await new Promise<{ code: number; stdout: string; stderr: string }>((finish) => {
      execFile(process.execPath, [join(scripts, "session-prompts.mjs"), "preview"], {
        env: { PATH: process.env.PATH ?? "", XDG_STATE_HOME: stateRoot, KONTOR_PLUGIN_CLI_COMMAND: command },
        cwd: s.root,
      }, (error, stdout, stderr) => finish({ code: error ? Number(error.code) : 0, stdout, stderr }));
    });
    expect(done).toMatchObject({ code: 0, stderr: "" });
    expect(JSON.parse(done.stdout)).toEqual({ command: "preview", ok: true, result: expect.objectContaining({ revision, config_dir: real, project_key: "EXM" }) });
  });

  it("neither command runs when a module imports it, whatever the importer's arguments, or when the entry path does not exist", async () => {
    const scripts = await linked(), s = await scene();
    const wrapper = join(dirname(dirname(scripts)), "importer.mjs");
    const urls = ["install.mjs", "session-prompts.mjs"].map((name) => pathToFileURL(join(scripts, name)).href);
    await writeFile(wrapper, `for (const url of ${JSON.stringify(urls)}) process.stdout.write(Object.keys(await import(url)).join(",") + "\\n");\n`);
    const argv = ["--config-dir", s.config, "--paseo-project", "prj-exm", "--paseo-home", s.home, "--paseo-command", s.installer];
    expect(await node([wrapper, ...argv])).toEqual({ code: 0, stdout: "main\ndefaultModule\n", stderr: "" });
    const inline = `for (const url of ${JSON.stringify(urls)}) process.stdout.write(Object.keys(await import(url)).join(",") + "\\n");`;
    expect(await node(["--input-type=module", "-e", inline, "preview"])).toEqual({ code: 0, stdout: "main\ndefaultModule\n", stderr: "" });
    expect(await s.calls()).toEqual([]);
    expect(existsSync(s.state)).toBe(false);
  });
});

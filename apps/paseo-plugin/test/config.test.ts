import { chmod, mkdir, mkdtemp, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  DEFAULT_CREDENTIAL_TIER,
  DEFAULT_MCP_COMMAND,
  readConfig,
} from "../server/config";

describe("readConfig", () => {
  it("defaults to the documented state root and observer authority", () => {
    const config = readConfig({ HOME: "/Users/test" });
    expect(config.stateRoot).toBe("/Users/test/.local/state/kontor/asma");
    expect(config.mcpCommand).toBe(DEFAULT_MCP_COMMAND);
    expect(config.cliCommand).toBe("kontor");
    expect(config.paseoCommand).toBe("paseo");
    expect(config.paseoHome).toBeNull();
    expect(config.paseoHost).toBeNull();
    expect(config.mcpEnabled).toBe(true);
    expect(config.serveProfile).toBeNull();
    expect(config.placementRoots).toEqual([]);
    expect(config.paseoWorktreesRoot).toBe("/Users/test/.paseo/worktrees");
    expect(DEFAULT_CREDENTIAL_TIER).toBe("observer");
  });

  it("follows a custom Paseo home for the worktree root", () => {
    const config = readConfig({ HOME: "/Users/test", PASEO_HOME: "/srv/paseo" });
    expect(config.paseoWorktreesRoot).toBe("/srv/paseo/worktrees");
    expect(config.paseoHome).toBe("/srv/paseo");
  });

  it("reads the plugin's read-only overrides", () => {
    const config = readConfig({
      HOME: "/Users/test",
      KONTOR_PLUGIN_STATE_ROOT: "/srv/kontor",
      KONTOR_PLUGIN_MCP_COMMAND: "/opt/kontor-mcp",
      KONTOR_PLUGIN_CLI_COMMAND: "/opt/kontor",
      KONTOR_PLUGIN_PASEO_COMMAND: "/opt/paseo",
      KONTOR_PLUGIN_PASEO_HOME: "/srv/paseo-home",
      KONTOR_PLUGIN_PASEO_HOST: "127.0.0.1:6767",
      KONTOR_PLUGIN_MCP: "off",
      KONTOR_PLUGIN_SERVE_PROFILE: "leadership",
      KONTOR_PLUGIN_PLACEMENT_ROOTS: "/Users/test/repos, /Users/test/other",
      KONTOR_PLUGIN_LABEL_TIMEOUT_MS: "250",
    });
    expect(config.stateRoot).toBe("/srv/kontor");
    expect(config.mcpCommand).toBe("/opt/kontor-mcp");
    expect(config.cliCommand).toBe("/opt/kontor");
    expect(config.paseoCommand).toBe("/opt/paseo");
    expect(config.paseoHome).toBe("/srv/paseo-home");
    expect(config.paseoHost).toBe("127.0.0.1:6767");
    expect(config.mcpEnabled).toBe(false);
    expect(config.serveProfile).toBe("leadership");
    expect(config.placementRoots).toEqual(["/Users/test/repos", "/Users/test/other"]);
    expect(config.labelReadTimeoutMs).toBe(250);
  });

  it("defaults to the desktop executable on Windows, where the paseo shim cannot be started without a shell", () => {
    const exe = "C:\\Users\\test\\AppData\\Local\\Programs\\Paseo\\Paseo.exe";
    const command = (platform: NodeJS.Platform, execPath: string, configured?: string) =>
      readConfig({ HOME: "/Users/test", KONTOR_PLUGIN_PASEO_COMMAND: configured }, { platform, execPath }).paseoCommand;
    expect(command("win32", exe)).toBe(exe);
    expect(command("win32", exe, "D:\\tools\\paseo.exe")).toBe("D:\\tools\\paseo.exe");
    expect(command("win32", "C:\\Program Files\\nodejs\\node.exe")).toBe("paseo");
    expect(command("darwin", "/Applications/Paseo.app/Contents/MacOS/Paseo")).toBe("paseo");
    expect(command("linux", "/opt/Paseo/paseo.exe")).toBe("paseo");
  });

  it("carries no credential setting", () => {
    const config = readConfig({ HOME: "/Users/test" });
    expect(Object.keys(config)).not.toContain("credentialTier");
    expect(Object.keys(config)).not.toContain("auth");
    expect(JSON.stringify(config)).not.toContain("KONTOR_AUTH");
  });
});

describe("readConfig Paseo host fallback", () => {
  const SECRET = "planted-daemon-secret";
  const dirs: string[] = [];
  afterEach(async () => {
    vi.restoreAllMocks();
    await Promise.all(dirs.splice(0).map((dir) => rm(dir, { recursive: true, force: true })));
  });
  async function paseoHome(config?: string): Promise<string> {
    const dir = await mkdtemp(join(tmpdir(), "kontor-config-paseo-"));
    dirs.push(dir);
    if (config !== undefined) await writeFile(join(dir, "config.json"), config);
    return dir;
  }
  const listening = (listen: unknown) => JSON.stringify({ daemon: { listen, relay: { password: SECRET } } });
  const hostFor = (paseo: string, extra: Record<string, string> = {}) =>
    readConfig({ HOME: "/Users/test", PASEO_HOME: paseo, ...extra }).paseoHost;

  it("lets the variable win over the daemon config", async () => {
    const home = await paseoHome(listening("127.0.0.1:7000"));
    expect(hostFor(home, { KONTOR_PLUGIN_PASEO_HOST: "127.0.0.1:6767" })).toBe("127.0.0.1:6767");
  });

  it.each(["", "  "])("reads daemon.listen when the variable is blank (%j)", async (value) => {
    const home = await paseoHome(listening("127.0.0.1:7000"));
    expect(hostFor(home, { KONTOR_PLUGIN_PASEO_HOST: value })).toBe("127.0.0.1:7000");
  });

  it.each([
    ["127.0.0.1:6767", "127.0.0.1:6767"],
    [" localhost:6767 ", "localhost:6767"],
    ["0.0.0.0:6767", "127.0.0.1:6767"],
    ["[::]:6767", "[::1]:6767"],
    ["[::0]:6767", "[::1]:6767"],
    ["[0:0:0:0:0:0:0:0]:6767", "[::1]:6767"],
    ["[::ffff:0.0.0.0]:6767", "127.0.0.1:6767"],
    ["[::1]:7001", "[::1]:7001"],
  ])("maps daemon.listen %j to the client host %j", async (listen, host) => {
    expect(hostFor(await paseoHome(listening(listen)))).toBe(host);
  });

  it("reads the configured Paseo home, else ~/.paseo", async () => {
    const plugin = await paseoHome(listening("127.0.0.1:7001"));
    const paseo = await paseoHome(listening("127.0.0.1:7002"));
    const user = await paseoHome();
    await mkdir(join(user, ".paseo"));
    await writeFile(join(user, ".paseo", "config.json"), listening("127.0.0.1:7003"));
    expect(readConfig({ HOME: user, PASEO_HOME: paseo, KONTOR_PLUGIN_PASEO_HOME: plugin }).paseoHost).toBe("127.0.0.1:7001");
    expect(readConfig({ HOME: user, PASEO_HOME: paseo }).paseoHost).toBe("127.0.0.1:7002");
    expect(readConfig({ HOME: user }).paseoHost).toBe("127.0.0.1:7003");
  });

  it.each([
    ["a unix socket URI", listening("unix:///tmp/paseo.sock")],
    ["a socket path", listening("/tmp/paseo.sock")],
    ["a home socket path", listening("~/.paseo/paseo.sock")],
    ["a pipe", listening("pipe://paseo")],
    ["a WebSocket URL", listening("ws://127.0.0.1:6767")],
    ["a tcp URI", listening("tcp://127.0.0.1:6767")],
    ["a host without a port", listening("localhost")],
    ["a bare port", listening("6767")],
    ["an empty host", listening(":6767")],
    ["port 0", listening("127.0.0.1:0")],
    ["an out-of-range port", listening("127.0.0.1:65536")],
    ["a path suffix", listening("127.0.0.1:6767/ws")],
    ["an invalid IPv6 literal", listening("[:::]:6767")],
    ["an empty listen", listening("")],
    ["a null listen", listening(null)],
    ["a numeric listen", listening(6767)],
    ["a missing listen", JSON.stringify({ daemon: {} })],
    ["a missing daemon", JSON.stringify({})],
    ["a JSON null", "null"],
    ["invalid JSON", `{ "daemon": { "listen": "127.0.0.1:6767", "password": "${SECRET}" `],
  ])("keeps the no-host gap for %s", async (_name, config) => {
    expect(hostFor(await paseoHome(config))).toBeNull();
  });

  it("keeps the no-host gap for a missing or unreadable config file", async () => {
    expect(hostFor(await paseoHome())).toBeNull();
    const unreadable = await paseoHome();
    await mkdir(join(unreadable, "config.json"));
    expect(hostFor(unreadable)).toBeNull();
  });

  it("never logs or carries the daemon config contents", async () => {
    const logs = (["log", "info", "warn", "error", "debug"] as const).map((method) => vi.spyOn(console, method).mockImplementation(() => {}));
    const read = readConfig({ HOME: "/Users/test", PASEO_HOME: await paseoHome(listening("0.0.0.0:6767")) });
    hostFor(await paseoHome(`{ "password": "${SECRET}" `));
    expect(read.paseoHost).toBe("127.0.0.1:6767");
    expect(JSON.stringify(read)).not.toContain(SECRET);
    for (const log of logs) expect(log).not.toHaveBeenCalled();
  });
});


describe("readConfig trial isolation", () => {
  const dirs: string[] = [];
  afterEach(async () => { for (const path of dirs.splice(0)) await rm(path, { recursive: true, force: true }); });

  it("accepts separate homes, state, Paseo home and config inside the trial root", async () => {
    const root = await mkdtemp(join(tmpdir(), "kontor-trial-config-"));
    dirs.push(root);
    await chmod(root, 0o700);
    const home = join(root, "home");
    await mkdir(home);
    const config = readConfig({
      HOME: home,
      XDG_STATE_HOME: join(root, "state"),
      PASEO_HOME: join(root, "paseo"),
      XDG_CONFIG_HOME: join(root, "xdg/config"),
      XDG_DATA_HOME: join(root, "xdg/data"),
      XDG_CACHE_HOME: join(root, "xdg/cache"),
      KONTOR_CONFIG_DIR: join(root, "config"),
      KONTOR_TRIAL_ROOT: root,
      TMPDIR: join(root, "tmp"),
      KONTOR_PLUGIN_PLACEMENT_ROOTS: `${join(root, "repos")}`,
    });
    expect(config.stateRoot).toBe(join(home, ".local/state/kontor/asma"));
    expect(config.paseoHome).toBe(join(root, "paseo"));
    expect(config.placementRoots).toEqual([join(root, "repos")]);
  });

  it("refuses live homes, state, Paseo home, placement roots and symlink escapes", async () => {
    const root = await mkdtemp(join(tmpdir(), "kontor-trial-config-"));
    const live = await mkdtemp(join(tmpdir(), "kontor-live-"));
    dirs.push(root, live);
    await chmod(root, 0o700);
    const home = join(root, "home");
    await mkdir(home);
    const base = { HOME: home, KONTOR_TRIAL_ROOT: root, TMPDIR: join(root, "tmp") };
    for (const env of [
      { ...base, HOME: live },
      { ...base, KONTOR_PLUGIN_STATE_ROOT: join(live, "state") },
      { ...base, PASEO_HOME: join(live, "paseo") },
      { ...base, XDG_STATE_HOME: join(live, "state") },
      { ...base, XDG_CONFIG_HOME: join(live, "config") },
      { ...base, XDG_DATA_HOME: join(live, "data") },
      { ...base, XDG_CACHE_HOME: join(live, "cache") },
      { ...base, KONTOR_PLUGIN_PASEO_HOME: join(live, "plugin-paseo") },
      { ...base, KONTOR_PLUGIN_PLACEMENT_ROOTS: `${live}/repos` },
      { ...base, KONTOR_CONFIG_DIR: join(live, "config") },
      { ...base, HOME: "/relative" },
      { ...base, HOME: root },
      { ...base, HOME: join(root, "live-home") },
      { ...base, TMPDIR: undefined },
    ]) {
      expect(() => readConfig(env)).toThrow(/Trial mode refused/);
    }
    const link = join(root, "escape");
    await symlink(live, link);
    expect(() => readConfig({ ...base, KONTOR_CONFIG_DIR: join(link, "config") })).toThrow(/Trial mode refused/);
    const relativeRoot = "relative-trial";
    expect(() => readConfig({ HOME: home, KONTOR_TRIAL_ROOT: relativeRoot })).toThrow(/Trial mode refused/);
    await chmod(root, 0o777);
    expect(() => readConfig(base)).toThrow(/Trial mode refused/);
  });
});

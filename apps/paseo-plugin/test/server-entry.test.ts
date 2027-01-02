import type { PluginServerContext } from "@getpaseo/plugin/server";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import plugin from "../index.server";
import { FLOOR_INVALID_EVENT, FLOOR_MODE_EVENT } from "../server/floor";
import { PLACEMENT_MODE_EVENT } from "../server/hooks";

const HOOKS = ["agent.create", "agent.session_open", "workspace.create"];
/** Placement is registered whatever the floor; floor off leaves only it. */
const PLACEMENT_ONLY = ["workspace.create"];

type Started = {
  hooks: string[];
  events: string[];
  settings: string[];
  handlers: string[];
  info: Record<string, unknown>[];
  errors: Record<string, unknown>[];
  cleanup: () => void;
};

/** One plugin server start, as a new worker runs it, against a recording host. */
function start(): Started {
  const started: Omit<Started, "cleanup"> = { hooks: [], events: [], settings: [], handlers: [], info: [], errors: [] };
  const server = {
    before: (name: string) => {
      started.hooks.push(name);
      return () => {};
    },
    addHook: (name: string) => { started.events.push(name); return () => {}; },
    on: (name: string) => {
      started.events.push(name);
      return () => {};
    },
    handle: (contract: { readonly name: string }) => {
      started.handlers.push(contract.name);
    },
    registerSettings: (definition: { readonly id: string }) => {
      started.settings.push(definition.id);
      return {
        read: async () => ({ status: "ready", revision: "r1", values: {} }),
        subscribe: () => () => {},
      };
    },
  } as unknown as PluginServerContext;
  const log = vi.spyOn(console, "log").mockImplementation((line) => {
    started.info.push(JSON.parse(String(line)));
  });
  const error = vi.spyOn(console, "error").mockImplementation((line) => {
    started.errors.push(JSON.parse(String(line)));
  });
  try {
    return { ...started, cleanup: plugin(server) };
  } finally {
    log.mockRestore();
    error.mockRestore();
  }
}

describe("server entry floor mode", () => {
  let home: string;
  let file: string;
  const placement = (mode: "enforced" | "off") => ({ event: PLACEMENT_MODE_EVENT, placement: mode, reason: "not-configured", file: join(home, "plugin-config", "kontor", "placement.json") });

  beforeEach(() => {
    home = mkdtempSync(join(tmpdir(), "kontor-floor-home-"));
    file = join(home, "plugin-config", "kontor", "floor.json");
    vi.stubEnv("PASEO_HOME", home);
    vi.stubEnv("KONTOR_PLUGIN_READ_SOURCES", "");
    vi.stubEnv("KONTOR_PLUGIN_MCP", "");
    vi.stubEnv("KONTOR_PLUGIN_FLOOR", "");
  });

  afterEach(() => {
    vi.unstubAllEnvs();
    rmSync(home, { recursive: true, force: true });
  });

  const writeFloor = (content: string) => {
    mkdirSync(join(home, "plugin-config", "kontor"), { recursive: true });
    writeFileSync(file, content, { mode: 0o600 });
  };

  it("registers one takeover operation and no second prepared-flow writer", () => {
    const registered = start();
    for (const name of ["sessions.takeover-review", "sessions.takeover-apply", "sessions.takeover-check"]) expect(registered.handlers).toContain(name);
    for (const name of ["sessions.procedural-takeover.capability", "sessions.procedural-takeover.import", "sessions.procedural-takeover.prepare", "sessions.procedural-takeover.execute", "sessions.procedural-takeover.check"])
      expect(registered.handlers).not.toContain(name);
    expect(existsSync(join(home, "plugin-state"))).toBe(false);
    registered.cleanup();
  });

  it("registers the light session list page once", () => {
    const started = start();
    expect(started.handlers.filter(item => item === "sessions.page")).toHaveLength(1);
    started.cleanup();
  });

  it("registers title edits and in-place provider switches once alongside replacement", () => {
    const started = start();
    for (const name of ["sessions.rename", "sessions.provider-switch-capability", "sessions.provider-switch", "sessions.takeover-apply"]) {
      expect(started.handlers.filter(item => item === name)).toHaveLength(1);
    }
    started.cleanup();
  });

  it("registers the independent capacity reads once without account controls", () => {
    const started = start();
    expect(started.handlers.filter(name => name.startsWith("capacity."))).toEqual(["capacity.usage", "capacity.routing", "capacity.history", "capacity.timeline", "capacity.providers", "capacity.stats"]);
    started.cleanup();
  });

  it("registers the read-only desk projection once", () => {
    const desk = start();
    expect(desk.handlers.filter(name => name.startsWith("pr-desk."))).toEqual(["pr-desk.read"]);
    desk.cleanup();
  });

  it("registers the bounded live dashboard read once without new hooks or settings", () => {
    const started = start();
    expect(started.handlers.filter((name) => name === "live-dashboard.read")).toHaveLength(1);
    expect(started.hooks).toEqual(HOOKS);
    expect(started.events).toEqual(["agent.open.before", "agent.turn.after", "agent.turn.after", "agent.turn.before", "agent.turn.after", "workspace.created"]);
    expect(started.settings).toEqual(["organization", "organization-folders", "topic-offer", "limit-switch", "keyboard", "host-monitor"]);
    const cleaned = started.cleanup();
    expect(cleaned).toBeUndefined();
  });

  it("registers the fleet page reads and its one apply handler once", () => {
    const started = start();
    expect(started.handlers.filter(name => name.startsWith("fleet.")).sort()).toEqual(["fleet.apply", "fleet.check", "fleet.quality", "fleet.read", "fleet.room"]);
    started.cleanup();
  });

  it("registers summary-only RPCs and exactly one capabilities handler without attachment", () => {
    const started = start();
    for (const name of ["sessions.navigator-capabilities", "sessions.summary-save", "sessions.summary-read", "sessions.summary-latest"]) expect(started.handlers.filter(item => item === name)).toHaveLength(1);
    expect(started.handlers).not.toContain("sessions.summary-attach");
    started.cleanup();
  });

  it("registers the pending permission review and its one batch writer", () => {
    const started = start();
    for (const name of ["sessions.pending-questions", "sessions.accept-questions"]) expect(started.handlers.filter((item) => item === name)).toHaveLength(1);
    started.cleanup();
  });

  it("registers the three hooks when floor.json is absent, with the mode line only", () => {
    const started = start();
    expect(started.hooks).toEqual(HOOKS);
    expect(started.info).toEqual([{ event: FLOOR_MODE_EVENT, floor: "enabled", reason: "not-configured", file }, placement("enforced")]);
    expect(started.events).toEqual(["agent.open.before", "agent.turn.after", "agent.turn.after", "agent.turn.before", "agent.turn.after", "workspace.created"]);
    expect(started.handlers.filter(name => name === "sessions.topic-choice")).toHaveLength(1);
    expect(started.errors).toEqual([]);
    expect(existsSync(join(home, "plugin-config"))).toBe(false);
  });

  it("registers the three hooks for an explicit on", () => {
    writeFloor('{"floor":"on"}');
    const started = start();
    expect(started.hooks).toEqual(HOOKS);
    expect(started.info).toEqual([{ event: FLOOR_MODE_EVENT, floor: "enabled", reason: "explicit-on", file }, placement("enforced")]);
    expect(started.errors).toEqual([]);
  });

  it("registers only the placement hook for an explicit off, inert, and keeps the navigator", () => {
    const on = start();
    writeFloor('{\n  "floor": "off"\n}\n');
    const off = start();
    expect(off.hooks).toEqual(PLACEMENT_ONLY);
    expect(off.info).toEqual([{ event: FLOOR_MODE_EVENT, floor: "disabled", reason: "explicit-off", file }, placement("off")]);
    expect(off.events).toEqual(["agent.open.before", "agent.turn.after", "agent.turn.after", "agent.turn.before", "agent.turn.after", "workspace.created"]);
    expect(off.errors).toEqual([]);
    expect(off.settings).toEqual(["organization", "organization-folders", "topic-offer", "limit-switch", "keyboard", "host-monitor"]);
    expect(off.settings).toEqual(on.settings);
    expect(off.handlers).toEqual(on.handlers);
    expect(off.handlers).toEqual(expect.arrayContaining(["sources.list", "sources.summaries", "sources.read", "sources.associations", "kontor.status"]));
    expect(off.cleanup()).toBeUndefined();
  });

  it("registers the three hooks for a non-conforming file and reports why", () => {
    writeFloor('{"floor":"on","floor":"off"}');
    const started = start();
    expect(started.hooks).toEqual(HOOKS);
    expect(started.info).toEqual([{ event: FLOOR_MODE_EVENT, floor: "enabled", reason: "invalid", file }, placement("enforced")]);
    expect(started.errors).toEqual([
      { event: FLOOR_INVALID_EVENT, floor: "enabled", file, error: 'expected exactly one "floor" member, found it repeated' },
    ]);
  });

  it("never reads KONTOR_PLUGIN_FLOOR", () => {
    vi.stubEnv("KONTOR_PLUGIN_FLOOR", "off");
    expect(start().hooks).toEqual(HOOKS);
    writeFloor('{"floor":"off"}');
    vi.stubEnv("KONTOR_PLUGIN_FLOOR", "on");
    expect(start().hooks).toEqual(PLACEMENT_ONLY);
  });

  it("keeps the three hooks with KONTOR_PLUGIN_MCP=off alone, and floor-off wins over it", () => {
    vi.stubEnv("KONTOR_PLUGIN_MCP", "off");
    expect(start().hooks).toEqual(HOOKS);
    writeFloor('{"floor":"off"}');
    expect(start().hooks).toEqual(PLACEMENT_ONLY);
  });

  it("reads the file once per start, so only a new worker sees a change", () => {
    writeFloor('{"floor":"off"}');
    const off = start();
    writeFloor('{"floor":"on"}');
    expect(off.hooks).toEqual(PLACEMENT_ONLY);
    const reEnabled = start();
    expect(reEnabled.hooks).toEqual(HOOKS);
    rmSync(file);
    expect(start().hooks).toEqual(HOOKS);
    writeFloor('{"floor":"off"}');
    expect(start().hooks).toEqual(PLACEMENT_ONLY);
  });

  it("never writes, moves or removes floor.json", () => {
    writeFloor('{"floor":"off"}');
    const before = statSync(file);
    start().cleanup();
    const after = statSync(file);
    expect(after.mtimeMs).toBe(before.mtimeMs);
    expect(after.ino).toBe(before.ino);
    expect(after.mode).toBe(before.mode);
    expect(readdirSync(join(home, "plugin-config", "kontor"))).toEqual(["floor.json"]);
  });
});

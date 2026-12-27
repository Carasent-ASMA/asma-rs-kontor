import { createHash } from "node:crypto";
import { chmod, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { afterEach, expect, it, vi } from "vitest";
import type { PaseoApi } from "@getpaseo/client";
import { fleetStatus } from "../server/fleet-status";
import { readFleetStatus } from "../shared/ai-capacity";

const digest = (text: string) => createHash("sha256").update(text).digest("hex");
const request = { hostId: "host", projectId: "project", workspaceId: "space", agentId: "session", updatedAt: "2026-12-20T09:30:00Z" };
const dirs: string[] = [];
afterEach(async () => {
  vi.useRealTimers();
  vi.unstubAllEnvs();
  for (const dir of dirs.splice(0)) await rm(dir, { recursive: true, force: true });
});

function fixture() {
  const agent = { id: "session", updatedAt: request.updatedAt, cwd: "/fixture/checkout", workspaceId: "space",
    labels: { orchestration: "paseo-direct", operation: "previous-goal" }, archivedAt: null as string | null };
  const workspace = { id: "space", projectId: "project", workspaceDirectory: agent.cwd, archivingAt: null as string | null };
  const address = { serverId: "host", agentId: "session" };
  const self = { serverId: "host" };
  const paseo = { hosts: { list: async () => ({ self }) }, agents: { ref: () => ({ address, refresh: async () => ({ agent }) }) },
    workspaces: { ref: () => ({ refresh: async () => workspace }) } } as unknown as PaseoApi;
  const args = ["project", "space", "session", digest(agent.cwd)];
  const row = { schema: "kontor/session-status@1", scope: digest(JSON.stringify(args)), revision: "a".repeat(64),
    phase: "accepted", reason: "pool_exhausted", recovery: "switch" };
  const run = vi.fn(async (_args: string[]) => JSON.stringify({ ...row, observedAt: new Date().toISOString() }));
  return { agent, workspace, address, self, paseo, args, row, run };
}

it("limits the CLI input and UI output to the exact native scope and recorded phase", async () => {
  const { agent, args, paseo, run } = fixture();
  const data = await fleetStatus(paseo, request, run);
  expect(run).toHaveBeenCalledExactlyOnceWith(["fleet", "selection", "--session-status", ...args]);
  expect(data).toMatchObject({ reason: "pool_exhausted", recovery: "switch" });
  expect(JSON.stringify(data)).not.toMatch(/scope|schema|previous-goal|checkout/);
  for (const key of ["cwd", "configDir", "goal", "command", "role"])
    expect(readFleetStatus.input.safeParse({ ...request, [key]: agent.cwd }).success).toBe(false);
  expect(readFleetStatus.input.safeParse({ ...request, agentId: "--sync" }).success).toBe(false);
});

it.each(["host", "address", "project", "workspace", "archive", "session", "revision", "ordinary", "checkout"])(
  "rejects a changed %s before and after reading", async key => {
    const { agent, workspace, address, self, paseo, run, row } = fixture();
    const change = () => {
      if (key === "host") self.serverId = "other";
      if (key === "address") address.agentId = "another";
      if (key === "project") workspace.projectId = "other";
      if (key === "workspace") workspace.id = "other";
      if (key === "archive") agent.archivedAt = request.updatedAt;
      if (key === "session") agent.id = "new";
      if (key === "revision") agent.updatedAt = "2026-12-20T09:31:00Z";
      if (key === "ordinary") agent.labels.orchestration = "";
      if (key === "checkout") workspace.workspaceDirectory = "/different";
    };
    expect(await fleetStatus(paseo, request, async () => {
      change();
      return JSON.stringify({ ...row, observedAt: new Date().toISOString() });
    })).toBeNull();
    expect(await fleetStatus(paseo, request, run)).toBeNull();
    expect(run).not.toHaveBeenCalled();
  });

it("rejects stale, unrelated, malformed or overbroad workflow results", async () => {
  const { paseo, row } = fixture();
  const read = (changes: object) => fleetStatus(paseo, request, async () => JSON.stringify({ ...row, observedAt: new Date().toISOString(), ...changes }));
  expect(await read({ observedAt: "2001-01-01T00:00:00Z" })).toBeNull();
  expect(await read({ scope: "b".repeat(64) })).toBeNull();
  for (const changed of [{ phase: "resuming" }, { reason: "transport" }, { phase: "sending" }, { recovery: "none" }])
    expect(await read(changed)).toBeNull();
  for (const bad of [{ schema: "other" }, { account: "private" }, { reason: "invented" }])
    await expect(read(bad)).rejects.toThrow();
});

it("accepts a canonical second-precision observation made during the read", async () => {
  vi.useFakeTimers();
  vi.setSystemTime(Date.parse("2026-12-20T09:30:00.750Z"));
  const { paseo, row } = fixture();
  const data = await fleetStatus(paseo, request, async () => JSON.stringify({ ...row, observedAt: "2026-12-20T09:30:00Z" }));
  expect(data).toMatchObject({ reason: "pool_exhausted", recovery: "switch" });
});

it("starts the real fleet child with its folder first on PATH and the XDG roots", async () => {
  const { paseo, args, row } = fixture();
  const binDir = await mkdtemp(join(tmpdir(), "fleet-status-bin-"));
  dirs.push(binDir);
  const script = join(binDir, "asma"), envFile = join(binDir, "env.txt");
  const body = JSON.stringify(row).slice(0, -1) + ",\"observedAt\":\"%s\"}";
  await writeFile(script, `#!/bin/sh\nprintf '%s\\n' "$PATH" > '${envFile}'\nprintf '%s\\n' "$XDG_CONFIG_HOME" >> '${envFile}'\nprintf '%s\\n' "$XDG_STATE_HOME" >> '${envFile}'\nprintf '${body}' "$(date -u +%Y-%m-%dT%H:%M:%SZ)"\n`);
  await chmod(script, 0o755);
  vi.stubEnv("KONTOR_PLUGIN_ASMA_COMMAND", script);
  vi.stubEnv("PATH", "/usr/bin:/bin");
  const configHome = join(binDir, "config"), stateHome = join(binDir, "state");
  vi.stubEnv("XDG_CONFIG_HOME", configHome);
  vi.stubEnv("XDG_STATE_HOME", stateHome);
  const data = await fleetStatus(paseo, request);
  expect(data).toMatchObject({ reason: "pool_exhausted", recovery: "switch" });
  expect((await readFile(envFile, "utf8")).trim().split("\n")).toEqual([`${dirname(script)}:/usr/bin:/bin`, configHome, stateHome]);
  expect(args).toEqual(["project", "space", "session", digest("/fixture/checkout")]);
});

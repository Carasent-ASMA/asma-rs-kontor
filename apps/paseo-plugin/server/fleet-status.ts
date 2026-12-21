import { execFile } from "node:child_process";
import { createHash } from "node:crypto";
import { isAbsolute } from "node:path";
import { promisify } from "node:util";
import type { PaseoApi } from "@getpaseo/client";
import { z } from "zod";
import { fleetObservation, type FleetScope } from "../shared/ai-capacity";
import { resolveAsmaCommand } from "./asma-cli";

const digest = (text: string) => createHash("sha256").update(text).digest("hex");
const receipt = fleetObservation.extend({ schema: z.literal("kontor/session-status@1"), scope: z.string().regex(/^[a-f0-9]{64}$/) }).strict();

async function installed(args: string[]) {
  const env = { HOME: process.env.HOME, PATH: process.env.PATH, XDG_CONFIG_HOME: process.env.XDG_CONFIG_HOME,
    XDG_STATE_HOME: process.env.XDG_STATE_HOME, PYTHONDONTWRITEBYTECODE: "1", GIT_NO_LAZY_FETCH: "1" };
  const { stdout } = await promisify(execFile)(await resolveAsmaCommand(), args, {
    env, encoding: "utf8", timeout: 8000, maxBuffer: 8192,
  });
  return stdout;
}

/** Labels only nominate an exact session. The selected workflow alone can identify its current assignment. */
export async function fleetStatus(paseo: PaseoApi, scope: FleetScope, run = installed) {
  const { hostId, projectId, workspaceId, agentId, updatedAt } = scope;
  const opened = Date.now();
  async function identity() {
    const ref = paseo.agents.ref(agentId);
    if (ref.address.serverId !== hostId || ref.address.agentId !== agentId || (await paseo.hosts.list()).self.serverId !== hostId) return null;
    const agent = (await ref.refresh())?.agent;
    if (!agent || agent.id !== agentId || agent.updatedAt !== updatedAt || agent.archivedAt || agent.workspaceId !== workspaceId ||
      agent.labels?.orchestration !== "paseo-direct" || !isAbsolute(agent.cwd)) return null;
    const workspace = await paseo.workspaces.ref(workspaceId).refresh();
    if (workspace?.id !== workspaceId || workspace.archivingAt || workspace.projectId !== projectId ||
      workspace.workspaceDirectory !== agent.cwd) return null;
    return digest(agent.cwd);
  }
  const cwd = await identity();
  if (!cwd || Date.now() - opened >= 6000) return null;
  const request = [projectId, workspaceId, agentId, cwd];
  const started = Date.now();
  // Older adapters reject the option on this existing no-refresh command before any callback.
  const { schema: _schema, scope: source, ...data } = receipt.parse(JSON.parse(await run(["fleet", "selection", "--session-status", ...request])));
  if ((data.phase === "resuming") !== (data.recovery === "pending") ||
    (data.reason === null) !== (data.recovery === "none") ||
    (data.phase === "sending" && data.recovery !== "none") ||
    (data.recovery === "switch" && !["capacity", "handoff", "pool_exhausted"].includes(data.reason ?? "")) ||
    (data.recovery === "resume" && !["transport", "checkpoint", "provider_exit"].includes(data.reason ?? ""))) return null;
  const at = Date.parse(data.observedAt);
  if (source !== digest(JSON.stringify(request)) || at < started || at > Date.now() || await identity() !== cwd) return null;
  return data;
}

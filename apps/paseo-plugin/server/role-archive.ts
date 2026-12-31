import type { PaseoAgentListResult } from "@getpaseo/client";
import { defineAgentTool, type AgentToolContext } from "@getpaseo/plugin/server";
import { z } from "zod";
import { ARCHIVE_BATCH_LIMIT, DEFAULT_RECOVERY_TARGET } from "../shared/session-lifecycle";
import { readConfig } from "./config";
import { fleetCommand, runEditCommand, type RunEdit } from "./fleet";
import { parentBinding, seatBinding } from "./labels";
import { createCompleteScheduleReader, type CompleteScheduleReader } from "./paseo-host";
import { createLifecycleService, lifecycleRoot, readDirectWakeState } from "./session-lifecycle";

type Agent = PaseoAgentListResult["entries"][number]["agent"];
type Owner = { agentId: string; workspaceId: string | null; cwd: string };
type Dependencies = { root?: string; run?: RunEdit; schedules?: CompleteScheduleReader };
const selection = z.object({
  agentIds: z.array(z.string().uuid()).min(1).max(ARCHIVE_BATCH_LIMIT),
}).strict();
const answer = z.object({
  status: z.literal("ok"), lead: z.string(),
  agents: z.tuple([z.object({ id: z.string(), eligible: z.boolean(), assigned: z.boolean(), reason: z.string(),
    settledTurnIds: z.array(z.string().min(1)).optional(), settledOrders: z.array(z.string().min(1)).optional() })]),
});

const settled = (agent: Agent) => "lastSettledTurnId" in agent && typeof agent.lastSettledTurnId === "string" ? agent.lastSettledTurnId : null;
const request = z.object({
  type: z.literal("tool_call"), name: z.literal("agent_message"), status: z.literal("completed"),
  agentMessage: z.object({ event: z.literal("message"), sender: z.object({ id: z.string() }), text: z.string() }),
});

function checkRole(agent: Agent, lead: string, host: string) {
  const binding = parentBinding(agent), labels = agent.labels;
  if (agent.id === lead || binding.status !== "ok" || binding.parent !== lead
    || labels?.["paseo.parent-agent-id"] !== lead || ("paseo.parent-server-id" in labels && labels["paseo.parent-server-id"] !== host)
    || labels.orchestration !== "paseo-direct" || !labels.task || seatBinding(labels).seat
    || !["SWE", "DEV", "SA", "UX", "QA", "AUD", "UAT", "BA", "TW"].includes(labels.role ?? ""))
    throw new Error("Only this lead's own direct team roles on this host can be archived.");
  if (agent.archivedAt || agent.background || !["idle", "closed"].includes(agent.status)
    || ("waitingOn" in agent && agent.waitingOn) || agent.activeTurn || agent.pendingPermissions?.length !== 0 || agent.lastError
    || agent.attentionReason === "error" || agent.backgroundWork?.count || agent.backgroundWork?.runningCount)
    throw new Error("The role is busy, awaiting permission or has an unresolved error.");
}

export function roleArchiveTool(owner: Owner, deps: Dependencies = {}) {
  return defineAgentTool({
    name: "archive_finished_roles",
    description: "Archive your own finished direct Kontor AI team roles by exact session IDs. Use only after verified completion or requested cleanup of a finished readiness test. Keeps history. Reports each role separately.",
    input: selection,
    async execute(input, { agent, paseo, signal }: AgentToolContext) {
      const lead = owner.agentId, parsed = selection.safeParse(input);
      if (!parsed.success || new Set(input.agentIds).size !== input.agentIds.length || !z.string().uuid().safeParse(lead).success
        || agent.id !== lead || signal.aborted) return { isError: true, text: "Use distinct exact role IDs from the original active lead chat." };
      async function checkLead() {
        if (signal.aborted) throw new Error("Cleanup cancelled.");
        const current = (await paseo.agents.ref(lead).refresh())?.agent;
        const binding = current && parentBinding(current);
        if (!current || current.id !== lead || current.labels?.role !== "LSA" || current.archivedAt || current.background
          || current.cwd !== owner.cwd || current.workspaceId !== owner.workspaceId || binding?.status !== "ok" || binding.parent)
          throw new Error("The original lead chat could not be confirmed.");
      }
      const results: string[] = [];
      let failed = false;
      try {
        await checkLead();
        const host = (await paseo.hosts.list()).self.serverId;
        if (!host?.trim()) throw new Error();
        const schedules = deps.schedules ?? createCompleteScheduleReader(readConfig());
        const turns = new Map<string, string>();
        const service = createLifecycleService(paseo, deps.root ?? lifecycleRoot(), { roleArchive: {
          lead, signal,
          async check(role) {
            checkRole(role, lead, host);
            const id = role.id, handle = paseo.agents.ref(id);
            const wake = await readDirectWakeState({}, schedules, id);
            if (wake.wakes !== "clear" || wake.hostId !== host) throw new Error("The role has scheduled work or its schedule could not be confirmed.");
            const result = await (deps.run ?? runEditCommand)(fleetCommand(readConfig()), ["archive-check", "--lead", lead, "--agent", id], "");
            const data = !result.failure && result.code === 0 ? answer.safeParse(JSON.parse(result.stdout)) : null;
            if (!data?.success || data.data.lead !== lead || data.data.agents[0].id !== id)
              throw new Error("Fleet could not confirm this role's obligations.");
            const row = data.data.agents[0];
            if (!row.eligible || row.reason) throw new Error(row.reason || "Fleet has unfinished work for this role.");
            const turn = settled(role);
            if (!turn) throw new Error("No settled turn could be confirmed.");
            if (row.assigned) {
              const order = row.settledOrders?.indexOf(role.labels?.operation ?? "") ?? -1;
              if (order < 0 || row.settledOrders?.length !== row.settledTurnIds?.length || row.settledTurnIds?.[order] !== turn)
                throw new Error("This role has changed since its verified assignment.");
            } else {
              if (["operation", "fleet", "attempt"].some(key => key in (role.labels ?? {})))
                throw new Error("Fleet has not yet confirmed this role's placement.");
              // A single settled readiness reply is completion evidence only. It grants no authority.
              const page = await handle.timeline.refetch({ direction: "tail", projection: "canonical", limit: 200 });
              const last = page.entries.at(-1);
              const first = request.safeParse(page.entries[0]?.item);
              if (!first.success || first.data.agentMessage.sender.id !== lead
                || !/\breadiness (test|check) only\b/i.test(first.data.agentMessage.text)
                || !/\bno delivery assignment\b/i.test(first.data.agentMessage.text)
                || page.entries.slice(1, -1).some(entry => entry.item.type !== "reasoning")
                || page.agentId !== id || page.agent?.id !== id || !["canonical", "projected"].includes(page.projection) || !page.epoch
                || page.error !== null || page.gap !== false || page.reset !== false || page.staleCursor !== false
                || page.hasOlder !== false || page.hasNewer !== false || last?.turnId !== turn || settled(page.agent) !== turn
                || page.entries.some(entry => entry.turnId !== last.turnId)
                || last.item.type !== "assistant_message" || last.item.text.trim().toLowerCase() !== "ready")
                throw new Error("No verified assignment or completed readiness-only test was found.");
            }
            turns.set(id, turn);
            await checkLead();
            const queue = await handle.queue.list();
            if (queue.held !== false || !Array.isArray(queue.items) || queue.items.length) throw new Error("The role has queued or held work.");
          },
          confirm(role, all) {
            checkRole(role, lead, host);
            if (turns.get(role.id) !== settled(role)) throw new Error("The role has had a new turn.");
            if (all.some(child => !child.archivedAt && child.labels?.["paseo.parent-agent-id"]?.trim() === role.id))
              throw new Error("This role still has a child session.");
          },
        } });
        const review = await service.preview({ action: "archive", scope: "filtered", agentIds: input.agentIds, target: DEFAULT_RECOVERY_TARGET });
        for (const id of input.agentIds) {
          if (signal.aborted) throw new Error("Cleanup cancelled.");
          const row = await service.execute(review.id, id);
          if (row.outcome !== "archived" || row.runtime !== "closed") failed = true;
          results.push(id + " " + (row.message || row.reason));
        }
      } catch {
        failed = true;
        results.push("Cleanup interrupted or the lead could not be confirmed. Check native status before retrying unconfirmed roles.");
      }
      return { isError: failed, text: results.join("\n") };
    },
  });
}

import type { PaseoApi, PaseoAgentListResult } from "@getpaseo/client";
import { createProviders } from "../shared/session-create";
import type { SeatInfo, Specialist } from "../shared/team-runs";
import { readProviderCatalog } from "./provider-catalog";
import { parentBinding } from "./labels";
import { digest } from "./team-placement";

type Agent = PaseoAgentListResult["entries"][number]["agent"];
function settled(a: Agent) {
  return "lastSettledTurnId" in a && typeof a.lastSettledTurnId === "string" ? a.lastSettledTurnId : null;
}
export function seatStamp(a: Agent) {
  return digest([a.id, a.createdAt, a.updatedAt, a.workspaceId, a.cwd, a.provider, a.model, a.status,
    Object.entries(a.labels ?? {}).sort(([left], [right]) => left.localeCompare(right)), parentBinding(a),
    a.background, a.internal, a.archivedAt, settled(a), a.attentionReason, a.lastError, a.effectiveThinkingOptionId]);
}
export function inactive(a: Agent) {
  return !a.background && !a.internal && !a.archivedAt && ["idle", "closed", "error"].includes(a.status)
    && !a.activeTurn && !("nextTurnPending" in a && a.nextTurnPending)
    && !("waitingOn" in a && a.waitingOn) && !("localWaitingOn" in a && a.localWaitingOn)
    && !a.backgroundWork?.count && !a.backgroundWork?.runningCount
    && a.attentionReason !== "permission" && a.pendingPermissions?.length === 0;
}

async function report(api: PaseoApi, agent: Agent) {
  const turn = settled(agent);
  if (!turn) return null;
  const page = await api.agents.ref(agent.id).timeline.refetch({ direction: "tail", projection: "canonical", limit: 24 });
  if (!page.epoch || !["canonical", "projected"].includes(page.projection) || page.agentId !== agent.id || page.agent?.id !== agent.id || settled(page.agent) !== turn ||
      page.error !== null || page.gap !== false || page.reset !== false || page.staleCursor !== false || page.hasNewer !== false) return null;
  const last = page.entries.findLast(e => e.turnId === turn && e.item.type === "assistant_message");
  if (last?.item.type !== "assistant_message") return null;
  const text = last.item.text.split("```")[0]?.replace(/\[([^\]]+)\]\([^)]+\)/g, "$1")
    .replace(/\*\*|`|^#+\s*/g, "").replace(/\s+/g, " ").trim();
  if (!text) return null;
  return text.length <= 200 ? text : text.slice(0, 199).replace(/\s+\S*$/, "").trimEnd() + "…";
}

async function picker(api: PaseoApi, agent: Agent, slot: Specialist) {
  if (!slot.model) return {};
  const overrides = (await api.config.get()).config.providers ?? null;
  const catalog = await readProviderCatalog(api, agent.cwd, { fresh: false, overrides });
  const provider = createProviders(catalog).find(p => p.id === agent.provider);
  const model = provider?.models.find(m => m.id === slot.model);
  return { providerLabel: provider?.label, modelLabel: model?.label,
    effortLabel: model?.efforts.find(e => e.id === slot.effort)?.label };
}
export async function seatInfo(api: PaseoApi, agent: Agent, slot: Specialist): Promise<SeatInfo> {
  const [labels, excerpt] = await Promise.all([picker(api, agent, slot).catch(() => ({})), report(api, agent).catch(() => null)]);
  return { provider: agent.provider, ...labels, report: excerpt };
}

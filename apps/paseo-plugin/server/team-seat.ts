import type { PaseoApi, PaseoAgentListResult } from "@getpaseo/client";
import { createProviders } from "../shared/session-create";
import { DEFAULT_RECOVERY_TARGET } from "../shared/session-lifecycle";
import type { ArchiveResult, SeatInfo, SeatRef, Specialist } from "../shared/team-runs";
import { readConfig } from "./config";
import { createCompleteScheduleReader } from "./paseo-host";
import { readProviderCatalog } from "./provider-catalog";
import { createLifecycleService, lifecycleRoot, readDirectWakeState } from "./session-lifecycle";
import { directChildren } from "./ticket-teams";
import { parentBinding } from "./labels";
import { digest, requirePlacement as check } from "./team-placement";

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

// Only an explicit operator confirmation enters this path. Reuse the session
// archive fence and native readback, but never stop work or include descendants.
export async function archiveMember(api: PaseoApi, lead: string, host: string, seat: SeatRef,
  revalidate: () => Promise<unknown>): Promise<ArchiveResult> {
  const skipped = (message: string): ArchiveResult => ({ outcome: "skipped", message });
  const controller = new AbortController(), signal = controller.signal;
  let reason = "Session changed or unavailable. Review it again.";
  function confirm(a: Agent, all: Agent[] = []) {
    check(a.id === seat.agentId && a.id !== lead && inactive(a) && seatStamp(a) === seat.stamp);
    check(!all.some(child => !child.archivedAt && child.labels?.["paseo.parent-agent-id"]?.trim() === a.id));
  }
  const service = createLifecycleService(api, lifecycleRoot(), { roleArchive: {
    lead, signal, confirm,
    async check(a) {
      confirm(a);
      const wake = await readDirectWakeState({}, createCompleteScheduleReader(readConfig()), a.id);
      if (wake.wakes !== "clear" || wake.hostId !== host) {
        reason = "Scheduled work is present or could not be checked.";
        throw new Error(reason);
      }
      if ((await directChildren(api, a.id)).size) {
        reason = "Has child sessions. Review them in Sessions.";
        throw new Error(reason);
      }
      await revalidate();
      const queue = await api.agents.ref(a.id).queue.list();
      if (queue.held !== false || !Array.isArray(queue.items) || queue.items.length) {
        reason = "Has queued or held work.";
        throw new Error(reason);
      }
    },
  } });
  const timer = setTimeout(() => controller.abort(), 25_000);
  try {
    const review = await service.preview({ action: "archive", scope: "filtered", agentIds: [seat.agentId], target: DEFAULT_RECOVERY_TARGET });
    const row = review.rows.find(r => r.id === seat.agentId);
    if (row?.children.length) return skipped("Has child sessions. Review them in Sessions.");
    if (!row?.eligible || signal.aborted) return skipped(reason);
    const result = await service.execute(review.id, seat.agentId);
    if (result.outcome === "archived" && result.runtime !== "unconfirmed") return {
      outcome: "archived", message: result.runtime === "closed" ? "Session archived." : "Session archived. Paseo did not report runtime closure.",
    };
    if (result.outcome === "already_archived") return skipped("Already archived.");
    if (result.outcome === "blocked" && !result.reconcileReviewId) return skipped(reason);
    return { outcome: "uncertain", message: "Check the archive receipt in Sessions before retrying." };
  } finally { clearTimeout(timer); }
}

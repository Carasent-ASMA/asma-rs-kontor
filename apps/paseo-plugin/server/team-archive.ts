import type { PaseoApi, PaseoAgentListResult } from "@getpaseo/client";
import { DEFAULT_RECOVERY_TARGET } from "../shared/session-lifecycle";
import type { ArchiveResult, SeatRef } from "../shared/team-runs";
import { readConfig } from "./config";
import { withPublicHostClient, type PublicHostClient } from "./host-connector";
import { createCompleteScheduleReader } from "./paseo-host";
import { createLifecycleService, lifecycleRoot, readDirectWakeState } from "./session-lifecycle";
import { inactive, seatStamp } from "./team-seat";
import { directChildren } from "./ticket-teams";

type Agent = PaseoAgentListResult["entries"][number]["agent"];
type Receipt = { agentId: string; archivedAt: string };
type BatchClient = PublicHostClient & {
  closeItems(input: { agentIds: string[]; terminalIds: string[] }): Promise<{
    agents: Receipt[]; failedAgents?: { agentId: string; error: string }[];
  }>;
};
type Intent = { deadline: number; owns(): Promise<boolean>; started(): void };

const changed = "Seat changed or protected. Review it again.";
const uncertain: ArchiveResult = { outcome: "uncertain", message: "Check the archive receipt in Sessions before retrying." };
const skipped = (message: string): ArchiveResult => ({ outcome: "skipped", message });

// Each lifecycle worker either joins once or exits early. Only the last
// arrival starts the shared operation, including when a sibling was blocked.
function together<T, R>(ids: string[], run: (entries: Map<string, T>) => Promise<R>) {
  const remaining = new Set(ids), entries = new Map<string, T>();
  let release!: () => void;
  const ready = new Promise<void>(resolve => { release = resolve; });
  let result: Promise<R> | undefined;
  function leave(id: string) {
    if (remaining.delete(id) && !remaining.size) release();
  }
  return {
    leave,
    join(id: string, value: T) {
      if (!remaining.has(id)) throw new Error("Unexpected batch member");
      entries.set(id, value);
      leave(id);
      return result ??= ready.then(() => run(entries));
    },
  };
}

async function execute(api: PaseoApi, lead: string, host: string, seats: SeatRef[],
  verify: () => Promise<Set<string>>, client: BatchClient | undefined, signal: AbortSignal, onSend?: () => void) {
  const selected = new Map(seats.map(s => [s.agentId, s]));
  const results = new Map<string, ArchiveResult>(), reasons = new Map<string, string>();
  const schedules = createCompleteScheduleReader(readConfig());
  let scheduleRead: ReturnType<typeof schedules> | undefined, roster: Promise<Set<string>> | undefined;
  function confirm(a: Agent, all: Agent[] = []) {
    const seat = selected.get(a.id);
    if (!seat || a.id === lead || !inactive(a) || seatStamp(a) !== seat.stamp ||
        all.some(child => !child.archivedAt && child.labels?.["paseo.parent-agent-id"]?.trim() === a.id))
      throw new Error(changed);
  }
  const ids = [...selected.keys()];
  const scan = together<() => Promise<Agent[]>, Agent[]>(ids, reads => reads.values().next().value!());
  const send = together<Intent, Map<string, Receipt>>(ids, async intents => {
    const owners = await Promise.all([...intents.values()].map(intent => intent.owns()));
    if (!client || owners.includes(false) || signal.aborted || [...intents.values()].some(intent => Date.now() >= intent.deadline) ||
        client.getLastServerInfoMessage?.()?.serverId !== host) throw new Error("Archive preflight expired");
    for (const intent of intents.values()) intent.started();
    onSend?.();
    const reply = await client.closeItems({ agentIds: [...intents.keys()], terminalIds: [] });
    if (client.getLastServerInfoMessage?.()?.serverId !== host) throw new Error("Host changed");
    const receipts = new Map<string, Receipt>();
    for (const receipt of reply.agents) {
      if (!intents.has(receipt.agentId) || !receipt.archivedAt || receipts.has(receipt.agentId))
        throw new Error("Invalid archive acknowledgement");
      receipts.set(receipt.agentId, receipt);
    }
    for (const failure of reply.failedAgents ?? []) receipts.delete(failure.agentId);
    return receipts;
  });
  const service = createLifecycleService(api, lifecycleRoot(), { roleArchive: {
    lead, signal, confirm,
    async check(a) {
      confirm(a);
      function block(message: string): never {
        reasons.set(a.id, message);
        throw new Error(message);
      }
      const wake = await readDirectWakeState({}, () => scheduleRead ??= schedules(), a.id);
      if (wake.wakes !== "clear" || wake.hostId !== host) block("Scheduled work is present or could not be checked.");
      if ((await directChildren(api, a.id)).size) block("Has child sessions. Review them in Sessions.");
      if (!(await (roster ??= verify())).has(a.id)) block(changed);
      const queue = await api.agents.ref(a.id).queue.list();
      if (queue.held !== false || !Array.isArray(queue.items) || queue.items.length) block("Has queued or held work.");
    },
    batch: client ? {
      inventory: scan.join,
      async dispatch(id, deadline, owns, started) {
        const receipt = (await send.join(id, { deadline, owns, started })).get(id);
        if (!receipt) throw new Error("Missing archive acknowledgement");
        return receipt;
      },
    } : undefined,
  } });
  const review = await service.preview({ action: "archive", scope: "filtered", agentIds: ids, target: DEFAULT_RECOVERY_TARGET });
  await Promise.all(ids.map(async id => {
    try {
      const row = review.rows.find(item => item.id === id);
      if (row?.children.length) return results.set(id, skipped("Has child sessions. Review them in Sessions."));
      if (!row?.eligible || signal.aborted) return results.set(id, skipped(changed));
      const result = await service.execute(review.id, id);
      if (result.outcome === "archived" && result.runtime !== "unconfirmed") {
        results.set(id, { outcome: "archived", runtimeWarning: result.runtime !== "closed", message: result.runtime === "closed"
          ? "Session archived." : "Session archived. Paseo did not report runtime closure." });
      } else if (result.outcome === "already_archived") results.set(id, skipped("Already archived."));
      else if (result.outcome === "blocked" && !result.reconcileReviewId) results.set(id, skipped(reasons.get(id) ?? changed));
      else results.set(id, uncertain);
    } catch { results.set(id, uncertain); }
    finally { scan.leave(id); send.leave(id); }
  }));
  return results;
}

// Keep single-seat calls (including existing clients) on the host's direct
// archive method, using the same safeguards and result handling as a batch.
export async function archiveMember(api: PaseoApi, lead: string, host: string, seat: SeatRef, verify: () => Promise<unknown>) {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), 25_000);
  try {
    const result = await execute(api, lead, host, [seat], async () => {
      await verify();
      return new Set([seat.agentId]);
    }, undefined, controller.signal);
    return result.get(seat.agentId) ?? uncertain;
  } finally { clearTimeout(timer); }
}

export async function archiveMembers(api: PaseoApi, lead: string, host: string, seats: SeatRef[], verify: () => Promise<Set<string>>) {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), 25_000);
  try {
    const eligible = await verify().catch(() => new Set<string>());
    let sent = false;
    const active = seats.filter(s => eligible.has(s.agentId));
    const result = active.length && !controller.signal.aborted ? await withPublicHostClient(
      readConfig().paseoHost ?? "", "kontor-teams-archive", host, async raw => {
        const client = raw as BatchClient;
        if (typeof client.closeItems !== "function") return new Map<string, ArchiveResult>();
        return execute(api, lead, host, active, verify, client, controller.signal, () => { sent = true; });
      }) : null;
    return seats.map(({ agentId }) => {
      const outcome = !eligible.has(agentId) ? skipped(changed)
        : result?.ok && result.value.has(agentId) ? result.value.get(agentId)!
        : sent ? uncertain : skipped("Batch archive unavailable. Check the Paseo connection.");
      return { agentId, ...outcome };
    });
  } finally { clearTimeout(timer); }
}

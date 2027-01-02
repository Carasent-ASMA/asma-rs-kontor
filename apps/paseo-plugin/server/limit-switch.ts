import type { PaseoApi } from "@getpaseo/client";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { z } from "zod";
import { limitNoteKind, limitSwitchSettings, permissionLevel, VENDORS, type NextVendor } from "../shared/limit-switch";
import { createChoiceProblem, createProviders } from "../shared/session-create";
import { connected, openLocal } from "./capacity-host";
import { publicModel } from "./capacity-reports";
import { rememberMove } from "./automatic-moves";
import type { RouteEvidenceService } from "./capacity-route-evidence";
import { hasRouteOwner } from "./labels";
import type { SwitchSession } from "./session-switch";

export { VENDORS };
/** The words of Claude's and ChatGPT's limit messages, wide enough for all of ZeroSub's patterns. Other turn ends cost one read. */
const LIMIT_WORDS = /(?:hit|reached) your|usage[ _]limit|out of (?:[\w-]+ )?(?:usage|credits)|(?:usage|extra) (?:credits|usage|allocation)|spend(?:ing)? (?:limit|cap)|include usage/i;
const LIMIT_TEXT_MAX = 1_000;
/** ZeroSub refreshes the usage of each account before it writes its row, one chat at a time per account. */
const POLL_MS = 5_000, POLL_FOR_MS = 5 * 60_000;
const VENDORS_FOR_MS = 45_000;
/** An older row belongs to an earlier stop. */
const ROW_MAX_AGE_MS = 10 * 60_000;
/** A chat does not return to a vendor it left this recently, so two empty vendors never pass it back and forth. */
const RETURN_AFTER_MS = 30 * 60_000;
/** The modes in which no person is asked before a command runs. In any other mode somebody approves, and the chat stays. */
const UNATTENDED: Readonly<Record<string, readonly string[]>> = { claude: ["auto", "bypassPermissions"], codex: ["auto-review", "full-access"] };
/** Paseo's switch drops every vendor setting, so a chat may only have ones that restrict nothing: its speed, and plan mode when it is off. */
const restricts = ([key, value]: [string, unknown]) => key !== "fast_mode" && key !== "service_tier" && !(key === "plan_mode" && value === false);

/**
 * ZeroSub's final answer: every account of this vendor is used up, and it left the chat where it is. Anything else —
 * a copy it made, a chat a person pinned, a wording this does not know — is not permission to move the chat.
 */
const stayedRow = z.object({
  type: z.literal("plugin"), pluginId: z.literal("zerosub"), id: z.string().min(1), kind: z.literal("zerosub-switch"), version: z.literal(1),
  data: z.object({
    family: z.string(), from: z.string(), to: z.string(), at: z.iso.datetime(),
    reason: z.literal("exhausted"), outcome: z.literal("stayed"), continued: z.literal(false),
    continuedIn: z.null(), toFamily: z.null(), toProvider: z.null(),
    delivery: z.undefined().optional(), allowLimited: z.undefined().optional(), sameConversation: z.undefined().optional(),
    detail: z.string().regex(/^Or continue on (?:ChatGPT|Claude) in a new agent from the account button\.$/).nullable(),
  }).refine((row) => row.from === row.to),
});

export const zerosubState = z.object({
  version: z.literal(1), autoSwitch: z.literal(true),
  accounts: z.array(z.object({
    family: z.string(), status: z.string(), auth: z.string(), disabled: z.boolean(), limitedUntil: z.string().nullable(), ceilingHit: z.boolean().optional(),
  })),
});
export type ZeroSubAccount = z.infer<typeof zerosubState>["accounts"][number];
/** One ZeroSub account has room exactly under Limit switch's rule. */
export function zerosubAccountReady(account: ZeroSubAccount): boolean {
  return account.status === "ready" && account.auth === "subscription" && !account.disabled
    && !account.limitedUntil && !account.ceilingHit;
}

type Entry = { item: { type: string; [key: string]: unknown }; turnId?: string; timestamp: string };
type Deps = {
  /** The vendors that have an account with room now, or null when ZeroSub did not answer. */
  readyVendors?: (hostId: string) => Promise<ReadonlySet<string> | null>;
  wait?: (ms: number, signal: AbortSignal) => Promise<void>;
  now?: () => number;
  /** Optional private durable route store for move receipts surviving restart. */
  routeEvidence?: RouteEvidenceService | null;
};

async function zerosubReady(hostId: string): Promise<ReadonlySet<string> | null> {
  try {
    const state = zerosubState.parse(await connected(hostId, openLocal, 50_000, (client) => client.invokePluginRpc("zerosub", "zerosub.state", {})));
    return new Set(state.accounts.filter(zerosubAccountReady).map((account) => account.family));
  } catch { return null; }
}

const pause = (ms: number, signal: AbortSignal) => new Promise<void>((resolve) => {
  if (signal.aborted) return resolve();
  const done = () => { clearTimeout(timer); signal.removeEventListener("abort", done); resolve(); };
  const timer = setTimeout(done, ms);
  signal.addEventListener("abort", done);
});

/** The ZeroSub row this chat stopped on, while it is ZeroSub's latest, only other plugins' notes follow it and Kontor has not answered it yet. */
function openRow(entries: readonly Entry[], provider: string, now: number): { id: string } | "none" | "unknown" {
  const index = entries.findLastIndex(({ item }) => item.type === "plugin" && item.pluginId === "zerosub" && item.kind === "zerosub-switch");
  // A later row means ZeroSub or a person at its account button acted after the limit. Kontor must not act as well.
  if ((entries[index]?.item.data as { reason?: unknown } | undefined)?.reason !== "exhausted" || entries.slice(index + 1).some(({ item }) => item.type !== "plugin" || item.kind === limitNoteKind)) return "none";
  const at = Date.parse(entries[index]!.timestamp);
  if (!(now - at <= ROW_MAX_AGE_MS)) return "none";
  const row = stayedRow.safeParse(entries[index]!.item);
  if (row.success && row.data.data.family === provider) return { id: row.data.id };
  // A copy that carried the work on is ZeroSub's own answer, not a gap to report.
  return (entries[index]!.item.data as { continuedIn?: unknown }).continuedIn ? "none" : "unknown";
}

function handoff(agentId: string, from: string, to: string): string {
  return [
    `Kontor moved this chat from ${from} to ${to}, because every ${from} account has reached its usage limit.`,
    "It is still the same chat, with the same ID, title, files and workers.",
    `You received only the latest part of the history. Run \`paseo logs ${agentId}\` to read all of it.`,
    "Commands that ran in the background may have stopped with the move. Check them before you rely on them.",
    "Pick up exactly where the work stopped, unless the latest instruction says to stop, pause or wait. Do not redo finished work.",
  ].join(" ");
}

/**
 * Moves a chat to the next vendor in place when ZeroSub reports that every account of its vendor is used up. ZeroSub
 * keeps switching accounts within one vendor; this only answers its final row, once, with Paseo's own provider switch.
 * It never opens a chat. A chat with a `fleet` label belongs to Kontor's worker continuation and one with a `kontor.*`
 * label to kontord; both are left alone.
 */
export function contributeLimitSwitch(server: PluginServerContext, switchSession: SwitchSession, deps: Deps = {}): () => void {
  const { readyVendors = zerosubReady, wait = pause, now = Date.now, routeEvidence = null } = deps;
  const settings = server.registerSettings(limitSwitchSettings);
  const stopping = new AbortController();
  /** The chats being followed, each with the turn end that came meanwhile. */
  const following = new Map<string, (() => Promise<void>) | null>();

  const tail = async (paseo: PaseoApi, agentId: string) => (await paseo.agents.ref(agentId).timeline
    .refetch({ direction: "tail", projection: "canonical", limit: 100 })).entries as unknown as readonly Entry[];

  async function next(): Promise<readonly NextVendor[]> {
    const state = await settings.read();
    return state.status === "ready" ? state.values.next : [];
  }

  /** The chat may have stopped at a limit, so ZeroSub's row is worth waiting for. */
  function mayBeLimited(entries: readonly Entry[], turnId: string | null, failed: boolean): boolean {
    return failed || entries.some(({ item, turnId: turn }) => turn === turnId && typeof item.text === "string"
      && item.type !== "user_message" && item.text.length <= LIMIT_TEXT_MAX && LIMIT_WORDS.test(item.text));
  }

  async function follow(paseo: PaseoApi, agentId: string, provider: string, turnId: string | null, failed: boolean): Promise<void> {
    if (!(await next()).length || !mayBeLimited(await tail(paseo, agentId), turnId, failed)) return;
    // ponytail: in-memory wait; a plugin restart within these minutes leaves the chat stopped, as without this feature.
    for (const until = now() + POLL_FOR_MS; now() < until && !stopping.signal.aborted;) {
      await wait(POLL_MS, stopping.signal);
      const agent = (await paseo.agents.ref(agentId).refresh())?.agent;
      if (stopping.signal.aborted || !agent || agent.archivedAt || agent.provider !== provider || agent.activeTurn || hasRouteOwner(agent.labels)) return;
      const row = openRow(await tail(paseo, agentId), provider, now());
      if (row === "none") continue;
      const problem = row === "unknown" ? "Kontor does not recognise ZeroSub's answer, so it did not move this chat."
        : await move(paseo, agent, row.id).catch(() => "Kontor could not finish this chat's move. Check its model before you continue.");
      if (problem && !stopping.signal.aborted) await note(paseo, agentId, problem);
      return;
    }
  }

  /** Null once the chat moved or no longer needs it, else the sentence for the person who opens the chat. */
  async function move(paseo: PaseoApi, agent: { id: string; provider: string; model?: string | null; workspaceId?: string | null; currentModeId?: string | null; runtimeInfo?: { modeId?: string | null } | null; options?: Record<string, unknown> },
    rowId: string): Promise<string | null> {
    const modeId = agent.currentModeId ?? agent.runtimeInfo?.modeId ?? null;
    if (!UNATTENDED[agent.provider]?.includes(modeId ?? "")) return "Kontor left this chat here, because it asks before it runs commands. You can move it yourself with Take over.";
    if (!agent.options || Object.entries(agent.options).some(restricts)) return "Kontor left this chat here, because a move would drop its own vendor settings.";
    const self = (await paseo.hosts.list()).self.serverId ?? "";
    // Paseo lists a vendor as loading for a while after it refreshes. One that hangs must not hide the others.
    const vendors = paseo.providers.waitForReady({ timeoutMs: VENDORS_FOR_MS }).catch(() => paseo.providers.snapshot());
    const [entries, snapshot, ready] = await Promise.all([tail(paseo, agent.id), vendors, readyVendors(self)]);
    const providers = createProviders(snapshot), source = providers.find((entry) => entry.id === agent.provider);
    const left = new Set(entries.filter(({ item, timestamp }) => item.type === "provider_switch" && now() - Date.parse(timestamp) < RETURN_AFTER_MS).map(({ item }) => item.fromProvider));
    const ceiling = permissionLevel(source, modeId);
    const skipped: string[] = [];
    for (const choice of await next()) {
      if (choice.provider === agent.provider) continue;
      const target = providers.find((entry) => entry.id === choice.provider), name = VENDORS[choice.provider] ?? target?.label ?? choice.provider;
      const level = permissionLevel(target, choice.mode);
      const why = !target ? "it is not on this host"
        : left.has(choice.provider) ? "this chat left it in the last 30 minutes"
        : !target.available ? "it is not available"
        : choice.provider in VENDORS && !ready ? "ZeroSub did not say whether it has room"
        : choice.provider in VENDORS && !ready!.has(choice.provider) ? "all its accounts are used up"
        : level < 0 || level > ceiling ? "its permission mode in Settings is not known to be as strict as this chat's"
        : createChoiceProblem([target], { provider: choice.provider, model: choice.model, effort: choice.effort, modeId: choice.mode });
      if (why) { skipped.push(`${name}: ${why.replace(/\.$/, "")}`); continue; }
      const started = now();
      const from = agent.provider, fromModel = publicModel(agent.model);
      const outcome = await switchSession({
        agentId: agent.id, expectedProvider: agent.provider, expectedModel: agent.model ?? null, expectedWorkspaceId: agent.workspaceId ?? null,
        provider: choice.provider, model: choice.model, thinkingOptionId: choice.effort, modeId: choice.mode,
        text: handoff(agent.id, VENDORS[agent.provider] ?? agent.provider, name),
      }, paseo, { allowBackground: true, recheck: async () => {
        const allowed = (await next()).some((candidate) => candidate.provider === choice.provider
          && candidate.model === choice.model && candidate.effort === choice.effort && candidate.mode === choice.mode);
        if (!allowed) return "The selected fallback changed.";
        const row = openRow(await tail(paseo, agent.id), agent.provider, now());
        return typeof row === "object" && row.id === rowId ? null : "The chat changed.";
      } });
      if (outcome.state === "switched") {
        if (outcome.agentId === agent.id && outcome.provider === choice.provider) {
          await rememberMove(server, { host: self, agent: agent.id, row: rowId, from, fromModel, to: choice.provider,
            toModel: publicModel(outcome.model), start: started, end: now() }, routeEvidence);
        }
        return null;
      }
      if (outcome.state === "queued") return `Messages are waiting in this chat's queue. It moves to ${name} after them.`;
      // The chat went on without this row: it moved after all, or a person took it over. Paseo shows both.
      const row = openRow(await tail(paseo, agent.id), agent.provider, now());
      if (typeof row !== "object" || row.id !== rowId) return null;
      // One attempt only: a second vendor after an unclear answer could move the chat twice.
      return `Kontor could not move this chat to ${name}. ${outcome.message}`;
    }
    return `Kontor found no vendor to move this chat to.${skipped.length ? ` ${skipped.join("; ")}.` : ""}`;
  }

  async function note(paseo: PaseoApi, agentId: string, message: string): Promise<void> {
    await paseo.agents.ref(agentId).timeline.append({ type: "plugin", id: `limit-${now()}`, kind: limitNoteKind, version: 1, data: { message: message.slice(0, 1000) } });
  }

  /** One at a time per chat. A turn that ends meanwhile is looked at afterwards, so its limit is not missed. */
  function start(agentId: string, run: () => Promise<void>): void {
    if (following.has(agentId)) { following.set(agentId, run); return; }
    following.set(agentId, null);
    void run().catch(() => console.warn("Kontor could not follow a chat that may have reached a usage limit.")).finally(() => {
      const later = following.get(agentId);
      following.delete(agentId);
      if (later && !stopping.signal.aborted) start(agentId, later);
    });
  }

  const stopHook = server.addHook("agent.turn.after", async ({ agent, outcome, turnId }, { paseo }) => {
    if (stopping.signal.aborted || agent.background || outcome.kind === "canceled" || !(agent.provider in VENDORS)) return;
    // Not awaited: the wait for ZeroSub's row outlives this hook.
    start(agent.id, () => follow(paseo, agent.id, agent.provider, turnId, outcome.kind === "failed"));
  });
  return () => { stopHook(); stopping.abort(); };
}

import { randomUUID } from "node:crypto";
import type { PaseoApi } from "@getpaseo/client";
import type { JsonValue } from "@getpaseo/protocol/agent-types";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { z } from "zod";
import {
  limitAnswerKind, limitAsk, limitAskChoice, limitAskKind, limitBack, limitBackChoice, limitBackKind,
  limitNoteKind, limitRecoverMaxAgeMs, limitSwitchSettings, limitSwitchSettingsSchema, limitWait, limitWaitKind, limitWaitMs,
  permissionLevel, providerLabel, VENDORS, type LimitChoiceResult, type LimitSwitchSettings,
} from "../shared/limit-switch";
import { parseStep } from "../shared/fleet";
import { createChoiceProblem, createProviders, type CreateProvider } from "../shared/session-create";
import { bounded, connected, openLocal } from "./capacity-host";
import { hasKontorLabels, type AgentLabels } from "./labels";
import type { SwitchSession } from "./session-switch";
import type { ActiveFleetPolicy } from "./fleet";
import { zerosubAccountReady, zerosubState, type ZeroSubAccount } from "./zerosub";

export { VENDORS, zerosubAccountReady, zerosubState, type ZeroSubAccount };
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
const RECOVERY_CHATS = 20;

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

type Entry = { item: { type: string; [key: string]: unknown }; turnId?: string; timestamp: string; provider?: string };
type Agent = {
  id: string; provider: string; model?: string | null; title?: string | null; workspaceId?: string | null;
  currentModeId?: string | null; runtimeInfo?: { modeId?: string | null } | null; options?: Record<string, unknown> | null;
  archivedAt?: string | null; activeTurn?: { turnId?: string } | null; labels?: AgentLabels; background?: boolean;
  updatedAt?: string | null;
};
type RecoveryConnection = { paseo: PaseoApi; close: () => void };
type Deps = {
  /** The vendors that have an account with room now, or null when ZeroSub did not answer. */
  readyVendors?: (hostId: string) => Promise<ReadonlySet<string> | null>;
  wait?: (ms: number, signal: AbortSignal) => Promise<void>;
  now?: () => number;
  /** Reads the active fleet fresh, at limit time. */
  readFleet?: () => Promise<ActiveFleetPolicy>;
  /** Opens the local Paseo client once at start to find chats whose wait outlived a plugin reload. */
  openRecovery?: () => Promise<RecoveryConnection | null>;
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

const clockTime = (ms: number) => {
  const date = new Date(ms);
  return `${String(date.getHours()).padStart(2, "0")}:${String(date.getMinutes()).padStart(2, "0")}`;
};
const currentMode = (agent: Pick<Agent, "currentModeId" | "runtimeInfo">) => agent.currentModeId ?? agent.runtimeInfo?.modeId ?? null;
const untouched = (agent: Pick<Agent, "labels">) => !!agent.labels?.fleet?.trim() || hasKontorLabels(agent.labels);

type Row = { id: string; timestamp: number };
/** The ZeroSub row this chat stopped on, while it is ZeroSub's latest, only other plugins' notes follow it and Kontor has not answered it yet. */
function openRow(entries: readonly Entry[], provider: string, at: number, maxAge = ROW_MAX_AGE_MS): Row | "none" | "unknown" {
  const index = entries.findLastIndex(({ item }) => item.type === "plugin" && item.pluginId === "zerosub" && item.kind === "zerosub-switch");
  const item = entries[index]?.item;
  if (!item || (item.data as { reason?: unknown } | undefined)?.reason !== "exhausted") return "none";
  // A later row, a person's message, or Kontor's own final note means the row is answered or no longer the last word.
  if (entries.slice(index + 1).some(({ item: later }) =>
    later.type !== "plugin" || later.kind === limitNoteKind || later.kind === limitAnswerKind)) return "none";
  const timestamp = Date.parse(entries[index]!.timestamp);
  if (!(at - timestamp <= maxAge)) return "none";
  const row = stayedRow.safeParse(item);
  if (row.success && row.data.data.family === provider) return { id: row.data.id, timestamp };
  // A copy that carried the work on is ZeroSub's own answer, not a gap to report.
  return (item.data as { continuedIn?: unknown } | undefined)?.continuedIn ? "none" : "unknown";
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

function backHandoff(agentId: string, to: string): string {
  return [
    `Kontor returned this chat to ${to}, because ${to} has room again.`,
    "It is still the same chat, with the same ID, title, files and workers.",
    `You received only the latest part of the history. Run \`paseo logs ${agentId}\` to read all of it.`,
    "Commands that ran in the background may have stopped with the move. Check them before you rely on them.",
    "Pick up exactly where the work stopped, unless the latest instruction says to stop, pause or wait. Do not redo finished work.",
  ].join(" ");
}

type RoleResolution = { ok: true; steps: string[][] } | { ok: false; message: string };
function resolveRole(agent: Pick<Agent, "labels" | "title">, fleet: ActiveFleetPolicy): RoleResolution {
  const label = agent.labels?.role?.trim();
  const title = typeof agent.title === "string" ? agent.title : "";
  const prefix = /^\s*([A-Z][A-Z0-9_-]*)\s*•/u.exec(title);
  const code = (label || prefix?.[1] || "LSA").toUpperCase();
  if (code !== "LSA" && code !== "TPM") return { ok: false, message: `Kontor left this chat here, because the fleet has no steps for role ${code}.` };
  const slot = code.toLowerCase();
  const refs = Object.keys(fleet.bindings).filter((ref) => /^leadership\/[^/]+\/[^/]+$/.test(ref) && ref.split("/")[2] === slot);
  if (refs.length !== 1) return { ok: false, message: `Kontor left this chat here, because the fleet has no steps for role ${code}.` };
  const chain = fleet.bindings[refs[0]!];
  const steps = chain ? fleet.chains[chain] : undefined;
  if (!steps?.length) return { ok: false, message: `Kontor left this chat here, because the fleet has no steps for role ${code}.` };
  return { ok: true, steps };
}

type Target = { provider: string; model: string; alias: string; effort: string | null; mode: string; label: string };
type WalkInput = {
  entries: readonly Entry[]; at: number; fleet: ActiveFleetPolicy; steps: readonly string[][];
  settings: LimitSwitchSettings; providers: readonly CreateProvider[]; ready: ReadonlySet<string> | null;
  provider: string; ceiling: number; allowBackProvider?: string; ignoreLeft?: boolean; ignoreRoom?: boolean;
  required?: { provider: string; alias?: string; model?: string };
};
function recentlyLeft(entries: readonly Entry[], at: number): Set<string> {
  return new Set(entries.filter(({ item, timestamp }) =>
    item.type === "provider_switch" && typeof item.fromProvider === "string" && at - Date.parse(timestamp) < RETURN_AFTER_MS)
    .map(({ item }) => item.fromProvider as string));
}
function walkTargets(input: WalkInput): { target: Target | null; skipped: string[] } {
  const skipped: string[] = [];
  const left = input.ignoreLeft ? new Set<string>() : recentlyLeft(input.entries, input.at);
  for (const names of input.steps) {
    for (const name of names) {
      const { alias, effort } = parseStep(name);
      const model = input.fleet.models.find((entry) => entry.alias === alias);
      if (!model) { skipped.push(`${alias}: the model is not in the fleet`); continue; }
      const provider = model.provider;
      if (!provider) { skipped.push(`${alias}: its provider is unknown`); continue; }
      const hostProvider = input.providers.find((entry) => entry.id === provider);
      const label = providerLabel(provider, hostProvider?.label);
      if (input.required && (provider !== input.required.provider
        || (input.required.alias !== undefined && alias !== input.required.alias)
        || (input.required.model !== undefined && model.id !== input.required.model))) continue;
      if (model.free) { skipped.push(`${label}: free models are skipped`); continue; }
      if (!model.usable) { skipped.push(`${label}: the model is unavailable`); continue; }
      if (provider === input.provider) continue;
      const mode = input.settings.modes[provider];
      if (!mode) { skipped.push(`${label}: its permission mode is not chosen`); continue; }
      if (left.has(provider) && provider !== input.allowBackProvider) { skipped.push(`${label}: this chat left it in the last 30 minutes`); continue; }
      if (!hostProvider) { skipped.push(`${provider}: it is not on this host`); continue; }
      if (!hostProvider.available) { skipped.push(`${label}: it is not available`); continue; }
      if (!input.ignoreRoom && provider in VENDORS) {
        if (!input.ready) { skipped.push(`${label}: ZeroSub did not say whether it has room`); continue; }
        if (!input.ready.has(provider)) { skipped.push(`${label}: all its accounts are used up`); continue; }
      }
      const level = permissionLevel(hostProvider, mode);
      if (level < 0 || level > input.ceiling) { skipped.push(`${label}: its permission mode in Settings is not known to be as strict as this chat's`); continue; }
      const problem = createChoiceProblem([hostProvider], { provider, model: model.id, effort, modeId: mode });
      if (problem) { skipped.push(`${label}: ${problem.replace(/\.$/, "")}`); continue; }
      return { target: { provider, model: model.id, alias: model.alias, effort, mode, label }, skipped };
    }
  }
  return { target: null, skipped };
}

function sourceProblem(agent: Pick<Agent, "provider" | "currentModeId" | "runtimeInfo" | "options">, requireUnattended: boolean): string | null {
  const modeId = currentMode(agent);
  if (requireUnattended && !UNATTENDED[agent.provider]?.includes(modeId ?? ""))
    return "Kontor left this chat here, because it asks before it runs commands. You can move it yourself with Take over.";
  if (!agent.options || Object.entries(agent.options).some(restricts))
    return "Kontor left this chat here, because a move would drop its own vendor settings.";
  return null;
}

async function snapshotProviders(paseo: PaseoApi): Promise<CreateProvider[]> {
  // Paseo lists a vendor as loading for a while after it refreshes. One that hangs must not hide the others.
  const vendors = paseo.providers.waitForReady({ timeoutMs: VENDORS_FOR_MS }).catch(() => paseo.providers.snapshot());
  return createProviders(await vendors);
}

function noteMessage(skipped: readonly string[]): string {
  return `Kontor found no vendor to move this chat to.${skipped.length ? ` ${skipped.join("; ")}.` : ""}`;
}

function lastProviderSwitch(entries: readonly Entry[]): { index: number; fromProvider: string; toProvider: string } | null {
  for (let index = entries.length - 1; index >= 0; index -= 1) {
    const item = entries[index]!.item;
    if (item.type === "provider_switch" && typeof item.fromProvider === "string" && typeof item.toProvider === "string")
      return { index, fromProvider: item.fromProvider, toProvider: item.toProvider };
  }
  return null;
}
function isKontorLimitMove(entries: readonly Entry[], index: number): boolean {
  const firstUser = entries.slice(index + 1).find(({ item }) => item.type === "user_message");
  return typeof firstUser?.item.text === "string" && firstUser.item.text.startsWith("Kontor moved this chat from ");
}
function findOwnItem(entries: readonly Entry[], kind: string, id: string): { index: number; data: unknown } | null {
  for (let index = entries.length - 1; index >= 0; index -= 1) {
    const item = entries[index]!.item;
    if (item.type === "plugin" && item.kind === kind && (item.data as { id?: unknown } | undefined)?.id === id) return { index, data: item.data };
  }
  return null;
}
function hasAnswerAfter(entries: readonly Entry[], index: number, id: string): boolean {
  return entries.slice(index + 1).some(({ item }) => item.type === "plugin" && item.kind === limitAnswerKind
    && (item.data as { id?: unknown; action?: unknown } | undefined)?.id === id
    && (item.data as { action?: unknown }).action === "stay");
}

function askState(entries: readonly Entry[], ask: z.infer<typeof limitAsk>): LimitChoiceResult {
  const found = findOwnItem(entries, limitAskKind, ask.id);
  if (!found) return { state: "continued", message: "This offer is no longer in the chat." };
  if (hasAnswerAfter(entries, found.index, ask.id)) return { state: "stayed", message: `Stayed on ${ask.fromLabel}.` };
  const later = entries.slice(found.index + 1);
  const switched = later.find(({ item }) => item.type === "provider_switch");
  if (switched) {
    const item = switched.item as { fromProvider?: unknown; toProvider?: unknown };
    return item.fromProvider === ask.fromProvider && item.toProvider === ask.toProvider
      ? { state: "moved", message: `Continued on ${ask.alias}.` }
      : { state: "continued", message: "The chat moved on." };
  }
  if (later.some(({ item }) => item.type !== "plugin"
    || (item.pluginId === "zerosub" && item.kind === "zerosub-switch") || item.kind === limitNoteKind))
    return { state: "continued", message: "The chat went on. Kontor did not move it." };
  return { state: "open", message: null };
}

function backState(entries: readonly Entry[], back: z.infer<typeof limitBack>): LimitChoiceResult {
  const found = findOwnItem(entries, limitBackKind, back.id);
  if (!found) return { state: "continued", message: "This offer is no longer in the chat." };
  if (hasAnswerAfter(entries, found.index, back.id)) return { state: "stayed", message: "Stayed here." };
  const later = entries.slice(found.index + 1);
  const switched = later.find(({ item }) => item.type === "provider_switch");
  if (switched) return (switched.item as { toProvider?: unknown }).toProvider === back.provider
    ? { state: "moved", message: `Moved back to ${back.label}.` } : { state: "continued", message: "The chat moved on." };
  if (later.some(({ item }) => item.type !== "plugin"
    || (item.pluginId === "zerosub" && item.kind === "zerosub-switch") || item.kind === limitNoteKind))
    return { state: "continued", message: "The chat went on." };
  return { state: "open", message: null };
}

/** The local Paseo API adapter built on the host's lean client, used only for recovery at plugin start. */
function createLocalPaseo(client: NonNullable<ReturnType<typeof openLocal>>, serverId: string): PaseoApi {
  const paseo = {
    hosts: { list: async () => ({ self: { serverId }, hosts: [] }) },
    providers: {
      snapshot: async () => client.getProvidersSnapshot(),
      waitForReady: async (options?: { timeoutMs?: number }) => {
        const deadline = Date.now() + (options?.timeoutMs ?? 60_000);
        for (;;) {
          const snapshot = await client.getProvidersSnapshot();
          if (!snapshot.entries.some((entry) => entry.status === "loading") || Date.now() >= deadline) return snapshot;
          await new Promise((resolve) => setTimeout(resolve, 500));
        }
      },
    },
    agents: {
      list: async (options?: Record<string, unknown>) => client.fetchAgents(options as never),
      ref: (agentId: string) => ({
        refresh: async () => client.fetchAgent({ agentId }),
        timeline: {
          refetch: async (options: Record<string, unknown>) => client.fetchAgentTimeline(agentId, options as never),
          append: async (item: Record<string, unknown>) => {
            await client.appendAgentTimelineItem(agentId, item as never);
            return { seq: 0, epoch: "" };
          },
        },
      }),
    },
  };
  return paseo as unknown as PaseoApi;
}

/** Opens this host's own Paseo once for the start-up wait recovery. No connection is made from a unit test's default deps. */
export async function openLocalRecovery(): Promise<RecoveryConnection | null> {
  try {
    const client = openLocal({ clientId: "kontor-limit-switch" });
    if (!client) return null;
    try {
      await bounded(10_000, () => client.connect());
    } catch {
      await client.close().catch(() => {});
      return null;
    }
    const serverId = client.getLastServerInfoMessage()?.serverId?.trim();
    if (!serverId) {
      await client.close().catch(() => {});
      return null;
    }
    let closed = false;
    return {
      paseo: createLocalPaseo(client, serverId),
      close: () => { if (closed) return; closed = true; void client.close().catch(() => {}); },
    };
  } catch { return null; }
}

/**
 * Moves a chat to the next vendor in place when ZeroSub reports that every account of its vendor is used up. ZeroSub
 * keeps switching accounts within one vendor; this only answers its final row, once, with Paseo's own provider switch.
 * The order comes from the chat role's chain in the active fleet, filtered by the saved permission mode of each target.
 * It never opens a chat. A chat with a `fleet` label belongs to Kontor's worker continuation and one with a `kontor.*`
 * label to kontord; both are left alone.
 */
export function contributeLimitSwitch(server: PluginServerContext, switchSession: SwitchSession, deps: Deps = {}): () => void {
  const {
    readyVendors = zerosubReady, wait = pause, now = Date.now,
    readFleet = async () => { throw new Error("No fleet reader configured."); },
    openRecovery = openLocalRecovery,
  } = deps;
  const settings = server.registerSettings(limitSwitchSettings);
  const stopping = new AbortController();
  /** The chats being followed, each with the turn end that came meanwhile. */
  const following = new Map<string, (() => Promise<void>) | null>();
  const acting = new Set<string>();
  let recovery: RecoveryConnection | null = null;

  const tail = async (paseo: PaseoApi, agentId: string) => (await paseo.agents.ref(agentId).timeline
    .refetch({ direction: "tail", projection: "canonical", limit: 100 })).entries as unknown as readonly Entry[];

  async function readSettings(): Promise<LimitSwitchSettings | null> {
    const state = await settings.read();
    if (state.status !== "ready") return null;
    const parsed = limitSwitchSettingsSchema.safeParse(state.values);
    return parsed.success ? parsed.data : null;
  }

  async function append(paseo: PaseoApi, agentId: string, kind: string, data: JsonValue, id = randomUUID()): Promise<void> {
    await paseo.agents.ref(agentId).timeline.append({ type: "plugin", id, kind, version: 1, data });
  }
  async function note(paseo: PaseoApi, agentId: string, message: string): Promise<void> {
    await append(paseo, agentId, limitNoteKind, { message: message.slice(0, 1000) });
  }

  /** The chat may have stopped at a limit, so ZeroSub's row is worth waiting for. */
  function mayBeLimited(entries: readonly Entry[], turnId: string | null, failed: boolean): boolean {
    return failed || entries.some(({ item, turnId: turn }) => turn === turnId && typeof item.text === "string"
      && item.type !== "user_message" && item.text.length <= LIMIT_TEXT_MAX && LIMIT_WORDS.test(item.text));
  }

  async function trySwitch(paseo: PaseoApi, agent: Agent, target: Target, text: string,
    recheck: () => Promise<string | null>) {
    return await switchSession({
      agentId: agent.id, expectedProvider: agent.provider, expectedModel: agent.model ?? null, expectedWorkspaceId: agent.workspaceId ?? null,
      provider: target.provider, model: target.model, thinkingOptionId: target.effort, modeId: target.mode, text,
    }, paseo, { allowBackground: true, recheck });
  }

  async function moveAtLimit(paseo: PaseoApi, agent: Agent, row: Row, current: LimitSwitchSettings): Promise<string | null> {
    const guarded = sourceProblem(agent, true);
    if (guarded) return guarded;
    let fleet: ActiveFleetPolicy;
    try { fleet = await readFleet(); }
    catch { return "Kontor left this chat here, because the fleet could not be read."; }
    const role = resolveRole(agent, fleet);
    if (!role.ok) return role.message;
    const self = (await paseo.hosts.list()).self.serverId ?? "";
    const providersPromise = snapshotProviders(paseo);
    const [entries, providers, ready] = await Promise.all([tail(paseo, agent.id), providersPromise, readyVendors(self)]);
    const modeId = currentMode(agent);
    const ceiling = permissionLevel(providers.find((entry) => entry.id === agent.provider), modeId);
    const { target, skipped } = walkTargets({
      entries, at: now(), fleet, steps: role.steps, settings: current, providers, ready,
      provider: agent.provider, ceiling,
    });
    if (!target) return noteMessage(skipped);
    const fromLabel = providerLabel(agent.provider, providers.find((entry) => entry.id === agent.provider)?.label);
    const outcome = await trySwitch(paseo, agent, target, handoff(agent.id, fromLabel, target.label), async () => {
      const latest = openRow(await tail(paseo, agent.id), agent.provider, now(), limitRecoverMaxAgeMs);
      return typeof latest === "object" && latest.id === row.id ? null : "The chat changed.";
    });
    if (outcome.state === "switched") return null;
    if (outcome.state === "queued") return `Messages are waiting in this chat's queue. It moves to ${target.label} after them.`;
    // The chat went on without this row: it moved after all, or a person took it over. Paseo shows both.
    const after = openRow(await tail(paseo, agent.id), agent.provider, now(), limitRecoverMaxAgeMs);
    if (typeof after !== "object" || after.id !== row.id) return null;
    // One attempt only: a second vendor after an unclear answer could move the chat twice.
    return `Kontor could not move this chat to ${target.label}. ${outcome.message}`;
  }

  async function askAtLimit(paseo: PaseoApi, agent: Agent, row: Row, current: LimitSwitchSettings): Promise<string | null> {
    const guarded = sourceProblem(agent, false);
    if (guarded) return guarded;
    let fleet: ActiveFleetPolicy;
    try { fleet = await readFleet(); }
    catch { return "Kontor left this chat here, because the fleet could not be read."; }
    const role = resolveRole(agent, fleet);
    if (!role.ok) return role.message;
    const self = (await paseo.hosts.list()).self.serverId ?? "";
    const providersPromise = snapshotProviders(paseo);
    const [entries, providers, ready] = await Promise.all([tail(paseo, agent.id), providersPromise, readyVendors(self)]);
    if (entries.some(({ item }) => item.type === "plugin" && item.kind === limitAskKind
      && (item.data as { rowId?: unknown } | undefined)?.rowId === row.id)) return null;
    const modeId = currentMode(agent);
    const ceiling = permissionLevel(providers.find((entry) => entry.id === agent.provider), modeId);
    const { target, skipped } = walkTargets({
      entries, at: now(), fleet, steps: role.steps, settings: current, providers, ready,
      provider: agent.provider, ceiling,
    });
    if (!target) return noteMessage(skipped);
    const refreshed = (await paseo.agents.ref(agent.id).refresh())?.agent as Agent | undefined;
    if (!refreshed || refreshed.id !== agent.id || refreshed.archivedAt || refreshed.background || refreshed.provider !== agent.provider
      || refreshed.activeTurn || untouched(refreshed)) return null;
    const fresh = await tail(paseo, agent.id);
    const latestRow = openRow(fresh, agent.provider, now());
    if (typeof latestRow !== "object" || latestRow.id !== row.id) return null;
    if (fresh.some(({ item }) => item.type === "plugin" && item.kind === limitAskKind
      && (item.data as { rowId?: unknown } | undefined)?.rowId === row.id)) return null;
    const fromLabel = providerLabel(agent.provider, providers.find((entry) => entry.id === agent.provider)?.label);
    const id = randomUUID();
    const message = `Every ${fromLabel} account is used up. Continue this chat on ${target.alias}?`;
    await append(paseo, agent.id, limitAskKind, {
      id, rowId: row.id, fromProvider: agent.provider, fromLabel,
      toProvider: target.provider, alias: target.alias, model: target.model, effort: target.effort, message,
    }, id);
    return null;
  }

  async function waitAtLimit(paseo: PaseoApi, agent: Agent, row: Row, current: LimitSwitchSettings, entries: readonly Entry[]): Promise<string | null> {
    const guarded = sourceProblem(agent, true);
    if (guarded) return guarded;
    let fleet: ActiveFleetPolicy;
    try { fleet = await readFleet(); }
    catch { return "Kontor left this chat here, because the fleet could not be read."; }
    const role = resolveRole(agent, fleet);
    if (!role.ok) return role.message;
    const providers = await snapshotProviders(paseo);
    const modeId = currentMode(agent);
    const ceiling = permissionLevel(providers.find((entry) => entry.id === agent.provider), modeId);
    const { target, skipped } = walkTargets({
      entries, at: now(), fleet, steps: role.steps, settings: current, providers, ready: null, ignoreRoom: true,
      provider: agent.provider, ceiling,
    });
    if (!target) return noteMessage(skipped);
    const fromLabel = providerLabel(agent.provider, providers.find((entry) => entry.id === agent.provider)?.label);
    const untilMs = row.timestamp + limitWaitMs;
    const until = new Date(untilMs).toISOString();
    const message = `Every ${fromLabel} account is used up. Kontor waits until ${clockTime(untilMs)}, then moves this chat to ${target.label}.`;
    const existing = entries.find(({ item }) => item.type === "plugin" && item.kind === limitWaitKind
      && (item.data as { rowId?: unknown } | undefined)?.rowId === row.id);
    if (!existing) await append(paseo, agent.id, limitWaitKind, { rowId: row.id, provider: agent.provider, until, message }, randomUUID());
    const remaining = untilMs - now();
    if (remaining > 0) await wait(remaining, stopping.signal);
    if (stopping.signal.aborted) return null;
    const refreshed = (await paseo.agents.ref(agent.id).refresh())?.agent as Agent | undefined;
    if (!refreshed || refreshed.id !== agent.id || refreshed.archivedAt || refreshed.background || refreshed.provider !== agent.provider
      || refreshed.activeTurn || untouched(refreshed)) return null;
    const fresh = await tail(paseo, agent.id);
    const still = openRow(fresh, agent.provider, now(), limitRecoverMaxAgeMs);
    if (typeof still !== "object" || still.id !== row.id) return null;
    const self = (await paseo.hosts.list()).self.serverId ?? "";
    const ready = await readyVendors(self);
    if (ready === null || ready.has(agent.provider)) return null;
    const active = (await readSettings()) ?? current;
    if (active.atLimit === "ask") return await askAtLimit(paseo, refreshed, row, active);
    return await moveAtLimit(paseo, refreshed, row, active);
  }

  async function handleRow(paseo: PaseoApi, agent: Agent, row: Row, current: LimitSwitchSettings): Promise<void> {
    let problem: string | null;
    try {
      if (current.atLimit === "ask") problem = await askAtLimit(paseo, agent, row, current);
      else if (current.atLimit === "wait") problem = await waitAtLimit(paseo, agent, row, current, await tail(paseo, agent.id));
      else problem = await moveAtLimit(paseo, agent, row, current);
    } catch {
      problem = "Kontor could not finish this chat's move. Check its model before you continue.";
    }
    if (problem && !stopping.signal.aborted) await note(paseo, agent.id, problem);
  }

  async function follow(paseo: PaseoApi, agentId: string, provider: string, turnId: string | null, failed: boolean): Promise<void> {
    if (!mayBeLimited(await tail(paseo, agentId), turnId, failed)) return;
    for (const until = now() + POLL_FOR_MS; now() < until && !stopping.signal.aborted;) {
      await wait(POLL_MS, stopping.signal);
      const agent = (await paseo.agents.ref(agentId).refresh())?.agent as Agent | undefined;
      if (stopping.signal.aborted || !agent || agent.id !== agentId || agent.archivedAt || agent.background
        || agent.provider !== provider || agent.activeTurn || untouched(agent)) return;
      const entries = await tail(paseo, agentId);
      const row = openRow(entries, provider, now());
      if (row === "none") continue;
      const current = await readSettings();
      if (!current) return;
      if (row === "unknown") {
        if (!stopping.signal.aborted) await note(paseo, agentId, "Kontor does not recognise ZeroSub's answer, so it did not move this chat.");
        return;
      }
      await handleRow(paseo, agent, row, current);
      return;
    }
  }

  async function offerBack(paseo: PaseoApi, agentId: string): Promise<boolean> {
    const entries = await tail(paseo, agentId);
    const agent = (await paseo.agents.ref(agentId).refresh())?.agent as Agent | undefined;
    if (!agent || agent.id !== agentId || agent.archivedAt || agent.background || untouched(agent)) return false;
    const last = lastProviderSwitch(entries);
    if (!last || last.toProvider !== agent.provider || last.fromProvider === agent.provider
      || !(last.fromProvider in VENDORS) || !isKontorLimitMove(entries, last.index)) return false;
    if (entries.slice(last.index + 1).some(({ item }) => item.type === "plugin" && item.kind === limitBackKind)) return false;
    const self = (await paseo.hosts.list()).self.serverId ?? "";
    const ready = await readyVendors(self);
    if (!ready?.has(last.fromProvider)) return false;
    const label = providerLabel(last.fromProvider);
    const id = randomUUID();
    await append(paseo, agentId, limitBackKind, { id, provider: last.fromProvider, label, message: `${label} has room again` }, id);
    return true;
  }

  async function readAsk(paseo: PaseoApi, agentId: string, id: string): Promise<LimitChoiceResult> {
    const entries = await tail(paseo, agentId);
    const found = findOwnItem(entries, limitAskKind, id);
    if (!found) return { state: "continued", message: "This offer is no longer in the chat." };
    const parsed = limitAsk.safeParse(found.data);
    if (!parsed.success) return { state: "continued", message: "This offer is no longer in the chat." };
    return askState(entries, parsed.data);
  }

  async function stayAsk(paseo: PaseoApi, agentId: string, id: string): Promise<LimitChoiceResult> {
    const entries = await tail(paseo, agentId);
    const found = findOwnItem(entries, limitAskKind, id);
    if (!found) return { state: "continued", message: "This offer is no longer in the chat." };
    const parsed = limitAsk.safeParse(found.data);
    if (!parsed.success) return { state: "continued", message: "This offer is no longer in the chat." };
    const state = askState(entries, parsed.data);
    if (state.state !== "open") return state;
    if (!hasAnswerAfter(entries, found.index, id)) await append(paseo, agentId, limitAnswerKind, { id, action: "stay" });
    return { state: "stayed", message: `Stayed on ${parsed.data.fromLabel}.` };
  }

  async function continueAsk(paseo: PaseoApi, agentId: string, id: string): Promise<LimitChoiceResult> {
    const entries = await tail(paseo, agentId);
    const found = findOwnItem(entries, limitAskKind, id);
    if (!found) return { state: "continued", message: "This offer is no longer in the chat." };
    const parsed = limitAsk.safeParse(found.data);
    if (!parsed.success) return { state: "continued", message: "This offer is no longer in the chat." };
    const ask = parsed.data;
    const state = askState(entries, ask);
    if (state.state !== "open") return state;
    const agent = (await paseo.agents.ref(agentId).refresh())?.agent as Agent | undefined;
    if (!agent || agent.id !== agentId || agent.archivedAt || agent.background || agent.provider !== ask.fromProvider
      || agent.activeTurn || untouched(agent)) return { state: "continued", message: "The chat went on. Kontor did not move it." };
    const guarded = sourceProblem(agent, false);
    if (guarded) return { state: "refused", message: guarded };
    const row = openRow(entries, agent.provider, now(), limitRecoverMaxAgeMs);
    if (typeof row !== "object" || row.id !== ask.rowId) return { state: "continued", message: "The chat went on. Kontor did not move it." };
    let fleet: ActiveFleetPolicy;
    try { fleet = await readFleet(); }
    catch { return { state: "refused", message: "Kontor left this chat here, because the fleet could not be read." }; }
    const role = resolveRole(agent, fleet);
    if (!role.ok) return { state: "refused", message: role.message };
    const current = await readSettings();
    if (!current) return { state: "refused", message: "Kontor could not read its settings." };
    const self = (await paseo.hosts.list()).self.serverId ?? "";
    const [providers, ready] = await Promise.all([snapshotProviders(paseo), readyVendors(self)]);
    const modeId = currentMode(agent);
    const ceiling = permissionLevel(providers.find((entry) => entry.id === agent.provider), modeId);
    const { target, skipped } = walkTargets({
      entries, at: now(), fleet, steps: role.steps, settings: current, providers, ready,
      provider: agent.provider, ceiling, required: { provider: ask.toProvider, alias: ask.alias, model: ask.model },
    });
    if (!target) return { state: "refused", message: `Kontor could not move this chat to ${ask.alias}.${skipped.length ? ` ${skipped.join("; ")}.` : " The fleet changed."}` };
    const fromLabel = providerLabel(agent.provider, providers.find((entry) => entry.id === agent.provider)?.label);
    const outcome = await trySwitch(paseo, agent, target, handoff(agent.id, fromLabel, target.label), async () => {
      const fresh = await tail(paseo, agentId);
      const latestRow = openRow(fresh, agent.provider, now(), limitRecoverMaxAgeMs);
      if (typeof latestRow !== "object" || latestRow.id !== ask.rowId) return "The chat changed.";
      return askState(fresh, ask).state === "open" ? null : "The chat changed.";
    });
    if (outcome.state === "switched") return { state: "moved", message: `Continued on ${ask.alias}.` };
    if (outcome.state === "queued") return { state: "continued", message: `Messages are waiting in this chat's queue. It moves to ${target.label} after them.` };
    const after = askState(await tail(paseo, agentId), ask);
    if (after.state !== "open") return after;
    return { state: "refused", message: `Kontor could not move this chat to ${target.label}. ${outcome.message}` };
  }

  async function readBack(paseo: PaseoApi, agentId: string, id: string): Promise<LimitChoiceResult> {
    const entries = await tail(paseo, agentId);
    const found = findOwnItem(entries, limitBackKind, id);
    if (!found) return { state: "continued", message: "This offer is no longer in the chat." };
    const parsed = limitBack.safeParse(found.data);
    if (!parsed.success) return { state: "continued", message: "This offer is no longer in the chat." };
    return backState(entries, parsed.data);
  }

  async function stayBack(paseo: PaseoApi, agentId: string, id: string): Promise<LimitChoiceResult> {
    const entries = await tail(paseo, agentId);
    const found = findOwnItem(entries, limitBackKind, id);
    if (!found) return { state: "continued", message: "This offer is no longer in the chat." };
    const parsed = limitBack.safeParse(found.data);
    if (!parsed.success) return { state: "continued", message: "This offer is no longer in the chat." };
    const state = backState(entries, parsed.data);
    if (state.state !== "open") return state;
    if (!hasAnswerAfter(entries, found.index, id)) await append(paseo, agentId, limitAnswerKind, { id, action: "stay" });
    return { state: "stayed", message: "Stayed here." };
  }

  async function goBack(paseo: PaseoApi, agentId: string, id: string): Promise<LimitChoiceResult> {
    const entries = await tail(paseo, agentId);
    const found = findOwnItem(entries, limitBackKind, id);
    if (!found) return { state: "continued", message: "This offer is no longer in the chat." };
    const parsed = limitBack.safeParse(found.data);
    if (!parsed.success) return { state: "continued", message: "This offer is no longer in the chat." };
    const back = parsed.data;
    const state = backState(entries, back);
    if (state.state !== "open") return state;
    const agent = (await paseo.agents.ref(agentId).refresh())?.agent as Agent | undefined;
    if (!agent || agent.id !== agentId || agent.archivedAt || agent.background || agent.provider === back.provider
      || agent.activeTurn || untouched(agent)) return { state: "continued", message: "The chat moved on." };
    const last = lastProviderSwitch(entries);
    if (!last || last.index >= found.index || last.fromProvider !== back.provider
      || last.toProvider !== agent.provider || !isKontorLimitMove(entries, last.index))
      return { state: "continued", message: "The chat moved on." };
    const guarded = sourceProblem(agent, false);
    if (guarded) return { state: "refused", message: guarded };
    let fleet: ActiveFleetPolicy;
    try { fleet = await readFleet(); }
    catch { return { state: "refused", message: "Kontor left this chat here, because the fleet could not be read." }; }
    const role = resolveRole(agent, fleet);
    if (!role.ok) return { state: "refused", message: role.message };
    const current = await readSettings();
    if (!current) return { state: "refused", message: "Kontor could not read its settings." };
    const self = (await paseo.hosts.list()).self.serverId ?? "";
    const [providers, ready] = await Promise.all([snapshotProviders(paseo), readyVendors(self)]);
    if (!ready?.has(back.provider)) return { state: "refused", message: `${back.label} has no room now.` };
    const modeId = currentMode(agent);
    const ceiling = permissionLevel(providers.find((entry) => entry.id === agent.provider), modeId);
    const { target, skipped } = walkTargets({
      entries, at: now(), fleet, steps: role.steps, settings: current, providers, ready,
      provider: agent.provider, ceiling, allowBackProvider: back.provider, required: { provider: back.provider },
    });
    if (!target) return { state: "refused", message: `Kontor could not move this chat back to ${back.label}.${skipped.length ? ` ${skipped.join("; ")}.` : ""}` };
    const outcome = await trySwitch(paseo, agent, target, backHandoff(agent.id, back.label), async () => {
      const fresh = await tail(paseo, agentId);
      if (backState(fresh, back).state !== "open") return "The chat changed.";
      const latest = lastProviderSwitch(fresh);
      return latest && latest.index === last.index && latest.fromProvider === back.provider && latest.toProvider === agent.provider
        ? null : "The chat changed.";
    });
    if (outcome.state === "switched") return { state: "moved", message: `Moved back to ${back.label}.` };
    if (outcome.state === "queued") return { state: "continued", message: `Messages are waiting in this chat's queue. It moves back to ${back.label} after them.` };
    const after = backState(await tail(paseo, agentId), back);
    if (after.state !== "open") return after;
    return { state: "refused", message: `Kontor could not move this chat back to ${back.label}. ${outcome.message}` };
  }

  server.handle(limitAskChoice, async ({ agentId, id, action }, { paseo }) => {
    if (stopping.signal.aborted) return { state: "refused" as const, message: "Kontor is stopping, so nothing was moved." };
    if (action === "read") return await readAsk(paseo, agentId, id);
    if (acting.has(agentId)) return { state: "refused" as const, message: "A move for this chat is already starting." };
    acting.add(agentId);
    try { return action === "stay" ? await stayAsk(paseo, agentId, id) : await continueAsk(paseo, agentId, id); }
    finally { acting.delete(agentId); }
  });
  server.handle(limitBackChoice, async ({ agentId, id, action }, { paseo }) => {
    if (stopping.signal.aborted) return { state: "refused" as const, message: "Kontor is stopping, so nothing was moved." };
    if (action === "read") return await readBack(paseo, agentId, id);
    if (acting.has(agentId)) return { state: "refused" as const, message: "A move for this chat is already starting." };
    acting.add(agentId);
    try { return action === "stay" ? await stayBack(paseo, agentId, id) : await goBack(paseo, agentId, id); }
    finally { acting.delete(agentId); }
  });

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

  // A reload loses the in-memory wait. Look once at recently stopped chats, never at every chat on the host.
  async function recoverWaiting(): Promise<void> {
    if (stopping.signal.aborted) return;
    const current = await readSettings();
    if (!current || current.atLimit !== "wait") return;
    let connection: RecoveryConnection | null = null;
    try { connection = await openRecovery(); } catch { return; }
    if (!connection) return;
    if (stopping.signal.aborted) { connection.close(); return; }
    recovery = connection;
    let tasks = 0;
    const closeIfIdle = () => {
      if (tasks !== 0) return;
      connection?.close();
      if (recovery === connection) recovery = null;
    };
    try {
      const page = await connection.paseo.agents.list({
        filter: { statuses: ["idle", "error"], includeArchived: false },
        sort: [{ key: "updated_at", direction: "desc" }],
        page: { limit: RECOVERY_CHATS },
      });
      if (stopping.signal.aborted) return;
      for (const entry of page.entries.slice(0, RECOVERY_CHATS)) {
        const agent = (entry as { agent?: Agent }).agent;
        if (!agent || agent.background || agent.archivedAt || agent.activeTurn || untouched(agent)
          || !(agent.provider in VENDORS)) continue;
        const updated = agent.updatedAt ? Date.parse(agent.updatedAt) : Number.NaN;
        if (!Number.isFinite(updated) || now() - updated > limitRecoverMaxAgeMs) continue;
        let entries: readonly Entry[];
        try { entries = await tail(connection.paseo, agent.id); } catch { continue; }
        if (stopping.signal.aborted) return;
        const row = openRow(entries, agent.provider, now(), limitRecoverMaxAgeMs);
        if (typeof row !== "object") continue;
        const paseo = connection.paseo;
        tasks += 1;
        start(agent.id, async () => {
          try {
            const currentSettings = await readSettings();
            if (!currentSettings || currentSettings.atLimit !== "wait") return;
            const problem = await waitAtLimit(paseo, agent, row, currentSettings, entries);
            if (problem && !stopping.signal.aborted) await note(paseo, agent.id, problem);
          } catch {
            // A recovered chat that cannot be read stays as it is.
          } finally {
            tasks -= 1;
            closeIfIdle();
          }
        });
      }
    } catch {
      // Recovery is best effort; a chat that cannot be listed stays where it is.
    } finally {
      if (tasks === 0) closeIfIdle();
    }
  }

  const stopHook = server.addHook("agent.turn.after", async ({ agent, outcome, turnId }, { paseo }) => {
    if (stopping.signal.aborted || agent.background || outcome.kind === "canceled") return;
    // Not awaited: the wait for ZeroSub's row outlives this hook.
    start(agent.id, async () => {
      if (await offerBack(paseo, agent.id)) return;
      if (agent.provider in VENDORS) await follow(paseo, agent.id, agent.provider, turnId, outcome.kind === "failed");
    });
  });
  void recoverWaiting();
  return () => {
    stopHook();
    stopping.abort();
    recovery?.close();
    recovery = null;
  };
}

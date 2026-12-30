import { randomUUID } from "node:crypto";
import { createPaseoApi, type PaseoAgent, type PaseoApi } from "@getpaseo/client";
import type { JsonValue } from "@getpaseo/protocol/agent-types";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { z } from "zod";
import {
  limitAnswerKind, limitAsk, limitAskChoice, limitAskKind, limitBack, limitBackChoice, limitBackKind, limitNoteKind,
  limitRecoverMaxAgeMs, limitRecoveryWrite, limitSwitchSettings, limitSwitchSettingsSchema, limitWaitKind, limitWaitMs,
  permissionLevel, providerLabel, VENDORS, type LimitAskData, type LimitBackData, type LimitChoiceResult,
  type LimitRecoveryWriteInput, type LimitSwitchSettings,
} from "../shared/limit-switch";
import { parseStep } from "../shared/fleet";
import { createChoiceProblem, createProviders, type CreateProvider } from "../shared/session-create";
import { bounded, connected, openLocal } from "./capacity-host";
import { hasRouteOwner } from "./labels";
import type { SwitchSession } from "./session-switch";
import type { ActiveFleetPolicy } from "./fleet";
import { zerosubAccountReady, zerosubState } from "./zerosub";

const LIMIT_WORDS = /(?:hit|reached) your|usage[ _]limit|out of (?:[\w-]+ )?(?:usage|credits)|(?:usage|extra) (?:credits|usage|allocation)|spend(?:ing)? (?:limit|cap)|include usage/i;
const LIMIT_TEXT_MAX = 1_000, POLL_MS = 5_000, POLL_FOR_MS = 5 * 60_000, VENDORS_FOR_MS = 45_000;
const ROW_MAX_AGE_MS = 10 * 60_000, RETURN_AFTER_MS = 30 * 60_000, RECOVERY_CHATS = 20, LIMIT_MOVE_KEY = "kontor.limit-move";
const KONTOR_PLUGIN_ID = "kontor";
const UNATTENDED: Readonly<Record<string, readonly string[]>> = { claude: ["auto", "bypassPermissions"], codex: ["auto-review", "full-access"] };
const restricts = ([key, value]: [string, unknown]) => key !== "fast_mode" && key !== "service_tier" && !(key === "plan_mode" && value === false);
const RESUME = " Pick up exactly where the work stopped, unless the latest instruction says to stop, pause or wait."
  + " Do not redo finished work.";
const WORKING_BACK = "This chat is working. Press again when it is idle.";
const MOVE_FAILED = "Kontor could not finish this chat's move. Check its model before you continue.";
const result = (state: LimitChoiceResult["state"], message: string | null): LimitChoiceResult => ({ state, message });
const NO_OFFER = result("continued", "This offer is no longer in the chat."), MOVED_ON = result("continued", "The chat moved on.");
const WENT_ON = result("continued", "The chat went on. Kontor did not move it.");
const REFUSED_SETTINGS = result("refused", "Kontor could not read its settings.");
const couldNotMove = (where: string, why: string) => `Kontor could not move this chat ${where}. ${why}`;
const queued = (where: string) => `Messages are waiting in this chat's queue. It moves ${where} after them.`;
const list = (skipped: readonly string[], fallback = "") => skipped.length ? ` ${skipped.join("; ")}.` : fallback;
const left = (why: string) => `Kontor left this chat here, ${why}.`;
const waitNote = (label: string, at: string, next: string) =>
  `Every ${label} account is used up. At ${at} this chat goes on with ${label} if it has room again, otherwise with ${next}.`;
const unseenRoom = (label: string) => `Kontor could not see whether ${label} has room, so it left the chat here.`;

const stayedRow = z.object({
  type: z.literal("plugin"), pluginId: z.literal("zerosub"), id: z.string().min(1), kind: z.literal("zerosub-switch"), version: z.literal(1),
  data: z.object({
    family: z.string(), from: z.string(), to: z.string(), at: z.iso.datetime(), reason: z.literal("exhausted"),
    outcome: z.literal("stayed"), continued: z.literal(false), continuedIn: z.null(), toFamily: z.null(), toProvider: z.null(),
    delivery: z.undefined().optional(), allowLimited: z.undefined().optional(), sameConversation: z.undefined().optional(),
    detail: z.string().regex(/^Or continue on (?:ChatGPT|Claude) in a new agent from the account button\.$/).nullable(),
  }).refine((row) => row.from === row.to),
});

type Entry = { item: { type: string; [key: string]: unknown }; turnId?: string; timestamp: string };
type Agent = PaseoAgent; type MoveKey = { from: string; to: string };
type RecoveryConnection = { paseo: PaseoApi; invoke: (method: string, input: unknown) => Promise<unknown>; close: () => void };
type Deps = {
  readyVendors?: (hostId: string) => Promise<ReadonlySet<string> | null>; wait?: (ms: number, signal: AbortSignal) => Promise<void>;
  now?: () => number; readFleet?: () => Promise<ActiveFleetPolicy>; openRecovery?: () => Promise<RecoveryConnection | null>;
};
type Row = { id: string; timestamp: number };
type Target = { provider: string; model: string; alias: string; effort: string | null; mode: string; label: string };
type WalkInput = {
  agent: Agent; entries: readonly Entry[]; fleet: ActiveFleetPolicy; steps: readonly string[][];
  providers: readonly CreateProvider[]; ready: ReadonlySet<string> | null; ceiling: number; fromLabel: string;
  settings: LimitSwitchSettings; at: number; allowBackProvider?: string; ignoreRoom?: boolean;
  required?: { provider: string; alias?: string; model?: string };
};
type Facts = Omit<WalkInput, "settings" | "at" | "allowBackProvider" | "ignoreRoom" | "required">;
type Offer = { kind: "ask"; data: LimitAskData } | { kind: "back"; data: LimitBackData };

async function zerosubReady(hostId: string) {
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
const clockTime = (ms: number) => new Date(ms).toTimeString().slice(0, 5);
const currentMode = (agent: Agent) => agent.currentModeId ?? agent.runtimeInfo?.modeId ?? null;
const untouched = (agent: Agent) => hasRouteOwner(agent.labels);
const alive = (agent: Agent | undefined, agentId: string): agent is Agent =>
  !!agent && agent.id === agentId && !agent.archivedAt && !agent.background && !untouched(agent);
const live = (agent: Agent | undefined, agentId: string, provider: string): agent is Agent =>
  alive(agent, agentId) && agent.provider === provider;
const refreshAgent = async (paseo: PaseoApi, agentId: string) => (await paseo.agents.ref(agentId).refresh())?.agent as Agent | undefined;
function moveKey(metadata: Record<string, JsonValue> | null | undefined) {
  const raw = metadata?.[LIMIT_MOVE_KEY] as { from?: unknown; to?: unknown } | undefined;
  return raw && typeof raw === "object" && !Array.isArray(raw) && typeof raw.from === "string" && raw.from
    && typeof raw.to === "string" && raw.to ? { from: raw.from, to: raw.to } : null;
}
async function setMoveKey(paseo: PaseoApi, agentId: string, value: MoveKey | null) { try {
  const ref = paseo.agents.ref(agentId);
  if (typeof ref.setMetadata === "function") await ref.setMetadata({ [LIMIT_MOVE_KEY]: value });
} catch { /* A host without metadata offers no back move; nothing else changes. */ } }
function openRow(entries: readonly Entry[], provider: string, at: number, maxAge = ROW_MAX_AGE_MS): Row | "none" | "unknown" {
  const index = entries.findLastIndex(({ item }) => item.type === "plugin" && item.pluginId === "zerosub" && item.kind === "zerosub-switch");
  const item = entries[index]?.item; if (!item || (item.data as { reason?: unknown } | undefined)?.reason !== "exhausted") return "none";
  if (entries.slice(index + 1).some(({ item: row }) =>
    row.type !== "plugin" || row.kind === limitNoteKind || row.kind === limitAnswerKind)) return "none";
  const timestamp = Date.parse(entries[index]!.timestamp), row = stayedRow.safeParse(item);
  if (!(at - timestamp <= maxAge)) return "none";
  if (row.success && row.data.data.family === provider) return { id: row.data.id, timestamp };
  return (item.data as { continuedIn?: unknown } | undefined)?.continuedIn ? "none" : "unknown";
}
const HANDOFF_TAIL = [
  "It is still the same chat, with the same ID, title, files and workers.",
  "You received only the latest part of the history. Run `paseo logs AGENT` to read all of it.",
  "Commands that ran in the background may have stopped with the move. Check them before you rely on them.",
  RESUME.slice(1),
].join(" ");
const handoff = (agentId: string, from: string, to: string) =>
  `Kontor moved this chat from ${from} to ${to}, because every ${from} account has reached its usage limit.`
  + ` ${HANDOFF_TAIL.replace("AGENT", agentId)}`;
const backHandoff = (agentId: string, to: string) =>
  `Kontor returned this chat to ${to}, because ${to} has room again. ${HANDOFF_TAIL.replace("AGENT", agentId)}`;

function resolveRole(agent: Agent, fleet: ActiveFleetPolicy): string[][] | string {
  const prefix = /^\s*([A-Z][A-Z0-9_-]*)\s*•/u.exec(agent.title ?? "")?.[1];
  const unknown = prefix && !/^[A-Z][A-Z0-9]*-\d+$/i.test(prefix) ? prefix : "";
  const code = (agent.labels?.role?.trim() || unknown || "LSA").toUpperCase();
  if (code !== "LSA" && code !== "TPM") return `Kontor left this chat here. It moves only lead chats (LSA, TPM); this one is ${code}.`;
  const refs = Object.keys(fleet.bindings).filter((ref) =>
    /^leadership\/[^/]+\/[^/]+$/.test(ref) && ref.split("/")[2] === code.toLowerCase());
  const steps = refs.length === 1 ? fleet.chains[fleet.bindings[refs[0]!]!] : undefined;
  return steps?.length ? steps : left(`because the fleet has no steps for role ${code}`);
}
function walkStep(input: WalkInput, name: string, left: ReadonlySet<string>): Target | string | null {
  const { alias, effort } = parseStep(name), model = input.fleet.models.find((entry) => entry.alias === alias);
  if (!model) return `${alias}: the model is not in the fleet`;
  const provider = model.provider, host = input.providers.find((entry) => entry.id === provider);
  const label = providerLabel(provider ?? "", host?.label), required = input.required;
  if (!provider) return `${alias}: its provider is unknown`;
  if (required && (provider !== required.provider || (required.alias !== undefined && alias !== required.alias)
    || (required.model !== undefined && model.id !== required.model))) return null;
  if (model.free) return `${label}: free models are skipped`; if (!model.usable) return `${label}: the model is unavailable`;
  if (provider === input.agent.provider) return null;
  const mode = input.settings.modes[provider]; if (!mode) return `${label}: its permission mode is not chosen`;
  if (left.has(provider) && provider !== input.allowBackProvider) return `${label}: this chat left it in the last 30 minutes`;
  if (!host) return `${provider}: it is not on this host`; if (!host.available) return `${label}: it is not available`;
  if (!input.ignoreRoom && provider in VENDORS) {
    if (!input.ready) return `${label}: ZeroSub did not say whether it has room`;
    if (!input.ready.has(provider)) return `${label}: all its accounts are used up`;
  }
  const level = permissionLevel(host, mode);
  if (level < 0 || level > input.ceiling) return `${label}: its permission mode in Settings is not known to be as strict as this chat's`;
  const problem = createChoiceProblem([host], { provider, model: model.id, effort, modeId: mode });
  if (problem) return `${label}: ${problem.replace(/\.$/, "")}`;
  return { provider, model: model.id, alias: model.alias, effort, mode, label };
}
function walkTargets(input: WalkInput): { target: Target | null; skipped: string[] } {
  const skipped: string[] = [], left = new Set(input.entries.filter(({ item, timestamp }) =>
    item.type === "provider_switch" && typeof item.fromProvider === "string"
    && input.at - Date.parse(timestamp) < RETURN_AFTER_MS).map(({ item }) => item.fromProvider as string));
  for (const names of input.steps) for (const name of names) { const found = walkStep(input, name, left);
    if (found && typeof found !== "string") return { target: found, skipped }; if (typeof found === "string") skipped.push(found);
  }
  return { target: null, skipped };
}
function sourceProblem(agent: Agent, requireUnattended: boolean) {
  if (requireUnattended && !UNATTENDED[agent.provider]?.includes(currentMode(agent) ?? ""))
    return left("because it asks before it runs commands. You can move it yourself with Take over");
  if (!agent.options || Object.entries(agent.options).some(restricts))
    return left("because a move would drop its own vendor settings");
  return null;
}
async function snapshotProviders(paseo: PaseoApi) {
  return createProviders(await paseo.providers.waitForReady({ timeoutMs: VENDORS_FOR_MS }).catch(() => paseo.providers.snapshot()));
}
const noteMessage = (skipped: readonly string[]) => `Kontor found no vendor to move this chat to.${list(skipped)}`;

function findOwnItem(entries: readonly Entry[], kind: string, id: string) {
  const index = entries.findLastIndex(({ item }) => item.type === "plugin" && item.kind === kind
    && (item.data as { id?: unknown } | undefined)?.id === id);
  return index < 0 ? null : { index, data: entries[index]!.item.data };
}
const hasAnswerAfter = (entries: readonly Entry[], index: number, id: string) =>
  entries.slice(index + 1).some(({ item }) => item.type === "plugin" && item.kind === limitAnswerKind
    && (item.data as { id?: unknown; action?: unknown } | undefined)?.id === id
    && (item.data as { action?: unknown }).action === "stay");
const offerKind = (kind: Offer["kind"]) => kind === "ask" ? limitAskKind : limitBackKind;
const stayText = (offer: Offer) => offer.kind === "ask" ? `Stayed on ${offer.data.fromLabel}.` : "Stayed here.";
function offerState(entries: readonly Entry[], offer: Offer) {
  const found = findOwnItem(entries, offerKind(offer.kind), offer.data.id); if (!found) return NO_OFFER;
  if (hasAnswerAfter(entries, found.index, offer.data.id)) return result("stayed", stayText(offer));
  const later = entries.slice(found.index + 1), switched = later.find(({ item }) => item.type === "provider_switch");
  if (switched) {
    const moved = switched.item as { fromProvider?: unknown; toProvider?: unknown };
    if (offer.kind === "back" ? moved.toProvider !== offer.data.provider
      : moved.fromProvider !== offer.data.fromProvider || moved.toProvider !== offer.data.toProvider) return MOVED_ON;
    return result("moved", offer.kind === "back" ? `Moved back to ${offer.data.label}.` : `Continued on ${offer.data.alias}.`);
  }
  const wentOn = offer.kind === "ask" && later.some(({ item }) => item.type !== "plugin"
    || (item.pluginId === "zerosub" && item.kind === "zerosub-switch") || item.kind === limitNoteKind);
  return wentOn ? WENT_ON : result("open", null);
}

export async function openLocalRecovery(): Promise<RecoveryConnection | null> {
  try {
    const client = openLocal({ clientId: "kontor-limit-switch" }); if (!client) return null;
    const paseo = createPaseoApi(client);
    const close = async () => { await paseo.dispose().catch(() => {}); await client.close().catch(() => {}); };
    try { await bounded(10_000, () => client.connect()); } catch { await close(); return null; }
    if (!client.getLastServerInfoMessage()?.serverId?.trim()) { await close(); return null; }
    let closed = false, invoke = (method: string, input: unknown) => client.invokePluginRpc(KONTOR_PLUGIN_ID, method, input);
    return { paseo, invoke, close: () => { if (!closed) { closed = true; void close(); } } };
  } catch { return null; }
}

/**
 * Recovery reads stay on the loopback client, but timeline appends, messages and metadata run on the plugin's own
 * session through limitRecoveryWrite: the daemon rejects plugin timeline appends from a plain local client.
 */
function recoveryPaseo(connection: RecoveryConnection): PaseoApi {
  const local = connection.paseo;
  const write = (input: LimitRecoveryWriteInput) => connection.invoke(limitRecoveryWrite.name, input);
  return {
    ...local,
    agents: {
      ...local.agents,
      ref: (agentId: string) => {
        const handle = local.agents.ref(agentId);
        return {
          ...handle,
          timeline: {
            ...handle.timeline,
            append: async (item) => {
              const op = item.kind === limitWaitKind ? "wait" : item.kind === limitNoteKind ? "note" : item.kind === limitAskKind ? "ask" : null;
              if (!op) throw new Error("Kontor recovery only writes limit-switch timeline items.");
              await write({ op, agentId, itemId: item.id, data: item.data } as LimitRecoveryWriteInput);
              return { seq: 0, epoch: "" };
            },
          },
          send: async (text) => { await write({ op: "send", agentId, text }); },
          setMetadata: async (patch) => {
            if (Object.keys(patch).some((key) => key !== LIMIT_MOVE_KEY)) throw new Error("Kontor recovery only writes the limit move key.");
            await write({ op: "move", agentId, key: (patch[LIMIT_MOVE_KEY] ?? null) as MoveKey | null });
          },
        };
      },
    },
  } as PaseoApi;
}

export function contributeLimitSwitch(server: PluginServerContext, switchSession: SwitchSession, deps: Deps = {}): () => void {
  const { readyVendors = zerosubReady, wait = pause, now = Date.now, openRecovery = openLocalRecovery,
    readFleet = async () => { throw new Error("No fleet reader configured."); } } = deps;
  const settings = server.registerSettings(limitSwitchSettings), stopping = new AbortController();
  const following = new Map<string, (() => Promise<void>) | null>(), acting = new Set<string>();
  const waiting = new Map<string, AbortController>();
  let recovery: RecoveryConnection | null = null;

  const tail = async (paseo: PaseoApi, agentId: string) => (await paseo.agents.ref(agentId).timeline
    .refetch({ direction: "tail", projection: "canonical", limit: 100 })).entries as unknown as readonly Entry[];
  async function readSettings() {
    const state = await settings.read(), parsed = state.status === "ready" && limitSwitchSettingsSchema.safeParse(state.values);
    return parsed && parsed.success ? parsed.data : null;
  }
  const append = (paseo: PaseoApi, agentId: string, kind: string, data: JsonValue, id: string = randomUUID()) =>
    paseo.agents.ref(agentId).timeline.append({ type: "plugin", id, kind, version: 1, data });
  function beginWait(agentId: string) {
    const wake = new AbortController(), onStop = () => wake.abort();
    stopping.signal.addEventListener("abort", onStop, { once: true }); if (stopping.signal.aborted) wake.abort();
    waiting.set(agentId, wake);
    return { signal: wake.signal, end: () => {
      stopping.signal.removeEventListener("abort", onStop); if (waiting.get(agentId) === wake) waiting.delete(agentId);
    } };
  }
  const rowOpen = (entries: readonly Entry[], provider: string, rowId: string, maxAge = limitRecoverMaxAgeMs) => {
    const row = openRow(entries, provider, now(), maxAge); return typeof row === "object" && row.id === rowId; };
  async function checkChat(paseo: PaseoApi, agentId: string, provider: string, rowId?: string, maxAge = ROW_MAX_AGE_MS) {
    const fresh = await refreshAgent(paseo, agentId); if (!live(fresh, agentId, provider) || fresh.activeTurn) return null;
    const entries = await tail(paseo, agentId);
    return rowId !== undefined && !rowOpen(entries, provider, rowId, maxAge) ? null : { agent: fresh, entries };
  }
  const room = async (paseo: PaseoApi) => readyVendors((await paseo.hosts.list()).self.serverId ?? "");

  async function readPlan(paseo: PaseoApi, agent: Agent, requireUnattended: boolean, includeRoom: boolean,
    knownEntries?: readonly Entry[]): Promise<{ ok: true; plan: Facts } | { ok: false; message: string }> {
    const guarded = sourceProblem(agent, requireUnattended); if (guarded) return { ok: false, message: guarded };
    const fleet = await readFleet().catch(() => null);
    if (!fleet) return { ok: false, message: left("because the fleet could not be read") };
    const steps = resolveRole(agent, fleet); if (typeof steps === "string") return { ok: false, message: steps };
    const [entries, providers, ready] = await Promise.all([
      knownEntries ?? tail(paseo, agent.id), snapshotProviders(paseo), includeRoom ? room(paseo) : null]);
    const mine = providers.find((entry) => entry.id === agent.provider);
    return { ok: true, plan: { agent, entries, fleet, steps, providers, ready,
      ceiling: permissionLevel(mine, currentMode(agent)), fromLabel: providerLabel(agent.provider, mine?.label) } };
  }
  const pickTarget = (plan: Facts, current: LimitSwitchSettings,
    options: Partial<Pick<WalkInput, "at" | "allowBackProvider" | "ignoreRoom" | "required">> = {}) =>
    walkTargets({ ...plan, settings: current, at: now(), ...options });
  const mayBeLimited = (entries: readonly Entry[], turnId: string | null, failed: boolean) =>
    failed || entries.some(({ item, turnId: turn }) => turn === turnId && typeof item.text === "string"
      && item.type !== "user_message" && item.text.length <= LIMIT_TEXT_MAX && LIMIT_WORDS.test(item.text));
  const trySwitch = (paseo: PaseoApi, agent: Agent, target: Target, text: string, recheck: () => Promise<string | null>) =>
    switchSession({ agentId: agent.id, expectedProvider: agent.provider, expectedModel: agent.model ?? null,
      expectedWorkspaceId: agent.workspaceId ?? null, provider: target.provider, model: target.model,
      thinkingOptionId: target.effort, modeId: target.mode, text }, paseo, { allowBackground: true, recheck });
  async function runNoted(paseo: PaseoApi, agentId: string, run: () => Promise<string | null>) {
    const problem = await run().catch(() => MOVE_FAILED);
    if (problem && !stopping.signal.aborted) await append(paseo, agentId, limitNoteKind, { message: problem.slice(0, 1000) });
  }

  async function applyLimit(paseo: PaseoApi, plan: Facts, row: Row, current: LimitSwitchSettings, ask: boolean,
    maxAge = limitRecoverMaxAgeMs) {
    const asked = (entries: readonly Entry[]) => entries.some(({ item }) => item.type === "plugin"
      && item.kind === limitAskKind && (item.data as { rowId?: unknown } | undefined)?.rowId === row.id);
    if (ask && asked(plan.entries)) return null;
    const { target, skipped } = pickTarget(plan, current), agent = plan.agent; if (!target) return noteMessage(skipped);
    if (ask) {
      const still = await checkChat(paseo, agent.id, agent.provider, row.id, maxAge);
      if (!still || asked(still.entries)) return null;
      const id = randomUUID();
      await append(paseo, agent.id, limitAskKind, { id, rowId: row.id, fromProvider: agent.provider, fromLabel: plan.fromLabel,
        toProvider: target.provider, alias: target.alias, model: target.model, effort: target.effort,
        message: `Every ${plan.fromLabel} account is used up. Continue this chat on ${target.alias}?` }, id);
      return null;
    }
    const outcome = await trySwitch(paseo, agent, target, handoff(agent.id, plan.fromLabel, target.label), async () => {
      const freshSettings = await readSettings();
      if (!freshSettings || freshSettings.modes[target.provider] !== target.mode) return "The selected fallback changed.";
      return rowOpen(await tail(paseo, agent.id), agent.provider, row.id, maxAge) ? null : "The chat changed.";
    });
    if (outcome.state === "switched") { await setMoveKey(paseo, agent.id, { from: agent.provider, to: target.provider }); return null; }
    if (outcome.state === "queued") return queued(`to ${target.label}`);
    return rowOpen(await tail(paseo, agent.id), agent.provider, row.id, maxAge)
      ? couldNotMove(`to ${target.label}`, outcome.message) : null;
  }

  async function waitAtLimit(paseo: PaseoApi, agent: Agent, row: Row, current: LimitSwitchSettings, entries: readonly Entry[]) {
    const wake = beginWait(agent.id);
    try {
      const first = await readPlan(paseo, agent, true, false, entries); if (!first.ok) return first.message;
      const untilMs = row.timestamp + limitWaitMs, label = first.plan.fromLabel;
      const { target, skipped } = pickTarget(first.plan, current, { at: Math.max(now(), untilMs), ignoreRoom: true });
      if (!target) return noteMessage(skipped); if (wake.signal.aborted) return null;
      if (!entries.some(({ item }) => item.type === "plugin" && item.kind === limitWaitKind
        && (item.data as { rowId?: unknown } | undefined)?.rowId === row.id))
        await append(paseo, agent.id, limitWaitKind, { rowId: row.id, provider: agent.provider, until: new Date(untilMs).toISOString(),
          message: waitNote(label, clockTime(untilMs), target.label) }, randomUUID());
      if (untilMs > now()) await wait(untilMs - now(), wake.signal); if (stopping.signal.aborted || wake.signal.aborted) return null;
      // This wait owns the row: a host sleep or clock jump past the wait must not make it stale.
      const still = await checkChat(paseo, agent.id, agent.provider, row.id, Infinity); if (!still) return null;
      const after = await readPlan(paseo, still.agent, true, true, still.entries); if (!after.ok) return after.message;
      const ready = after.plan.ready; if (!ready) return unseenRoom(after.plan.fromLabel);
      if (ready.has(agent.provider)) {
        const again = await checkChat(paseo, agent.id, agent.provider, row.id, Infinity);
        const guarded = again && sourceProblem(again.agent, true); if (!again || guarded) return guarded;
        await paseo.agents.ref(agent.id).send(`${after.plan.fromLabel} has room again.${RESUME}`); return null;
      }
      const active = (await readSettings()) ?? current;
      return await applyLimit(paseo, after.plan, row, active, active.atLimit === "ask", Infinity);
    } finally { wake.end(); }
  }

  async function follow(paseo: PaseoApi, agentId: string, provider: string, turnId: string | null, failed: boolean) {
    if (!mayBeLimited(await tail(paseo, agentId), turnId, failed)) return false;
    for (const until = now() + POLL_FOR_MS; now() < until && !stopping.signal.aborted;) {
      await wait(POLL_MS, stopping.signal);
      const chat = await checkChat(paseo, agentId, provider); if (stopping.signal.aborted || !chat) return true;
      const row = openRow(chat.entries, provider, now()); if (row === "none") continue;
      const current = await readSettings(); if (!current) return true;

      if (row === "unknown") {
        if (!stopping.signal.aborted) await append(paseo, agentId, limitNoteKind,
          { message: "Kontor does not recognise ZeroSub's answer, so it did not move this chat." });
        return true;
      }
      await runNoted(paseo, agentId, async () => {
        if (current.atLimit === "wait") return await waitAtLimit(paseo, chat.agent, row, current, chat.entries);
        const planned = await readPlan(paseo, chat.agent, current.atLimit !== "ask", true, chat.entries);
        return planned.ok ? await applyLimit(paseo, planned.plan, row, current, current.atLimit === "ask") : planned.message;
      });
      return true;
    }
    return true;
  }

  async function offerBack(paseo: PaseoApi, agentId: string, moved: MoveKey) {
    const agent = await refreshAgent(paseo, agentId), key = agent && moveKey(agent.metadata);
    if (!alive(agent, agentId) || !key || key.from !== moved.from || key.to !== moved.to) return;
    if (agent.provider !== key.to) { await setMoveKey(paseo, agentId, null); return; }
    if (!(await room(paseo))?.has(key.from)) return;
    const entries = await tail(paseo, agentId), last = entries.findLastIndex(({ item }) => item.type === "plugin"
      && item.kind === limitBackKind && (item.data as { provider?: unknown } | undefined)?.provider === key.from);
    const parsed = last >= 0 ? limitBack.safeParse(entries[last]!.item.data) : null;
    if (parsed?.success && offerState(entries, { kind: "back", data: parsed.data }).state === "open") return;
    const label = providerLabel(key.from), id = randomUUID();
    await append(paseo, agentId, limitBackKind, { id, provider: key.from, label, message: `${label} has room again` }, id);
  }

  async function actOffer(paseo: PaseoApi, agentId: string, offer: Offer, entries: readonly Entry[]) {
    const ask = offer.kind === "ask" ? offer.data : null, back = offer.kind === "back" ? offer.data : null;
    let agent: Agent, planEntries = entries;
    if (ask) {
      const still = await checkChat(paseo, agentId, ask.fromProvider, ask.rowId, Infinity); if (!still) return WENT_ON;
      agent = still.agent; planEntries = still.entries;
    } else {
      const fresh = await refreshAgent(paseo, agentId), key = fresh && moveKey(fresh.metadata);
      if (!alive(fresh, agentId) || fresh.provider === back!.provider) return MOVED_ON;
      if (fresh.activeTurn) return result("open", WORKING_BACK);
      if (!key || key.from !== back!.provider || key.to !== fresh.provider) return MOVED_ON;
      agent = fresh;
    }
    const planned = await readPlan(paseo, agent, false, true, planEntries); if (!planned.ok) return result("refused", planned.message);
    const current = await readSettings(); if (!current) return REFUSED_SETTINGS;
    const plan = planned.plan; if (back && !plan.ready?.has(back.provider)) return result("refused", `${back.label} has no room now.`);
    const required = ask ? { provider: ask.toProvider, alias: ask.alias, model: ask.model } : { provider: back!.provider };
    const { target, skipped } = pickTarget(plan, current, ask ? { required } : { allowBackProvider: back!.provider, required });
    const pre = ask ? `to ${ask.alias}` : `back to ${back!.label}`;
    if (!target) return result("refused", couldNotMove(pre, list(skipped, ask ? " The fleet changed." : "")));
    const text = ask ? handoff(agent.id, plan.fromLabel, target.label) : backHandoff(agent.id, back!.label);
    const outcome = await trySwitch(paseo, agent, target, text, async () => {
      const fresh = await tail(paseo, agentId);
      return (!ask || rowOpen(fresh, agent.provider, ask.rowId, Infinity))
        && offerState(fresh, offer).state === "open" ? null : "The chat changed.";
    });
    if (outcome.state === "switched") {
      await setMoveKey(paseo, agentId, ask ? { from: agent.provider, to: target.provider } : null);
      return result("moved", ask ? `Continued on ${ask.alias}.` : `Moved back to ${back!.label}.`);
    }
    const dest = ask ? `to ${target.label}` : `back to ${back!.label}`;
    if (outcome.state === "queued") return result("continued", queued(dest));
    const after = offerState(await tail(paseo, agentId), offer);
    return after.state === "open" ? result("refused", couldNotMove(dest, outcome.message)) : after;
  }

  const handleOffer = async (kind: Offer["kind"], agentId: string, id: string, action: string, paseo: PaseoApi) => {
    if (stopping.signal.aborted) return result("refused", "Kontor is stopping, so nothing was moved."); const move = action !== "read";
    if (move && acting.has(agentId)) return result("refused", "A move for this chat is already starting."); if (move) acting.add(agentId);
    try {
      const entries = await tail(paseo, agentId), found = findOwnItem(entries, offerKind(kind), id); if (!found) return NO_OFFER;
      const parsed = kind === "ask" ? limitAsk.safeParse(found.data) : limitBack.safeParse(found.data);
      if (!parsed.success) return NO_OFFER; const offer = { kind, data: parsed.data } as Offer, state = offerState(entries, offer);
      if (!move || state.state !== "open") return state;
      if (action === "stay") { await append(paseo, agentId, limitAnswerKind, { id, action: "stay" });
        if (kind === "back") await setMoveKey(paseo, agentId, null); return result("stayed", stayText(offer)); }
      return await actOffer(paseo, agentId, offer, entries);
    } finally { if (move) acting.delete(agentId); }
  };
  server.handle(limitRecoveryWrite, async (input, { paseo }) => {
    if (input.op === "wait") await append(paseo, input.agentId, limitWaitKind, input.data, input.itemId);
    else if (input.op === "note") await append(paseo, input.agentId, limitNoteKind, input.data, input.itemId);
    else if (input.op === "ask") await append(paseo, input.agentId, limitAskKind, input.data, input.itemId);
    else if (input.op === "send") await paseo.agents.ref(input.agentId).send(input.text);
    else await setMoveKey(paseo, input.agentId, input.key);
    return { ok: true as const };
  });
  server.handle(limitAskChoice, ({ agentId, id, action }, { paseo }) => handleOffer("ask", agentId, id, action, paseo));
  server.handle(limitBackChoice, ({ agentId, id, action }, { paseo }) => handleOffer("back", agentId, id, action, paseo));

  function start(agentId: string, run: () => Promise<void>): void {
    if (following.has(agentId)) { following.set(agentId, run); return; } following.set(agentId, null);
    void run().catch(() => console.warn("Kontor could not follow a chat that may have reached a usage limit.")).finally(() => {
      const later = following.get(agentId); following.delete(agentId); if (later && !stopping.signal.aborted) start(agentId, later);
    });
  }

  async function recoverWaiting() {
    if (stopping.signal.aborted || (await readSettings())?.atLimit !== "wait") return;
    const connection = await openRecovery().catch(() => null); if (!connection) return;
    if (stopping.signal.aborted) return connection.close(); recovery = connection;
    const reader = connection.paseo, paseo = recoveryPaseo(connection), jobs: Promise<void>[] = [];
    try {
      const page = await reader.agents.list({ filter: { statuses: ["idle", "error"], includeArchived: false },
        sort: [{ key: "updated_at", direction: "desc" }], page: { limit: RECOVERY_CHATS } });
      if (stopping.signal.aborted) return; for (const entry of page.entries.slice(0, RECOVERY_CHATS)) {
        const agent = (entry as { agent?: Agent }).agent;
        if (!alive(agent, agent?.id ?? "") || agent.activeTurn || !(agent.provider in VENDORS)) continue;
        if (!agent.updatedAt || now() - Date.parse(agent.updatedAt) > limitRecoverMaxAgeMs) continue;
        const entries = await tail(reader, agent.id).catch(() => null);
        const row = entries && openRow(entries, agent.provider, now(), limitRecoverMaxAgeMs);
        if (!entries || !row || typeof row !== "object" || stopping.signal.aborted) continue;
        jobs.push(new Promise((done) => start(agent.id, () => runNoted(paseo, agent.id, async () => {
          const active = await readSettings();
          return !active || active.atLimit !== "wait" ? null : await waitAtLimit(paseo, agent, row, active, entries);
        }).finally(done))));
      }
      await Promise.all(jobs);
    } catch { /* Recovery is best effort; a chat that cannot be listed stays where it is. */ }
    finally { if (recovery === connection) recovery = null; connection.close(); }
  }

  const stopHook = server.addHook("agent.turn.after", async ({ agent, outcome, turnId }, { paseo }) => {
    if (stopping.signal.aborted) return; waiting.get(agent.id)?.abort(); if (agent.background || outcome.kind === "canceled") return;
    const moved = moveKey(agent.metadata);
    start(agent.id, async () => {
      const limited = agent.provider in VENDORS && await follow(paseo, agent.id, agent.provider, turnId, outcome.kind === "failed");
      if (!limited && moved) await offerBack(paseo, agent.id, moved);
    });
  });
  void recoverWaiting(); return () => { stopHook(); stopping.abort(); recovery?.close(); recovery = null; };
}

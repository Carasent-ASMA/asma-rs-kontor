import { hasRouteOwner, type AgentLabels } from "./labels";
import type { PaseoApi } from "@getpaseo/client";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import type { KontorPluginConfig } from "./config";
import { primeInBackground, withPublicHostClient, type PublicHostClient } from "./host-connector";
import { loadPublicHostConnector, type LoadPublicNodeConnector } from "./paseo-host";
import { readSwitchCapability, switchProvider, type SwitchOutcome } from "../shared/session-switch";
import type { z } from "zod";

/** The connector methods a native switch needs; each is verified at runtime before use. */
type SwitchClient = PublicHostClient & {
  switchAgentProvider?(agentId: string, options: {
    provider: string; model?: string | null; modeId?: string | null; thinkingOptionId?: string | null;
    providerOptions?: Record<string, unknown>;
    text: string; messageId?: string; activeTurnBehavior?: "queue";
  }): Promise<{ agent?: unknown; deliveryStatus?: "queued" }>;
};

const CLIENT_ID = "kontor-paseo-plugin";
const UNCERTAIN = "Kontor could not confirm the switch; check the session's model before switching again. Nothing was sent twice.";
const STOPPING = "Kontor is stopping, so nothing was switched.";

type Snapshot = {
  labels?: AgentLabels;
  id: string; provider?: string | null; model?: string | null; title?: string | null; workspaceId?: string | null;
  status?: string | null; archivedAt?: unknown; lastError?: unknown;
  activeTurn?: { turnId?: string } | null; pendingPermissions?: unknown;
  currentModeId?: string | null; effectiveThinkingOptionId?: string | null;
  runtimeInfo?: { modeId?: string | null; thinkingOptionId?: string | null } | null;
  backgroundWork?: { count?: number; runningCount?: number } | null;
};

const modeOf = (agent: Snapshot) => agent.currentModeId ?? agent.runtimeInfo?.modeId ?? null;
const effortOf = (agent: Snapshot) => agent.effectiveThinkingOptionId ?? agent.runtimeInfo?.thinkingOptionId ?? null;
const backgroundActive = (agent: Snapshot) => (agent.backgroundWork?.runningCount ?? agent.backgroundWork?.count ?? 0) > 0;

async function selfServerId(paseo: PaseoApi): Promise<string> {
  const self = (await paseo.hosts.list()).self.serverId?.trim();
  if (!self) throw new Error("Kontor could not read this host's identity, so nothing was switched.");
  return self;
}

type Expected = { provider: string; model: string | null; workspaceId: string | null };
type Target = { provider: string; model: string | null; modeId: string | null; thinkingOptionId: string | null };

export type SwitchInput = z.infer<typeof switchProvider.input>;
/** What only Kontor's own automatic move may set; no request can. */
export type SwitchOptions = {
  /** Move although commands still run in the background: they stop with the old vendor's session. */
  allowBackground?: boolean;
  /** Runs on the last fresh read before dispatch; a sentence refuses the switch. */
  recheck?: () => Promise<string | null>;
};
export type SwitchSession = (input: SwitchInput, paseo: PaseoApi, options?: SwitchOptions) => Promise<SwitchOutcome>;

/** Why this exact session cannot switch right now, or null when it may. Re-checked before dispatch and after. */
function blocked(agent: Snapshot, expected: Expected, target: Target, options: SwitchOptions): string | null {
  if (hasRouteOwner(agent.labels)) return "This assignment uses its own model selection and recovery rules.";
  if (agent.archivedAt) return "Archived sessions cannot switch models.";
  if (agent.provider !== expected.provider) return agent.provider
    ? `This session moved to ${agent.provider} while the picker was open. Reopen Take over to review it.`
    : "Paseo could not identify this session's current provider.";
  if (expected.model && agent.model && agent.model !== expected.model)
    return "This session's model changed while the picker was open. Reopen Take over to review it.";
  if (expected.workspaceId && agent.workspaceId !== expected.workspaceId)
    return "This session moved workspace while the picker was open. Reopen Take over to review it.";
  if (agent.activeTurn?.turnId) return "Finish the running turn, then switch models.";
  if (Array.isArray(agent.pendingPermissions) && agent.pendingPermissions.length)
    return "Resolve the pending permission request, then switch models.";
  if (!options.allowBackground && backgroundActive(agent)) return "Finish the session's background work, then switch models.";
  // The host rejects a same-provider direct switch; same-vendor model changes belong to the session's own controls.
  if (agent.provider === target.provider)
    return `This session is already on ${target.provider}; use the session's own model controls for a same-vendor change.`;
  return null;
}

/**
 * The exact target readback a `switched` claim requires: the same Paseo agent with its title and workspace
 * intact, on the destination vendor and requested model, with the requested mode/effort where the host reports
 * them, and no new error or error state — the host may switch vendor yet fail the first message, which is
 * uncertain, never switched. Provider-local persistence IDs are deliberately not compared: a vendor change
 * legitimately creates a new target session behind the same Paseo ID.
 */
function exactTarget(before: Snapshot, after: Snapshot | undefined, target: Target): boolean {
  if (!after || after.id !== before.id || after.archivedAt) return false;
  if (before.workspaceId && after.workspaceId !== before.workspaceId) return false;
  if (before.title && after.title !== before.title) return false;
  if (after.provider !== target.provider) return false;
  if (target.model && after.model !== target.model) return false;
  if (target.modeId && modeOf(after) !== target.modeId) return false;
  if (target.thinkingOptionId && effortOf(after) !== target.thinkingOptionId) return false;
  // Paseo clears the previous provider's error when it starts the new turn.
  if (after.lastError != null && after.lastError !== before.lastError) return false;
  return after.status !== "error";
}

function switchMethod(client: SwitchClient): NonNullable<SwitchClient["switchAgentProvider"]> | string {
  const features = client.getLastServerInfoMessage?.()?.features;
  if (!features || features.providerSwitching !== true)
    return "This host cannot switch models in place. Use Replace session… to start a new session.";
  if (typeof client.switchAgentProvider !== "function")
    return "The public host client does not expose in-place switching.";
  return client.switchAgentProvider;
}

/**
 * Switch one session's vendor/model in place through the public host connector, on its own host. Nothing is
 * archived, replaced or resent: the operator's own message starts the first turn on the new model. The in-flight
 * claim is taken synchronously before the first await (and released in `finally`), a disposed plugin starts
 * nothing, feature readiness and exact identity are rechecked against a fresh read immediately before dispatch,
 * and `switched` is claimed only from positive host acceptance plus exact readback — a queued, thrown, missing
 * or ambiguous outcome is reported honestly, never as switched.
 */
export function contributeSessionSwitch(server: PluginServerContext, config: Pick<KontorPluginConfig, "paseoHost">,
  load: LoadPublicNodeConnector = loadPublicHostConnector): { stop(): void; switchSession: SwitchSession } {
  primeInBackground(load);
  const inFlight = new Set<string>();
  let disposed = false;
  server.handle(readSwitchCapability, async (_input, { paseo }) => {
    if (disposed) return { supported: false as const, reason: STOPPING };
    const result = await withPublicHostClient(config.paseoHost ?? "", CLIENT_ID, await selfServerId(paseo), async (client) => {
      const method = switchMethod(client);
      return typeof method === "string" ? method : null;
    }, load);
    const gap = result.ok ? result.value : result.gap;
    return gap ? { supported: false as const, reason: gap } : { supported: true as const };
  });
  const switchSession: SwitchSession = async (input, paseo, options = {}) => {
    const { agentId } = input;
    const done = (state: SwitchOutcome["state"], message: string, agent?: Snapshot | null): SwitchOutcome =>
      ({ state, message, agentId, provider: agent?.provider ?? null, model: agent?.model ?? null });
    // Claim synchronously, before the very first await: two same-tick starts can never both pass.
    if (disposed) return done("refused", STOPPING);
    if (inFlight.has(agentId)) return done("refused", "A switch for this session is already starting; wait for its result.");
    inFlight.add(agentId);
    try {
      const { expectedProvider, expectedModel, expectedWorkspaceId, provider, model, thinkingOptionId, modeId, providerOptions } = input;
      const text = input.text.trim();
      if (!text) return done("refused", "Write the message to send on the new model first.");
      if (providerOptions && Object.keys(providerOptions).length)
        return done("refused", "The listed model settings cannot be carried by an in-place switch. Remove them, or use Replace session… for a fresh session with those settings.");
      const ref = paseo.agents.ref(agentId);
      const before = (await ref.refresh())?.agent as Snapshot | undefined;
      if (disposed) return done("refused", STOPPING);
      if (!before || before.id !== agentId) return done("refused", "This session is not on Kontor's own host, so it cannot switch here.");
      const expected: Expected = { provider: expectedProvider, model: expectedModel, workspaceId: expectedWorkspaceId };
      const target: Target = { provider, model: model ?? null, modeId: modeId ?? null, thinkingOptionId: thinkingOptionId ?? null };
      const refusal = blocked(before, expected, target, options);
      if (refusal) return done("refused", refusal, before);
      const self = await selfServerId(paseo);
      if (disposed) return done("refused", STOPPING);
      type Work = { kind: "refused"; message: string } | { kind: "queued" } | { kind: "accepted" } | { kind: "unaccepted" };
      const applied = await withPublicHostClient(config.paseoHost ?? "", CLIENT_ID, self, async (client): Promise<Work> => {
        if (disposed) return { kind: "refused", message: STOPPING };
        const changed = await options.recheck?.();
        if (changed) return { kind: "refused", message: changed };
        const latest = (await ref.refresh())?.agent as Snapshot | undefined;
        if (disposed) return { kind: "refused", message: STOPPING };
        if (!latest || latest.id !== agentId) return { kind: "refused", message: "This session is no longer on this host. Nothing was switched." };
        const moved = blocked(latest, expected, target, options);
        if (moved) return { kind: "refused", message: moved };
        if (disposed) return { kind: "refused", message: STOPPING };
        const switchTo = switchMethod(client);
        if (typeof switchTo === "string") return { kind: "refused", message: switchTo };
        const result = await switchTo.call(client, agentId, {
          provider, ...(model ? { model } : {}), ...(modeId ? { modeId } : {}), ...(thinkingOptionId ? { thinkingOptionId } : {}), text,
        });
        if (result.deliveryStatus === "queued") return { kind: "queued" };
        // The SDK throws on a rejected switch; a reply without the host's agent snapshot is not acceptance.
        return result.agent ? { kind: "accepted" } : { kind: "unaccepted" };
      }, load);
      const after = (await ref.refresh())?.agent as Snapshot | undefined;
      if (applied.ok && applied.value.kind === "refused") return done("refused", applied.value.message, after ?? before);
      if (applied.ok && applied.value.kind === "queued")
        return done("queued", "Queued: this session switches after its current turn. Nothing else was sent.", after ?? before);
      if (applied.ok && applied.value.kind === "accepted" && exactTarget(before, after, target))
        return done("switched", `Switched to ${after!.model ?? provider} in this session.`, after);
      if (!applied.ok && !applied.ran) return done("refused", applied.gap, after ?? before);
      // Thrown, unaccepted, identity-flapped or inexact: the switch may have happened — uncertain, never success.
      return done("uncertain", UNCERTAIN, after ?? before);
    } catch {
      return done("uncertain", UNCERTAIN);
    } finally { inFlight.delete(agentId); }
  };
  server.handle(switchProvider, (input, { paseo }) => switchSession(input, paseo));
  return { switchSession, stop: () => { disposed = true; inFlight.clear(); } };
}

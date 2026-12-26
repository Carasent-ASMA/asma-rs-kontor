import { createHash } from "node:crypto";
import { join } from "node:path";
import { isDeepStrictEqual } from "node:util";
import { z } from "zod";
import { SHIPPED_LEAD } from "../shared/lead-default";
import { createChoiceProblem, createProviders, type ChatProfile, type CreateRequest } from "../shared/session-create";
import type { NewLeadDefault } from "../shared/organization";
import { teamsSourceBindings } from "../shared/teams-source-bindings";
import { readConfig } from "./config";
import { chatApproval, chatHoldReason, chatProposal } from "./chat-proposal";
import { boundedRead, sourceCatalog } from "./read-sources";
import { createTeamsSourceAdapter } from "./teams-source-adapter";
import { harnessBase, readProviderCatalog } from "./provider-catalog";
import { BINDING_KEY, configuredAccountCatalogFromFleet, resolveFleetRoute, routeHealthFromProviderSnapshot,
  ROUTE_HEALTH_MAX_AGE_SECONDS, type ResolverRun } from "./session-takeover";
import type { CreateClient } from "./session-create";

const digest = z.string().regex(/^[0-9a-f]{64}$/);
const activation = z.object({ schema_version: z.literal(2), policy_schema_version: z.literal(2),
  policy_hash: digest, core_team_revision_hash: digest });

const roster = z.object({ schema_version: z.literal(1), value: z.object({ seats: z.array(z.object({
  role_slot_id: z.string(), role: z.object({ role_code: z.string() }), ad_hoc_allowed: z.boolean(),
})) }) });

/** Only the configured operator source can associate this project. Read the
 * activated bytes by hash. The local resolver still owns eligibility. `slot`, from
 * the project's session prompts, names which ad hoc LSA seat to read; it never
 * widens eligibility. */
export async function chatFleet(projectId: string, config = readConfig(), sources = sourceCatalog(), slot?: string) {
  const operator = sources.sources.find(entry => entry.id === "operator");
  if (!operator || !teamsSourceBindings(sources.sources).formats.operator ||
    operator.path !== join(config.stateRoot, "fleet.yml") || (operator.projectId && operator.projectId !== projectId))
    throw new Error("No matching operator fleet for this project.");
  const active = activation.parse(JSON.parse(await boundedRead(join(config.stateRoot, "fleet-activation.json"))));
  if (operator.expectedSha256 && operator.expectedSha256 !== active.policy_hash) throw new Error("Fleet pin changed.");
  const source = { ...operator, path: join(config.stateRoot, "fleet-history", active.policy_hash + ".yml"), expectedSha256: active.policy_hash };
  const snapshot = await createTeamsSourceAdapter({ sources: [source], diagnostics: [] }, { operator: "fleet-operator" }).read({ sourceId: "operator" });
  if (snapshot.status !== "ready" || snapshot.data?.kind !== "fleet" || snapshot.data.schemaVersion !== 2) throw new Error("No verified fleet.");
  const bytes = await boundedRead(join(config.stateRoot, "core-team-history", active.core_team_revision_hash + ".json"));
  if (createHash("sha256").update(bytes).digest("hex") !== active.core_team_revision_hash) throw new Error("Roster digest changed.");
  const seats = roster.parse(JSON.parse(bytes)).value.seats.filter(s => s.role.role_code === "LSA" && s.ad_hoc_allowed
    && (slot === undefined || s.role_slot_id === slot));
  if (seats.length !== 1) throw new Error(slot === undefined ? "No unique ad hoc LSA seat." : `The configured seat ${slot} is not an ad hoc LSA seat of the active core team.`);
  const matches = snapshot.data.bindings.filter(b => b.groupKind === "leadership" && b.slotId === seats[0]!.role_slot_id && b.chainResolved && BINDING_KEY.test(b.reference));
  const binding = matches[0];
  if (matches.length !== 1 || !binding || binding.groupId !== active.core_team_revision_hash)
    throw new Error("No unique LSA profile matches the active core team revision.");
  const catalog = configuredAccountCatalogFromFleet(snapshot.data.domains, active.policy_hash);
  if (!catalog) throw new Error("Ambiguous accounts.");
  const profile = { bindingKey: binding.reference, policyHash: active.policy_hash, chain: binding.chainName };
  return { profile, catalog, domains: snapshot.data.domains, associated: operator.projectId === projectId };
}

type RouteResult = { problem: string; profile?: ChatProfile } | {
  model: string; effort: string | null; validUntil: number; notice?: string; profile?: ChatProfile;
};
export type ChatDefaults = () => Promise<NewLeadDefault | null>;

/** Without a saved operator default, a one-tap chat starts on this provider's own catalog default. */
export const LEAD_FALLBACK = SHIPPED_LEAD;

/** A project-bound request names its full proposal. Do not translate permissions or
 * substitute providers on the legacy one-tap path.
 * An unrelated session's refusal is not a health observation for a new chat.
 * `fallback` is the project's configured lead default; a saved operator default still wins. */
export async function chatRoute(client: CreateClient, cwd: string, input: CreateRequest, defaults: ChatDefaults,
  fleet = chatFleet, run?: ResolverRun, fallback: { provider: string; model: string | null } = LEAD_FALLBACK,
  approvalFile?: string): Promise<RouteResult> {
  const saved = await defaults();
  const config = await client.config.get();
  const overrides = config.config.providers;
  const snapshot = await client.providers.snapshot({ cwd });
  const validUntil = Date.parse(snapshot.generatedAt) + ROUTE_HEALTH_MAX_AGE_SECONDS * 1000;
  if (!snapshot.requestId.trim() || !(Date.now() <= validUntil && Date.parse(snapshot.generatedAt) <= Date.now()))
    return { problem: "Provider status is stale or unverified." };
  const catalog = await readProviderCatalog(client, cwd, { snapshot, fresh: false, overrides });
  if (!saved && input.quickChat && !input.quickChat.fleetPin && approvalFile &&
    await chatApproval(input.projectId, approvalFile).catch(() => true))
    return { problem: "Refresh the configured project route before starting this chat." };
  if (input.quickChat?.fleetPin) {
    const changed = { problem: "The project route, permissions or saved default could not be verified." };
    if (saved || input.featureValues || input.quickChat.profile || input.role !== "LSA" || input.start !== "ad-hoc" || !input.autoTopic)
      return changed;
    try {
      const approval = await chatApproval(input.projectId, approvalFile);
      if (!approval) return changed;
      const now = await chatProposal(approval, fleet, createProviders(catalog), overrides, catalog.problemFor, run);
      const { offer, profile } = now;
      if (!isDeepStrictEqual(offer, { provider: input.provider, modeId: input.modeId, model: input.model,
        effort: input.effort, pin: input.quickChat.fleetPin }) || Date.now() >= validUntil) return changed;
      return { model: input.model, effort: input.effort, profile, validUntil: Math.min(now.validUntil, validUntil),
        notice: `Using ${offer.provider}/${offer.model}${offer.effort ? " · " + offer.effort : ""} from ${profile.chain} for this chat only.` };
    } catch (error) { return { problem: chatHoldReason(error) }; }
  }
  const providers = createProviders(catalog).filter(p => p.id === input.provider);
  const provider = providers[0];
  if (providers.length !== 1 || !provider || catalog.problemFor(input.provider) || ["unknown", "loading"].includes(provider.status))
    return { problem: "The default provider or its status is unconfirmed." };
  const mode = provider.modes.filter(m => m.id === input.modeId);
  if (!input.modeId || input.modeId !== provider.defaultMode || mode.length !== 1 || mode[0]!.dangerous)
    return { problem: "Review the operating mode before creating a lead." };
  const model = provider.models.find(m => m.id === input.model);
  if (saved ? saved.provider !== input.provider || saved.model !== input.model || saved.effort !== input.effort ||
    !isDeepStrictEqual(saved.featureValues ?? {}, input.featureValues ?? {})
    : input.provider !== fallback.provider || input.model !== (fallback.model ?? provider.defaultModel) || input.effort !== model?.defaultEffort || input.featureValues)
    return { problem: "The New lead default changed or is unconfirmed." };
  if (provider.available && model) {
    const problem = createChoiceProblem(providers, input);
    if (problem || input.quickChat?.profile || provider.models.filter(m => m.id === model.id).length !== 1)
      return { problem: problem ?? "The default model changed or is ambiguous." };
    return { model: input.model, effort: input.effort, validUntil };
  }
  const why = `${input.provider}/${input.model} is unavailable.`;
  const policy = await fleet(input.projectId).catch(() => null);
  if (!policy) return { problem: why + " No unique configured LSA profile matches this project and active core team revision." };
  const { profile, associated, domains } = policy;
  if (input.quickChat?.profile && !isDeepStrictEqual(profile, input.quickChat.profile)) return { problem: "The selected LSA profile changed." };
  if (!associated && !input.quickChat?.profile)
    return { problem: why + " No LSA profile is linked to this desk. Choose a profile for this chat or pick a model.", profile };
  const account = input.provider;
  if (!domains.some(d => d.provider === harnessBase(account, overrides) && d.accounts.includes(account)))
    return { problem: why + " The configured accounts do not match this provider and account." };
  const health = routeHealthFromProviderSnapshot({ ...snapshot, entries: snapshot.entries.filter(e => e.provider === account) }, input.modeId, policy.catalog);
  health.observations = health.observations.filter(o => o.model !== input.model &&
    !createChoiceProblem(providers, { provider: account, model: o.model, effort: o.effort ?? null, modeId: input.modeId }));
  const route = await resolveFleetRoute(readConfig(), profile.bindingKey, health, run);
  const chosen = route.selected;
  if (route.state !== "selected" || !chosen || !route.validity || route.provenance?.policyHash !== profile.policyHash ||
    route.provenance.chain !== profile.chain || chosen.account !== account)
    return { problem: why + " No verified LSA route is available within this account and permission mode." };
  const observations = health.observations.filter(o => o.account === account && o.model === chosen.model && (o.effort ?? null) === chosen.effort);
  if (observations.length !== 1 || observations[0]!.state !== "available" || Date.parse(route.validity.observedAt) > Date.now() ||
    Date.parse(route.validity.validUntil) < Date.now()) return { problem: why + " Route health is missing, ambiguous or expired." };
  return { model: chosen.model, effort: chosen.effort, profile, validUntil: Math.min(validUntil, Date.parse(route.validity.validUntil)),
    notice: `${why} Using ${account}/${chosen.model}${chosen.effort ? " · " + chosen.effort : ""} from ${profile.chain} for this chat only.` };
}

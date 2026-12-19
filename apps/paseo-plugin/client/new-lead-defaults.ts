import { SHIPPED_LEAD } from "../shared/lead-default";
import type { CreateProvider, FeatureValues } from "../shared/session-create";
import type { NewLeadDefault } from "../shared/organization";

/** The provider whose own catalog default a new lead starts with. */
export const SHIPPED_PROVIDER = SHIPPED_LEAD.provider;

/** A model for one lead: what the picker returns and what Make default saves. */
export type LeadModel = { readonly provider: string; readonly model: string; readonly effort: string | null; readonly featureValues?: FeatureValues };

/** The project's configured lead default from its activated session prompts; null inherits the shipped pack. */
export type PreferredLead = { readonly provider: string; readonly model: string | null } | null | undefined;
/** How the fallback is named: the project's configured default, or the shipped default. */
export const defaultWord = (preferred: PreferredLead) => preferred ? "Project default" : `${SHIPPED_PROVIDER.charAt(0).toUpperCase() + SHIPPED_PROVIDER.slice(1)} default`;

/**
 * The fallback default: the project's configured provider and model when its session prompts name one, else the shipped provider's
 * catalog default; the model at its default effort. Null when that provider is not available or flags no such model.
 */
export function codexDefault(providers: readonly CreateProvider[], preferred: PreferredLead = null): LeadModel | null {
  const id = preferred?.provider ?? SHIPPED_PROVIDER;
  const entry = providers.find((candidate) => candidate.id === id && candidate.available);
  const model = entry?.models.find((candidate) => candidate.id === ((preferred ?? SHIPPED_LEAD).model ?? entry.defaultModel));
  return model ? { provider: id, model: model.id, effort: model.defaultEffort } : null;
}

/** A saved choice counts only while this host offers its provider, model and effort. */
function offered(providers: readonly CreateProvider[], choice: LeadModel): boolean {
  const model = providers.find((entry) => entry.id === choice.provider && entry.available)?.models.find((entry) => entry.id === choice.model);
  return !!model && (model.efforts.length ? model.efforts.some((effort) => effort.id === choice.effort) : choice.effort === null);
}

/**
 * The model a new lead starts with when the operator chose none: the saved new-lead default while this host offers it,
 * else the shipped provider's own default. A role profile or the first listed model never stands in, and a saved default that is gone is named.
 */
export function leadDefault(providers: readonly CreateProvider[], saved: NewLeadDefault | null | undefined, preferred: PreferredLead = null): { choice: LeadModel | null; saved: boolean; note: string | null } {
  if (saved && offered(providers, saved)) return { choice: saved, saved: true, note: null };
  const codex = codexDefault(providers, preferred);
  const note = saved ? `The saved new-lead default ${saved.model} is not offered here now, so ${codex ? `this lead starts on the ${defaultWord(preferred)}` : "choose a model"}.` : null;
  return { choice: codex, saved: false, note };
}

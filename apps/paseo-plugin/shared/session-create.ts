import { ISSUE_KEY } from "./tracker-key";
import { defineRpc, defineSettings } from "@getpaseo/plugin";
import { z } from "zod";
import { summaryPinSchema } from "./session-navigator";

/** A lead role and the way its session starts; together they select the persona and the lead workspace. */
export const CREATE_ROLES = ["LSA", "TPM"] as const;
export type CreateRole = (typeof CREATE_ROLES)[number];
export const CREATE_STARTS = ["ad-hoc", "from-jira"] as const;
export type CreateStart = (typeof CREATE_STARTS)[number];
/** The scope word for an unbound LSA; it is not a workspace-kind code. */
export const CREATE_SCOPE = "ADHOC";
export const LEAD_WORKSPACES = ["ADHOC", "LSA", "TPM"] as const;
export type LeadWorkspace = (typeof LEAD_WORKSPACES)[number];
export const TITLE_SEPARATOR = " • ";
export const TOPIC_MIN = 3;
export const TOPIC_MAX = 48;
/** The label that correlates a native session with the request that created it. */
export const CREATE_REQUEST_LABEL = "create.request";
/** The title the session or Kontor last wrote; a native rename that differs stops automation. */
export const TITLE_AUTO_LABEL = "title.auto";
/** The exact session-prompts revision a lead was issued from: its persona text and its bootstrap messages. */
export const PROMPTS_REVISION_LABEL = "persona.revision";
/** Distinct while two fresh chats are still waiting for their first topic. */
export const openingTopic = (requestId: string) => `NEW CONVERSATION ${requestId.slice(0, 8).toUpperCase()}`;
/** Providers whose `systemPrompt` mapping was confirmed on the host; any other gets a bootstrap prompt. */
export const PERSONA_PROVIDERS: readonly string[] = ["claude", "codex"];
export const JIRA_KEY_PATTERN = ISSUE_KEY;
/** The classes `asma jira search` can filter before its 50-slot cap. */
export const JIRA_ISSUE_CLASSES = ["epic", "non-epic", "eligible"] as const;
export type JiraIssueClass = (typeof JIRA_ISSUE_CLASSES)[number];

/** NFC, trimmed, whitespace runs collapsed; case kept as typed. */
export function normalizeTopic(raw: string): string {
  return raw.normalize("NFC").trim().replace(/\s+/g, " ");
}

/** Why a normalized topic is refused, or null. Refused, never escaped, so a topic cannot forge a title segment. */
export function topicProblem(topic: string): string | null {
  if (/[•·]/.test(topic)) return "A topic cannot contain • or ·, which separate title parts.";
  if (/\p{Cc}/u.test(topic)) return "A topic cannot contain control characters.";
  const length = [...topic].length;
  if (length < TOPIC_MIN) return `Type a topic of at least ${TOPIC_MIN} characters.`;
  if (length > TOPIC_MAX) return `A topic has at most ${TOPIC_MAX} characters.`;
  return null;
}

/** A Jira summary as a topic: normalized, then cut to the title budget without splitting a character. */
export function issueTopic(summary: string): string {
  return [...normalizeTopic(summary)].slice(0, TOPIC_MAX).join("").trim();
}

export function leadTitle(role: CreateRole, key: string | null, topic: string): string {
  return [role, key ?? CREATE_SCOPE, topic].join(TITLE_SEPARATOR);
}

/** The Jira key a visible `LSA • KEY • topic` lead title carries; null for every other title. */
export function leadKeyFromTitle(visible: string | null | undefined): string | null {
  if (typeof visible !== "string") return null;
  const prefix = `LSA${TITLE_SEPARATOR}`;
  if (!visible.startsWith(prefix)) return null;
  const rest = visible.slice(prefix.length);
  const split = rest.indexOf(TITLE_SEPARATOR);
  if (split <= 0) return null;
  const key = rest.slice(0, split);
  const topic = rest.slice(split + TITLE_SEPARATOR.length);
  return topic.length > 0 && ISSUE_KEY.test(key) ? key : null;
}

/** Which lead workspace a role and start belong in. */
export function leadWorkspaceName(role: CreateRole, start: CreateStart): LeadWorkspace {
  return start === "ad-hoc" ? "ADHOC" : role;
}

/** The desk a native project's name makes it, `DESK • PR REVIEW` → `PR REVIEW`; null for any other project. */
export function deskName(projectName: string | null | undefined): string | null {
  const parts = (projectName ?? "").split("•");
  if (parts.length < 2 || parts[0]!.trim().toLowerCase() !== "desk") return null;
  const name = parts.slice(1).join("•").trim();
  return name || null;
}

/** The epic a native project's name makes it an epic project of, `ESW • ASMA-1` → `ASMA-1`; null for any other project. */
export function epicProjectKey(projectName: string | null | undefined): string | null {
  const parts = (projectName ?? "").split("•");
  if (parts.length !== 2 || parts[0]!.trim().toUpperCase() !== "ESW") return null;
  const key = parts[1]!.trim();
  return JIRA_KEY_PATTERN.test(key) ? key : null;
}

export type DeskKind = "adam" | "tickets" | "pr-review" | "other";
/** How a desk's start list is constrained: epics on ADAM, non-epic issues on TICKETS, ad hoc elsewhere. */
export function deskKind(desk: string): DeskKind {
  const name = desk.trim().toUpperCase();
  return name === "ADAM" ? "adam" : name === "TICKETS" ? "tickets" : name === "PR REVIEW" ? "pr-review" : "other";
}

/** A desk's Adam workspace is named exactly ADAM (any case). Kept for the legacy desk read. */
export function isAdamWorkspace(name: string | null | undefined): boolean {
  return (name ?? "").trim().toUpperCase() === "ADAM";
}

/** A lead workspace is named exactly ADHOC, LSA or TPM (any case). */
export function isLeadWorkspace(name: string | null | undefined): name is LeadWorkspace {
  return (LEAD_WORKSPACES as readonly string[]).includes((name ?? "").trim().toUpperCase());
}

const id = z.string().min(1).max(200);

export const createDeskSchema = z.object({
  projectId: id, project: z.string(), desk: z.string(), kind: z.enum(["adam", "tickets", "pr-review", "other"]),
  /** The desk checkout's working directory; null only when no workspace on the desk has one. */
  cwd: z.string().nullable(),
  /** The desk's lead workspaces by kind; null when the desk does not have one yet. */
  lead: z.object({ ADHOC: id.nullable(), LSA: id.nullable(), TPM: id.nullable() }).strict(),
}).strict();
export type CreateDesk = z.infer<typeof createDeskSchema>;

export const createProviderSchema = z.object({
  id, label: z.string(), available: z.boolean(), note: z.string().nullable(), persona: z.enum(["supported", "unverified"]),
  status: z.enum(["ready", "loading", "error", "unavailable", "disabled", "unknown"]),
  models: z.array(z.object({ id, label: z.string(), efforts: z.array(z.object({ id, label: z.string() })), defaultEffort: z.string().nullable() })),
  /** The host's user-picked models for this route, in display order; absent when the operator picked none. */
  shownModels: z.array(id).optional(),
  defaultModel: z.string().nullable(),
  modes: z.array(z.object({ id, label: z.string(), dangerous: z.boolean(), description: z.string().nullable().optional(), icon: z.string().nullable().optional(), colorTier: z.string().nullable().optional() })),
  defaultMode: z.string().nullable(),
}).strict();
export type CreateProvider = z.infer<typeof createProviderSchema>;

/** One provider as the host's snapshot lists it: only the fields New lead reads. */
export type ProviderSnapshotEntry = {
  provider: string; label?: string | null; enabled?: boolean | null; status?: string | null; error?: string | null; defaultModeId?: string | null;
  /** The host's user-picked models for this route, in display order; absent when the operator picked none. */
  shownModels?: readonly string[] | null;
  models?: readonly { id: string; label: string; isDefault?: boolean | null; isSelectable?: boolean | null; defaultThinkingOptionId?: string | null;
    thinkingOptions?: readonly { id: string; label: string; isDefault?: boolean | null }[] | null }[] | null;
  modes?: readonly { id: string; label: string; description?: string | null; icon?: string | null; colorTier?: string | null }[] | null;
};

/** The host's providers as choices. Only a model the catalog flags is a provider's default; none flagged is null, never the first listed. */
export function createProviders(snapshot: { entries: readonly ProviderSnapshotEntry[] }): CreateProvider[] {
  return snapshot.entries.map((entry) => {
    const selectable = (entry.models ?? []).filter((model) => model.isSelectable !== false);
    const models = selectable.map((model) => ({ id: model.id, label: model.label, efforts: (model.thinkingOptions ?? []).map((option) => ({ id: option.id, label: option.label })),
      defaultEffort: model.defaultThinkingOptionId ?? model.thinkingOptions?.find((option) => option.isDefault)?.id ?? null }));
    // Paseo publishes the operator's shown models ahead of all models; only ids this route still offers carry over.
    const shownModels = [...new Set(entry.shownModels ?? [])].filter((shownId) => models.some((model) => model.id === shownId));
    const status: CreateProvider["status"] = entry.enabled === false ? "disabled" : entry.enabled !== true ? "unknown"
      : ["ready", "loading", "error", "unavailable"].includes(entry.status ?? "") ? entry.status as CreateProvider["status"] : "unknown";
    let note: string | null = null;
    if (status === "disabled") note = "Disabled on this host.";
    else if (status === "unknown") note = "Provider availability is unknown.";
    else if (status !== "ready") note = `Provider ${status}${entry.error ? `: ${entry.error}` : ""}.`;
    else if (!models.length) note = "No selectable model on this host.";
    return { id: entry.provider, label: entry.label ?? entry.provider, available: note === null, status, note,
      persona: PERSONA_PROVIDERS.includes(entry.provider) ? "supported" as const : "unverified" as const, models,
      ...(shownModels.length ? { shownModels } : {}),
      defaultModel: selectable.find((model) => model.isDefault)?.id ?? null,
      modes: (entry.modes ?? []).map((mode) => ({ id: mode.id, label: mode.label, dangerous: mode.colorTier === "dangerous", description: mode.description, icon: mode.icon, colorTier: mode.colorTier })),
      defaultMode: entry.defaultModeId ?? null };
  });
}

/** What a request asks for that a choice from these providers cannot give, or null. */
export function createChoiceProblem(providers: readonly CreateProvider[], request: { provider: string; model: string; effort: string | null; modeId: string | null }): string | null {
  const provider = providers.find((entry) => entry.id === request.provider);
  if (!provider) return `Provider ${request.provider} is not on this host.`;
  if (!provider.available) return `${provider.label}: ${provider.note}`;
  const model = provider.models.find((entry) => entry.id === request.model);
  if (!model) return `Model ${request.model} is not selectable for ${provider.label}.`;
  if (model.efforts.length ? !model.efforts.some((effort) => effort.id === request.effort) : request.effort !== null) return `Effort ${request.effort ?? "none"} is not offered for ${model.label}.`;
  if (provider.modes.length ? !provider.modes.some((mode) => mode.id === request.modeId) : request.modeId !== null) return `Mode ${request.modeId ?? "none"} is not offered by ${provider.label}.`;
  return null;
}

/** One project issue as `asma jira search` returns it; the parent is present only for a child issue. */
export const jiraIssueSchema = z.object({
  id: z.string(), key: z.string(), summary: z.string(), created: z.string(), type: z.string(), epic: z.boolean(),
  status: z.string(), statusCategory: z.string(), open: z.boolean(),
  parent: z.object({ key: z.string(), summary: z.string(), statusCategory: z.string(), open: z.boolean() }).strict().nullable(),
}).strict();
export type JiraIssue = z.infer<typeof jiraIssueSchema>;

/** Why an issue cannot start a lead on this desk; null when it can. */
export function deskIssueProblem(desk: Pick<CreateDesk, "project" | "kind">, issue: JiraIssue): string | null {
  if (!issue.open) return `${issue.key} is ${issue.status}; choose an open issue.`;
  if (desk.kind === "adam" && !issue.epic) return `${issue.key} is a ${issue.type}, not an epic. ${desk.project} takes epics; a non-epic issue belongs on DESK • TICKETS.`;
  if (desk.kind === "tickets" && issue.epic) return `${issue.key} is an epic. ${desk.project} takes non-epic issues; an epic belongs on DESK • ADAM.`;
  if (desk.kind === "tickets" && issue.parent?.open) return `${issue.key} is under the active epic ${issue.parent.key} (${issue.parent.statusCategory}), whose ESW delivers it. Start from ${issue.parent.key} instead.`;
  return null;
}

/**
 * The desk an issue starts on, whatever desk the dialog opened in: an epic on DESK • ADAM, a non-epic issue on
 * DESK • TICKETS. `problem` says why it cannot start; the desk is null then.
 */
export function issueDesk<D extends Pick<CreateDesk, "project" | "kind">>(desks: readonly D[], issue: JiraIssue): { desk: D | null; problem: string | null } {
  const kind = issue.epic ? "adam" : "tickets", name = issue.epic ? "DESK • ADAM" : "DESK • TICKETS";
  const desk = desks.find((entry) => entry.kind === kind) ?? null;
  const problem = deskIssueProblem({ kind, project: desk?.project ?? name }, issue)
    ?? (desk ? null : `${issue.key} starts on ${name}, which has no checkout on this host. Create its lead workspaces through adoption first.`);
  return problem ? { desk: null, problem } : { desk, problem: null };
}

const chatProfile = z.object({ bindingKey: id, policyHash: z.string().regex(/^[a-f0-9]{64}$/), chain: id }).strict();
export type ChatProfile = z.infer<typeof chatProfile>;

/**
 * - `verified`: the host's readback of the new session matches every requested field (and bootstrap delivery when required).
 * - `differences`: created; the readback differs in the listed fields. Check returns the same outcome; it does not upgrade to verified.
 * - `unknown`: dispatched, but neither a reply nor a readback confirmed the effect. Do not retry; Check may re-read the host.
 * - `refused`: nothing was dispatched.
 */
export const createOutcomeSchema = z.object({
  requestId: z.string().uuid(),
  state: z.enum(["verified", "differences", "unknown", "refused"]),
  title: z.string(),
  agentId: id.nullable(),
  workspaceId: id.nullable(),
  message: z.string(),
  differences: z.array(z.string()),
  persona: z.enum(["supported", "unverified"]),
  checkedAt: z.string(),
  chatProfile: chatProfile.optional(),
  routeNotice: z.string().optional(),
}).strict();
export type CreateOutcome = z.infer<typeof createOutcomeSchema>;

export const createOptionsSchema = z.object({
  enabled: z.boolean(),
  /** Why creation is off; null when it is on. */
  disabledReason: z.string().nullable(),
  desks: z.array(createDeskSchema),
  /** The desk whose working directory scoped this provider catalog; null when no desk is available. */
  catalogProjectId: id.nullable(),
  providers: z.array(createProviderSchema),
  /** The host's agent profile for the chosen role, the form's defaults when present. */
  profile: z.object({ name: z.string(), provider: z.string(), model: z.string().nullable(), modeId: z.string().nullable(), effort: z.string().nullable() }).nullable(),
  /** The selected-class, pre-cap Jira issues for a From Jira ticket start; empty for any other start. */
  issues: z.array(jiraIssueSchema),
  /** Why the issue list could not be read; null when it was or was not requested. */
  jiraProblem: z.string().nullable(),
  /** An earlier request whose effect is not settled; it blocks a new creation until a Check settles it. */
  pending: createOutcomeSchema.nullable(),
  /** Read problems that do not stop the form, such as an unreadable profile list. */
  notes: z.array(z.string()),
  /** The project's configured lead default when the operator saved none; absent or null keeps the Codex default. */
  leadDefault: z.object({ provider: z.string(), model: z.string().nullable() }).nullable().optional(),
  /** A project-bound proposal for one fresh chat. No path, credential or account identity leaves the server. */
  chatFleet: z.union([z.object({ problem: id }), z.object({ provider: id, model: id, effort: id.nullable(), modeId: id,
    pin: z.string().regex(/^[a-f0-9]{64}$/) })]).optional(),
}).strict();
export type CreateOptions = z.infer<typeof createOptionsSchema>;

export const createScopeSchema = z.object({
  projectId: id.optional(),
  /** The workspace the dialog was opened in; the server resolves its desk when projectId is absent. */
  workspaceId: id.optional(),
  role: z.enum(CREATE_ROLES).optional(),
  start: z.enum(CREATE_STARTS).optional(),
  /** The From Jira search: a project key or words; empty lists the newest open issues. */
  issueKey: z.string().max(200).optional(),
  /** The picker's selected Jira class, filtered before the 50-slot cap. */
  issueClass: z.enum(JIRA_ISSUE_CLASSES).optional(),
  /** Whether a harness whose own list changes between sessions must be re-read; default true. A Jira search reuses the list. */
  freshCatalog: z.boolean().optional(),
}).strict();
export type CreateScope = z.infer<typeof createScopeSchema>;

/** A provider setting for one model, as the host lists it: a toggle (Plan) or a select (Speed). Other kinds are not offered. */
export const createFeatureSchema = z.union([
  z.object({ type: z.literal("toggle"), id, label: z.string(), value: z.boolean() }).strict(),
  z.object({ type: z.literal("select"), id, label: z.string(), value: z.string().nullable(), options: z.array(z.object({ id, label: z.string(), isDefault: z.boolean() }).strict()) }).strict(),
]);
export type CreateFeature = z.infer<typeof createFeatureSchema>;
/**
 * Why a setting id cannot cross the host protocol, or null. The resolved SDK builds its `featureValues` record by
 * assignment, which drops an own `__proto__` key; that id is refused at every boundary instead of being silently
 * lost. Every other id is carried as an own data property. The contract test runs every admitted id through the
 * resolved SDK schema, so a future dropped id fails a test here rather than disappearing.
 */
export function settingIdProblem(id: string): string | null {
  return id === "__proto__" ? `Setting ${id} cannot cross the host protocol; its value would be dropped.` : null;
}

/** Only listed features with an offered value; the server checks them again and the readback confirms each one. */
const featureValueSchema = z.union([z.string().min(1).max(200), z.boolean()]);
/**
 * A plain record of setting values, keyed by setting id. The shape check keeps the former record rejection: arrays,
 * primitives, dates, maps, sets and boxed primitives are not records. It passes the raw object through, so the
 * transform below still sees an own `__proto__` key and can refuse it.
 */
export type FeatureValues = Record<string, string | boolean>;
const settingValuesRecord = z.custom<Record<string, unknown>>((value) =>
  typeof value === "object" && value !== null && !Array.isArray(value)
  && (Object.getPrototypeOf(value) === Object.prototype || Object.getPrototypeOf(value) === null),
  "Setting values must be a plain record.");
export const featureValuesSchema: z.ZodType<FeatureValues, Record<string, unknown>> = settingValuesRecord.transform((input, ctx): FeatureValues => {
  const entries: [string, string | boolean][] = [];
  for (const key of Object.keys(input)) {
    const idProblem = settingIdProblem(key);
    if (idProblem) { ctx.addIssue({ code: "custom", message: idProblem }); continue; }
    if (!id.safeParse(key).success) { ctx.addIssue({ code: "custom", message: `Setting id ${key} is not valid.` }); continue; }
    const value = featureValueSchema.safeParse((input as Record<string, unknown>)[key]);
    if (!value.success) { ctx.addIssue({ code: "custom", message: `Setting ${key} is not a string or boolean.` }); continue; }
    entries.push([key, value.data]);
  }
  return Object.fromEntries(entries);
});
export const createFeaturesSchema = z.object({ features: z.array(createFeatureSchema), problem: z.string().nullable() }).strict();

/** The value a feature takes when the request names none: its own current value. */
export function featureDefault(feature: CreateFeature): string | boolean | null {
  return feature.type === "toggle" ? feature.value : feature.value ?? feature.options.find((option) => option.isDefault)?.id ?? null;
}

/** Why these values cannot be sent for these listed features, or null. */
export function featureValuesProblem(features: readonly CreateFeature[], values: FeatureValues): string | null {
  for (const [key, value] of Object.entries(values)) {
    const idProblem = settingIdProblem(key);
    if (idProblem) return idProblem;
    const feature = features.find((entry) => entry.id === key);
    if (!feature) return `Setting ${key} is not offered for this model.`;
    if (feature.type === "toggle" ? typeof value !== "boolean" : typeof value !== "string" || !feature.options.some((option) => option.id === value)) return `${feature.label} ${String(value)} is not offered for this model.`;
  }
  return null;
}

/** "Speed Fast" or "Plan on", named as `known` lists the setting; its id and value when it does not. */
export function settingLabel(known: readonly CreateFeature[], key: string, value: string | boolean): string {
  const feature = known.find((entry) => entry.id === key);
  const shown = typeof value === "boolean" ? value ? "on" : "off" : feature?.type === "select" ? feature.options.find((option) => option.id === value)?.label ?? value : value;
  return `${feature?.label ?? key} ${shown}`;
}

/** The values these listed features offer, and the labels of those they do not, which a change of model drops. */
export function keptFeatureValues(features: readonly CreateFeature[], values: FeatureValues, known: readonly CreateFeature[] = features): { kept: FeatureValues; dropped: string[] } {
  const kept: [string, string | boolean][] = [], dropped: string[] = [];
  for (const [key, value] of Object.entries(values)) {
    if (!featureValuesProblem(features, { [key]: value })) kept.push([key, value]);
    else dropped.push(settingLabel(known, key, value));
  }
  // Ordinary owned setting ids are carried as own data properties; `__proto__` is refused by settingIdProblem
  // with a named problem, so a refused value is named in `dropped` rather than silently swallowed.
  return { kept: Object.fromEntries(kept), dropped };
}

/**
 * Why a destination cannot inherit the source operating mode, or null. Modes are provider-specific: a mode
 * id another provider also lists does not establish equivalent behavior or permissions, so only the seat's own provider, listing that
 * exact mode, keeps it. No mapping between providers is qualified. A mode the seat never reported is missing evidence,
 * not a match: nothing can be kept that was never read.
 */
export function inheritedModeProblem(providers: readonly CreateProvider[], source: string, mode: string | null, destination: string): string | null {
  const target = providers.find((entry) => entry.id === destination), label = target?.label ?? destination;
  if (destination !== source) return `${label} cannot inherit operating mode ${mode ?? "not reported"} from ${source}. Cross-provider mode and permission equivalence must be verified by the host.`;
  if (mode === null) return `${label}: the source operating mode was not reported, so its inherited mode cannot be confirmed.`;
  if (!target?.modes.some((entry) => entry.id === mode)) return `${label} does not list the source operating mode ${mode}, so it cannot be inherited.`;
  return null;
}

/**
 * The successor's operating mode for one takeover: inherit the source's own provider's mode, or require the operator
 * to choose one for this takeover. The reason is the inheritance rule's own reason, so the picker and the operation
 * that opens it say the same thing. Nothing is defaulted or mapped across providers.
 */
export type TakeoverModeChoice = { readonly kind: "inherit"; readonly mode: string } | { readonly kind: "require"; readonly reason: string };

export function takeoverModeChoice(providers: readonly CreateProvider[], source: string, mode: string | null, destination: string): TakeoverModeChoice {
  const problem = inheritedModeProblem(providers, source, mode, destination);
  if (!problem && mode !== null) return { kind: "inherit", mode };
  return { kind: "require", reason: problem ?? `${source}: the source operating mode was not reported, so an operating mode must be chosen.` };
}

export const createRequestSchema = z.object({
  requestId: z.string().uuid(),
  role: z.enum(CREATE_ROLES),
  start: z.enum(CREATE_STARTS),
  projectId: id,
  /** The title topic. A From Jira start without one takes the issue summary; the key is never part of it. */
  topic: z.string().max(400).optional(),
  /** Opt in only for a fresh, untitled ad hoc conversation. */
  autoTopic: z.literal(true).optional(),
  quickChat: z.object({ profile: chatProfile.optional(), fleetPin: z.string().regex(/^[0-9a-f]{64}$/).optional() }).strict().optional(),
  issueKey: z.string().max(200).nullable().optional(),
  /** A source session whose handoff summary the new lead reads before its first task. */
  sourceAgentId: z.string().max(200).nullable().optional(),
  /** The saved summary revision the new lead reads before its first task; pinned, so a later source update never changes it. */
  sourceSummary: summaryPinSchema.nullable().optional(),
  provider: id,
  model: id,
  effort: id.nullable(),
  modeId: id.nullable(),
  /** Speed, Plan and other listed settings the operator chose; absent keeps each one's own value. */
  featureValues: featureValuesSchema.optional(),
}).strict();
export type CreateRequest = z.infer<typeof createRequestSchema>;

export const readCreateOptions = defineRpc({ name: "sessions.create-options", input: createScopeSchema, output: createOptionsSchema });
export const executeCreate = defineRpc({ name: "sessions.create", input: createRequestSchema, output: createOutcomeSchema });
export const readCreateFeatures = defineRpc({ name: "sessions.create-features", input: z.object({ projectId: id, provider: id, model: id }).strict(), output: createFeaturesSchema });
export const checkCreate = defineRpc({ name: "sessions.create-check", input: z.object({ requestId: z.string().uuid() }).strict(), output: createOutcomeSchema });

export const topicOffer = z.object({
  id: z.string().uuid(), topic: z.string().min(3).max(96), handoff: z.string().trim().min(5).max(6000),
  /** The confirmed Jira key the new lead gets after it is created. */
  key: z.string().regex(JIRA_KEY_PATTERN).optional(),
  /** When a timer opens the lead by itself; null when only a click opens it. */
  dueAt: z.iso.datetime().nullable().optional(),
}).strict();
export const topicOfferSettingsSchema = z.object({
  /** Minutes before a separate-work card opens a new lead by itself; 0 means only by click. */
  waitMinutes: z.number().int().min(0).max(24 * 60).default(10),
}).strict();
export type TopicOfferSettings = z.infer<typeof topicOfferSettingsSchema>;
export const topicOfferSettings = defineSettings({ id: "topic-offer", scope: "host", version: 1, schema: topicOfferSettingsSchema });
export const topicKind = "kontor-new-topic";
export const topicChoice = defineRpc({
  name: "sessions.topic-choice",
  input: z.object({
    agentId: id, offer: topicOffer, action: z.enum(["read", "stay", "start", "check", "bringback"]),
  }).strict(),
  output: z.object({
    state: z.enum(["offered", "stayed", "started", "sent", "ambiguous", "refused"]),
    trigger: z.enum(["click", "auto"]).optional(),
    outcome: createOutcomeSchema.optional(),
    message: z.string().optional(),
    dueAt: z.iso.datetime().nullable().optional(),
    title: z.string().optional(),
    keyFailed: z.boolean().optional(),
    keyMessage: z.string().optional(),
    broughtBack: z.boolean().optional(),
    names: z.array(z.string()).optional(),
    retryAt: z.iso.datetime().optional(),
  }),
});

import { projectIdentity, selectedIssue } from "./project-identity";
import { execFile } from "node:child_process";
import { lstatSync, statSync } from "node:fs";
import { mkdir, open, readdir, readFile, rename, rm } from "node:fs/promises";
import { dirname, join } from "node:path";
import { promisify } from "node:util";
import { z } from "zod";
import type { PaseoAgentListOptions, PaseoAgentListResult, PaseoApi, PaseoWorkspace, PaseoWorkspaceCreateOptions, PaseoWorkspaceListOptions, PaseoWorkspaceListResult } from "@getpaseo/client";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { isFolderProject } from "../shared/project-folders";
import { folderIdentity, folderPlacement, folderToken, isAdamDesk, matchesFolder, verifySelection, type LibraryReader } from "./project-folders";
import { summaryPinSchema, UNSUPPORTED } from "../shared/session-navigator";
import { titleProblem } from "../shared/session-rename";
import { asmaEnvironment, resolveAsmaCommand } from "./asma-cli";
import { readConfig } from "./config";
import { chatFleet, chatRoute, type ChatDefaults } from "./chat-route";
import { contributeChatTitles, reconciledTitleRequest } from "./chat-title";
import { parent } from "./labels";
import { isProtectedLabel, protectedLabelDifference, protectedLabels } from "./label-match";
import { canonicalLeadProblem } from "./session-canonical";
import { readPinnedSummary, summaryStateRoot } from "./session-summaries";
import { OPENCODE_ROUTE, readProviderCatalog } from "./provider-catalog";
import type { HostConfigDeps } from "./opencode-config";
import { readFloor } from "./floor";
import { createRootWorkstreamResolver, type RootWorkstreamInput, type RootWorkstreamResolution } from "./workstream-assignment-service";
import type { CreateWorkstreamResolution } from "../shared/workstream-assignment";
import { createWorkstreamResolutionRootForState, writeCreateWorkstreamResolution } from "./create-workstream-resolution";
import { DEFAULT_SESSION_PROMPTS_YAML, RETIRED_TEMPLATES } from "./session-prompts-default";
import { KINDS, PERSONA_KINDS, SESSION_PROMPTS_STATE, builtinCatalog, loadPromptCatalog, sha256, templateVersion,
  type PersonaKind, type PromptCatalog, type ResolvedPrompts } from "./session-prompts";
import {
  CREATE_REQUEST_LABEL, CREATE_ROLES, PROMPTS_REVISION_LABEL, CREATE_SCOPE, CREATE_STARTS, PERSONA_PROVIDERS, TITLE_AUTO_LABEL, TITLE_SEPARATOR, checkCreate, createChoiceProblem, createOutcomeSchema, createProviders, createRequestSchema,
  deskIssueProblem, deskKind, deskName, executeCreate, featureValuesProblem, featureValuesSchema, issueTopic, jiraIssueSchema, leadTitle, leadWorkspaceName, normalizeTopic, openingTopic, readCreateFeatures, readCreateOptions, settingIdProblem, topicProblem,
  type CreateDesk, type CreateFeature, type CreateOptions, type CreateOutcome, type CreateRequest, type CreateRole, type CreateScope, type CreateStart, type FeatureValues, type JiraIssue, type JiraIssueClass, type LeadWorkspace,
} from "../shared/session-create";

type Agent = PaseoAgentListResult["entries"][number]["agent"];
type Page<T> = { entries: T[]; pageInfo: { hasMore: boolean; nextCursor?: string | null } };
type WorkspaceHandle = ReturnType<PaseoApi["workspaces"]["ref"]>;
type AgentHandle = ReturnType<PaseoApi["agents"]["ref"]>;
export type CreateClient = {
  workspaces: {
    list(options?: PaseoWorkspaceListOptions): Promise<PaseoWorkspaceListResult>;
    ref(id: string): Pick<WorkspaceHandle, "refresh" | "agents">;
    create(options: PaseoWorkspaceCreateOptions): Promise<Pick<WorkspaceHandle, "id" | "refresh">>;
  };
  agents: { list(options?: PaseoAgentListOptions): Promise<PaseoAgentListResult>; ref(id: string): Pick<AgentHandle, "refresh" | "timeline"> };
  /** `refresh` is optional: a host or SDK without it cannot re-read a harness's own model list, and that route is withheld. */
  providers: Pick<PaseoApi["providers"], "snapshot" | "listFeatures"> & Partial<Pick<PaseoApi["providers"], "refresh">>;
  config: Pick<PaseoApi["config"], "get">;
};

/** How long a dispatched create may stay unanswered before its outcome is reported unknown. */
export const CREATE_ANSWER_MS = 120_000;
/** Why a configured route cannot be filtered when the daemon's own provider configuration cannot be read. */
export const UNCONFIRMED_HARNESS = "The host's provider configuration could not be read, so this route's harness is unconfirmed.";
const MAX_BYTES = 2 * 1024 * 1024;

/** The operator-owned switch on the host, read on every request: `<PASEO_HOME or ~/.paseo>/plugin-config/kontor/create.json`. */
export function createSwitchFile(): string {
  return join(dirname(readConfig().paseoWorktreesRoot), "plugin-config", "kontor", "create.json");
}

export function createStateRoot(): string {
  return join(dirname(readConfig().paseoWorktreesRoot), "plugin-state", "kontor", "session-create-v1");
}

/** Available by default when absent; explicit off, unreadable or malformed switches keep creation off. */
export function createSwitchProblem(file: string): string | null {
  const mode = readFloor(file, "create");
  if (mode.reason === "explicit-on") return null;
  if (mode.reason === "explicit-off") return "New session is switched off on this host.";
  if (mode.reason === "not-configured") {
    // Missing descendants are valid only when the nearest existing ancestor resolves to a directory.
    try {
      if (!lstatSync(file, { throwIfNoEntry: false })) {
        let path = dirname(file);
        while (!lstatSync(path, { throwIfNoEntry: false })) {
          const parent = dirname(path);
          if (parent === path) break;
          path = parent;
        }
        if (statSync(path).isDirectory()) return null;
      }
    } catch {}
  }
  return "New session is off: the host's create switch is not valid. The operator corrects it on the host computer.";
}

const LAUNCH_NAMES: Record<PersonaKind, string> = {
  "lsa-project": "A project chat", "lsa-chat": "An Adam desk chat", "lsa-ad-hoc": "An ad hoc LSA", "lsa-ticket": "An LSA for a ticket",
  "lsa-bound": "An LSA for an epic", "tpm-ticket": "A TPM for a ticket", "tpm-bound": "A TPM for an epic",
};

async function noProjectFleet(): Promise<never> {
  throw new Error("Choose a model for this project in New lead.");
}

/** The compiled-in default. A Paseo project without an activation uses it, and every compiled legacy label reissues as it. */
const BUILTIN = builtinCatalog(DEFAULT_SESSION_PROMPTS_YAML);
export type PromptReader = (paseoProject: string | null) => Promise<PromptCatalog>;
/** Tests and callers without host state: the compiled-in default only. */
export const builtinPrompts: PromptReader = async () => BUILTIN;
/** The installed reader: this host's per-project activations under the Paseo home, read per request without kontord. */
export function installedPrompts(): PromptReader {
  const root = join(dirname(readConfig().paseoWorktreesRoot), SESSION_PROMPTS_STATE);
  return (paseoProject) => loadPromptCatalog(root, DEFAULT_SESSION_PROMPTS_YAML, paseoProject);
}

// Unpinned compiled revisions issued before the prompts became configuration (664a5e72 with ASMA-9560, 068d3869,
// ASMA-9552, ASMA-9520 and the pre-ASMA-9520 revisions). Only their hashes are kept: a takeover reissues them as the
// compiled-in default. Every session issued since configuration carries a pin; see RETIRED_DEFAULT_TEMPLATES.
const LEGACY_REVISIONS: Partial<Record<PersonaKind, readonly string[]>> = {
  "lsa-chat": ["7b53a381ef0b", "1a470872b7c7", "c7a9c7547e38", "1c0e8f6e6ee6", "6eec3c52d7f6"],
  "lsa-ad-hoc": ["02a97a78d109", "d2c11a8d1fc4", "108802271652", "6897453290bd", "af322735f939"],
  "lsa-bound": ["45f06ec082fe", "64700cb1a9f8", "810bab78621d", "a7fb22855cd9", "221f330876c5"],
  "tpm-bound": ["98c59773a1f2", "496bf80c8f76", "85b625734f46", "c7fe2396c1ac", "f2dd71d1af35"],
};
/** Exact retired revision, persona and template bindings retained by sync-default. */
export const RETIRED_DEFAULT_TEMPLATES: ReadonlyMap<string, Readonly<Partial<Record<PersonaKind, string>>>> =
  new Map(Object.entries(RETIRED_TEMPLATES));
/** A project chat grants no desk authority and is never issued again by takeover. */
const REISSUABLE = KINDS.filter((kind) => kind !== "lsa-project");
const PERSONA_LABEL = /^(kontor-[a-z-]+?)(\+bootstrap)?@([0-9a-f]{12})$/;

/** The compiled-in label of one launch. */
export function personaVersion(kind: PersonaKind, supported: boolean): string {
  return templateVersion(kind, BUILTIN.builtin.templates[kind]!, supported);
}
/**
 * The kind of one exact persona label and the revision that issued it; null `issued` is a compiled legacy revision.
 * A session issued from configuration carries the exact revision (`pin`, its persona.revision label), because two
 * revisions may share a template and differ only in their bootstrap messages. An unpinned label predates
 * configuration, so only the compiled-in default or a compiled legacy revision can have issued it. A pin naming a
 * retired compiled-in default that no project retains matches only the exact template hash that default issued for
 * the label's kind (RETIRED_DEFAULT_TEMPLATES); every other pairing refuses.
 */
function issuedPersona(label: string, pin: string | undefined, catalog: PromptCatalog): { kind: PersonaKind; previous: boolean; issued: ResolvedPrompts | null } | null {
  const match = PERSONA_LABEL.exec(label);
  const kind = match ? REISSUABLE.find((candidate) => PERSONA_KINDS[candidate].label === match[1]) : undefined;
  if (!match || !kind) return null;
  const issues = (entry: ResolvedPrompts) => entry.templates[kind] !== null && sha256(entry.templates[kind]!).slice(0, 12) === match[3];
  if (pin !== undefined) {
    const pinned = catalog.known.find((entry) => entry.revision === pin);
    if (pinned) return issues(pinned) ? { kind, previous: false, issued: pinned } : null;
    if (RETIRED_DEFAULT_TEMPLATES.get(pin)?.[kind] !== match[3]) return null;
    // Its text is not kept: an unchanged template is the current one, a changed one upgrades to the default.
    return issues(catalog.builtin) ? { kind, previous: false, issued: catalog.builtin } : { kind, previous: true, issued: null };
  }
  if (issues(catalog.builtin)) return { kind, previous: false, issued: catalog.builtin };
  return LEGACY_REVISIONS[kind]?.includes(match[3]!) ? { kind, previous: true, issued: null } : null;
}
/** Which persona kind and generation an exact persona label (and its revision pin) names in this project; unknown or mismatched revisions are null. */
export function personaRevision(label: string, catalog: PromptCatalog = BUILTIN, pin?: string): { kind: PersonaKind; previous: boolean } | null {
  const found = issuedPersona(label, pin, catalog);
  return found && { kind: found.kind, previous: found.previous };
}
/** The supported label of the revision that issued `label`, or the compiled-in one for a legacy revision. */
export function effectivePersonaVersion(label: string, catalog: PromptCatalog = BUILTIN, pin?: string): string | null {
  const found = issuedPersona(label, pin, catalog);
  if (!found) return null;
  return templateVersion(found.kind, (found.issued ?? catalog.builtin).templates[found.kind]!, true);
}
/**
 * Exact lsa-ad-hoc revisions that could have issued a verified chained ADAM successor under an earlier or
 * current host. The 664a5e72 and ASMA-9561 hosts issued 02a97a78d109, the 068d3869 host issued d2c11a8d1fc4, the prior
 * ASMA-9552 host issued 108802271652 and the prior ASMA-9520 host issued 6897453290bd (all supported and
 * bootstrap); pre-ASMA-9520 af322735f939 predates the chain rule and is deliberately not accepted. Current
 * revisions, compiled or activated for this project, stay eligible.
 */
const ADAM_LINEAGE_ISSUER_REVISIONS = ["ae8e19ad03a8", "02a97a78d109", "d2c11a8d1fc4", "108802271652", "6897453290bd"] as const;
export function adamLineagePersona(label: string, catalog: PromptCatalog = BUILTIN, pin?: string): boolean {
  const known = issuedPersona(label, pin, catalog);
  if (!known || known.kind !== "lsa-ad-hoc") return false;
  if (!known.previous) return true;
  return ADAM_LINEAGE_ISSUER_REVISIONS.some((revision) => label.endsWith(`@${revision}`));
}
/**
 * Exact historical lsa-ad-hoc template provenance, computed from the git blobs at the named commits.
 * Only these issued label forms are recognized; unknown or crossed hashes stay refused. The 14974094 host
 * always issued the supported label in the legacy ADAM workspace and never a bootstrap form.
 */
export type HistoricalPersonaProvenance = {
  kind: "lsa-ad-hoc";
  revision: string;
  commit: string;
  supportsBootstrap: boolean;
  workspace: "ADHOC" | "ADAM";
  recordShape: "adam-v1" | "role-v1" | "role-v2";
};
const HISTORICAL_PERSONAS: readonly HistoricalPersonaProvenance[] = [
  { kind: "lsa-ad-hoc", revision: "c9784085c889", commit: "14974094", supportsBootstrap: false, workspace: "ADAM", recordShape: "adam-v1" },
  { kind: "lsa-ad-hoc", revision: "79da7ff9c079", commit: "bc942520", supportsBootstrap: true, workspace: "ADHOC", recordShape: "role-v1" },
  { kind: "lsa-ad-hoc", revision: "0b42ad887dd2", commit: "bf560440", supportsBootstrap: true, workspace: "ADHOC", recordShape: "role-v2" },
];
export function historicalPersonaProvenance(label: string): HistoricalPersonaProvenance | null {
  for (const entry of HISTORICAL_PERSONAS) {
    if (label === `kontor-lsa-adhoc@${entry.revision}` || (entry.supportsBootstrap && label === `kontor-lsa-adhoc+bootstrap@${entry.revision}`)) return entry;
  }
  return null;
}
function historicalRevisionLabelProblem(label: string): string | null {
  for (const entry of HISTORICAL_PERSONAS) {
    if (label.endsWith(`@${entry.revision}`))
      return `This session's persona label does not match the historical ${entry.kind} revision ${entry.revision} that host issued.`;
  }
  return null;
}
/** The ad-hoc LSA persona, kept for readers of the previous single-persona contract. */
export const PERSONA_VERSION = personaVersion("lsa-ad-hoc", true);
const personaSupport = (provider: string) => PERSONA_PROVIDERS.includes(provider) ? "supported" as const : "unverified" as const;

/** The launch a lead start makes. A non-epic issue is a ticket launch; an epic or an issue-less start keeps its kind. */
export function personaFor(role: CreateRole, start: CreateStart, scope: "ticket" | "epic" = "epic"): PersonaKind {
  if (start === "ad-hoc") return "lsa-ad-hoc";
  if (role === "TPM") return scope === "ticket" ? "tpm-ticket" : "tpm-bound";
  return scope === "ticket" ? "lsa-ticket" : "lsa-bound";
}
export function personaPrompt(kind: PersonaKind, fields: { desk: string; workspace: string; workspaceId: string; topic: string; title: string; key: string | null },
  prompts: ResolvedPrompts = BUILTIN.builtin): string {
  const template = prompts.templates[kind];
  if (template === null) throw new Error(`The ${kind} launch is switched off in session prompts ${prompts.revision.slice(0, 12)}.`);
  return template.replace(/\{(desk|workspace|workspaceId|topic|title|key)\}/g, (_, name: keyof typeof fields) => fields[name] ?? "");
}
export type ReissuedPersona = { text: string; supported: boolean; version: string; revision: string; messages: ResolvedPrompts["messages"] };
function reissueHistoricalPersona(
  labels: Record<string, string>,
  historical: HistoricalPersonaProvenance,
  supported: boolean,
  place: { desk: string; workspace: string; workspaceId: string },
): ReissuedPersona | { refused: string } {
  const refusal = "This session's historical persona fields no longer match the title, scope and workspace that revision issued, so its persona cannot be issued again unchanged.";
  if (place.workspace.trim().toUpperCase() !== historical.workspace) return { refused: refusal };
  if (historical.workspace === "ADAM" && (deskName(place.desk) ?? "").toUpperCase() !== "ADAM") return { refused: refusal };
  const autoTitle = labels[TITLE_AUTO_LABEL] ?? "", parts = autoTitle.split(TITLE_SEPARATOR);
  if (parts.length !== 3) return { refused: refusal };
  const [role, scope, topic] = parts as [string, string, string];
  if (role !== "LSA" || !topic || topicProblem(topic) || titleProblem(autoTitle)
    || (labels.role !== undefined && labels.role !== "LSA")) return { refused: refusal };
  const allowed = ["role", TITLE_AUTO_LABEL, "persona", CREATE_REQUEST_LABEL];
  if (historical.recordShape === "adam-v1") {
    if (scope === CREATE_SCOPE) {
      if (autoTitle !== leadTitle("LSA", null, topic) || labels.epic !== undefined) return { refused: refusal };
    } else {
      if (!selectedIssue(scope) || autoTitle !== leadTitle("LSA", scope, topic) || labels.epic !== scope) return { refused: refusal };
      allowed.push("epic");
    }
  } else {
    if (scope !== CREATE_SCOPE || autoTitle !== leadTitle("LSA", null, topic) || labels.epic !== undefined) return { refused: refusal };
  }
  if (Object.keys(labels).some((key) => isProtectedLabel(key) && !allowed.includes(key)))
    return { refused: "This historical session carries a protected label that revision never issued, so its persona cannot be issued again unchanged." };
  const key = scope === CREATE_SCOPE ? null : scope;
  return {
    text: personaPrompt("lsa-ad-hoc", { ...place, topic, title: autoTitle, key }),
    supported,
    version: personaVersion("lsa-ad-hoc", supported),
    revision: BUILTIN.builtin.revision,
    messages: BUILTIN.builtin.messages,
  };
}
/**
 * A New-session lead's persona, issued again for a takeover successor on `provider` in the same lead workspace.
 * Its kind comes from the persona label and its fields from the `title.auto` the session was created with. A revision
 * this project activated is issued again exactly, whatever is active now; the compiled legacy revisions and the exact
 * historical lsa-ad-hoc revisions are upgraded to the compiled-in default. An unknown revision, a revision of another
 * project, or fields that do not rebuild that title refuse. The live display title is
 * never interpolated: the trusted title.auto (or validated historical structured title) is the only title in the
 * issued instructions. The successor and review keep the operator's display title separately.
 */
export type LegacyAdamPlacement = { epic: string | null };
/** This adapter is specific to a one-off choice. It never changes New session or the meaning of historical receipts. */
export type OpenCodeTakeoverHost = { serverId: string; version: string };
export function dsfTakeoverRoute(provider: string, model: string): boolean {
  return provider === OPENCODE_ROUTE && model === "deepseek/deepseek-flash";
}
export function reissuePersona(labels: Record<string, string>, provider: string, place: { desk: string; workspace: string; workspaceId: string },
  lineage?: { legacyAdamPlacement: LegacyAdamPlacement }, catalog: PromptCatalog = BUILTIN,
  explicit?: { model: string; host: OpenCodeTakeoverHost }): ReissuedPersona | { refused: string } {
  const supported = PERSONA_PROVIDERS.includes(provider) || (!!explicit && dsfTakeoverRoute(provider, explicit.model)
    && !!explicit.host.serverId.trim() && explicit.host.version === "0.21.6");
  for (const key of [labels.epic, labels.ticket]) {
    if (key !== undefined && (!selectedIssue(key) || (catalog.projectKey && !key.startsWith(catalog.projectKey + "-"))))
      return { refused: "The recorded issue is outside this project's prompt binding." };
  }
  const historical = historicalPersonaProvenance(labels.persona ?? "");
  if (historical) return reissueHistoricalPersona(labels, historical, supported, place);
  const historicalProblem = historicalRevisionLabelProblem(labels.persona ?? "");
  if (historicalProblem) return { refused: historicalProblem };
  const pin = labels[PROMPTS_REVISION_LABEL];
  const issuedKind = issuedPersona(labels.persona ?? "", pin, catalog);
  if (!issuedKind) return { refused: "This session's persona is not a revision this project can reissue, so it cannot be issued again unchanged." };
  const kind = issuedKind.kind, prompts = issuedKind.issued ?? catalog.builtin;
  const issue = (fields: { topic: string; title: string; key: string | null }): ReissuedPersona => ({ text: personaPrompt(kind, { ...place, ...fields }, prompts),
    supported, version: templateVersion(kind, prompts.templates[kind]!, supported), revision: prompts.revision, messages: prompts.messages });
  const autoTitle = labels[TITLE_AUTO_LABEL] ?? "", [role, scope, topic] = autoTitle.split(TITLE_SEPARATOR) as [CreateRole, string?, string?];
  const key = scope === CREATE_SCOPE ? null : scope ?? null, start: CreateStart = key ? "from-jira" : "ad-hoc";
  if (key && (!selectedIssue(key) || (catalog.projectKey && !key.startsWith(catalog.projectKey + "-"))))
    return { refused: "The title scope is outside this project's prompt binding." };
  // A successor created by the historical 14974094 ADAM adoption keeps its verified legacy placement only while the
  // caller has positively established the authoritative successor/predecessor receipt chain and current ownership.
  if (lineage) {
    const legacy = lineage.legacyAdamPlacement;
    if (!adamLineagePersona(labels.persona ?? "", catalog, pin) || kind !== "lsa-ad-hoc" || role !== "LSA" || !topic || leadTitle(role, key, topic) !== autoTitle
      || place.workspace.trim().toUpperCase() !== "ADAM" || (deskName(place.desk) ?? "").toUpperCase() !== "ADAM"
      || (labels.role !== undefined && labels.role !== "LSA"))
      return { refused: "This session's persona fields no longer match its created title and lead workspace, so its persona cannot be issued again unchanged." };
    if (key === null) {
      if (labels.epic !== undefined && labels.epic !== legacy.epic)
        return { refused: "This session's historical ADAM scope no longer matches its authoritative canon; reconcile it before takeover." };
    } else if (!selectedIssue(key) || labels.epic !== key || legacy.epic !== key) {
      return { refused: "This session's historical ADAM scope no longer matches its authoritative canon; reconcile it before takeover." };
    }
    const titleIssue = titleProblem(autoTitle);
    if (titleIssue) return { refused: titleIssue };
    return issue({ topic, title: autoTitle, key });
  }
  // A ticket launch is only ever issued for the ticket its labels name; a legacy ticket session keeps its epic kind.
  const ticket = kind === "lsa-ticket" || kind === "tpm-ticket";
  if (ticket && (key === null || labels.ticket !== key))
    return { refused: "This session's ticket persona no longer matches its ticket label, so its persona cannot be issued again unchanged." };
  if (!CREATE_ROLES.includes(role) || !topic || leadTitle(role, key, topic) !== autoTitle || (role === "TPM" && start === "ad-hoc")
    || (labels.role !== undefined && labels.role !== role)
    || personaFor(role, start, ticket ? "ticket" : "epic") !== (kind === "lsa-chat" ? "lsa-ad-hoc" : kind) || leadWorkspaceName(role, start) !== place.workspace.trim().toUpperCase())
    return { refused: "This session's persona fields no longer match its created title and lead workspace, so its persona cannot be issued again unchanged." };
  const titleIssue = titleProblem(autoTitle);
  if (titleIssue) return { refused: titleIssue };
  return issue({ topic, title: autoTitle, key });
}

/** The persona text with no task: for an unverified provider it rides here, and a source summary always does. */
export function bootstrapPrompt(persona: string, source: string | null, supported: boolean, messages: ResolvedPrompts["messages"] = BUILTIN.builtin.messages): string | null {
  const parts: string[] = [];
  if (!supported) parts.push(persona);
  if (source) parts.push(`${messages.handoffIntro}\n${source}`);
  if (!parts.length) return null;
  parts.push(messages.bootstrapNotice);
  return parts.join("\n\n");
}

/**
 * One lead seat, described by its caller. The core never chooses a title, a label set or a lead-workspace
 * allowlist; ASMA-8641's takeover caller reuses it with its own spec.
 */
export type SeatCreateSpec = {
  autoTopic?: true;
  openingChat?: true;
  chatProjectId?: string;
  quick?: { validUntil: number; notice?: string; profile?: CreateOutcome["chatProfile"];
    reselect?: () => Promise<{ model: string; effort: string | null; notice: string } | null>;
    check: () => Promise<string | null> };
  requireSafeMode?: true;
  requestId: string;
  title: string;
  labels: Record<string, string>;
  provider: string;
  model: string;
  effort: string | null;
  modeId: string | null;
  /** Listed provider settings such as Speed and Plan; absent keeps each one's own value. */
  featureValues?: FeatureValues;
  /** The lead workspace the seat belongs in; null asks the core to create it after the intent. */
  workspaceId: string | null;
  /** The desk's anchor workspace, recorded before a missing lead workspace has an id. */
  anchorWorkspaceId: string;
  workspaceName: string;
  /** The desk checkout that scopes the provider catalog. */
  cwd: string;
  /** A takeover's immutable placement; unlike a new lead, it may never adopt a moved workspace. */
  expectedPlacement?: { workspaceId: string; cwd: string; projectId?: string };
  /** A takeover's sealed evidence bounds. Ordinary New session requests have no such bound. */
  effectValidity?: { route: { observedAt: string; validUntil: string }; continuity: { observedAt: string; validUntil: string } };
  /** Creates the missing lead workspace and reads it back; null when it already exists. */
  createWorkspace: (() => Promise<{ id: string; cwd: string }>) | null;
  /** Re-validates the target at create time; null when it still matches. */
  revalidate: (() => Promise<string | null>) | null;
  folder?: { token: string; verify: () => Promise<void> };
  persona: { text: string; supported: boolean; acceptance?: { host: OpenCodeTakeoverHost; reply: string } };
  /** A bootstrap-only first message, never a task. */
  bootstrap: string | null;
};
export type SeatCreateOutcome = CreateOutcome;
export type SeatCreatePlan = { spec: SeatCreateSpec; sourceSummary: z.infer<typeof summaryPinSchema> | null; workstreamResolution?: CreateWorkstreamResolution } | { refused: string; requestId: string; title: string; profile?: CreateOutcome["chatProfile"] };
export type SeatCreateBuilder = () => Promise<SeatCreatePlan>;
export type SeatCreate = (requestId: string, build: SeatCreateBuilder) => Promise<SeatCreateOutcome>;

/** Checks the selector's bound and the owner receipt's bound, without evaluating or selecting any route. */
export function effectValidityProblem(spec: SeatCreateSpec): string | null {
  if (!spec.effectValidity) return null;
  const now = Date.now();
  for (const [kind, bound] of Object.entries(spec.effectValidity)) {
    const start = Date.parse(bound.observedAt), end = Date.parse(bound.validUntil);
    if (!Number.isFinite(start) || !Number.isFinite(end) || now < start || now > end)
      return kind === "route" ? "The selected route's health evidence expired or is dated in the future. No further takeover effect was dispatched."
        : "Its owner/wake continuity receipt is stale or dated in the future. No further takeover effect was dispatched.";
  }
  return null;
}

const EXPECTED_CHECKOUT_CHANGED = "The expected checkout or workspace changed. No successor will be dispatched.";
function placementProblem(spec: SeatCreateSpec, workspace: PaseoWorkspace | null): string | null {
  if (spec.folder && (!workspace || !matchesFolder(spec.folder.token, workspace, spec.cwd)))
    return "The selected project workspace changed. Refresh the project before starting.";
  const expected = spec.expectedPlacement;
  return expected && (spec.workspaceId !== expected.workspaceId || spec.cwd !== expected.cwd || !workspace || workspace.archivingAt
    || (expected.projectId !== undefined && workspace.projectId !== expected.projectId) || workspace.id !== expected.workspaceId || workspace.workspaceDirectory !== expected.cwd
    || (workspace.title ?? workspace.name ?? "").trim().toUpperCase() !== spec.workspaceName.toUpperCase()) ? EXPECTED_CHECKOUT_CHANGED : null;
}
/** Used at the retirement and dispatch boundaries; the expected placement is durable data in the reviewed spec. */
export async function expectedPlacementProblem(client: { workspaces: { ref(id: string): Pick<WorkspaceHandle, "refresh"> } }, spec: SeatCreateSpec): Promise<string | null> {
  if (!spec.expectedPlacement) return null;
  try { return placementProblem(spec, await client.workspaces.ref(spec.expectedPlacement.workspaceId).refresh()); }
  catch { return "The expected checkout could not be read. No successor will be dispatched."; }
}

const recordSchema = z.object({
  request: z.object({
    requestId: z.string().uuid(), title: z.string(), cwd: z.string(), workspaceId: z.string().min(1).max(200),
    labels: z.record(z.string(), z.string()), provider: z.string(), model: z.string(), effort: z.string().nullable(), modeId: z.string().nullable(), featureValues: featureValuesSchema.optional(), at: z.string(),
  }).passthrough(),
  outcome: createOutcomeSchema.nullable(),
});
export type CreateRecord = z.infer<typeof recordSchema>;

const errorText = (error: unknown) => error instanceof Error ? error.message : String(error);

export async function allPages<T>(read: (cursor: string | undefined) => Promise<Page<T>>): Promise<T[]> {
  const rows: T[] = [], cursors = new Set<string>();
  let cursor: string | undefined;
  for (let page = 0; page < 1_000; page++) {
    const result = await read(cursor);
    rows.push(...result.entries);
    if (!result.pageInfo.hasMore) return rows;
    const next = result.pageInfo.nextCursor;
    if (!next || cursors.has(next)) throw new Error("The host returned an incomplete list.");
    cursors.add(next); cursor = next;
  }
  throw new Error("The host list exceeded the bounded page walk.");
}

export type DeskInventory = Omit<CreateDesk, "cwd"> & { cwd: string; anchorWorkspaceId: string };
type Checkout = { cwd: string; id: string };
type DeskGroup = { projectId: string; project: string; desk: string; adam: Checkout | null; leadCheckout: Checkout | null; lead: Record<LeadWorkspace, string | null> };

/** The desks' workspaces grouped by project; a project root is never a checkout. */
function deskGroups(workspaces: readonly PaseoWorkspace[]): DeskGroup[] {
  const groups = new Map<string, DeskGroup>();
  for (const workspace of workspaces) {
    if (workspace.archivingAt || !workspace.projectId) continue;
    const project = workspace.projectCustomName ?? workspace.projectDisplayName ?? "", desk = deskName(project);
    if (!desk) continue;
    const group = groups.get(workspace.projectId) ?? { projectId: workspace.projectId, project, desk, adam: null, leadCheckout: null, lead: { ADHOC: null, LSA: null, TPM: null } };
    const name = (workspace.title ?? workspace.name ?? "").trim().toUpperCase();
    const lead = name === "ADHOC" || name === "LSA" || name === "TPM";
    if (workspace.workspaceDirectory) {
      const checkout = { cwd: workspace.workspaceDirectory, id: workspace.id };
      if (name === "ADAM") group.adam ??= checkout;
      if (lead) group.leadCheckout ??= checkout;
    }
    if (lead) group.lead[name as LeadWorkspace] = workspace.id;
    groups.set(workspace.projectId, group);
  }
  return [...groups.values()];
}

/**
 * Every native desk project, its checkout, and its lead workspaces by kind; `DESK • ADAM` first.
 * The checkout is the ADAM workspace when one exists, else a lead workspace. A ticket `TSW` worktree and the
 * non-git project root are never a checkout, so a desk without either is not offered for creation.
 */
export function desksOf(workspaces: readonly PaseoWorkspace[]): DeskInventory[] {
  return deskGroups(workspaces).flatMap((group) => {
    const checkout = group.adam ?? group.leadCheckout;
    return checkout ? [{ projectId: group.projectId, project: group.project, desk: group.desk, kind: deskKind(group.desk), cwd: checkout.cwd, anchorWorkspaceId: checkout.id, lead: group.lead }] : [];
  }).sort((left, right) => Number(right.kind === "adam") - Number(left.kind === "adam") || left.project.localeCompare(right.project));
}

/** A desk with neither an ADAM nor a lead checkout cannot host a new session; adoption creates its lead workspaces first. */
export function deskCheckoutProblem(workspaces: readonly PaseoWorkspace[], projectId: string): string | null {
  const group = deskGroups(workspaces).find((entry) => entry.projectId === projectId);
  return group && !group.adam && !group.leadCheckout ? "This desk has no checkout; create the lead workspaces through adoption first." : null;
}

/** The desks a form can offer, without the internal anchor identity. */
export function deskProjects(workspaces: readonly PaseoWorkspace[]): CreateOptions["desks"] {
  return desksOf(workspaces).map(({ anchorWorkspaceId: _anchor, ...desk }) => desk);
}

export { createProviders };

/** Each requested field or required creation state the host's readback does not show; empty when it matches. */
export function readbackDifferences(agent: Agent, request: CreateRecord["request"]): string[] {
  const differences: string[] = [];
  if (agent.title !== request.title) differences.push(`Title reads “${agent.title ?? "none"}”.`);
  if (agent.workspaceId !== request.workspaceId) differences.push("Placed outside the chosen workspace.");
  if (agent.cwd !== request.cwd) differences.push("Working directory differs from the chosen workspace.");
  for (const [key, value] of Object.entries(request.labels)) if (agent.labels?.[key] !== value) differences.push(`Label ${key} reads ${agent.labels?.[key] ?? "missing"}.`);
  // Protected scope and provenance must be pinned in both directions; harmless host metadata is never authority.
  for (const key of Object.keys(agent.labels ?? {}))
    if (isProtectedLabel(key) && !Object.prototype.hasOwnProperty.call(request.labels, key))
      differences.push(`Unexpected label ${key} reads ${agent.labels?.[key] ?? "missing"}.`);
  if (agent.provider !== request.provider) differences.push(`Provider reads ${agent.provider}.`);
  const model = agent.model ?? agent.runtimeInfo?.model ?? null;
  if (model !== request.model) differences.push(`Model reads ${model ?? "not reported yet"}.`);
  const mode = agent.currentModeId ?? agent.runtimeInfo?.modeId ?? null;
  if (request.modeId !== null && mode !== request.modeId) differences.push(`Mode reads ${mode ?? "not reported yet"}.`);
  const effort = agent.effectiveThinkingOptionId ?? agent.runtimeInfo?.thinkingOptionId ?? null;
  if (request.effort !== null && effort !== request.effort) differences.push(`Effort reads ${effort ?? "not reported yet"}.`);
  for (const [key, value] of Object.entries(request.featureValues ?? {})) {
    const feature = agent.features?.find((entry) => entry.id === key);
    if (feature?.value !== value) differences.push(`${feature?.label ?? key} reads ${feature?.value ?? "not reported yet"}.`);
  }
  if (agent.archivedAt) differences.push("Already archived.");
  // Host snapshots report `background` as an optional boolean; absence and false are foreground.
  if (agent.background) differences.push("Background reads true.");
  return differences;
}

const CREATION_MISMATCH = "This session no longer matches its verified creation record. Its owner must reconcile that before takeover.";
const HISTORICAL_OUTCOME_KEYS = ["agentId", "checkedAt", "differences", "message", "persona", "requestId", "state", "title", "workspaceId"].sort();
const ROLE_RECORD_KEYS = ["requestId", "title", "cwd", "workspaceId", "labels", "provider", "model", "effort", "modeId", "at"];
const ADAM_RECORD_KEYS = ["requestId", "topic", "workspaceId", "provider", "model", "effort", "modeId", "title", "cwd", "labels", "at"];
const ROLE_V2_OPTIONAL_KEYS = ["featureValues", "sourceSummary", "bootstrapPrompt"];

/** Exact creation and receipt shape validation for an issued historical lsa-ad-hoc revision. */
function historicalRecordProblem(record: CreateRecord, provenance: HistoricalPersonaProvenance, agentId: string): string | null {
  const request = record.request, outcome = record.outcome;
  if (!outcome || typeof outcome !== "object" || Object.keys(outcome).sort().join("\0") !== HISTORICAL_OUTCOME_KEYS.join("\0"))
    return "Its historical creation outcome shape does not match the receipt this host issued.";
  if (outcome.state !== "verified" || outcome.requestId !== request.requestId || outcome.agentId !== agentId
    || outcome.title !== request.title || outcome.workspaceId !== request.workspaceId || !Array.isArray(outcome.differences) || outcome.differences.length
    || outcome.persona !== (PERSONA_PROVIDERS.includes(request.provider) ? "supported" : "unverified"))
    return "Its historical creation outcome does not match the verified receipt this host issued.";
  const keys = Object.keys(request);
  const allowed = provenance.recordShape === "adam-v1" ? ADAM_RECORD_KEYS
    : provenance.recordShape === "role-v1" ? ROLE_RECORD_KEYS : [...ROLE_RECORD_KEYS, ...ROLE_V2_OPTIONAL_KEYS];
  const required = provenance.recordShape === "adam-v1" ? ADAM_RECORD_KEYS : ROLE_RECORD_KEYS;
  if (keys.some((key) => !allowed.includes(key)) || required.some((key) => !Object.prototype.hasOwnProperty.call(request, key))
    || !request.labels || typeof request.labels !== "object" || Array.isArray(request.labels)
    || Object.values(request.labels).some((value) => typeof value !== "string"))
    return "Its historical creation request shape does not match the record this host issued.";
  if (provenance.recordShape === "role-v2") {
    if (request.featureValues !== undefined && !featureValuesSchema.safeParse(request.featureValues).success)
      return "Its historical creation feature settings do not match the record this host issued.";
    if (request.bootstrapPrompt !== undefined && typeof request.bootstrapPrompt !== "string")
      return "Its historical saved-summary receipt is incomplete.";
    if (request.sourceSummary !== undefined && (!summaryPinSchema.safeParse(request.sourceSummary).success || typeof request.bootstrapPrompt !== "string"))
      return "Its historical saved-summary receipt is incomplete.";
  }
  const labels = request.labels, persona = labels.persona ?? "";
  const expectedPersona = `kontor-lsa-adhoc${provenance.recordShape !== "adam-v1" && !PERSONA_PROVIDERS.includes(request.provider) ? "+bootstrap" : ""}@${provenance.revision}`;
  if (persona !== expectedPersona)
    return "Its historical persona label does not match the provider revision this host issued.";
  const auto = labels[TITLE_AUTO_LABEL] ?? "", parts = auto.split(TITLE_SEPARATOR);
  if (parts.length !== 3 || parts[0] !== "LSA" || parts[1] !== CREATE_SCOPE || !parts[2] || topicProblem(parts[2]) || auto !== leadTitle("LSA", null, parts[2]))
    return "Its historical creation title.auto is not the ADHOC LSA title that revision issued.";
  if (provenance.recordShape === "adam-v1" && (typeof request.topic !== "string" || request.topic !== parts[2]))
    return "Its historical creation topic does not match the title that revision issued.";
  const expected = { role: "LSA", [TITLE_AUTO_LABEL]: auto, persona, [CREATE_REQUEST_LABEL]: request.requestId };
  if (protectedLabelDifference(labels, expected))
    return "Its historical creation labels do not match the scope and provenance that revision issued.";
  return null;
}
export type VerifiedHistoricalCreation = { provenance: HistoricalPersonaProvenance; request: CreateRecord["request"] };
/** Validates a stored historical creation receipt without reading a live session (also usable for retired predecessors). */
export function verifiedHistoricalCreation(record: CreateRecord, agentId: string): VerifiedHistoricalCreation | { refused: string } {
  if (!record.request || typeof record.request !== "object" || !record.request.labels || typeof record.request.labels !== "object")
    return { refused: `${CREATION_MISMATCH} Its historical creation receipt is unreadable.` };
  if (Object.keys(record.request).some(isProtectedLabel))
    return { refused: `${CREATION_MISMATCH} Its provenance carries an unexpected protected field.` };
  const provenance = historicalPersonaProvenance(record.request.labels.persona ?? "");
  if (!provenance) return { refused: `${CREATION_MISMATCH} Its historical persona is not a supported verified revision.` };
  const problem = historicalRecordProblem(record, provenance, agentId);
  if (problem) return { refused: `${CREATION_MISMATCH} ${problem}` };
  return { provenance, request: record.request };
}
function keyedHistoricalAuto(labels: Record<string, string>): { key: string; topic: string; autoTitle: string } | null {
  const autoTitle = labels[TITLE_AUTO_LABEL] ?? "", parts = autoTitle.split(TITLE_SEPARATOR);
  if (parts.length !== 3) return null;
  const [role, key, topic] = parts as [string, string, string];
  if (role !== "LSA" || !key || !selectedIssue(key) || !topic || topicProblem(topic) || titleProblem(autoTitle)
    || leadTitle("LSA", key, topic) !== autoTitle) return null;
  return { key, topic, autoTitle };
}
/**
 * Validates an archived historical session's own protected scope against its verified creation receipt. The only
 * accepted difference is the exact 14974094 self-promotion shape: the recorded ADHOC title.auto becomes the matching
 * keyed title.auto and an extra epic label equal to its key. Any other protected drift refuses the chain.
 */
export function historicalLiveLabelsProblem(request: CreateRecord["request"], live: Record<string, string> | null | undefined): string | null {
  const recordProtected = protectedLabels(request.labels);
  if (protectedLabelDifference(live, recordProtected) === null) return null;
  const labels = live ?? {}, keyed = keyedHistoricalAuto(labels);
  if (!keyed) return "Its live protected labels do not match its verified creation receipt.";
  const transformed = { ...recordProtected, [TITLE_AUTO_LABEL]: keyed.autoTitle, epic: keyed.key };
  if (labels.role !== "LSA" || labels.epic !== keyed.key || labels.persona !== request.labels.persona
    || labels[CREATE_REQUEST_LABEL] !== request.requestId
    || protectedLabelDifference(labels, transformed) !== null)
    return "Its live protected labels do not match its verified creation receipt.";
  return null;
}
export type ReconciledCreation = {
  request: CreateRecord["request"];
  historical?: HistoricalPersonaProvenance;
  /** The 14974094 self-promotion shape: raw labels/titles are a claim only, never authoritative ownership. */
  legacySelfPromotion?: { revision: "c9784085c889"; epic: string; autoTitle: string };
};
/**
 * Reconciles a verified creation record for a supported takeover readback. Only the operator's current title
 * and the session's current runtime route are mutable; workspace, checkout, creation labels (title.auto, role,
 * persona and request), parent, archived state and record identity stay exact. The one historical exception is
 * the 14974094 self-promotion shape (epic label plus matching keyed title.auto), which is returned as an
 * unverified claim for the caller to establish from authoritative canonical ownership. The returned request
 * carries the observed values so the caller can pin them into the review and revalidate them before any effect.
 */
export async function reconciledCreationReadback(root: string, record: CreateRecord, agent: Agent): Promise<ReconciledCreation | { refused: string }> {
  if (Object.keys(record.request).some(isProtectedLabel))
    return { refused: `${CREATION_MISMATCH} Its provenance carries an unexpected protected field.` };
  const personaLabel = record.request.labels.persona ?? "";
  const provenance = historicalPersonaProvenance(personaLabel) ?? undefined;
  if (!provenance) {
    const historicalProblem = historicalRevisionLabelProblem(personaLabel);
    if (historicalProblem) return { refused: `${CREATION_MISMATCH} ${historicalProblem}` };
  }
  if (provenance) {
    const problem = historicalRecordProblem(record, provenance, agent.id);
    if (problem) return { refused: `${CREATION_MISMATCH} ${problem}` };
  }
  if (Object.prototype.hasOwnProperty.call(record.request, "topic") && provenance?.recordShape !== "adam-v1")
    return { refused: `${CREATION_MISMATCH} Its legacy creation record shape is not a supported historical receipt.` };
  const titled = await reconciledTitleRequest(root, record, agent);
  if (!titled) return { refused: CREATION_MISMATCH };
  let expectedLabels = titled.labels;
  let legacySelfPromotion: ReconciledCreation["legacySelfPromotion"];
  if (provenance?.recordShape === "adam-v1") {
    const recordLabels = record.request.labels, recordProtected = protectedLabels(recordLabels);
    if (protectedLabelDifference(agent.labels, recordProtected) !== null) {
      const keyed = keyedHistoricalAuto(agent.labels ?? {});
      const transformed = keyed ? { ...recordProtected, [TITLE_AUTO_LABEL]: keyed.autoTitle, epic: keyed.key } : null;
      if (!keyed || !transformed || agent.labels?.role !== "LSA" || agent.labels?.epic !== keyed.key
        || agent.labels?.persona !== recordLabels.persona || agent.labels?.[CREATE_REQUEST_LABEL] !== record.request.requestId
        || protectedLabelDifference(agent.labels, transformed) !== null)
        return { refused: `${CREATION_MISMATCH} Its legacy scope labels do not match its verified creation record; reconcile them before takeover.` };
      legacySelfPromotion = { revision: "c9784085c889", epic: keyed.key, autoTitle: keyed.autoTitle };
      expectedLabels = { ...recordLabels, [TITLE_AUTO_LABEL]: keyed.autoTitle, epic: keyed.key };
    }
  }
  const provider = typeof agent.provider === "string" && agent.provider.trim() ? agent.provider : null;
  const rawModel = agent.model ?? agent.runtimeInfo?.model ?? null;
  const model = typeof rawModel === "string" && rawModel.trim() ? rawModel : null;
  const mode = agent.currentModeId ?? agent.runtimeInfo?.modeId ?? null;
  const effort = agent.effectiveThinkingOptionId ?? agent.runtimeInfo?.thinkingOptionId ?? null;
  if (!provider || !model || (mode !== null && (typeof mode !== "string" || !mode.trim()))
    || (effort !== null && (typeof effort !== "string" || !effort.trim())))
    return { refused: `${CREATION_MISMATCH} Its current route cannot be read.` };
  const expectedParent = record.request.labels["paseo.parent-agent-id"] ?? null;
  if (parent(agent) !== expectedParent)
    return { refused: `${CREATION_MISMATCH} Its parent or supervisor changed.` };
  const { featureValues: _featureValues, ...base } = titled;
  const reconciled: CreateRecord["request"] = { ...base, labels: expectedLabels, provider, model, modeId: mode, effort };
  // The visible name decides the chat key; a missing or different jira.issue label is repaired by Kontor, not here.
  const readbackLabels = { ...expectedLabels };
  delete readbackLabels["jira.issue"];
  if (readbackDifferences(agent, { ...reconciled, labels: readbackLabels }).length) return { refused: CREATION_MISMATCH };
  return { request: reconciled, ...(provenance ? { historical: provenance } : {}), ...(legacySelfPromotion ? { legacySelfPromotion } : {}) };
}

/** The select and toggle settings the host lists for one model in a checkout; a failed read is a problem, never an empty list. */
export async function createFeatures(client: Pick<CreateClient, "providers">, cwd: string, choice: Pick<SeatCreateSpec, "provider" | "model" | "modeId" | "effort">): Promise<{ features: CreateFeature[]; problem: string | null }> {
  const result = await client.providers.listFeatures({ provider: `${choice.provider}/${choice.model}`, cwd, ...(choice.modeId ? { modeId: choice.modeId } : {}), ...(choice.effort ? { thinkingOptionId: choice.effort } : {}) });
  if (result.error) return { features: [], problem: result.error };
  const features = (result.features ?? []).map((feature): CreateFeature => feature.type === "toggle"
    ? { type: "toggle", id: feature.id, label: feature.label, value: feature.value }
    : { type: "select", id: feature.id, label: feature.label, value: feature.value, options: feature.options.map((option) => ({ id: option.id, label: option.label, isDefault: option.isDefault === true })) });
  // A listed setting the host protocol cannot carry is refused here, before the picker can offer it for sending.
  for (const feature of features) {
    const idProblem = settingIdProblem(feature.id);
    if (idProblem) return { features: [], problem: idProblem };
  }
  return { features, problem: null };
}

/** One live Jira search through asma-cli; a failure is distinct from an empty result. */
export type JiraSearchInput = { query: string; issueClass: JiraIssueClass | null; openOnly: boolean };
export type JiraSearchResult = { issues: JiraIssue[]; hasMore: boolean; nextPageToken: string | null; failure: string | null };
export type JiraSearch = (input: JiraSearchInput) => Promise<JiraSearchResult>;
const jiraSearchOutput = z.object({
  issues: z.array(jiraIssueSchema),
  hasMore: z.boolean(),
  nextPageToken: z.string().nullable().optional(),
}).strict();
const executeFile = promisify(execFile);

/** The CLI arguments for one search; the 50 cap is applied before the result ever reaches the picker. */
export function jiraSearchArgs(input: JiraSearchInput): string[] {
  return ["jira", "search", "--query", input.query, "--limit", "50",
    ...(input.issueClass ? ["--class", input.issueClass] : []), ...(input.openOnly ? [] : ["--all"])];
}

/** Parse the CLI page without dropping its identity, timestamp or continuation fields. */
export function parseJiraSearchOutput(stdout: string): Omit<JiraSearchResult, "failure"> {
  const parsed = jiraSearchOutput.parse(JSON.parse(stdout));
  return { issues: parsed.issues, hasMore: parsed.hasMore, nextPageToken: parsed.nextPageToken ?? null };
}

type JiraExecute = (file: string, args: readonly string[], options: { timeout: number; maxBuffer: number; encoding: "utf8"; env: NodeJS.ProcessEnv }) => Promise<{ stdout: string }>;
type AsmaCommand = () => Promise<string>;

/** The CLI boundary, injectable so the contract can be tested without a live Jira or a child process. */
export async function runJiraSearch(input: JiraSearchInput, execute: JiraExecute = executeFile, command: AsmaCommand = resolveAsmaCommand): Promise<JiraSearchResult> {
  let file: string;
  try { file = await command(); }
  catch (error) { return { issues: [], hasMore: false, nextPageToken: null, failure: errorText(error) }; }
  try {
    const { stdout } = await execute(file, jiraSearchArgs(input), { timeout: 15_000, maxBuffer: MAX_BYTES, encoding: "utf8", env: asmaEnvironment(file) });
    return { ...parseJiraSearchOutput(stdout), failure: null };
  } catch (error) { return { issues: [], hasMore: false, nextPageToken: null, failure: errorText(error) }; }
}

export const asmaJiraSearch: JiraSearch = (input) => runJiraSearch(input);

/** The source session's last assistant message is its handoff summary; null when it wrote none. */
export async function sourceSummary(client: { agents: { ref(id: string): Pick<AgentHandle, "timeline"> } }, agentId: string): Promise<string | null> {
  const page = await client.agents.ref(agentId).timeline.refetch({ limit: 100, direction: "tail" });
  if ("error" in page && page.error) throw new Error("The source summary could not be refreshed.");
  for (let index = page.entries.length - 1; index >= 0; index--) {
    const item = page.entries[index]!.item;
    if (item.type === "assistant_message" && item.text.trim()) return item.text.trim();
  }
  return null;
}

/** Tail read used to prove bootstrap delivery; a match outside this window stays unverified. */
export const BOOTSTRAP_TIMELINE_TAIL_LIMIT = 20;

const HANDOFF_BOOTSTRAP_MARKER = "Handoff summary from the source session";

export type BootstrapDeliveryProof =
  | { state: "proven" }
  | { state: "missing" }
  | { state: "unreadable" }
  | { state: "tail_bounded"; limit: number };

/** Host-timeline proof that the exact bootstrap prompt was delivered within the tail window. */
export async function proveBootstrapDeliveredOnTimeline(client: { agents: { ref(id: string): Pick<AgentHandle, "timeline"> } }, agentId: string, bootstrap: string): Promise<BootstrapDeliveryProof> {
  try {
    const page = await client.agents.ref(agentId).timeline.refetch({ limit: BOOTSTRAP_TIMELINE_TAIL_LIMIT, direction: "tail" });
    if (page && "error" in page && page.error) return { state: "unreadable" };
    if (page?.entries.some((entry) => entry.item.type === "user_message" && entry.item.text === bootstrap)) return { state: "proven" };
    const pageInfo = page && "pageInfo" in page ? page.pageInfo as { hasMore?: boolean } | undefined : undefined;
    if (page && (page.entries.length >= BOOTSTRAP_TIMELINE_TAIL_LIMIT || pageInfo?.hasMore)) return { state: "tail_bounded", limit: BOOTSTRAP_TIMELINE_TAIL_LIMIT };
    return { state: "missing" };
  } catch { return { state: "unreadable" }; }
}

export function bootstrapRequiresDeliveryProof(request: CreateRecord["request"]): boolean {
  if (summaryPinSchema.safeParse(request.sourceSummary).success) return true;
  const bootstrap = typeof request.bootstrapPrompt === "string" ? request.bootstrapPrompt : null;
  return !!bootstrap?.includes(HANDOFF_BOOTSTRAP_MARKER);
}

export const SUMMARY_DELIVERY_NOT_VERIFIED = "Summary delivery is not verified on the host timeline.";

function bootstrapDeliveryMessage(proof: BootstrapDeliveryProof): string {
  if (proof.state === "tail_bounded") {
    return `${SUMMARY_DELIVERY_NOT_VERIFIED} The bootstrap was not found in the last ${proof.limit} timeline entries read from the tail. Check again or reconcile on the host.`;
  }
  if (proof.state === "unreadable") return `${SUMMARY_DELIVERY_NOT_VERIFIED} The bootstrap timeline could not be read. Check again.`;
  return `${SUMMARY_DELIVERY_NOT_VERIFIED} Do not treat the summary as attached; Check again after the host shows the bootstrap.`;
}

class WorkspaceCreateError extends Error {
  constructor(message: string, readonly mayExist: boolean) { super(message); }
}

/** Create a missing lead workspace on the desk and read back its id, name, project and directory. */
async function createLeadWorkspace(client: CreateClient, desk: DeskInventory, name: LeadWorkspace, requestId: string): Promise<{ id: string; cwd: string }> {
  const idempotencyKey = `workspace:${requestId}`;
  let refused = false, observedId: string | null = null;
  const verify = (snapshot: PaseoWorkspace | null, id: string): { id: string; cwd: string } => {
    if (!snapshot || !id || snapshot.id !== id || snapshot.archivingAt || snapshot.projectId !== desk.projectId ||
      (snapshot.title ?? snapshot.name ?? "").trim().toUpperCase() !== name || snapshot.workspaceDirectory !== desk.cwd) {
      throw new WorkspaceCreateError(`The ${name} workspace on ${desk.project} did not read back with its name, project and working directory.`, true);
    }
    return { id: snapshot.id, cwd: snapshot.workspaceDirectory };
  };
  let handle;
  try {
    handle = await client.workspaces.create({ source: { kind: "directory", path: desk.cwd, projectId: desk.projectId }, title: name,
      idempotencyKey, onEvent(snapshot) {
        if (snapshot.kind !== "workspace" || snapshot.idempotencyKey !== idempotencyKey) return;
        // The daemon reserves an ID before provisioning. Only its explicit no-effect result settles a refusal.
        observedId = snapshot.workspaceId;
        refused = snapshot.phase === "failed" && snapshot.failedStage === "workspace" && snapshot.outcomeUnknown === false && !snapshot.workspace;
      } });
  } catch (error) {
    if (refused) throw new WorkspaceCreateError(`The host refused the ${name} workspace: ${errorText(error)}.`, false);
    // A timed-out create can finish even after repeated empty reads. Never adopt a same-named sibling.
    const rows = await allPages((cursor) => client.workspaces.list({ page: { limit: 200, ...(cursor ? { cursor } : {}) } }));
    const matches = rows.filter(w => !w.archivingAt && w.projectId === desk.projectId && (w.title ?? w.name).trim().toUpperCase() === name);
    if (observedId && matches.length === 1) return verify(matches[0]!, observedId);
    throw new WorkspaceCreateError(`The host did not confirm the ${name} workspace: ${errorText(error)}.`, true);
  }
  return verify(await handle.refresh(), handle.id);
}

// shortcut: one plugin worker owns the state root; add an inter-process fence if the host supports concurrent workers.
let queue: Promise<unknown> = Promise.resolve();
export function serial<T>(step: () => Promise<T>): Promise<T> {
  const next = queue.then(step);
  queue = next.catch(() => {});
  return next;
}

/**
 * Host-local durable intents: a request is written before its dispatch, and its outcome after. An unsettled
 * request blocks the next creation until a Check settles it; nothing is ever re-dispatched.
 */
export function createSessionCreateService(client: CreateClient, root: string, switchFile: string, answerMs = CREATE_ANSWER_MS, jira: JiraSearch = asmaJiraSearch, summaryRoot = summaryStateRoot(),
  /** The OpenCode configuration host reads; a test injects them so it never reads the machine it runs on. */
  hostConfig: HostConfigDeps = {}, defaults?: ChatDefaults, selectChat = chatRoute, library?: LibraryReader,
  /** The session prompts per Paseo project; the default is the compiled-in revision, so a test never reads host state. */
  readPrompts: PromptReader = builtinPrompts,
  /** Kontor-only workstream matching at epic/top-level creation; the production entry passes the configured resolver. */
  resolveWorkstream: (input: RootWorkstreamInput) => Promise<RootWorkstreamResolution> = createRootWorkstreamResolver()) {
  const path = (requestId: string) => join(root, `${requestId}.json`);
  async function readRecord(requestId: string): Promise<CreateRecord | null> {
    try { return recordSchema.parse(JSON.parse(await readFile(path(requestId), "utf8"))); }
    catch (error) { if (error instanceof Error && "code" in error && error.code === "ENOENT") return null; throw error; }
  }
  async function writeRecord(record: CreateRecord) {
    await mkdir(root, { recursive: true, mode: 0o700 });
    const temporary = `${path(record.request.requestId)}.tmp`;
    const file = await open(temporary, "w", 0o600);
    try { await file.writeFile(JSON.stringify(record)); await file.sync(); } finally { await file.close(); }
    await rename(temporary, path(record.request.requestId));
  }
  async function settle(record: CreateRecord, result: CreateOutcome): Promise<CreateOutcome> {
    await writeRecord({ ...record, outcome: result });
    return result;
  }
  /** The first request whose effect is not settled; an unreadable record also blocks, since it may be one. */
  async function unsettled(): Promise<CreateOutcome | null> {
    let names: string[];
    try { names = (await readdir(root)).filter((name) => /^[0-9a-f-]{36}\.json$/i.test(name)).sort(); }
    catch (error) { if (error instanceof Error && "code" in error && error.code === "ENOENT") return null; throw error; }
    // Overlap disk reads without caching a clean result or changing the first blocking record.
    const batch = 8;
    for (let i = 0; i < names.length; i += batch) {
      const records = await Promise.all(names.slice(i, i + batch).map(name => readRecord(name.slice(0, -5)).catch(() => null)));
      for (const record of records) {
        if (!record) throw new Error("A creation record on the host cannot be read, so no new creation is allowed. The operator inspects Kontor's session-create state on the host.");
        if (!record.outcome || record.outcome.state === "unknown") return record.outcome ?? outcome(record, "unknown", null, "This creation was dispatched and its effect is not settled. Do not retry; Check reads the host for it.");
      }
    }
    return null;
  }
  function outcome(record: Pick<CreateRecord, "request">, state: CreateOutcome["state"], agentId: string | null, message: string, differences: string[] = []): CreateOutcome {
    return { requestId: record.request.requestId, state, title: record.request.title, agentId, workspaceId: record.request.workspaceId, message, differences,
      ...(typeof record.request.routeNotice === "string" ? { routeNotice: record.request.routeNotice } : {}),
      persona: record.request.takeoverSystemPrompt === true ? "supported" : personaSupport(record.request.provider), checkedAt: new Date().toISOString() };
  }
  function refusedOutcome(requestId: string, title: string, message: string): CreateOutcome {
    return { requestId, state: "refused", title, agentId: null, workspaceId: null, message: `${message} Nothing was created.`, differences: [],
      persona: "supported", checkedAt: new Date().toISOString() };
  }
  async function readback(record: CreateRecord, agentId: string): Promise<CreateOutcome> {
    let found;
    try { found = await client.agents.ref(agentId).refresh(); }
    catch (error) { return outcome(record, "unknown", agentId, `The host replied that it created this session, but reading it back failed: ${errorText(error)}. Check reads it again.`); }
    if (!found || found.agent.id !== agentId) return outcome(record, "unknown", agentId, "The host replied that it created this session, but an exact read returned no such session. Check reads it again.");
    const differences = readbackDifferences(found.agent, record.request);
    if (typeof record.request.folderToken === "string") {
      const workspace = await client.workspaces.ref(record.request.workspaceId).refresh().catch(() => null);
      if (!workspace) return outcome(record, "unknown", agentId, "The project workspace could not be verified. Check again.", differences);
      // The operator can change the sidebar selection after dispatch. Check the recorded
      // destination on this host, even when the workspace still reports the same path.
      const hostId = (await library?.().catch(() => undefined))?.hostId;
      const current = hostId ? await folderIdentity(hostId, record.request.cwd).catch(() => null) : null;
      if (!current) return outcome(record, "unknown", agentId, "The project folder could not be verified. Check again.", differences);
      if (!current.includes(folderId(record.request.folderToken)) || !matchesFolder(record.request.folderToken, workspace, record.request.cwd))
        differences.push("The project or workspace differs from the selected placement.");
    }
    const pin = summaryPinSchema.safeParse(record.request.sourceSummary);
    const needsDelivery = bootstrapRequiresDeliveryProof(record.request);
    const bootstrap = typeof record.request.bootstrapPrompt === "string" ? record.request.bootstrapPrompt : null;
    if (needsDelivery) {
      if (!bootstrap) {
        return outcome(record, "unknown", agentId, `Created: the request expected a bootstrap summary but none was recorded. ${SUMMARY_DELIVERY_NOT_VERIFIED} Check again.`, differences);
      }
      const proof = await proveBootstrapDeliveredOnTimeline(client, agentId, bootstrap);
      if (proof.state !== "proven") {
        const lead = differences.length
          ? "Created with differences: the host's readback does not match every requested field."
          : "Created: the host session matches the request configuration.";
        const state = differences.length ? "differences" as const : "unknown" as const;
        return outcome(record, state, agentId, `${lead} ${bootstrapDeliveryMessage(proof)}`, differences);
      }
      if (pin.success) {
        try {
          const revision = await readPinnedSummary(summaryRoot, pin.data);
          if (!bootstrap.includes(revision.text)) {
            return outcome(record, "unknown", agentId, `Created: the host timeline shows a bootstrap message, but not the exact saved summary r${revision.revision} text. ${SUMMARY_DELIVERY_NOT_VERIFIED} Check again.`, differences);
          }
          if (differences.length) return outcome(record, "differences", agentId, "Created with differences: the host's readback does not match every requested field.", differences);
          return outcome(record, "verified", agentId, `Created and verified: saved summary r${revision.revision} of ${revision.sourceAgentId} is in the delivered bootstrap before the first task.`);
        } catch {
          return outcome(record, "unknown", agentId, `Created: the bootstrap was delivered but saved summary r${pin.data.revision} is no longer stored on this host. ${SUMMARY_DELIVERY_NOT_VERIFIED} Check again.`, differences);
        }
      }
      if (differences.length) return outcome(record, "differences", agentId, "Created with differences: the host's readback does not match every requested field.", differences);
      return outcome(record, "verified", agentId, "Created and verified: the handoff summary is in the delivered bootstrap before the first task.");
    }
    const message = differences.length
      ? "Created with differences: the host's readback does not match every requested field."
      : "Created and verified: the host's readback matches the request.";
    return differences.length
      ? outcome(record, "differences", agentId, message, differences)
      : outcome(record, "verified", agentId, message);
  }

  // A folder shortcut is a filter, never a native project ID or a request to provision a workspace.
  // Pin the exact native placement offered by the catalog even if it is replaced before the click.
  const listWorkspaces = () => allPages((cursor) => client.workspaces.list({ page: { limit: 200, ...(cursor ? { cursor } : {}) } }));
  const folderId = (token: string) => token.split(":").slice(0, 2).join(":");
  async function resolveFolder(token: string, workspaces?: PaseoWorkspace[], opening = false) {
    const id = folderId(token);
    const folder = await verifySelection(library, id);
    const inventory = workspaces ?? await listWorkspaces();
    // A slow page walk during final dispatch must not outlive the selected folder binding.
    if (!workspaces) await verifySelection(library, id);
    const cwd = folder.workspacePath ?? folder.path;
    const { workspace, problem } = folderPlacement(inventory, cwd);
    if (!workspace) throw new Error(problem);
    const name = (workspace.title ?? workspace.name).trim();
    const projectId = folderToken(id, workspace);
    if (token !== projectId && !(opening && token === id)) throw new Error("The project workspace changed. Refresh the project before starting.");
    const desk: DeskInventory = { projectId, project: folder.name, desk: folder.name, cwd, kind: "other",
      anchorWorkspaceId: workspace.id, lead: { ADHOC: workspace.id, TPM: null, LSA: null } };
    return { desk, name, nativeProjectId: workspace.projectId, adam: isAdamDesk(workspace) };
  }

  async function options(scope: CreateScope = {}): Promise<CreateOptions> {
    const notes: string[] = [];
    const disabledReason = createSwitchProblem(switchFile);
    const unavailable = (error: unknown): CreateOptions => ({ enabled: false, disabledReason: errorText(error), desks: [],
      catalogProjectId: null, providers: [], profile: null, issues: [], jiraProblem: null, pending: null, notes });
    // A selected shortcut supplies an independently verifiable cwd. Don't make the host's
    // paged workspace scan and the fresh provider read spend the RPC deadline in series.
    let selectedPath: string | undefined;
    if (scope.projectId && isFolderProject(scope.projectId)) {
      try {
        const folder = await verifySelection(library, folderId(scope.projectId));
        selectedPath = folder.workspacePath ?? folder.path;
      }
      catch (error) {
        try { return { ...unavailable(error), pending: await unsettled() }; }
        catch (recordError) { return unavailable(recordError); }
      }
    }
    const profiles = client.config.get().catch((error: unknown) => { notes.push(`Agent profiles unavailable: ${errorText(error)}.`); return null; });
    const catalogFor = async (cwd: string) => {
      const config = await profiles;
      return readProviderCatalog(client, cwd, { fresh: scope.freshCatalog !== false, config: hostConfig,
        overrides: config?.config.providers ?? null, overridesProblem: config ? null : UNCONFIRMED_HARNESS });
    };
    const [workspaces, config, preview, receipt] = await Promise.all([
      listWorkspaces(),
      profiles,
      selectedPath ? catalogFor(selectedPath) : null,
      unsettled().then(pending => ({ pending }), error => ({ error })),
    ]);
    if ("error" in receipt) return unavailable(receipt.error);
    const { pending } = receipt;
    const projectId = scope.projectId ?? (scope.workspaceId ? workspaces.find((entry) => entry.id === scope.workspaceId)?.projectId : undefined);
    let desks = deskProjects(workspaces), folderProblem: string | null = null, nativeProjectId: string | null = null;
    if (projectId && isFolderProject(projectId)) {
      desks = [];
      try {
        const resolved = await resolveFolder(projectId, workspaces, true), { anchorWorkspaceId: _anchor, ...offered } = resolved.desk;
        desks = [offered];
        nativeProjectId = resolved.nativeProjectId ?? null;
      } catch (error) { folderProblem = errorText(error); }
    }
    const desk = (projectId && !isFolderProject(projectId) ? desks.find(entry => entry.projectId === projectId) : desks[0]) ?? null;
    // The desk's project prompts: the lead default it offers and the launches it has switched off.
    const prompts = desk ? await readPrompts(isFolderProject(desk.projectId) ? nativeProjectId : desk.projectId) : null;
    if (prompts?.problem) notes.push(`Session prompts could not be verified: ${prompts.problem}. New leads in this project are refused until the operator corrects them.`);
    const off = prompts?.current ? KINDS.filter((kind) => prompts.current!.templates[kind] === null) : [];
    if (off.length) notes.push(`Switched off in this project's session prompts: ${off.map((kind) => LAUNCH_NAMES[kind]).join(", ")}.`);
    const role = scope.role ?? CREATE_ROLES[0], start = scope.start ?? CREATE_STARTS[0];
    // Every surface that shows a model list reads the catalogue through this one rule: the harness's own list,
    // filtered by the harness's own configuration, with vendor exclusivity on top. Without the daemon's provider
    // overrides a configured account's harness is unconfirmed, so it is withheld instead of read as a base harness.
    const catalog = desk?.cwd ? preview ?? await catalogFor(desk.cwd) : null;
    if (catalog) notes.push(...catalog.problems);
    const providers = catalog ? createProviders(catalog) : [];
    const profile = isFolderProject(projectId) ? null : config?.config.agentProfiles?.find((entry) => [entry.name, entry.id].some((value) => value.trim().toUpperCase() === role));
    // The issue chooses its desk, so the search spans every type; an ineligible issue stays listed with its reason.
    let issues: JiraIssue[] = [], jiraProblem: string | null = null;
    if (desk && !isFolderProject(projectId) && start === "from-jira") {
      const issueClass = scope.issueClass ?? (desk.kind === "adam" ? "epic" : desk.kind === "tickets" ? "non-epic" : "eligible");
      const result = await jira({ query: scope.issueKey ?? "", issueClass, openOnly: true });
      if (result.failure) jiraProblem = `Jira could not be read: ${result.failure}`;
      else {
        const project = projectIdentity();
        issues = result.issues.filter(issue => selectedIssue(issue.key, project));
      }
    }
    return { enabled: !disabledReason && !folderProblem, disabledReason: disabledReason ?? folderProblem, desks, catalogProjectId: desk?.projectId ?? null, providers,
      profile: profile ? { name: profile.name, provider: profile.provider, model: profile.model ?? null, modeId: profile.modeId ?? null, effort: profile.thinkingOptionId ?? null } : null,
      issues, jiraProblem, pending, notes, leadDefault: prompts?.current?.leadDefault ?? null };
  }

  /**
   * Everything a creation checks before its intent: no unsettled request, the named workspace and its directory, the
   * route on this host, the caller's target and a free title. `replacing` is the session a takeover retires first, so
   * its own title does not count as taken.
   */
  async function validate(spec: SeatCreateSpec, replacing: string | null = null): Promise<{ problem: string } | { cwd: string; workspaceId: string | null }> {
    let cwd = spec.cwd;
    const workspaceId = spec.workspaceId;
    try {
      const earlier = await unsettled();
      if (earlier) return { problem: `An earlier creation, “${earlier.title}”, is not settled. Check it first.` };
      if (workspaceId) {
        const snapshot = await client.workspaces.ref(workspaceId).refresh();
        const placement = placementProblem(spec, snapshot);
        if (placement) return { problem: placement };
        if (!snapshot || snapshot.archivingAt || !snapshot.workspaceDirectory || (snapshot.title ?? snapshot.name ?? "").trim().toUpperCase() !== spec.workspaceName.toUpperCase()) {
          return { problem: `That workspace is no longer a ${spec.workspaceName} workspace on this host.` };
        }
        cwd = snapshot.workspaceDirectory;
      }
      const config = await client.config.get().catch(() => null);
      const catalog = await readProviderCatalog(client, cwd, { fresh: true, config: hostConfig, overrides: config?.config.providers ?? null,
        overridesProblem: config ? null : UNCONFIRMED_HARNESS });
      const withheld = catalog.problemFor(spec.provider);
      if (withheld) return { problem: withheld };
      const providers = createProviders(catalog);
      let choice = createChoiceProblem(providers, spec);
      // Reconcile a disappearing fallback before recording any intent. Both the original
      // and replacement must be selected by the same verified fleet binding.
      if (choice && spec.quick?.reselect) {
        const next = await spec.quick.reselect();
        if (next) {
          spec.model = next.model;
          spec.effort = next.effort;
          spec.quick.notice = next.notice;
          choice = createChoiceProblem(providers, spec);
        }
      }
      if (choice) return { problem: choice };
      if (spec.requireSafeMode && providers.find(p => p.id === spec.provider)?.modes.some(m => m.id === spec.modeId && m.dangerous))
        return { problem: "Review the operating mode in New lead before starting." };
      if (spec.featureValues && Object.keys(spec.featureValues).length) {
        const listed = await createFeatures(client, cwd, spec);
        const settings = listed.problem ? `Model settings could not be read: ${listed.problem}.` : featureValuesProblem(listed.features, spec.featureValues);
        if (settings) return { problem: settings };
      }
      const target = await spec.revalidate?.();
      if (target) return { problem: target };
      if (workspaceId) {
        const agents = await allPages((cursor) => client.agents.list({ page: { limit: 200, ...(cursor ? { cursor } : {}) } }));
        if (agents.some(({ agent }) => agent.id !== replacing && !agent.archivedAt && agent.workspaceId === workspaceId && agent.title === spec.title)) return { problem: `“${spec.title}” already names a session in ${spec.workspaceName}. Choose another topic.` };
      }
    } catch (error) { return { problem: `The host could not be read: ${errorText(error)}.` }; }
    return { cwd, workspaceId };
  }

  /** The creation checks alone, switch included, for a caller that must pass them before an earlier effect. Writes nothing. */
  const preflight = (spec: SeatCreateSpec, replacing: string | null) => serial(async () => {
    const off = createSwitchProblem(switchFile);
    return off ? { problem: off } : validate(spec, replacing);
  });

  /** The one internal creation core: spec, validate, durable intent, one idempotent create, readback. */
  const createSeat: SeatCreate = (requestId, build) => serial(async () => {
    const existing = await readRecord(requestId);
    // The same request again (a lost reply on the client) answers from its record and never dispatches twice.
    if (existing) return existing.outcome ?? outcome(existing, "unknown", null, "This request was dispatched and its effect is not settled. Do not retry; Check reads the host for it.");
    const off = createSwitchProblem(switchFile);
    if (off) return refusedOutcome(requestId, "", off);
    let plan: SeatCreatePlan;
    try { plan = await build(); } catch (error) { return refusedOutcome(requestId, "", `The host could not be read: ${errorText(error)}.`); }
    if ("refused" in plan) return { ...refusedOutcome(requestId, plan.title, plan.refused), ...(plan.profile ? { chatProfile: plan.profile } : {}) };
    const spec = plan.spec;
    const failure = (message: string) => refusedOutcome(requestId, spec.title, message);
    const checked = await validate(spec);
    if ("problem" in checked) return failure(checked.problem);
    const { cwd } = checked;
    let { workspaceId } = checked;
    const record: CreateRecord = { request: { requestId, title: spec.title, cwd, workspaceId: workspaceId ?? spec.anchorWorkspaceId,
      labels: spec.labels, provider: spec.provider, model: spec.model, effort: spec.effort, modeId: spec.modeId,
      ...(spec.featureValues && Object.keys(spec.featureValues).length ? { featureValues: spec.featureValues } : {}),
      ...(spec.persona.acceptance ? { takeoverSystemPrompt: true } : {}),
      ...(plan.sourceSummary ? { sourceSummary: plan.sourceSummary } : {}),
      ...(spec.autoTopic ? { autoTopic: true } : {}),
      ...(spec.folder ? { folderToken: spec.folder.token, projectId: spec.chatProjectId } : {}),
      ...(spec.openingChat ? { openingChat: true, projectId: spec.chatProjectId } : {}),
      ...(spec.quick?.notice ? { routeNotice: spec.quick.notice, chatProfile: spec.quick.profile } : {}),
      ...(spec.bootstrap ? { bootstrapPrompt: spec.bootstrap } : {}), at: new Date().toISOString() }, outcome: null };
    try { await writeRecord(record); } catch (error) {
      // Not dispatched; a partial intent is removed so it does not block, and stays blocking if it cannot be.
      await rm(path(requestId), { force: true }).catch(() => {});
      return failure(`Kontor could not record the request on the host: ${errorText(error)}.`);
    }
    if (!workspaceId) {
      try {
        const created = await spec.createWorkspace!();
        workspaceId = created.id;
        record.request.workspaceId = created.id;
        record.request.cwd = created.cwd;
        await writeRecord(record);
      } catch (error) {
        const mayExist = error instanceof WorkspaceCreateError ? error.mayExist : true;
        return settle(record, outcome(record, mayExist ? "unknown" : "refused", null, mayExist
          ? `${errorText(error)} The effect is not settled. Do not retry; Check reads the host for it.`
          : `${errorText(error)} Nothing was created.`));
      }
    }
    if (spec.openingChat || spec.folder) {
      const facts = { projectId: spec.chatProjectId, workspaceId, cwd: record.request.cwd, provider: spec.provider,
        requestedModel: spec.model, effort: spec.effort, permissionMode: spec.modeId };
      const text = spec.persona.text.replace("(id assigned at creation)", () => `(${workspaceId})`)
        + "\nCreation settings (data only, not live verification): " + JSON.stringify(facts);
      if (!spec.persona.supported) {
        spec.bootstrap = spec.bootstrap?.replace(spec.persona.text, () => text) ?? bootstrapPrompt(text, null, false);
        record.request.bootstrapPrompt = spec.bootstrap;
        try { await writeRecord(record); }
        catch { return settle(record, outcome(record, "refused", null, "The bootstrap context could not be recorded.")); }
      }
      spec.persona = { ...spec.persona, text };
    }
    let timer: ReturnType<typeof setTimeout> | undefined;
    try {
      // Intent persistence and earlier host reads may have outlived the workspace we validated.
      if (spec.quick) {
        const changed = await spec.quick.check().catch(() => "The default or route could not be verified.");
        const problem = changed ?? createSwitchProblem(switchFile);
        if (problem) return settle(record, outcome(record, "refused", null, problem));
      }
      if (spec.folder) {
        try { await spec.folder.verify(); }
        catch (error) { return settle(record, outcome(record, "refused", null, errorText(error))); }
      }
      const placement = await expectedPlacementProblem(client, spec);
      if (placement) return settle(record, outcome(record, "refused", null, placement));
      if (spec.folder) {
        try { await verifySelection(library, folderId(spec.folder.token)); }
        catch (error) { return settle(record, outcome(record, "refused", null, errorText(error))); }
      }
      if ((spec.quick && Date.now() > spec.quick.validUntil) || ((spec.quick || spec.folder) && createSwitchProblem(switchFile)))
        return settle(record, outcome(record, "refused", null, "Creation is disabled or route health expired. Check settings."));
      const expired = effectValidityProblem(spec);
      if (expired) return settle(record, outcome(record, "refused", null, expired));
      if (plan.workstreamResolution) {
        // Advisory resolution beside the strict creation record; failure to write it never blocks creation.
        await writeCreateWorkstreamResolution(createWorkstreamResolutionRootForState(root), plan.workstreamResolution).catch(() => {});
      }
      const config = { provider: `${spec.provider}/${spec.model}`, ...(spec.modeId ? { modeId: spec.modeId } : {}), ...(spec.effort ? { thinkingOptionId: spec.effort } : {}),
        ...(record.request.featureValues ? { featureValues: record.request.featureValues } : {}) };
      const handle = await Promise.race([
        client.workspaces.ref(record.request.workspaceId).agents.create({ idempotencyKey: requestId, title: spec.title, labels: spec.labels,
          config: spec.persona.supported ? { ...config, systemPrompt: spec.persona.text } : config,
          ...(spec.bootstrap ? { prompt: spec.bootstrap } : {}) }),
        new Promise<never>((_, reject) => { timer = setTimeout(() => reject(new Error(`no answer within ${Math.round(answerMs / 1000)} s`)), answerMs); }),
      ]);
      return settle(record, await readback(record, handle.id));
    } catch (error) {
      return settle(record, outcome(record, "unknown", null, `The host did not confirm the creation (${errorText(error)}). Do not retry; Check reads the host for this request.`));
    } finally { clearTimeout(timer); }
  });

  /** New session's caller: role, desk and start choose the title, labels, persona and lead workspace. */
  async function buildNewSession(input: CreateRequest, handoff?: string): Promise<SeatCreatePlan> {
    const refusal = (message: string, title = "") => ({ refused: message, requestId: input.requestId, title }) as const;
    if (input.autoTopic && (input.start !== "ad-hoc" || input.role !== "LSA" || input.topic !== undefined || input.issueKey || input.sourceAgentId || input.sourceSummary)) {
      return refusal("Automatic topics are only available for fresh ad hoc chats without a supplied topic.");
    }
    if (input.role === "TPM" && input.start === "ad-hoc") return refusal("Ad hoc creates an LSA only. Choose LSA, or start from a Jira ticket.");
    const workspaces = await listWorkspaces();
    const folder = isFolderProject(input.projectId) ? await resolveFolder(input.projectId, workspaces) : null;
    if (folder && (input.role !== "LSA" || input.start !== "ad-hoc" || input.issueKey || handoff))
      return refusal("Project chats support only an ad hoc LSA. Choose a desk for bound work.");
    const desk = folder?.desk ?? desksOf(workspaces).find((entry) => entry.projectId === input.projectId);
    if (!desk) return refusal(deskCheckoutProblem(workspaces, input.projectId) ?? "That desk is no longer available on this host.");
    if (input.start === "from-jira" && (desk.kind === "pr-review" || desk.kind === "other")) return refusal(`${desk.project} offers ad hoc sessions only; From Jira is not available there.`);
    let key: string | null = null, canonicalEpic: string | null = null, topic: string, workstreamInput: RootWorkstreamInput | null = null;
    let workstreamResolution: CreateWorkstreamResolution | undefined;
    if (input.start === "from-jira") {
      const wanted = (input.issueKey ?? "").trim().toUpperCase();
      if (!selectedIssue(wanted)) return refusal("Choose an issue key from the selected tracker project.");
      const read = await jira({ query: wanted, issueClass: null, openOnly: false });
      if (read.failure) return refusal(`Jira could not be read: ${read.failure}.`);
      const issue = read.issues.find((entry) => entry.key === wanted);
      if (!issue) return refusal(`${wanted} was not found in Jira.`);
      const gate = deskIssueProblem(desk, issue);
      if (gate) return refusal(gate);
      key = wanted;
      if (issue.epic) canonicalEpic = wanted;
      // Kontor-only workstream roots are tracker epics and standalone top-level issues; children inherit.
      workstreamInput = issue.epic
        ? { key: wanted, kind: "epic" }
        : issue.parent === null
          ? { key: wanted, kind: "issue" }
          : { key: wanted, kind: "issue", parentKey: issue.parent.key };
      topic = input.topic === undefined ? issueTopic(issue.summary) : normalizeTopic(input.topic);
    } else {
      topic = input.autoTopic ? openingTopic(input.requestId) : normalizeTopic(input.topic ?? "");
    }
    const problem = topicProblem(topic);
    if (problem) return refusal(problem);
    const title = leadTitle(input.role, key, topic);
    if (workstreamInput) {
      // Workstream matching is advisory at creation: it lives in a sidecar, never in the strict
      // create request/outcome or as a new session label. A conflict proceeds unassigned and the
      // screen may resolve it separately through the read-only workstreams resolver.
      let resolution: CreateWorkstreamResolution;
      const base = {
        schema: 1 as const, requestId: input.requestId, rootKey: workstreamInput.key, rootKind: workstreamInput.kind,
        parentKey: workstreamInput.parentKey ?? null, createdAt: new Date().toISOString(),
      };
      try {
        const resolved = await resolveWorkstream(workstreamInput);
        const match = resolved.match;
        if (match.status === "matched") {
          resolution = { ...base, status: "matched", workstream: match.workstream, name: match.name, source: match.source, candidates: [], suggestion: null, message: null };
        } else if (match.status === "inherit") {
          resolution = { ...base, status: "inherit", workstream: match.workstream, name: null, source: "parent", candidates: [], suggestion: null, message: null };
        } else if (match.status === "conflict") {
          resolution = { ...base, status: "conflict", workstream: null, name: null, source: null, candidates: match.candidates.map((candidate) => ({ ...candidate })), suggestion: null, message: match.message };
        } else {
          resolution = { ...base, status: "unmatched", workstream: null, name: null, source: null, candidates: [], suggestion: match.suggestion ? { ...match.suggestion } : null, message: match.reason };
        }
      } catch (error) {
        resolution = {
          ...base, status: "unmatched", workstream: null, name: null, source: null, candidates: [], suggestion: null,
          message: `Workstream matching failed: ${errorText(error)}`,
        };
      }
      workstreamResolution = resolution;
    }
    if (input.role === "LSA" && canonicalEpic) {
      const canonical = await canonicalLeadProblem(client, root, canonicalEpic);
      if (canonical) return refusal(canonical, title);
    }
    if (handoff && (desk.kind !== "adam" || input.start !== "ad-hoc" || input.role !== "LSA" || !desk.lead.ADHOC)) {
      return refusal("A new discussion needs the existing Adam ad hoc workspace.", title);
    }
    let source: string | null = handoff ?? null;
    let sourceId = input.sourceAgentId?.trim();
    const verifySource = async () => {
      if (!folder || !sourceId) return;
      const agent = (await client.agents.ref(sourceId).refresh())?.agent;
      if (!agent || agent.id !== sourceId || agent.workspaceId !== desk.anchorWorkspaceId || agent.cwd !== desk.cwd)
        throw new Error("Choose a source session in this project's workspace or clear the source.");
    };
    let pinned: z.infer<typeof summaryPinSchema> | null = null;
    if (input.sourceSummary) {
      const pin = summaryPinSchema.parse(input.sourceSummary);
      pinned = pin;
      try {
        const revision = await readPinnedSummary(summaryRoot, pin);
        if (sourceId && sourceId !== revision.sourceAgentId) return refusal(`Saved summary r${pin.revision} belongs to ${revision.sourceAgentId}, not ${sourceId}; nothing was created.`, title);
        if (folder && (revision.summaryId !== pin.summaryId || revision.revision !== pin.revision || !revision.sourceAgentId.trim()))
          return refusal("The saved summary's identity could not be verified.", title);
        sourceId = revision.sourceAgentId;
        source = revision.text;
      } catch {
        return refusal(`No saved summary ${pin.summaryId} r${pin.revision} is stored on this host; nothing was created.`, title);
      }
    }
    await verifySource();
    if (!pinned && sourceId) {
      try { source = await sourceSummary(client, sourceId); }
      catch (error) { return refusal(`The source session could not be read: ${errorText(error)}.`, title); }
      if (!source) return refusal(`The source session ${sourceId} has no handoff summary to read.`, title);
    }
    const ordinary = !!folder && !folder.adam;
    const openingChat = (!!folder || desk.kind === "adam") && input.start === "ad-hoc" && !source;
    // A non-epic issue is a ticket launch: it never receives an epic persona.
    const personaKind: PersonaKind = ordinary ? "lsa-project" : openingChat ? "lsa-chat" : personaFor(input.role, input.start, key && !canonicalEpic ? "ticket" : "epic");
    const catalog = await readPrompts(folder?.nativeProjectId ?? desk.projectId), prompts = catalog.current;
    if (key && (!selectedIssue(key) || (catalog.projectKey && !key.startsWith(catalog.projectKey + "-"))))
      return refusal("The issue and this desk's prompt binding belong to different projects.", title);
    if (!prompts) return refusal(`This project's session prompts could not be verified (${catalog.problem}). The operator reads them with the session-prompts status command.`, title);
    if (prompts.templates[personaKind] === null) return refusal(`${LAUNCH_NAMES[personaKind]} is switched off in this project's session prompts.`, title);
    const fleetSlot = prompts.fleetSlots[personaKind];
    const slot = leadWorkspaceName(input.role, input.start), workspaceName = folder?.name ?? slot, supported = PERSONA_PROVIDERS.includes(input.provider);
    const workspaceId = desk.lead[slot];
    let quick: SeatCreateSpec["quick"], checkout = desk.cwd;
    if (input.quickChat) {
      const original = folder ? { ...input, projectId: folder.nativeProjectId } : input;
      const places = workspaces.filter(w => w.projectId === desk.projectId && !w.archivingAt && (w.title ?? w.name)?.trim().toUpperCase() === "ADHOC");
      const cwd = folder?.desk.cwd ?? places[0]?.workspaceDirectory;
      if (!input.autoTopic || !openingChat || !workspaceId || !defaults || !cwd || (!folder && (places.length !== 1 ||
        desksOf(workspaces).filter(d => d.kind === "adam").length !== 1)))
        return refusal("Choose an existing, unambiguous Adam desk and ADHOC workspace in New lead.", title);
      checkout = cwd;
      // A private folder has no implicit association with the operator's fleet or role profiles.
      if (ordinary && original.quickChat?.profile) return refusal("Choose a model for this project in New lead.", title);
      // A configured seat is resolved by the same fleet resolver; only which eligible seat is read changes.
      // The project's lead default replaces the shipped fallback only; a saved operator default still wins.
      const choose = () => selectChat(client, cwd, original, defaults, ordinary ? noProjectFleet
        : fleetSlot ? (projectId: string) => chatFleet(projectId, undefined, undefined, fleetSlot) : undefined, undefined, prompts.leadDefault ?? undefined);
      const initial = await choose();
      if ("problem" in initial) return { ...refusal(initial.problem, title), profile: initial.profile };
      let selection = initial;
      const sameProfile = (other: typeof initial) => other.profile?.policyHash === initial.profile?.policyHash &&
        other.profile?.bindingKey === initial.profile?.bindingKey && other.profile?.chain === initial.profile?.chain;
      input = { ...original, model: selection.model, effort: selection.effort };
      quick = { validUntil: selection.validUntil, notice: selection.notice, profile: selection.profile,
        reselect: !initial.profile || ordinary || original.featureValues ? undefined : async () => {
          const next = await choose();
          if ("problem" in next || !next.notice || !sameProfile(next) || next.model === initial.model ||
            next.effort !== initial.effort || !(Date.now() < next.validUntil)) return null;
          selection = next;
          quick!.validUntil = next.validUntil;
          return { model: next.model, effort: next.effort, notice: next.notice };
        },
        check: async () => {
          const now = await choose();
          if ("problem" in now) return now.problem;
          const expiry = Math.min(selection.validUntil, now.validUntil);
          if (now.model !== selection.model || now.effort !== selection.effort || !sameProfile(now) || !(expiry > Date.now()))
            return "The route changed or expired before dispatch. No session was created.";
          quick!.validUntil = expiry;
          return null;
        },
      };
    }
    const persona = personaPrompt(personaKind, { desk: folder ? "DESK • ADAM" : desk.project,
      workspace: workspaceName, workspaceId: workspaceId ?? "id assigned at creation", topic, title, key }, prompts);
    const version = templateVersion(personaKind, prompts.templates[personaKind]!, supported);
    const labels: Record<string, string> = { role: input.role, [TITLE_AUTO_LABEL]: title, persona: version, [PROMPTS_REVISION_LABEL]: prompts.revision, [CREATE_REQUEST_LABEL]: input.requestId,
      ...(key && desk.kind === "adam" ? { epic: key } : key && desk.kind === "tickets" ? { ticket: key } : {}) };
    return { sourceSummary: pinned, ...(workstreamResolution ? { workstreamResolution } : {}), spec: {
      autoTopic: input.autoTopic,
      ...(handoff || quick ? { requireSafeMode: true as const } : {}),
      ...(quick ? { quick } : {}),
      ...(quick || folder ? { expectedPlacement: { workspaceId: workspaceId!, cwd: checkout, projectId: folder?.nativeProjectId ?? input.projectId } } : {}),
      ...(folder ? { folder: { token: desk.projectId, verify: async () => {
        await verifySource();
        await resolveFolder(desk.projectId);
      } } } : {}),
      // openingChat also enables an unscoped Adam handoff. Folder chats keep semantic naming through autoTopic.
      ...(openingChat && !folder ? { openingChat: true as const } : {}),
      ...(openingChat || folder ? { chatProjectId: folder?.nativeProjectId ?? desk.projectId } : {}),
      requestId: input.requestId, title, labels, provider: input.provider, model: input.model, effort: input.effort, modeId: input.modeId, featureValues: input.featureValues,
      workspaceId, anchorWorkspaceId: desk.anchorWorkspaceId, workspaceName, cwd: checkout,
      createWorkspace: workspaceId || folder ? null : () => createLeadWorkspace(client, desk, slot, input.requestId),
      revalidate: key ? async () => {
        if (!selectedIssue(key!)) return "The selected project changed before dispatch.";
        const current = await jira({ query: key!, issueClass: null, openOnly: false });
        if (current.failure) return `Jira could not be read: ${current.failure}.`;
        const issue = current.issues.find((entry) => entry.key === key);
        return issue ? deskIssueProblem(desk, issue) : `${key} is no longer in Jira.`;
      } : null,
      persona: { text: persona, supported }, bootstrap: bootstrapPrompt(persona, source, supported, prompts.messages),
    } };
  }

  /** Settles an unknown outcome from the host: an exact read, or the request's label. Never dispatches. `differences` and `verified` are terminal; only `unknown` is re-read. */
  function check(requestId: string): Promise<CreateOutcome> {
    return serial(async () => {
      const record = await readRecord(requestId);
      if (!record) throw new Error("This host has no record of that creation request. Its effect cannot be confirmed; do not retry creation.");
      if (record.outcome && record.outcome.state !== "unknown") return record.outcome;
      let agentId = record.outcome?.agentId ?? null;
      if (!agentId) {
        try {
          const found = await allPages((cursor) => client.agents.list({ filter: { labels: { [CREATE_REQUEST_LABEL]: requestId }, includeArchived: true }, page: { limit: 10, ...(cursor ? { cursor } : {}) } }));
          const matches = found.filter(({ agent }) => agent.labels?.[CREATE_REQUEST_LABEL] === requestId);
          if (matches.length > 1) return settle(record, outcome(record, "unknown", null, "Multiple sessions carry this request's label. The operator must reconcile them on the host; no new creation is allowed."));
          agentId = matches[0]?.agent.id ?? null;
        } catch (error) { return settle(record, outcome(record, "unknown", null, `The host could not be read: ${errorText(error)}. The outcome stays unknown; Check again.`)); }
      }
      if (!agentId) return settle(record, outcome(record, "unknown", null, "No session from this request is visible on the host yet. Creation may still complete; do not retry. Check again, or ask the operator to reconcile it on the host."));
      return settle(record, await readback(record, agentId));
    });
  }

  /** The settings a desk offers for one model, read live for the picker; New lead sends only what this lists. */
  async function features(input: { projectId: string; provider: string; model: string }): Promise<{ features: CreateFeature[]; problem: string | null }> {
    try {
      const desk = isFolderProject(input.projectId) ? (await resolveFolder(input.projectId)).desk
        : desksOf(await listWorkspaces()).find((entry) => entry.projectId === input.projectId);
      if (!desk) return { features: [], problem: "That desk is no longer available on this host." };
      return await createFeatures(client, desk.cwd, { ...input, modeId: null, effort: null });
    } catch (error) { return { features: [], problem: errorText(error) }; }
  }

  return { options, features, create: (input: CreateRequest, handoff?: string) => createSeat(input.requestId, () => buildNewSession(input, handoff)), check, createSeat, preflight, record: readRecord };
}

export function contributeSessionCreate(server: PluginServerContext, defaults?: ChatDefaults, getLibrary?: LibraryReader): () => void {
  const root = createStateRoot(), file = createSwitchFile();
  const prompts = installedPrompts();
  const resolveWorkstream = createRootWorkstreamResolver();
  const service = (paseo: PaseoApi) => createSessionCreateService(paseo, root, file, undefined, undefined, undefined, {}, defaults, chatRoute, async () => {
    const library = await getLibrary?.();
    if (library && library.hostId !== (await paseo.hosts.list()).self.serverId) throw new Error("Project belongs to a different Paseo host.");
    return library;
  }, prompts, resolveWorkstream);
  server.handle(readCreateOptions, (input, { paseo }) => service(paseo).options(input));
  server.handle(executeCreate, (input, { paseo }) => service(paseo).create(input));
  server.handle(readCreateFeatures, (input, { paseo }) => service(paseo).features(input));
  server.handle(checkCreate, (input, { paseo }) => service(paseo).check(input.requestId));
  return contributeChatTitles(server, root, (paseo) => createSwitchProblem(file) ? null
    : createSessionCreateService(paseo, root, file, undefined, undefined, undefined, undefined, undefined, undefined, undefined, prompts));
}

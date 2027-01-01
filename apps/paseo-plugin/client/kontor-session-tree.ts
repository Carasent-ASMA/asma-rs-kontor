import { hasSessionAttention, isSessionRunning, type DirectoryEntry } from "./session-directory";
import type {
  OrganizationAggregate,
  OrganizationGroup,
  OrganizationInput,
  OrganizationProject,
  OrganizationState,
  OrganizationWorkspace,
  SessionReference,
} from "./session-organization";

/**
 * The production Kontor folder projection.
 *
 * Sessions group by authoritative native IDs first: a fixed desk, an Epic project keyed by the
 * tracker key, or a preserved native project keyed by its project ID. Titles are display text
 * only and never merge two groups. Signals that disagree or resolve to nothing stay under
 * Unresolved with the reason; no home is guessed. Kontor-only extras (workstream wrappers and
 * lead references) are kept behind the tree mode so the Paseo sidebar contribution shows the
 * same folders without them.
 */

export const KONTOR_FIXED_PROJECTS = [
  { id: "adam", label: "Adam" },
  { id: "tickets", label: "Tickets" },
  { id: "pr-review", label: "PR Review" },
  { id: "pr-keeper", label: "PR Keeper" },
] as const;

const SEPARATOR = "\u2022";
const KEY_PATTERN = /^[A-Z][A-Z0-9_]*-[1-9]\d*$/;
const ROLE_PATTERN = /^(?:LSA|TPM|ADAM|SA|SWE|QA|AUD|UAT|SEC|JUDGE|REVIEWER|REV(?: [A-Z0-9_-]+)?)$/;

type FixedProjectId = "adam" | "tickets" | "pr-review" | "pr-keeper";
type SharedKind = "advisors" | "committees" | "investigations";
type DeskId = FixedProjectId | SharedKind;

const DESK_LABELS: Readonly<Record<DeskId, string>> = {
  adam: "Adam", tickets: "Tickets", "pr-review": "PR Review", "pr-keeper": "PR Keeper",
  advisors: "Advisors", committees: "Committees", investigations: "Investigations",
};

export type KontorUncertainReason =
  | "workspace-missing"
  | "project-missing"
  | "desk-conflict"
  | "desk-unknown"
  | "shared-conflict"
  | "ticket-labels-conflict"
  | "epic-labels-conflict";

function uncertainReasonLabel(reason: KontorUncertainReason): string {
  switch (reason) {
    case "workspace-missing": return "Workspace reference not found";
    case "project-missing": return "Project reference not found";
    case "desk-conflict": return "Conflicting desk signals";
    case "desk-unknown": return "Unrecognized desk label";
    case "shared-conflict": return "Conflicting shared workspace signals";
    case "ticket-labels-conflict": return "Conflicting ticket labels";
    case "epic-labels-conflict": return "Conflicting epic labels";
  }
}

export type KontorOriginal = {
  readonly projectId: string | null;
  readonly projectName: string | null;
  readonly workspaceId: string | null;
  readonly workspaceName: string | null;
  readonly workspaceMissing: boolean;
  readonly projectMissing: boolean;
  readonly projectMissingId: string | null;
};

export type KontorPlacement = {
  readonly entry: DirectoryEntry;
  readonly original: KontorOriginal;
  readonly role: string | null;
  readonly ticketKey: string | null;
  readonly titleTicketKey: string | null;
  readonly epicKey: string | null;
  readonly workstream: string | null;
  readonly desk: DeskId | null;
  readonly sharedKind: SharedKind | null;
  readonly ownerProject: "adam" | "tickets" | null;
  readonly uncertainReason: KontorUncertainReason | null;
  readonly uncertainDetail: string | null;
  readonly unmatchedReason: string | null;
  readonly promotedAdhoc: boolean;
  readonly isLead: boolean;
  readonly prGroup: "reviews" | "specialists" | null;
  readonly ticketTopic: string | null;
  readonly workspaceOwner: string | null;
};

type WorkspaceContext = {
  readonly id: string;
  readonly name: string | null;
  readonly projectId: string | null;
  readonly projectName: string | null;
  readonly projectMissing: boolean;
  readonly workspaceMissing: boolean;
  readonly present: boolean;
};

type ClassifyInput = Pick<OrganizationInput, "entries" | "workspaces" | "projects" | "displayMappings" | "labelsComplete">;

function clean(value: string | null | undefined): string | null {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : null;
}

function compareText(left: string, right: string): number {
  return left.localeCompare(right, undefined, { sensitivity: "base" }) || left.localeCompare(right);
}

function segment(value: string): string {
  return encodeURIComponent(value.trim()) || "unknown";
}

function normalizeRole(value: string): string {
  return value.trim().toUpperCase().replace(/\s+/g, " ");
}

function normalizeDeskValue(value: string): string {
  return value.trim().toLowerCase().replace(/[\s_]+/g, "-");
}

function splitSegments(value: string): string[] {
  return value.split(SEPARATOR).map((part) => part.trim());
}

function keyToken(value: string | null | undefined, loose = false): string | null {
  const token = clean(value);
  if (!token) return null;
  if (KEY_PATTERN.test(token)) return token.toUpperCase();
  if (loose && /^[A-Za-z0-9][A-Za-z0-9_.-]{0,63}$/.test(token)) return token.toUpperCase();
  return null;
}

function roleCategory(role: string | null): "lead" | "review" | "delivery" | "other" | null {
  if (!role) return null;
  const normalized = normalizeRole(role);
  if (normalized === "LSA" || normalized === "TPM" || normalized === "ADAM") return "lead";
  if (normalized === "REVIEWER" || normalized === "REV" || normalized.startsWith("REV ")) return "review";
  if (normalized === "SWE" || normalized === "QA" || normalized === "AUD" || normalized === "UAT") return "delivery";
  return "other";
}

function ticketTopicPriority(role: string | null): number {
  const normalized = role ? normalizeRole(role) : "";
  if (normalized === "SWE") return 0;
  if (normalized === "QA") return 1;
  if (normalized === "AUD" || normalized === "UAT") return 2;
  if (normalized === "LSA" || normalized === "TPM") return 4;
  return 3;
}

function isSpecialistCode(code: string | null): boolean {
  if (!code) return false;
  const normalized = normalizeRole(code);
  if (normalized === "REV A" || normalized === "REV B" || normalized === "REV" || normalized === "JUDGE" || normalized === "ADAM" || normalized === "REVIEWER") return false;
  return normalized.startsWith("REV ");
}

function projectDeskSignal(name: string | null | undefined): FixedProjectId | null {
  const text = clean(name);
  if (!text) return null;
  const segments = splitSegments(text);
  const first = segments[0]?.toUpperCase();
  if (first !== "DESK" || segments.length < 2) return null;
  const rest = segments.slice(1).join(" ").trim().toLowerCase().replace(/[\s_]+/g, " ");
  switch (rest) {
    case "adam": return "adam";
    case "tickets": case "ticket": return "tickets";
    case "pr review": case "pr-review": return "pr-review";
    case "pr keeper": case "pr-keeper": return "pr-keeper";
    default: return null;
  }
}

function projectSharedKind(name: string | null | undefined): SharedKind | null {
  const text = clean(name);
  if (!text) return null;
  const segments = splitSegments(text);
  const first = segments[0]?.toUpperCase();
  if (first !== "DESK" || segments.length < 2) return null;
  const rest = segments.slice(1).join(" ").trim().toLowerCase().replace(/[\s_]+/g, " ");
  switch (rest) {
    case "advisors": case "advisor": return "advisors";
    case "committees": case "committee": return "committees";
    case "investigations": case "investigation": return "investigations";
    default: return null;
  }
}

function projectEpicKey(name: string | null | undefined): string | null {
  const text = clean(name);
  if (!text) return null;
  const segments = splitSegments(text);
  if (segments[0]?.toUpperCase() !== "ESW" || segments.length < 2) return null;
  return keyToken(segments[1]);
}

function workspacePrefix(name: string | null | undefined): { prefix: string | null; segments: string[] } {
  const text = clean(name);
  if (!text) return { prefix: null, segments: [] };
  const segments = splitSegments(text);
  return { prefix: segments[0]?.toUpperCase() ?? null, segments };
}

/** Fixed-desk hints carried by structured workspace names only; primary desk identity always wins. */
function workspaceDeskHint(name: string | null | undefined): FixedProjectId | null {
  const text = clean(name);
  if (!text) return null;
  const { prefix } = workspacePrefix(text);
  switch (prefix) {
    case "RSW": return "pr-review";
    case "LSA": case "TPM": return "adam";
    default: return null;
  }
}

/** Shared workspace prefixes are structured identity; ordinary names containing the same words are not. */
function workspaceSharedKind(name: string | null | undefined): SharedKind | null {
  const text = clean(name);
  if (!text) return null;
  const { prefix } = workspacePrefix(text);
  if (prefix === "ASW") return "advisors";
  if (prefix === "CSW") return "committees";
  if (prefix === "ISW") return "investigations";
  return null;
}

function isTicketsWorkspace(name: string | null | undefined): boolean {
  const prefix = workspacePrefix(name).prefix;
  return prefix === "TSW" || prefix === "ESW" || prefix === "ECP";
}

function workspaceOwner(name: string | null | undefined): string | null {
  const { prefix, segments } = workspacePrefix(name);
  if ((prefix === "ASW" || prefix === "CSW") && segments.length > 1) return clean(segments[1]);
  return null;
}

function deskLabelFromValue(value: string): DeskId | "unknown" {
  const normalized = normalizeDeskValue(value);
  switch (normalized) {
    case "adam": return "adam";
    case "tickets": case "ticket": return "tickets";
    case "pr-review": return "pr-review";
    case "pr-keeper": return "pr-keeper";
    case "advisors": case "advisor": return "advisors";
    case "committees": case "committee": return "committees";
    case "investigations": case "investigation": return "investigations";
    default: return "unknown";
  }
}

function isSharedCategory(desk: DeskId | null | undefined): desk is SharedKind {
  return desk === "advisors" || desk === "committees" || desk === "investigations";
}

function titleParts(title: string): { readonly role: string | null; readonly middle: string | null; readonly middleKey: string | null; readonly adhoc: boolean; readonly topic: string | null } {
  const segments = splitSegments(title);
  const first = segments[0] ?? "";
  const normalizedFirst = normalizeRole(first);
  const role = ROLE_PATTERN.test(normalizedFirst) ? normalizedFirst : null;
  const middleRaw = clean(segments[1]);
  const middleKey = keyToken(middleRaw);
  const adhoc = middleRaw !== null && middleRaw.toUpperCase() === "ADHOC";
  const topic = segments.length > 2 ? clean(segments.slice(2).join(` ${SEPARATOR} `)) : null;
  return { role, middle: middleRaw, middleKey, adhoc, topic };
}

function mapped(entry: DirectoryEntry, field: "workstream" | "epic", mappings: OrganizationInput["displayMappings"]): string | null {
  const session = clean(mappings?.[`session:${entry.id}`]?.[field]);
  if (session !== null) return session;
  if (entry.workspaceId) {
    const workspace = clean(mappings?.[`workspace:${entry.workspaceId}`]?.[field]);
    if (workspace !== null) return workspace;
  }
  return null;
}

function labelValue(entry: DirectoryEntry, key: string, labelsComplete: boolean | undefined): string | null {
  if (labelsComplete === false) return null;
  return clean(entry.labels[key]);
}

function buildContexts(input: ClassifyInput): {
  readonly workspaces: Map<string, WorkspaceContext>;
  readonly projects: Map<string, OrganizationProject>;
  readonly providedProjects: ReadonlySet<string>;
} {
  const projects = new Map<string, OrganizationProject>();
  for (const project of input.projects ?? []) {
    if (!project.id || projects.has(project.id)) continue;
    projects.set(project.id, { id: project.id, name: clean(project.name) ?? project.id });
  }
  const providedProjects = new Set(projects.keys());
  const providedWorkspaces = input.workspaces !== undefined;
  const workspaces = new Map<string, WorkspaceContext>();
  if (input.workspaces !== undefined) {
    for (const workspace of input.workspaces) {
      if (!workspace.id || workspaces.has(workspace.id)) continue;
      const project = workspace.projectKey ? projects.get(workspace.projectKey) : undefined;
      const projectName = project?.name ?? clean(workspace.projectName);
      const projectMissing = !!workspace.projectKey && !project && !clean(workspace.projectName);
      workspaces.set(workspace.id, {
        id: workspace.id,
        name: clean(workspace.name),
        projectId: workspace.projectKey ?? null,
        projectName,
        projectMissing,
        workspaceMissing: false,
        present: true,
      });
      if (workspace.projectKey && projectName && !projects.has(workspace.projectKey)) projects.set(workspace.projectKey, { id: workspace.projectKey, name: projectName });
    }
  }
  // Directory entries carry the native project and workspace names observed by the host. They fill
  // workspaces the workspace read omits (deleted workspace, catalog row) without inventing an ID.
  for (const entry of input.entries) {
    if (entry.workspaceId && !workspaces.has(entry.workspaceId) && (entry.workspaceName || entry.projectKey || entry.projectName)) {
      const projectName = entry.projectName ?? (entry.projectKey ? projects.get(entry.projectKey)?.name ?? null : null);
      const projectMissing = !!entry.projectKey && !providedProjects.has(entry.projectKey) && !entry.projectName;
      workspaces.set(entry.workspaceId, {
        id: entry.workspaceId,
        name: clean(entry.workspaceName),
        projectId: entry.projectKey ?? null,
        projectName,
        projectMissing,
        workspaceMissing: false,
        present: true,
      });
    }
    if (entry.projectKey && entry.projectName && !projects.has(entry.projectKey)) projects.set(entry.projectKey, { id: entry.projectKey, name: entry.projectName });
    if (entry.workspaceId && !providedWorkspaces && !workspaces.has(entry.workspaceId)) {
      workspaces.set(entry.workspaceId, {
        id: entry.workspaceId,
        name: clean(entry.workspaceName),
        projectId: entry.projectKey ?? null,
        projectName: clean(entry.projectName),
        projectMissing: !!entry.projectKey && !providedProjects.has(entry.projectKey) && !entry.projectName,
        workspaceMissing: false,
        present: true,
      });
    }
  }
  return { workspaces, projects, providedProjects };
}

function originalFor(entry: DirectoryEntry, context: WorkspaceContext | undefined, providedProjects: ReadonlySet<string>): KontorOriginal {
  if (!entry.workspaceId) {
    return {
      projectId: entry.projectKey ?? null,
      projectName: entry.projectName ?? null,
      workspaceId: null,
      workspaceName: entry.workspaceName ?? null,
      workspaceMissing: false,
      projectMissing: false,
      projectMissingId: null,
    };
  }
  if (!context || context.workspaceMissing) {
    // A directory row that knows its workspace name is still usable; a bare unknown ID stays unresolved.
    if (entry.workspaceName || entry.projectName || entry.projectKey) {
      return {
        projectId: entry.projectKey ?? null,
        projectName: entry.projectName ?? null,
        workspaceId: entry.workspaceId,
        workspaceName: entry.workspaceName ?? null,
        workspaceMissing: false,
        projectMissing: !!entry.projectKey && !providedProjects.has(entry.projectKey) && !entry.projectName,
        projectMissingId: !!entry.projectKey && !providedProjects.has(entry.projectKey) && !entry.projectName ? entry.projectKey : null,
      };
    }
    return {
      projectId: null, projectName: null, workspaceId: entry.workspaceId, workspaceName: null,
      workspaceMissing: true, projectMissing: false, projectMissingId: null,
    };
  }
  return {
    projectId: context.projectId,
    projectName: context.projectName,
    workspaceId: context.id,
    workspaceName: context.name,
    workspaceMissing: false,
    projectMissing: context.projectMissing,
    projectMissingId: context.projectMissing ? context.projectId : null,
  };
}

function classifyEntry(entry: DirectoryEntry, context: WorkspaceContext | undefined, providedProjects: ReadonlySet<string>, input: ClassifyInput): KontorPlacement {
  const original = originalFor(entry, context, providedProjects);
  const labelsComplete = input.labelsComplete;
  const mappings = input.displayMappings;
  const workspace = context && !context.workspaceMissing ? context : undefined;
  const projectName = original.projectName;
  const workspaceName = original.workspaceName;
  const labelRole = labelValue(entry, "role", labelsComplete) ?? labelValue(entry, "kontor.role", labelsComplete);
  const title = titleParts(entry.title);
  const role = labelRole ? normalizeRole(labelRole) : title.role;
  const roleKind = roleCategory(role);
  const deskLabel = labelValue(entry, "desk", labelsComplete);
  const deskRoleLabel = labelValue(entry, "desk.role", labelsComplete);
  const workstreamLabel = mapped(entry, "workstream", mappings) ?? labelValue(entry, "workstream", labelsComplete);
  const explicitDesk = deskLabel ? deskLabelFromValue(deskLabel) : null;

  const ticketLabelRaw = labelValue(entry, "jira.issue", labelsComplete);
  const taskLabelRaw = labelValue(entry, "task", labelsComplete);
  const ticketLabel = keyToken(ticketLabelRaw, true);
  const taskLabel = keyToken(taskLabelRaw, true);
  const conflictingTicketLabels = ticketLabel !== null && taskLabel !== null && ticketLabel !== taskLabel;

  // Epic aliases are read conservatively: a display mapping wins; otherwise conflicting label
  // aliases stay unresolved instead of guessing which scope owns the session.
  const mappedEpic = keyToken(mapped(entry, "epic", mappings), true);
  const epicAliases = new Map<string, string>();
  for (const [key, source] of [["epic", "epic label"], ["jira.epic", "jira.epic label"], ["origin.epic", "origin.epic label"]] as const) {
    const token = keyToken(labelValue(entry, key, labelsComplete), true);
    if (token && !epicAliases.has(token)) epicAliases.set(token, `${source} "${clean(labelValue(entry, key, labelsComplete)) ?? ""}"`);
  }
  const conflictingEpicLabels = mappedEpic === null && epicAliases.size > 1;
  const epicLabel = mappedEpic ?? (epicAliases.size === 1 ? [...epicAliases.keys()][0]! : null);
  const workspaceSegments = workspacePrefix(workspaceName);
  const workspacePrefixKey = workspaceSegments.segments.length > 1 && workspaceSegments.prefix === "TSW" ? keyToken(workspaceSegments.segments[1]) : null;
  const workspaceEpicKey = workspaceSegments.prefix === "ECP" && workspaceSegments.segments.length > 1
    ? keyToken(workspaceSegments.segments[1])
    : workspaceSegments.prefix === "ESW" && workspaceSegments.segments.length > 1 ? keyToken(workspaceSegments.segments[1]) : null;
  const projectEpic = projectEpicKey(projectName);
  const epicKey = epicLabel ?? projectEpic ?? workspaceEpicKey;

  let ticketKey: string | null = null;
  if (conflictingTicketLabels) ticketKey = null;
  else ticketKey = ticketLabel ?? taskLabel ?? workspacePrefixKey ?? (title.middleKey && title.middleKey !== epicKey ? title.middleKey : null);
  const titleTicketKey = title.middleKey && title.middleKey !== epicKey ? title.middleKey : null;

  const titleTopic = title.topic;
  const workspaceTopic = workspaceSegments.segments.length > 2 ? clean(workspaceSegments.segments.slice(2).join(` ${SEPARATOR} `)) : null;

  // Primary placement identity: an explicit desk label or the native DESK • X project. These
  // outrank role and workspace hints so an LSA/TPM/ADHOC workspace inside another desk project
  // never creates a false conflict or leaves its desk.
  const fixedPrimary: { readonly desk: FixedProjectId; readonly source: string }[] = [];
  let unknownDeskLabel: string | null = null;
  const sharedKinds = new Set<SharedKind>();
  if (deskLabel) {
    if (explicitDesk === "unknown" || explicitDesk === null) unknownDeskLabel = deskLabel;
    else if (isSharedCategory(explicitDesk)) sharedKinds.add(explicitDesk);
    else fixedPrimary.push({ desk: explicitDesk, source: `desk label "${deskLabel}"` });
  }
  const projectDesk = projectDeskSignal(projectName);
  if (projectDesk) fixedPrimary.push({ desk: projectDesk, source: `project name "${projectName ?? ""}"` });
  const projectShared = projectSharedKind(projectName);
  if (projectShared) sharedKinds.add(projectShared);
  const workspaceShared = workspaceSharedKind(workspaceName);
  if (workspaceShared) sharedKinds.add(workspaceShared);
  const workspacePrefixKind = workspaceSegments.prefix;
  const promotedAdhoc = (title.adhoc || workspacePrefixKind === "ADHOC")
    && (roleKind === "lead" || projectDesk === "adam" || fixedPrimary.some((signal) => signal.desk === "adam"));

  const distinctDesks = [...new Set(fixedPrimary.map((signal) => signal.desk))];
  const deskConflict = distinctDesks.length > 1;
  const sharedKindValues = [...sharedKinds];
  const sharedConflict = sharedKindValues.length > 1;
  const sharedKind = sharedConflict ? null : sharedKindValues[0] ?? null;
  const ownerProject: "adam" | "tickets" | null = distinctDesks.length === 1 && (distinctDesks[0] === "adam" || distinctDesks[0] === "tickets") ? distinctDesks[0] : null;

  let uncertainReason: KontorUncertainReason | null = null;
  let uncertainDetail: string | null = null;
  if (unknownDeskLabel !== null) {
    uncertainReason = "desk-unknown";
    uncertainDetail = `desk label "${unknownDeskLabel}" is not one of the supported desk categories`;
  } else if (deskConflict) {
    uncertainReason = "desk-conflict";
    uncertainDetail = fixedPrimary.map((signal) => `${DESK_LABELS[signal.desk]} from ${signal.source}`).join("; ");
  } else if (sharedConflict) {
    uncertainReason = "shared-conflict";
    uncertainDetail = `shared workspace signals disagree: ${sharedKindValues.map((kind) => DESK_LABELS[kind]).join(", ")}`;
  } else if (conflictingTicketLabels) {
    uncertainReason = "ticket-labels-conflict";
    uncertainDetail = `jira.issue "${ticketLabelRaw ?? ""}" and task "${taskLabelRaw ?? ""}" name different tickets`;
  } else if (conflictingEpicLabels) {
    uncertainReason = "epic-labels-conflict";
    uncertainDetail = `epic labels disagree: ${[...epicAliases.values()].join(", ")}`;
  } else if (original.workspaceMissing) {
    uncertainReason = "workspace-missing";
    uncertainDetail = `workspace reference "${original.workspaceId ?? ""}" is not in the workspace list`;
  } else if (original.projectMissing) {
    uncertainReason = "project-missing";
    uncertainDetail = `project reference "${original.projectMissingId ?? ""}" is not in the project list`;
  } else if (workspace && workspace.projectId === null) {
    uncertainReason = "project-missing";
    uncertainDetail = "workspace has no project reference";
  }

  let desk: DeskId | null = null;
  let unmatchedReason: string | null = null;
  if (uncertainReason === null) {
    if (sharedKind !== null) {
      desk = sharedKind;
    } else if (distinctDesks.length === 1) {
      desk = distinctDesks[0]!;
    } else {
      // Secondary hints apply only without a primary desk identity. ADHOC promotes only for a
      // lead or an Adam context; plain workspaces with similar names stay native.
      const workspaceHint = workspaceDeskHint(workspaceName);
      if (roleKind === "lead") desk = "adam";
      else if (workspaceHint) desk = workspaceHint;
      else if (ticketKey || epicKey || isTicketsWorkspace(workspaceName)) desk = "tickets";
      else if (roleKind === "review") desk = "pr-review";
      else if (!entry.workspaceId) {
        unmatchedReason = "No workspace reference and no confirmed desk, role, ticket or epic signal";
      } else if (!original.projectMissing && !original.workspaceMissing) {
        desk = null;
      }
    }
  }

  const prGroup: "reviews" | "specialists" | null = desk === "pr-review" ? (isSpecialistCode(deskRoleLabel) || isSpecialistCode(role) ? "specialists" : "reviews") : null;

  return {
    entry,
    original,
    role,
    ticketKey,
    titleTicketKey,
    epicKey,
    workstream: workstreamLabel,
    desk: uncertainReason !== null || unmatchedReason !== null ? null : desk,
    sharedKind: uncertainReason !== null || unmatchedReason !== null ? null : sharedKind,
    ownerProject,
    uncertainReason,
    uncertainDetail,
    unmatchedReason,
    promotedAdhoc,
    isLead: roleKind === "lead",
    prGroup,
    ticketTopic: titleTopic ?? workspaceTopic,
    workspaceOwner: workspaceOwner(workspaceName),
  };
}

export function analyzeKontorPlacements(input: ClassifyInput): {
  readonly placements: readonly KontorPlacement[];
  readonly byId: ReadonlyMap<string, KontorPlacement>;
} {
  const contexts = buildContexts(input);
  const seen = new Set<string>();
  const uniqueEntries = input.entries.filter((entry) => {
    if (!entry.id || seen.has(entry.id)) return false;
    seen.add(entry.id);
    return true;
  });
  const placements = uniqueEntries.map((entry) => classifyEntry(
    entry,
    entry.workspaceId ? contexts.workspaces.get(entry.workspaceId) : undefined,
    contexts.providedProjects,
    input,
  ));
  return { placements, byId: new Map(placements.map((placement) => [placement.entry.id, placement])) };
}

function sessionState(entry: DirectoryEntry): OrganizationState {
  if (entry.needsInput || entry.goal?.question) return "needs_input";
  if (entry.status === "error") return "failed";
  if (isSessionRunning(entry)) return "running";
  if (hasSessionAttention(entry)) return "attention";
  return entry.status;
}

const STATE_KEYS: Readonly<Record<OrganizationState, keyof Omit<OrganizationAggregate, "total" | "native">>> = {
  needs_input: "needsInput", failed: "failed", running: "running", attention: "attention",
  initializing: "initializing", idle: "idle", closed: "closed",
};

function aggregateValues(entries: readonly DirectoryEntry[]): OrganizationAggregate {
  const counts = { needsInput: 0, failed: 0, running: 0, attention: 0, initializing: 0, idle: 0, closed: 0 };
  const native = { initializing: 0, idle: 0, running: 0, error: 0, closed: 0 };
  for (const entry of entries) {
    native[entry.status] += 1;
    counts[STATE_KEYS[sessionState(entry)]] += 1;
  }
  return { total: entries.length, ...counts, native };
}

type GroupExtras = {
  readonly alwaysVisible?: boolean;
  readonly defaultExpanded?: boolean;
  readonly emptyNote?: string;
  readonly references?: readonly SessionReference[];
  readonly detail?: string | null;
  readonly epic?: string | null;
  readonly desk?: boolean;
  readonly context?: string | null;
  readonly project?: OrganizationProject;
  readonly workspace?: OrganizationWorkspace;
};

function makeGroup(input: {
  readonly key: string;
  readonly kind: OrganizationGroup["kind"];
  readonly label: string;
  readonly parentKey: string | null;
  readonly depth: number;
  readonly sessions?: readonly DirectoryEntry[];
  readonly groups?: readonly OrganizationGroup[];
} & GroupExtras): OrganizationGroup {
  const sessions = input.sessions ?? [];
  const groups = input.groups ?? [];
  const entries = [...groups.flatMap((child) => child.entries), ...sessions];
  const references = input.references?.length ? input.references : undefined;
  return {
    key: input.key,
    kind: input.kind,
    label: input.label,
    shortCode: null,
    parentKey: input.parentKey,
    depth: input.depth,
    sessions,
    groups,
    entries,
    totalCount: entries.length,
    visibleCount: entries.length,
    aggregate: aggregateValues(entries),
    detail: input.detail ?? null,
    epic: input.epic ?? null,
    desk: input.desk ?? false,
    unit: "sessions",
    unitTotal: entries.length,
    unitVisible: entries.length,
    ...(input.alwaysVisible ? { alwaysVisible: true } : {}),
    ...(input.defaultExpanded !== undefined ? { defaultExpanded: input.defaultExpanded } : {}),
    ...(input.emptyNote !== undefined ? { emptyNote: input.emptyNote } : {}),
    ...(references ? { references } : {}),
    ...(input.context !== undefined ? { context: input.context } : {}),
    ...(input.project !== undefined ? { project: input.project } : {}),
    ...(input.workspace !== undefined ? { workspace: input.workspace } : {}),
  };
}

function orderIndex(siblingOrder: OrganizationInput["siblingOrder"], parentKey: string): Map<string, number> {
  const order = siblingOrder?.[parentKey] ?? [];
  return new Map(order.map((key, index) => [key, index]));
}

function sortSessions(entries: readonly DirectoryEntry[], parentKey: string, input: OrganizationInput): DirectoryEntry[] {
  const saved = orderIndex(input.siblingOrder, parentKey);
  return [...entries].sort((left, right) => {
    const leftLeaf = input.leafOrder?.get(left.id);
    const rightLeaf = input.leafOrder?.get(right.id);
    if (input.leafOrder && (leftLeaf !== undefined || rightLeaf !== undefined)) {
      return (leftLeaf ?? Number.MAX_SAFE_INTEGER) - (rightLeaf ?? Number.MAX_SAFE_INTEGER)
        || compareText(left.title, right.title) || compareText(left.id, right.id);
    }
    const leftOrder = saved.get(`session:${left.id}`);
    const rightOrder = saved.get(`session:${right.id}`);
    if (leftOrder !== undefined || rightOrder !== undefined) {
      return (leftOrder ?? Number.MAX_SAFE_INTEGER) - (rightOrder ?? Number.MAX_SAFE_INTEGER)
        || compareText(left.title, right.title) || compareText(left.id, right.id);
    }
    return compareText(left.title, right.title) || compareText(left.id, right.id);
  });
}

function sortGroups(
  groups: readonly OrganizationGroup[],
  parentKey: string,
  siblingOrder: OrganizationInput["siblingOrder"],
  rank: (group: OrganizationGroup) => number,
  tieBreak?: (left: OrganizationGroup, right: OrganizationGroup) => number,
): OrganizationGroup[] {
  const order = orderIndex(siblingOrder, parentKey);
  return [...groups].sort((left, right) => {
    const leftRank = rank(left);
    const rightRank = rank(right);
    if (leftRank !== rightRank) return leftRank - rightRank;
    const leftOrder = order.get(left.key);
    const rightOrder = order.get(right.key);
    if (leftOrder !== undefined || rightOrder !== undefined) {
      return (leftOrder ?? Number.MAX_SAFE_INTEGER) - (rightOrder ?? Number.MAX_SAFE_INTEGER);
    }
    return tieBreak?.(left, right) || compareText(left.label, right.label) || compareText(left.key, right.key);
  });
}

type TicketTopic = { readonly topic: string; readonly archived: boolean; readonly priority: number };
type TicketGroup = {
  readonly ticketKey: string;
  readonly epicKey: string | null;
  readonly leaves: KontorPlacement[];
  readonly references: { readonly placement: KontorPlacement; readonly association: string; readonly key: string }[];
  readonly topics: TicketTopic[];
};

type SharedGroup = {
  readonly ownerKind: "epic" | "tickets" | "adam";
  readonly ownerKey: string | null;
  readonly sharedKind: SharedKind;
  readonly sessions: KontorPlacement[];
};

type EpicGroup = {
  readonly epicKey: string;
  readonly tickets: TicketGroup[];
  readonly shared: SharedGroup[];
  readonly direct: KontorPlacement[];
  readonly directReferences: { readonly placement: KontorPlacement; readonly association: string; readonly key: string }[];
};

type Model = {
  readonly adamConversations: KontorPlacement[];
  readonly adamShared: SharedGroup[];
  readonly ticketsShared: SharedGroup[];
  readonly ticketsDirect: KontorPlacement[];
  readonly prReviews: KontorPlacement[];
  readonly prSpecialists: KontorPlacement[];
  readonly prKeeper: KontorPlacement[];
  readonly ticketsStandalone: TicketGroup[];
  readonly epics: EpicGroup[];
  readonly epicWorkstreams: ReadonlyMap<string, string | null>;
  readonly otherProjects: OrganizationGroup[];
  readonly unresolved: OrganizationGroup | null;
};

function sharedOwnerFor(placement: KontorPlacement): "epic" | "tickets" | "adam" {
  if (placement.epicKey) return "epic";
  if (placement.ownerProject === "tickets" || placement.ownerProject === "adam") return placement.ownerProject;
  if (placement.ticketKey) return "tickets";
  return "adam";
}

function buildModel(input: OrganizationInput, placements: readonly KontorPlacement[], includeReferences: boolean, includeWorkstreams: boolean): Model {
  const adamConversations: KontorPlacement[] = [];
  const prReviews: KontorPlacement[] = [];
  const prSpecialists: KontorPlacement[] = [];
  const prKeeper: KontorPlacement[] = [];
  const ticketsDirect: KontorPlacement[] = [];
  const shared = new Map<string, SharedGroup>();
  const tickets = new Map<string, TicketGroup>();
  const epics = new Map<string, EpicGroup>();
  const epicWorkstreamsRaw = new Map<string, Set<string>>();
  const unresolvedGroups = new Map<string, KontorPlacement[]>();
  const unrelated: KontorPlacement[] = [];
  const activeWorkspaceIds = new Set<string>();
  for (const placement of placements) if (placement.original.workspaceId) activeWorkspaceIds.add(placement.original.workspaceId);
  const inventoryWorkspaces: OrganizationWorkspace[] = [];
  const seenWorkspaceIds = new Set<string>();
  for (const workspace of input.workspaces ?? []) {
    if (!workspace.id || seenWorkspaceIds.has(workspace.id)) continue;
    seenWorkspaceIds.add(workspace.id);
    inventoryWorkspaces.push(workspace);
  }

  const ticketKeyOf = (epicKey: string | null, ticketKey: string) => `${epicKey ?? ""}\u0000${ticketKey}`;
  const ensureEpic = (epicKey: string): EpicGroup => {
    let epic = epics.get(epicKey);
    if (!epic) {
      epic = { epicKey, tickets: [], shared: [], direct: [], directReferences: [] };
      epics.set(epicKey, epic);
    }
    return epic;
  };
  const ensureTicket = (epicKey: string | null, ticketKey: string): TicketGroup => {
    const key = ticketKeyOf(epicKey, ticketKey);
    let ticket = tickets.get(key);
    if (!ticket) {
      ticket = { ticketKey, epicKey, leaves: [], references: [], topics: [] };
      tickets.set(key, ticket);
      if (epicKey) ensureEpic(epicKey).tickets.push(ticket);
    }
    return ticket;
  };
  const addUnresolved = (label: string, placement: KontorPlacement) => {
    const list = unresolvedGroups.get(label) ?? [];
    list.push(placement);
    unresolvedGroups.set(label, list);
  };
  const addEpicWorkstream = (epicKey: string | null, workstream: string | null) => {
    if (!includeWorkstreams || !epicKey || !workstream) return;
    const set = epicWorkstreamsRaw.get(epicKey) ?? new Set<string>();
    set.add(workstream);
    epicWorkstreamsRaw.set(epicKey, set);
  };
  const ensureShared = (ownerKind: "epic" | "tickets" | "adam", ownerKey: string | null, sharedKind: SharedKind): SharedGroup => {
    const key = `${ownerKind}:${ownerKey ?? ""}:${sharedKind}`;
    let group = shared.get(key);
    if (!group) {
      group = { ownerKind, ownerKey, sharedKind, sessions: [] };
      shared.set(key, group);
    }
    return group;
  };

  for (const placement of placements) {
    if (placement.epicKey) ensureEpic(placement.epicKey);
    if (placement.epicKey && placement.workstream) addEpicWorkstream(placement.epicKey, placement.workstream);
  }

  for (const placement of placements) {
    if (placement.uncertainReason !== null) { addUnresolved(uncertainReasonLabel(placement.uncertainReason), placement); continue; }
    if (placement.unmatchedReason !== null) { addUnresolved("Unmatched — no confirmed home", placement); continue; }
    const desk = placement.desk;
    if (isSharedCategory(desk)) {
      const sharedKind = placement.sharedKind ?? desk;
      const ownerKind = sharedOwnerFor(placement);
      const ownerKey = ownerKind === "epic" ? placement.epicKey : null;
      const group = ensureShared(ownerKind, ownerKey, sharedKind);
      group.sessions.push(placement);
      if (ownerKind === "epic" && placement.epicKey) {
        const epic = ensureEpic(placement.epicKey);
        if (!epic.shared.some((item) => item.sharedKind === sharedKind)) epic.shared.push(group);
      }
      continue;
    }
    if (desk === "adam") { adamConversations.push(placement); continue; }
    if (desk === "tickets") {
      if (placement.ticketKey) {
        const ticket = ensureTicket(placement.epicKey, placement.ticketKey);
        ticket.leaves.push(placement);
        if (placement.ticketTopic) ticket.topics.push({ topic: placement.ticketTopic, archived: placement.entry.archivedAt !== null, priority: ticketTopicPriority(placement.role) });
      } else if (placement.epicKey) {
        // A direct epic team session has no ticket workspace; it belongs directly on its epic.
        ensureEpic(placement.epicKey).direct.push(placement);
      } else {
        // A direct desk session has no ticket workspace; it belongs directly on Tickets.
        ticketsDirect.push(placement);
      }
      continue;
    }
    if (desk === "pr-review") {
      (placement.prGroup === "specialists" ? prSpecialists : prReviews).push(placement);
      continue;
    }
    if (desk === "pr-keeper") { prKeeper.push(placement); continue; }
    unrelated.push(placement);
  }

  // Empty shared native workspaces consolidate into their owning project's shared folder.
  for (const workspace of inventoryWorkspaces) {
    if (activeWorkspaceIds.has(workspace.id)) continue;
    const projectName = workspace.projectName ?? null;
    const sharedKind = workspaceSharedKind(workspace.name) ?? projectSharedKind(projectName);
    if (!sharedKind) continue;
    const epicKey = projectEpicKey(projectName);
    const projectDesk = projectDeskSignal(projectName);
    const ownerKind = epicKey ? "epic" : projectDesk === "tickets" ? "tickets" : "adam";
    const ownerKey = ownerKind === "epic" ? epicKey : null;
    if (!shared.has(`${ownerKind}:${ownerKey ?? ""}:${sharedKind}`)) {
      const group = ensureShared(ownerKind, ownerKey, sharedKind);
      if (ownerKind === "epic" && epicKey) {
        const epic = ensureEpic(epicKey);
        if (!epic.shared.some((item) => item.sharedKind === sharedKind)) epic.shared.push(group);
      }
    }
  }

  if (includeReferences) {
    for (const placement of placements) {
      if (placement.uncertainReason !== null || placement.unmatchedReason !== null) continue;
      if (!(placement.isLead && placement.desk === "adam" && (placement.ticketKey || placement.epicKey))) continue;
      const association = [placement.ticketKey ? `ticket key ${placement.ticketKey}` : null, placement.epicKey ? `epic key ${placement.epicKey}` : null].filter(Boolean).join(" · ");
      if (placement.ticketKey) {
        const ticket = ensureTicket(placement.epicKey, placement.ticketKey);
        ticket.references.push({ placement, association, key: `ref:${segment(placement.entry.id)}:ticket:${segment(placement.ticketKey)}` });
        if (placement.ticketTopic && ticket.topics.length === 0) ticket.topics.push({ topic: placement.ticketTopic, archived: placement.entry.archivedAt !== null, priority: ticketTopicPriority(placement.role) });
      } else if (placement.epicKey) {
        ensureEpic(placement.epicKey).directReferences.push({ placement, association, key: `ref:${segment(placement.entry.id)}:epic:${segment(placement.epicKey)}` });
      }
      addEpicWorkstream(placement.epicKey, placement.workstream);
    }
  }

  const sharedFor = (ownerKind: "epic" | "tickets" | "adam", ownerKey: string | null = null): SharedGroup[] => [...shared.values()]
    .filter((group) => group.ownerKind === ownerKind && (ownerKey === null || group.ownerKey === ownerKey))
    .sort((left, right) => compareText(DESK_LABELS[left.sharedKind], DESK_LABELS[right.sharedKind]));

  // Preserve other real projects and their native workspaces, including empty workspaces and
  // empty projects. Native identity is the project and workspace ID: missing inventory still
  // renders reachable session rows under their observed names, and duplicate inventory IDs count once.
  const unrelatedByWorkspace = new Map<string, KontorPlacement[]>();
  for (const placement of unrelated) {
    if (placement.original.workspaceId) {
      const list = unrelatedByWorkspace.get(placement.original.workspaceId) ?? [];
      list.push(placement);
      unrelatedByWorkspace.set(placement.original.workspaceId, list);
    } else {
      addUnresolved("Unmatched — no confirmed home", placement);
    }
  }
  const sessionCountsByWorkspace = new Map<string, number>();
  for (const placement of placements) if (placement.original.workspaceId) {
    sessionCountsByWorkspace.set(placement.original.workspaceId, (sessionCountsByWorkspace.get(placement.original.workspaceId) ?? 0) + 1);
  }
  const effectiveProjects = new Map<string, string>();
  for (const project of input.projects ?? []) {
    const name = clean(project.name);
    if (project.id && name && !effectiveProjects.has(project.id)) effectiveProjects.set(project.id, name);
  }
  for (const workspace of inventoryWorkspaces) {
    if (workspace.projectKey && workspace.projectName && !effectiveProjects.has(workspace.projectKey)) effectiveProjects.set(workspace.projectKey, clean(workspace.projectName) ?? workspace.projectName);
  }
  const nativeWorkspaces = new Map<string, NativeWorkspace>();
  for (const workspace of inventoryWorkspaces) {
    nativeWorkspaces.set(workspace.id, { id: workspace.id, name: clean(workspace.name), projectKey: workspace.projectKey ?? null, projectName: clean(workspace.projectName) });
  }
  for (const placement of placements) {
    const original = placement.original;
    if (original.projectId && original.projectName && !effectiveProjects.has(original.projectId)) effectiveProjects.set(original.projectId, original.projectName);
    if (!original.workspaceId) continue;
    const existing = nativeWorkspaces.get(original.workspaceId);
    if (existing) {
      nativeWorkspaces.set(original.workspaceId, {
        ...existing,
        name: existing.name ?? clean(original.workspaceName),
        projectKey: existing.projectKey ?? original.projectId,
        projectName: existing.projectName ?? clean(original.projectName),
      });
    } else {
      nativeWorkspaces.set(original.workspaceId, {
        id: original.workspaceId,
        name: clean(original.workspaceName),
        projectKey: original.projectId,
        projectName: clean(original.projectName),
      });
    }
  }
  for (const workspace of nativeWorkspaces.values()) {
    if (workspace.projectKey && workspace.projectName && !effectiveProjects.has(workspace.projectKey)) effectiveProjects.set(workspace.projectKey, workspace.projectName);
  }
  const preserved = [...effectiveProjects.entries()].filter(([, name]) =>
    projectDeskSignal(name) === null && projectSharedKind(name) === null && projectEpicKey(name) === null
  ).map(([id, name]) => ({ id, name })).sort((left, right) => compareText(left.name, right.name) || compareText(left.id, right.id));
  const projectNameCounts = new Map<string, number>();
  for (const project of preserved) projectNameCounts.set(project.name, (projectNameCounts.get(project.name) ?? 0) + 1);
  const workspaceNameCounts = new Map<string, Map<string, number>>();
  type NativeWorkspace = { id: string; name: string | null; projectKey: string | null; projectName: string | null };
  const candidateWorkspacesByProject = new Map<string, NativeWorkspace[]>();
  for (const workspace of nativeWorkspaces.values()) {
    if (!workspace.projectKey) continue;
    const list = candidateWorkspacesByProject.get(workspace.projectKey) ?? [];
    const included = unrelatedByWorkspace.has(workspace.id) || (sessionCountsByWorkspace.get(workspace.id) ?? 0) === 0;
    if (included) list.push(workspace);
    candidateWorkspacesByProject.set(workspace.projectKey, list);
  }
  for (const [projectId, workspaces] of candidateWorkspacesByProject) {
    const counts = new Map<string, number>();
    for (const workspace of workspaces) {
      const label = workspace.name ?? workspace.id;
      counts.set(label, (counts.get(label) ?? 0) + 1);
    }
    workspaceNameCounts.set(projectId, counts);
  }
  const otherProjects: OrganizationGroup[] = preserved.map((project) => {
    const projectKey = `folders:project:${segment(project.id)}`;
    const label = (projectNameCounts.get(project.name) ?? 0) > 1 ? `${project.name} · ${project.id}` : project.name;
    const workspaces = (candidateWorkspacesByProject.get(project.id) ?? [])
      .sort((left, right) => compareText(left.name ?? left.id, right.name ?? right.id) || compareText(left.id, right.id));
    const workspaceGroups = workspaces.map((workspace) => {
      const workspaceBase = workspace.name ?? workspace.id;
      const counts = workspaceNameCounts.get(project.id);
      const workspaceLabel = (counts?.get(workspaceBase) ?? 0) > 1 ? `${workspaceBase} · ${workspace.id}` : workspaceBase;
      const workspaceKey = `${projectKey}/workspace:${segment(workspace.id)}`;
      const sessions = (unrelatedByWorkspace.get(workspace.id) ?? []).map((placement) => placement.entry);
      const metadata: OrganizationWorkspace = {
        id: workspace.id,
        name: workspace.name ?? workspace.id,
        projectKey: project.id,
        projectName: project.name,
      };
      return makeGroup({
        key: workspaceKey,
        kind: "workspace",
        label: workspaceLabel,
        parentKey: projectKey,
        depth: 1,
        sessions: sortSessions(sessions, workspaceKey, input),
        workspace: metadata,
        defaultExpanded: true,
        emptyNote: "No sessions",
      });
    });
    return makeGroup({
      key: projectKey,
      kind: "project",
      label,
      parentKey: null,
      depth: 0,
      groups: sortGroups(workspaceGroups, projectKey, input.siblingOrder, () => 0),
      project: { id: project.id, name: project.name },
      defaultExpanded: true,
      emptyNote: "No sessions",
    });
  });

  const unresolvedReasons: OrganizationGroup[] = [...unresolvedGroups.entries()].sort((left, right) => compareText(left[0], right[0])).map(([label, list]) => {
    const key = `folders:unresolved:${segment(label)}`;
    return makeGroup({
      key,
      kind: "workspace",
      label,
      parentKey: "folders:unresolved",
      depth: 1,
      sessions: sortSessions(list.map((placement) => placement.entry), key, input),
      defaultExpanded: true,
      emptyNote: "No sessions",
    });
  });
  const unresolved = unresolvedReasons.length > 0 ? makeGroup({
    key: "folders:unresolved",
    kind: "project",
    label: "Unresolved",
    parentKey: null,
    depth: 0,
    groups: unresolvedReasons,
    defaultExpanded: true,
    emptyNote: "No sessions",
  }) : null;

  const epicWorkstreams = new Map<string, string | null>();
  for (const epic of epics.keys()) {
    const values = [...(epicWorkstreamsRaw.get(epic) ?? [])];
    epicWorkstreams.set(epic, values.length === 1 ? values[0]! : null);
  }
  for (const epic of epics.values()) {
    epic.tickets.sort((left, right) => compareText(left.ticketKey, right.ticketKey));
    epic.shared.sort((left, right) => compareText(DESK_LABELS[left.sharedKind], DESK_LABELS[right.sharedKind]));
  }
  return {
    adamConversations,
    adamShared: sharedFor("adam"),
    ticketsShared: sharedFor("tickets"),
    ticketsDirect,
    prReviews,
    prSpecialists,
    prKeeper,
    ticketsStandalone: [...tickets.values()].filter((ticket) => ticket.epicKey === null).sort((left, right) => compareText(left.ticketKey, right.ticketKey)),
    epics: [...epics.values()].sort((left, right) => compareText(left.epicKey, right.epicKey)),
    epicWorkstreams,
    otherProjects,
    unresolved,
  };
}

function ticketWorkspaceLabel(ticket: TicketGroup): string {
  const active = ticket.topics.filter((item) => !item.archived && item.topic);
  const pool = active.length > 0 ? active : ticket.topics.filter((item) => item.topic);
  const topic = [...pool].sort((left, right) => left.priority - right.priority || compareText(left.topic, right.topic))[0]?.topic ?? null;
  return `Ticket ${SEPARATOR} ${ticket.ticketKey}${topic ? ` ${SEPARATOR} ${topic}` : ""}`;
}

function referenceRow(placement: KontorPlacement, key: string, association: string): SessionReference {
  return { entry: placement.entry, key, association };
}

function renderSharedWorkspace(group: SharedGroup, keyPrefix: string, depth: number, input: OrganizationInput): OrganizationGroup {
  const key = `${keyPrefix}/shared:${group.sharedKind}`;
  const sessions = [...group.sessions].sort((left, right) => compareText(left.entry.title, right.entry.title) || compareText(left.entry.id, right.entry.id)).map((placement) => placement.entry);
  return makeGroup({
    key,
    kind: "workspace",
    label: DESK_LABELS[group.sharedKind],
    parentKey: keyPrefix,
    depth,
    sessions: sortSessions(sessions, key, input),
    defaultExpanded: true,
    emptyNote: "No sessions",
  });
}

function renderTicketWorkspace(ticket: TicketGroup, keyPrefix: string, depth: number, input: OrganizationInput, includeReferences: boolean): OrganizationGroup {
  const key = `${keyPrefix}/ticket:${segment(ticket.ticketKey)}`;
  const references = includeReferences ? ticket.references.map((reference) => referenceRow(reference.placement, `${key}/${reference.key}`, reference.association)) : [];
  return makeGroup({
    key,
    kind: "workspace",
    label: ticketWorkspaceLabel(ticket),
    parentKey: keyPrefix,
    depth,
    sessions: sortSessions(ticket.leaves.map((placement) => placement.entry), key, input),
    references,
    defaultExpanded: true,
    emptyNote: "No sessions",
  });
}

export function buildKontorSessionTree(input: OrganizationInput): OrganizationGroup[] {
  const includeReferences = input.treeMode !== "paseo";
  const includeWorkstreams = input.treeMode !== "paseo";
  const { placements } = analyzeKontorPlacements(input);
  const model = buildModel(input, placements, includeReferences, includeWorkstreams);
  const joinOptions = { ...input, labelsComplete: input.labelsComplete };

  const adamKey = "folders:project:adam";
  const adamChildren = sortGroups([
    makeGroup({
      key: `${adamKey}/conversations`,
      kind: "workspace",
      label: "Conversations",
      parentKey: adamKey,
      depth: 1,
      sessions: sortSessions(model.adamConversations.map((placement) => placement.entry), `${adamKey}/conversations`, joinOptions),
      defaultExpanded: true,
      emptyNote: "No sessions",
    }),
    ...model.adamShared.map((group) => renderSharedWorkspace(group, adamKey, 1, joinOptions)),
  ], adamKey, input.siblingOrder, (group) => group.label === "Conversations" ? 0 : 1, (left, right) => {
    const order = ["Advisors", "Committees", "Investigations"];
    return order.indexOf(left.label) - order.indexOf(right.label);
  });

  const ticketsKey = "folders:project:tickets";
  const ticketStandaloneNodes = model.ticketsStandalone.map((ticket) => renderTicketWorkspace(ticket, ticketsKey, 1, joinOptions, includeReferences));
  const ticketsChildren = sortGroups([
    ...ticketStandaloneNodes,
    ...model.ticketsShared.map((group) => renderSharedWorkspace(group, ticketsKey, 1, joinOptions)),
  ], ticketsKey, input.siblingOrder, () => 0);
  const ticketsDirectSessions = sortSessions(model.ticketsDirect.map((placement) => placement.entry), ticketsKey, joinOptions);

  const prReviewKey = "folders:project:pr-review";
  const prReviewChildren = sortGroups([
    makeGroup({
      key: `${prReviewKey}/reviews`,
      kind: "workspace",
      label: "Reviews",
      parentKey: prReviewKey,
      depth: 1,
      sessions: sortSessions(model.prReviews.map((placement) => placement.entry), `${prReviewKey}/reviews`, joinOptions),
      defaultExpanded: true,
      emptyNote: "No sessions",
    }),
    makeGroup({
      key: `${prReviewKey}/specialists`,
      kind: "workspace",
      label: "Specialists",
      parentKey: prReviewKey,
      depth: 1,
      sessions: sortSessions(model.prSpecialists.map((placement) => placement.entry), `${prReviewKey}/specialists`, joinOptions),
      defaultExpanded: true,
      emptyNote: "No sessions",
    }),
  ], prReviewKey, input.siblingOrder, (group) => group.label === "Reviews" ? 0 : 1);

  const prKeeperKey = "folders:project:pr-keeper";
  const prKeeperChildren = [makeGroup({
    key: `${prKeeperKey}/follow-ups`,
    kind: "workspace",
    label: "Follow-ups",
    parentKey: prKeeperKey,
    depth: 1,
    sessions: sortSessions(model.prKeeper.map((placement) => placement.entry), `${prKeeperKey}/follow-ups`, joinOptions),
    defaultExpanded: true,
    emptyNote: "No sessions",
  })];

  const fixedRoots: OrganizationGroup[] = [
    makeGroup({ key: adamKey, kind: "project", label: "Adam", parentKey: null, depth: 0, groups: adamChildren, alwaysVisible: true, defaultExpanded: true, emptyNote: "No sessions" }),
    makeGroup({ key: ticketsKey, kind: "project", label: "Tickets", parentKey: null, depth: 0, groups: ticketsChildren, sessions: ticketsDirectSessions, alwaysVisible: true, defaultExpanded: true, emptyNote: "No sessions" }),
    makeGroup({ key: prReviewKey, kind: "project", label: "PR Review", parentKey: null, depth: 0, groups: prReviewChildren, alwaysVisible: true, defaultExpanded: true, emptyNote: "No sessions" }),
    makeGroup({ key: prKeeperKey, kind: "project", label: "PR Keeper", parentKey: null, depth: 0, groups: prKeeperChildren, alwaysVisible: true, defaultExpanded: true, emptyNote: "No sessions" }),
  ];

  const workstreamFor = (epicKey: string) => includeWorkstreams ? model.epicWorkstreams.get(epicKey) ?? null : null;
  const epicNodes: OrganizationGroup[] = model.epics.map((epic) => {
    const epicPrefix = `folders:epic:${segment(epic.epicKey)}`;
    const workstream = workstreamFor(epic.epicKey);
    const epicDepth = workstream ? 1 : 0;
    const epicParent = workstream ? `folders:workstream:${segment(workstream)}` : null;
    const ticketNodes = epic.tickets.map((ticket) => renderTicketWorkspace(ticket, epicPrefix, epicDepth + 1, joinOptions, includeReferences));
    const sharedNodes = epic.shared.map((group) => renderSharedWorkspace(group, epicPrefix, epicDepth + 1, joinOptions));
    const references = includeReferences ? epic.directReferences.map((reference) => referenceRow(reference.placement, `${epicPrefix}/${reference.key}`, reference.association)) : [];
    const children = sortGroups([
      ...ticketNodes,
      ...sharedNodes,
    ], epicPrefix, input.siblingOrder, (group) => group.label.startsWith(`Ticket ${SEPARATOR}`) ? 0 : 1);
    return makeGroup({
      key: epicPrefix,
      kind: "project",
      label: `Epic ${SEPARATOR} ${epic.epicKey}`,
      parentKey: epicParent,
      depth: epicDepth,
      groups: children,
      sessions: sortSessions(epic.direct.map((placement) => placement.entry), epicPrefix, joinOptions),
      references,
      epic: epic.epicKey,
      defaultExpanded: true,
      emptyNote: "No sessions",
    });
  });

  let topEpics: OrganizationGroup[] = epicNodes;
  if (includeWorkstreams) {
    const wrapped = new Map<string, OrganizationGroup[]>();
    const unwrapped: OrganizationGroup[] = [];
    for (const node of epicNodes) {
      const epicKey = node.epic ?? "";
      const workstream = workstreamFor(epicKey);
      if (workstream) {
        const list = wrapped.get(workstream) ?? [];
        list.push(node);
        wrapped.set(workstream, list);
      } else {
        unwrapped.push(node);
      }
    }
    const workstreamNodes: OrganizationGroup[] = [...wrapped.entries()].sort((left, right) => compareText(left[0], right[0])).map(([workstream, children]) => {
      const key = `folders:workstream:${segment(workstream)}`;
      return makeGroup({
        key,
        kind: "workstream",
        label: workstream,
        parentKey: null,
        depth: 0,
        groups: sortGroups(children, key, input.siblingOrder, () => 0),
        defaultExpanded: true,
        emptyNote: "No sessions",
      });
    });
    topEpics = [...workstreamNodes, ...unwrapped];
  }

  const foldRoots = [
    ...fixedRoots,
    ...topEpics,
    ...model.otherProjects,
    ...(model.unresolved ? [model.unresolved] : []),
  ];
  const fixedIndex = new Map(KONTOR_FIXED_PROJECTS.map((project, index) => [`folders:project:${project.id}`, index]));
  return sortGroups(foldRoots, "root", input.siblingOrder, (group) => {
    if (fixedIndex.has(group.key)) return 0;
    if (group.key.startsWith("folders:workstream:") || group.key.startsWith("folders:epic:")) return 1;
    if (group.key === "folders:unresolved") return 3;
    return 2;
  }, (left, right) => {
    const leftFixed = fixedIndex.get(left.key);
    const rightFixed = fixedIndex.get(right.key);
    if (leftFixed !== undefined && rightFixed !== undefined) return leftFixed - rightFixed;
    return compareText(left.label, right.label);
  });
}

import { buildKontorSessionTree } from "./kontor-session-tree";
import {
  hasSessionAttention,
  isSessionRunning,
  type DirectoryEntry,
} from "./session-directory";

export const OTHER_WORKSTREAM = "Other work";
export const UNASSIGNED_EPIC = "Unassigned";
/**
 * What the tree and results show for UNASSIGNED_EPIC: nothing links an epic, which is not "no epic". Group keys
 * keep the original word, so saved disclosure still applies.
 */
export const NO_LINKED_EPIC = "No epic linked";
/** A session Kontor created as intentional ad hoc work. */
export const AD_HOC_WORK = "Ad hoc";
/** A session whose epic sources disagree; never read as ad hoc or as no epic. */
export const EPIC_CONFLICT = "Epic sources disagree";
export const UNASSIGNED_WORKSPACE = "Unassigned workspace";

export type OrganizationGroupKind =
  | "workstream"
  | "epic"
  | "workspace-kind"
  | "workspace"
  | "project"
  | "role"
  | "flat";

/** Each session counts once, in the first state of STATE_PRIORITY it shows. */
export type OrganizationAggregate = {
  readonly total: number;
  readonly needsInput: number;
  readonly failed: number;
  readonly running: number;
  readonly attention: number;
  readonly initializing: number;
  readonly idle: number;
  readonly closed: number;
  readonly native: Readonly<Record<DirectoryEntry["status"], number>>;
};

export type OrganizationState =
  | "needs_input"
  | "failed"
  | "running"
  | "attention"
  | "initializing"
  | "idle"
  | "closed";

export const STATE_PRIORITY: readonly OrganizationState[] = [
  "needs_input",
  "failed",
  "running",
  "attention",
  "initializing",
  "idle",
  "closed",
];

export const STATE_LABELS: Readonly<Record<OrganizationState, string>> = {
  needs_input: "Needs input",
  failed: "Error",
  running: "Running",
  attention: "Attention",
  initializing: "Starting",
  idle: "Idle",
  closed: "Closed",
};

const STATE_COUNTS: Readonly<Record<OrganizationState, keyof Omit<OrganizationAggregate, "total" | "native">>> = {
  needs_input: "needsInput",
  failed: "failed",
  running: "running",
  attention: "attention",
  initializing: "initializing",
  idle: "idle",
  closed: "closed",
};

export type OrganizationGroup = {
  readonly key: string;
  readonly kind: OrganizationGroupKind;
  readonly label: string;
  readonly shortCode: string | null;
  readonly parentKey: string | null;
  readonly depth: number;
  readonly sessions: readonly DirectoryEntry[];
  readonly groups: readonly OrganizationGroup[];
  readonly entries: readonly DirectoryEntry[];
  readonly totalCount: number;
  readonly visibleCount: number;
  /** Summarizes the visible sessions once a filter has run. */
  readonly aggregate: OrganizationAggregate;
  /** Secondary context beside the label, such as an epic count. */
  readonly detail: string | null;
  /** Resolved epic of an epic group; null elsewhere and for the no-linked-epic group. */
  readonly epic: string | null;
  /** How an epic row's sessions settle their epic; absent on other rows. */
  readonly association?: EpicAssociation;
  /** An epic row's native project where its workstream spans projects: secondary context, never the label. */
  readonly context?: string | null;
  /** Workspace-kind groups count workspaces; every other group counts sessions. */
  readonly unit: "sessions" | "workspaces";
  readonly unitTotal: number;
  readonly unitVisible: number;
  /** A native desk project or a workstream containing declared desk work. */
  readonly desk: boolean;
  /** Native identity for a durable desk project; associations never parent its workspaces. */
  readonly project?: OrganizationProject;
  /** Native metadata for an empty workspace, retained through display placement. */
  readonly workspace?: OrganizationWorkspace;
  /** Fixed desk roots and their structural folders stay visible even when empty. */
  readonly alwaysVisible?: boolean;
  /** First-visit disclosure for a group when the saved choice is absent. */
  readonly defaultExpanded?: boolean;
  /** Empty-state note for a fixed/projection folder, such as "No sessions". */
  readonly emptyNote?: string;
  /** Kontor-only lead references under this group; they never count as another session. */
  readonly references?: readonly SessionReference[];
};

export type OrganizationDisplayMapping = {
  readonly workstream?: string;
  readonly epic?: string;
};

/** A Kontor-only reference to a session whose one real row sits elsewhere. */
export type SessionReference = {
  readonly entry: DirectoryEntry;
  readonly key: string;
  readonly association: string;
};

export type OrganizationInput = {
  readonly entries: readonly DirectoryEntry[];
  readonly grouping?: "hierarchy" | "placement" | "role" | "flat" | "folders";
  /** The projection mode for the folders grouping; Kontor adds workstream wrappers and lead references. */
  readonly treeMode?: "kontor" | "paseo";
  readonly favorites?: readonly string[];
  readonly siblingOrder?: Readonly<Record<string, readonly string[]>>;
  readonly displayMappings?: Readonly<Record<string, OrganizationDisplayMapping>>;
  readonly expandedGroups?: Readonly<Record<string, boolean>>;
  readonly workspaces?: readonly OrganizationWorkspace[];
  readonly projects?: readonly OrganizationProject[];
  /** An explicit sort's position per session ID; it replaces saved and default session order, never group order. */
  readonly leafOrder?: ReadonlyMap<string, number>;
  /** A workstream filter is active: sessions group by their workstream and epic, not by native desk project or project. */
  readonly byWorkstream?: boolean;
  /** Shared catalog rows carry labels only when this is true; false keeps label-derived grouping out of the tree. */
  readonly labelsComplete?: boolean;
};
export type OrganizationWorkspace = { readonly id: string; readonly name: string; readonly projectKey?: string | null; readonly projectName?: string | null };
export type OrganizationProject = { readonly id: string; readonly name: string };

const DESK_PROJECT_SCOPE = "desk-project:";
export function deskProjectScope(projectId: string): string {
  return `${DESK_PROJECT_SCOPE}${encodeURIComponent(projectId)}`;
}

/** Native IDs keep same-named desks distinct and survive a rename; the project feed includes empty desks. */
export function deriveDeskScopes(
  entries: readonly DirectoryEntry[],
  workspaces: readonly OrganizationWorkspace[] = [],
  projects: readonly OrganizationProject[] = [],
): { readonly id: string; readonly label: string; readonly projectId: string }[] {
  const names = new Map(projects.map((project) => [project.id, project.name]));
  for (const workspace of workspaces) {
    if (workspace.projectKey && workspace.projectName && !names.has(workspace.projectKey)) names.set(workspace.projectKey, workspace.projectName);
  }
  for (const entry of entries) {
    if (entry.projectKey && entry.projectName && !names.has(entry.projectKey)) names.set(entry.projectKey, entry.projectName);
  }
  return [...names].filter(([, name]) => nativeDesk(name) !== null)
    .map(([projectId, label]) => ({ id: deskProjectScope(projectId), label, projectId }))
    .sort((left, right) => left.label.localeCompare(right.label) || left.projectId.localeCompare(right.projectId));
}

export type OrganizationRow =
  | {
      readonly kind: "group";
      readonly group: OrganizationGroup;
      readonly depth: number;
      readonly expanded: boolean;
    }
  | {
      readonly kind: "session";
      readonly entry: DirectoryEntry;
      readonly depth: number;
      readonly parentKey: string;
    }
  | {
      /** A Kontor-only lead reference rendered as a light link, never a second session row. */
      readonly kind: "reference";
      readonly entry: DirectoryEntry;
      readonly depth: number;
      readonly parentKey: string;
      readonly referenceKey: string;
      readonly association: string;
    }
  | {
      /** Expanded empty workspaces and zero-workspace native desks say so explicitly. */
      readonly kind: "empty";
      readonly depth: number;
      readonly parentKey: string;
      readonly entity?: "project";
      readonly note?: string;
    };

const SEPARATOR = "\u2022";

/** The Role view's role headers are top-level rows; this is only their parent key, so a saved Arrange order applies. */
export const ROLE_ROOT_KEY = "roles";
export const NO_ROLE = "No role";
export const NO_ROLE_KEY = `${ROLE_ROOT_KEY}/no-role`;
/** Display order only; it implies no handoff, sequence or completion. */
export const ROLE_ORDER: readonly string[] = ["LSA", "TPM", "SA", "SWE", "QA", "AUD", "UAT", "SEC", "REV A", "REV B", "JUDGE"];

function clean(value: string | null | undefined): string | null {
  if (typeof value !== "string") {
    return null;
  }
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : null;
}

function segment(value: string): string {
  return encodeURIComponent(value.trim()) || "unknown";
}

export function sessionKey(id: string): string {
  return `session:${id}`;
}

export function workspaceMappingKey(workspaceId: string): string {
  return `workspace:${workspaceId}`;
}

export function sessionMappingKey(sessionId: string): string {
  return `session:${sessionId}`;
}

export function prefixBeforeSeparator(value: string | null | undefined): string | null {
  const trimmed = clean(value);
  if (trimmed === null) {
    return null;
  }
  const separator = trimmed.indexOf(SEPARATOR);
  if (separator < 0) {
    return null;
  }
  return clean(trimmed.slice(0, separator));
}

export function workspaceKindPrefix(workspaceName: string | null | undefined): string | null {
  return prefixBeforeSeparator(workspaceName);
}

export function sessionRolePrefix(title: string | null | undefined): string | null {
  return prefixBeforeSeparator(title);
}

/**
 * Role text as one code: NFC, Unicode whitespace trimmed and collapsed to one space, and upper case
 * without the host locale, so "qi" reads as QI under a Turkish locale too. Punctuation and suffixes
 * stay: QA1 is not QA, and REV A is not REV B. This is not full Unicode case folding.
 */
function roleCode(value: string): string | null {
  return value.normalize("NFC").replace(/\s+/gu, " ").trim().toUpperCase() || null;
}

/** A role label's code; `-` and `_` read as spaces in role labels, so `rev_a` is REV A. */
export function labelRoleCode(value: string | null | undefined): string | null {
  return typeof value === "string" ? roleCode(value.replace(/[-_]+/g, " ")) : null;
}

/** The code of a title's prefix before the first "•"; its punctuation is kept. */
export function titleRoleCode(title: string | null | undefined): string | null {
  const prefix = sessionRolePrefix(title);
  return prefix === null ? null : roleCode(prefix);
}

export type RoleSource = "kontor.role" | "role" | "title";

export type SessionRole = {
  /** The role's code, also its Role view group; null when nothing names a role. */
  readonly code: string | null;
  readonly source: RoleSource | null;
  /** A source that names another role; it loses, and the row shows it as a cue. */
  readonly conflicts: readonly { readonly source: RoleSource; readonly code: string }[];
};

/**
 * The role a session is shown under: the `kontor.role` label, then the `role` label, then the title
 * prefix. Display only: Board task joins and team declarations read labels, never the title.
 */
export function sessionRole(entry: DirectoryEntry): SessionRole {
  const named = [
    { source: "kontor.role" as const, code: labelRoleCode(entry.labels["kontor.role"]) },
    { source: "role" as const, code: labelRoleCode(entry.labels.role) },
    { source: "title" as const, code: titleRoleCode(entry.title) },
  ].filter((candidate): candidate is { source: RoleSource; code: string } => candidate.code !== null);
  const chosen = named[0];
  if (!chosen) return { code: null, source: null, conflicts: [] };
  const conflicts = named.filter((other, index) => other.code !== chosen.code && named.findIndex((first) => first.code === other.code) === index);
  return { code: chosen.code, source: chosen.source, conflicts };
}

function shortCode(prefix: string): string {
  return prefix.toLocaleUpperCase();
}

function normalizedPrefix(prefix: string): string {
  return prefix.trim().toLocaleLowerCase();
}

function mappedValue(
  mappings: OrganizationInput["displayMappings"],
  entry: DirectoryEntry,
  field: "workstream" | "epic",
): string | null {
  const session = mappings?.[sessionMappingKey(entry.id)]?.[field];
  if (clean(session) !== null) {
    return clean(session);
  }
  if (entry.workspaceId) {
    const workspace = mappings?.[workspaceMappingKey(entry.workspaceId)]?.[field];
    if (clean(workspace) !== null) {
      return clean(workspace);
    }
  }
  return null;
}

/** Label keys whose value names a session's epic. */
export const EPIC_LABELS = ["epic", "jira.epic", "origin.epic", "asma.epic"] as const;
/** Label keys whose exact value may name a task's Jira key. */
export const TASK_JIRA_LABELS = ["jira.issue", "task", "asma.task"] as const;
/** Label key whose exact value may name a task's Kontor ticket. */
export const TASK_TICKET_LABEL = "kontor.ticket";

/** Persona label prefixes Kontor writes on a session it creates as ad hoc work; the hash after `@` versions the text. */
export const AD_HOC_PERSONAS = ["kontor-lsa-adhoc@", "kontor-lsa-adhoc+bootstrap@"] as const;
/** What the current Jira identity says of a key with no epic above it; it disagrees with any epic. */
const NO_EPIC = "no epic";
/** The label Kontor writes on every session it creates, carrying the create request's ID. */
export const CREATED_BY_KONTOR_LABEL = "create.request";

/**
 * How a session's epic is settled, in resolution order: an epic; a conflict, which stops there; a declared task
 * no source files, which stays unlinked; a standalone ticket Kontor verified when it created the session; ad hoc
 * work Kontor created as such; otherwise unlinked.
 */
export type EpicAssociation = "epic" | "conflict" | "ticket" | "adhoc" | "unlinked";

/** A session's epic, null when unknown; the note names the sources that settle it or why it is unknown. */
export type SessionEpic = { readonly epic: string | null; readonly note: string; readonly association: EpicAssociation; readonly ticket?: string };

/**
 * A display mapping wins. Otherwise the epic labels and, for each key they, a task label or the `ticket` label
 * name, the current Jira identity, else the dated captures, must all agree. The identity answers every key it
 * covers, and an older key it returns under its current one names that same issue; a capture is dated evidence only
 * for a key the identity was never asked for, so a key it could not answer stays unanswered. A label they disagree
 * with makes the epic unknown. Only the identity can show an issue has no epic above it, and that leaves the session
 * unlinked with the reason, never filed elsewhere. Without an epic, a `ticket` label or the ad hoc persona counts
 * only on a session Kontor created; a title, parent session, project or persona hash never settles anything.
 */
export function sessionEpic(entry: DirectoryEntry, mappings: OrganizationInput["displayMappings"]): SessionEpic {
  const mapped = mappedValue(mappings, entry, "epic");
  if (mapped !== null) return { epic: mapped, note: "from a display mapping", association: "epic" };
  const identity = entry.jira?.identity;
  // An epic key Jira now returns under another names the same issue as that one.
  const current = (key: string): string => identity?.issues.get(key.toUpperCase())?.key ?? key;
  const labelled = EPIC_LABELS.flatMap((key) => {
    const value = clean(entry.labels[key]);
    return value === null ? [] : [{ value: current(value), source: `the ${key} label${current(value) === value ? "" : ` ${value.toUpperCase()}`}` }];
  });
  const tasks = [...new Set(TASK_JIRA_LABELS.flatMap((key) => clean(entry.labels[key])?.toUpperCase() ?? []))];
  const ticket = clean(entry.labels.ticket)?.toUpperCase();
  const observed = entry.jira?.observed.join(" / ");
  const declared = [...EPIC_LABELS.flatMap((key) => clean(entry.labels[key])?.toUpperCase() ?? []), ...tasks, ...ticket ? [ticket] : []];
  const captured = [...new Set(declared)].flatMap((key) => {
    const issue = identity?.issues.get(key);
    if (identity && issue) return [{ value: issue.epic ?? NO_EPIC, source: `Jira as observed ${identity.asOf} for ${key}${issue.key === key ? "" : ` (now ${issue.key})`}` }];
    if (identity?.unanswered.has(key)) return [];
    const epic = entry.jira?.epics.get(key);
    return epic === undefined ? [] : [{ value: epic === null ? null : current(epic), source: epic === null ? `the Jira captures of ${observed} disagree on ${key}` : `the Jira capture of ${observed} for ${key}` }];
  });
  const claims = [...labelled, ...captured];
  const values = claims.map(({ value }) => value?.toUpperCase() ?? null);
  if (new Set(values).size > 1 || values.includes(null)) {
    // One statement per distinct value; labels come first.
    const said = claims.filter((_, index) => values.indexOf(values[index] ?? null) === index);
    return { epic: null, note: `sources disagree: ${said.map(({ value, source }) => value === null ? source : `${source} says ${value}`).join("; ")}`, association: "conflict" };
  }
  // What the identity said of a key it answered with no epic, or could not answer; a dated capture of it stays apart.
  const answered = (key: string): string | null => {
    const issue = identity?.issues.get(key);
    if (issue) return `${key} (${issue.type}${issue.key === key ? "" : `, now ${issue.key}`}) has no epic in Jira as observed ${identity!.asOf}`;
    const reason = identity?.unanswered.get(key);
    const dated = entry.jira?.epics.get(key);
    return reason ? `${reason} as of ${identity!.asOf}${dated ? `; the Jira capture of ${observed} filed it under ${dated}` : ""}` : null;
  };
  const epic = labelled[0]?.value ?? captured[0]?.value ?? null;
  // An epic label stays the assignment when Jira could not answer for a key; the note says what went unverified.
  const unverified = [...new Set(declared)].filter((key) => identity?.unanswered.has(key)).map((key) => answered(key)).join("; ");
  if (epic !== null && epic !== NO_EPIC) return { epic, note: `from ${claims.map(({ source }) => source).join(" and ")}${unverified ? `; not verified: ${unverified}` : ""}`, association: "epic" };
  const created = clean(entry.labels[CREATED_BY_KONTOR_LABEL]) !== null;
  const verified = created && ticket !== undefined;
  // A declared task no source files stays unlinked: the intent recorded at creation never stands in for its epic.
  const named = tasks.filter((key) => !(verified && key === ticket));
  const checked = ticket === undefined ? null : answered(ticket);
  if (!named.length && verified) return { epic: null, note: `a standalone ticket, checked in Jira when Kontor created the session${checked ? `; ${checked}` : ""}`, association: "ticket", ticket };
  const persona = entry.labels.persona ?? "";
  if (!named.length && created && AD_HOC_PERSONAS.some((prefix) => persona.startsWith(prefix))) return { epic: null, note: "created by Kontor as ad hoc work", association: "adhoc" };
  const unchecked = ticket === undefined ? "" : created ? `; the ticket ${ticket} is not the declared task` : `; the ticket label ${ticket} has no Kontor creation record`;
  const uncovered = named.filter((key) => answered(key) === null);
  const reads = [identity ? `the Jira identity read of ${identity.asOf}` : null, observed ? `the Jira capture of ${observed}` : null].filter((read) => read !== null);
  const reasons = [
    ...named.flatMap((key) => answered(key) ?? []),
    ...uncovered.length ? [reads.length ? `${uncovered.join(", ")} is not in ${reads.join(" or ")}` : `no Jira capture read for ${uncovered.join(", ")}`] : [],
  ];
  return { epic: null, note: `${reasons.length ? reasons.join("; ") : "no epic or task label"}${unchecked}`, association: "unlinked" };
}
/** What a row or result shows for the session's association: its epic, else the kind of work it is. */
export function associationLabel({ epic, association, ticket }: SessionEpic): string {
  return epic ?? (association === "ticket" ? `Ticket ${ticket}` : association === "adhoc" ? AD_HOC_WORK : association === "conflict" ? EPIC_CONFLICT : NO_LINKED_EPIC);
}
/** The epic as session details show it, with its sources; ad hoc work and a verified ticket name what they are. */
export function epicDetail(resolved: SessionEpic): string {
  const known = resolved.association === "adhoc" || resolved.association === "ticket";
  return `${known ? associationLabel(resolved) : resolved.epic ?? "Unknown"}, ${resolved.note}`;
}

/** The workstream a display mapping or label names and the session's epic; null where none does, so a declared "Other work" is not read as absent. */
export function declaredScope(
  entry: DirectoryEntry,
  mappings: OrganizationInput["displayMappings"],
): { readonly workstream: string | null; readonly epic: string | null } {
  const workstream =
    mappedValue(mappings, entry, "workstream") ??
    clean(entry.labels.desk) ??
    clean(entry.labels.workstream);
  return { workstream, epic: sessionEpic(entry, mappings).epic };
}

/**
 * The desk a native project's name makes it: "DESK • PR REVIEW" is pr-review, the form the PR desk's
 * own `desk` label uses, so labelled and unlabelled members share one group. A naming convention, not
 * a label: it only fills a workstream nothing declares, and the project ID stays the identity.
 */
export function nativeDesk(projectName: string | null | undefined): string | null {
  const prefix = prefixBeforeSeparator(projectName);
  if (prefix === null || normalizedPrefix(prefix) !== "desk") {
    return null;
  }
  const name = clean(projectName!.slice(projectName!.indexOf(SEPARATOR) + 1));
  return name === null ? null : name.toLocaleLowerCase().replace(/[\s_]+/g, "-");
}

/** Mapping, then desk and workstream labels; a native desk project fills what none declares, then Other work. */
export function organizationScope(
  entry: DirectoryEntry,
  mappings: OrganizationInput["displayMappings"],
): { readonly workstream: string; readonly epic: string } {
  const declared = declaredScope(entry, mappings);
  return {
    workstream: declared.workstream ?? nativeDesk(entry.projectName) ?? OTHER_WORKSTREAM,
    epic: declared.epic ?? UNASSIGNED_EPIC,
  };
}

/** The epic as shown: UNASSIGNED_EPIC is unknown, never a claim that the session has no epic. */
export function epicLabel(epic: string): string {
  return epic === UNASSIGNED_EPIC ? NO_LINKED_EPIC : epic;
}

function workspaceOf(entry: DirectoryEntry): {
  readonly key: string;
  readonly label: string;
} {
  if (entry.workspaceId) {
    return {
      key: `id:${entry.workspaceId}`,
      label:
        clean(entry.workspaceName) ??
        `Workspace ${entry.workspaceId}`,
    };
  }
  const name = clean(entry.workspaceName);
  if (name !== null) {
    return { key: `name:${normalizedPrefix(name)}`, label: name };
  }
  const cwd = clean(entry.cwd);
  if (cwd !== null) {
    return { key: `cwd:${cwd}`, label: cwd };
  }
  return { key: "unassigned", label: UNASSIGNED_WORKSPACE };
}

/** The workspace label the tree shows for a session. */
export function workspaceLabel(entry: DirectoryEntry): string {
  return workspaceOf(entry).label;
}

export function sessionState(entry: DirectoryEntry): OrganizationState {
  if (entry.needsInput || entry.goal?.question) {
    return "needs_input";
  }
  if (entry.status === "error") {
    return "failed";
  }
  // Reported background work is running work: Paseo's own bucket ranks it with `running`.
  if (isSessionRunning(entry)) {
    return "running";
  }
  if (hasSessionAttention(entry)) {
    return "attention";
  }
  return entry.status;
}

function aggregateValues(entries: readonly DirectoryEntry[]): OrganizationAggregate {
  const counts = { needsInput: 0, failed: 0, running: 0, attention: 0, initializing: 0, idle: 0, closed: 0 };
  const native = { initializing: 0, idle: 0, running: 0, error: 0, closed: 0 };
  for (const entry of entries) {
    native[entry.status] += 1;
    counts[STATE_COUNTS[sessionState(entry)]] += 1;
  }
  return { total: entries.length, ...counts, native };
}

/** Highest-priority state among the counted sessions, or null when there are none. */
export function aggregateState(aggregate: OrganizationAggregate): OrganizationState | null {
  return STATE_PRIORITY.find((state) => aggregate[STATE_COUNTS[state]] > 0) ?? null;
}

/** The first `limit` non-zero states in STATE_PRIORITY order, with their counts. */
export function leadingStates(aggregate: OrganizationAggregate, limit = 2): { readonly state: OrganizationState; readonly count: number }[] {
  return STATE_PRIORITY.map((state) => ({ state, count: aggregate[STATE_COUNTS[state]] })).filter(({ count }) => count > 0).slice(0, limit);
}

export function aggregateSummary(aggregate: OrganizationAggregate): string {
  const parts = STATE_PRIORITY.filter((state) => aggregate[STATE_COUNTS[state]] > 0).map(
    (state) => `${aggregate[STATE_COUNTS[state]]} ${STATE_LABELS[state].toLocaleLowerCase()}`,
  );
  return parts.length > 0 ? parts.join(" · ") : "No sessions";
}

function group(input: {
  readonly key: string;
  readonly kind: OrganizationGroupKind;
  readonly label: string;
  readonly shortCode: string | null;
  readonly parentKey: string | null;
  readonly depth: number;
  readonly sessions: readonly DirectoryEntry[];
  readonly groups: readonly OrganizationGroup[];
  readonly detail?: string | null;
  readonly epic?: string | null;
  readonly desk?: boolean;
  readonly workspace?: OrganizationWorkspace;
  readonly project?: OrganizationProject;
  readonly association?: EpicAssociation;
  readonly context?: string | null;
}): OrganizationGroup {
  const entries = [
    ...input.groups.flatMap((child) => child.entries),
    ...input.sessions,
  ];
  const unit = input.kind === "workspace-kind" ? "workspaces" : "sessions";
  const unitTotal = unit === "workspaces" ? input.groups.length : entries.length;
  return {
    ...input,
    detail: input.detail ?? null,
    epic: input.epic ?? null,
    desk: input.desk ?? false,
    entries,
    totalCount: entries.length,
    visibleCount: entries.length,
    aggregate: aggregateValues(entries),
    unit,
    unitTotal,
    unitVisible: unitTotal,
  };
}

function orderIndex(
  siblingOrder: OrganizationInput["siblingOrder"],
  parentKey: string,
): Map<string, number> {
  const order = siblingOrder?.[parentKey] ?? [];
  return new Map(order.map((key, index) => [key, index]));
}

function sortSessions(
  entries: readonly DirectoryEntry[],
  parentKey: string,
  siblingOrder: OrganizationInput["siblingOrder"],
  nativeOrder: ReadonlyMap<string, number>,
): DirectoryEntry[] {
  const order = orderIndex(siblingOrder, parentKey);
  return [...entries].sort((left, right) => {
    const leftOrder = order.get(sessionKey(left.id));
    const rightOrder = order.get(sessionKey(right.id));
    if (leftOrder !== undefined || rightOrder !== undefined) {
      return (leftOrder ?? Number.MAX_SAFE_INTEGER) - (rightOrder ?? Number.MAX_SAFE_INTEGER);
    }
    return (nativeOrder.get(left.id) ?? 0) - (nativeOrder.get(right.id) ?? 0);
  });
}

function sortGroups(
  groups: readonly OrganizationGroup[],
  parentKey: string,
  siblingOrder: OrganizationInput["siblingOrder"],
  rank?: (group: OrganizationGroup) => number,
  /** Default order among groups no saved order places, before the label. */
  tieBreak?: (left: OrganizationGroup, right: OrganizationGroup) => number,
): OrganizationGroup[] {
  const order = orderIndex(siblingOrder, parentKey);
  return [...groups].sort((left, right) => {
    const leftRank = rank?.(left) ?? 0;
    const rightRank = rank?.(right) ?? 0;
    if (leftRank !== rightRank) {
      return leftRank - rightRank;
    }
    const leftOrder = order.get(left.key);
    const rightOrder = order.get(right.key);
    if (leftOrder !== undefined || rightOrder !== undefined) {
      return (leftOrder ?? Number.MAX_SAFE_INTEGER) - (rightOrder ?? Number.MAX_SAFE_INTEGER);
    }
    if (parentKey === "root") {
      const defaults = ["pr review", "pr-review", "adam", "qa"];
      const leftDefault = defaults.indexOf(left.label.toLocaleLowerCase());
      const rightDefault = defaults.indexOf(right.label.toLocaleLowerCase());
      if (leftDefault >= 0 && rightDefault >= 0) return leftDefault - rightDefault;
    }
    return tieBreak?.(left, right) || left.label.localeCompare(right.label) || (left.context ?? "").localeCompare(right.context ?? "");
  });
}

export function workstreamRank(label: string): number {
  const normalized = label.trim().toLocaleLowerCase();
  if (normalized === "pr review" || normalized === "pr-review") {
    return 0;
  }
  if (normalized === "adam") {
    return 0;
  }
  if (normalized === "qa") {
    return 0;
  }
  if (normalized === "tickets") {
    return 0;
  }
  if (normalized === OTHER_WORKSTREAM.toLocaleLowerCase()) {
    return 100;
  }
  return 50;
}

function buildRoleGroups(input: {
  readonly entries: readonly DirectoryEntry[];
  readonly parentKey: string;
  readonly depth: number;
  readonly siblingOrder: OrganizationInput["siblingOrder"];
  readonly nativeOrder: ReadonlyMap<string, number>;
  /** Keeps keys unique when several native scopes share one displayed parent. */
  readonly scopeKey?: string;
  readonly detail?: string;
}): { readonly sessions: DirectoryEntry[]; readonly groups: OrganizationGroup[] } {
  const byPrefix = new Map<string, { label: string; entries: DirectoryEntry[] }>();
  const direct: DirectoryEntry[] = [];
  for (const entry of input.entries) {
    const prefix = sessionRolePrefix(entry.title);
    if (prefix === null) {
      direct.push(entry);
      continue;
    }
    const key = normalizedPrefix(prefix);
    const existing = byPrefix.get(key);
    if (existing) {
      existing.entries.push(entry);
    } else {
      byPrefix.set(key, { label: prefix, entries: [entry] });
    }
  }
  const groups: OrganizationGroup[] = [];
  for (const [key, value] of byPrefix) {
    if (value.entries.length < 2) {
      direct.push(...value.entries);
      continue;
    }
    const code = shortCode(value.label);
    const roleKey = `${input.scopeKey ?? input.parentKey}/role:${key}`;
    groups.push(
      group({
        key: roleKey,
        kind: "role",
        label: code,
        shortCode: code,
        parentKey: input.parentKey,
        depth: input.depth,
        sessions: sortSessions(
          value.entries,
          roleKey,
          input.siblingOrder,
          input.nativeOrder,
        ),
        groups: [],
        detail: input.detail,
      }),
    );
  }
  return {
    sessions: sortSessions(direct, input.parentKey, input.siblingOrder, input.nativeOrder),
    groups: sortGroups(groups, input.parentKey, input.siblingOrder),
  };
}

function buildWorkspaceGroups(input: {
  readonly entries: readonly DirectoryEntry[];
  readonly parentKey: string;
  readonly depth: number;
  readonly siblingOrder: OrganizationInput["siblingOrder"];
  readonly nativeOrder: ReadonlyMap<string, number>;
  readonly emptyWorkspaces?: readonly OrganizationWorkspace[];
  /** A lead order that outranks saved order; other workspaces share its last rank. */
  readonly rank?: (group: OrganizationGroup) => number;
}): OrganizationGroup[] {
  const byWorkspace = new Map<string, { label: string; entries: DirectoryEntry[] }>();
  for (const workspace of input.emptyWorkspaces ?? []) byWorkspace.set(`id:${workspace.id}`, { label: workspace.name, entries: [] });
  for (const entry of input.entries) {
    const workspace = workspaceOf(entry);
    const existing = byWorkspace.get(workspace.key);
    if (existing) {
      existing.entries.push(entry);
    } else {
      byWorkspace.set(workspace.key, { label: workspace.label, entries: [entry] });
    }
  }
  return sortGroups(
    [...byWorkspace.entries()].map(([key, value]) => {
      const workspaceKey = `${input.parentKey}/workspace:${segment(key)}`;
      const promoted = value.label.trim().toUpperCase() === "ADHOC"
        ? value.entries.filter((entry) => clean(entry.labels.epic) !== null) : [];
      const ordinary = promoted.length ? value.entries.filter((entry) => !promoted.includes(entry)) : value.entries;
      const roles = buildRoleGroups({
        entries: ordinary,
        parentKey: workspaceKey,
        depth: input.depth + 1,
        siblingOrder: input.siblingOrder,
        nativeOrder: input.nativeOrder,
      });
      const epics = new Map<string, DirectoryEntry[]>();
      for (const entry of promoted) {
        const epic = clean(entry.labels.epic)!.toUpperCase();
        const groupEntries = epics.get(epic) ?? [];
        groupEntries.push(entry);
        epics.set(epic, groupEntries);
      }
      return group({
        key: workspaceKey,
        kind: "workspace",
        label: value.label,
        shortCode: null,
        parentKey: input.parentKey,
        depth: input.depth,
        workspace: input.emptyWorkspaces?.find((workspace) => key === `id:${workspace.id}`),
        sessions: roles.sessions,
        groups: [
          ...[...epics.entries()].map(([epic, entries]) => {
            const epicKey = `${workspaceKey}/epic:${segment(epic)}`;
            const children = buildRoleGroups({ entries, parentKey: epicKey, depth: input.depth + 2, siblingOrder: input.siblingOrder, nativeOrder: input.nativeOrder });
            return group({ key: epicKey, kind: "epic", label: epic, shortCode: null, parentKey: workspaceKey, depth: input.depth + 1,
              sessions: children.sessions, groups: children.groups, epic, association: "epic" });
          }),
          ...roles.groups,
        ],
      });
    }),
    input.parentKey,
    input.siblingOrder,
    input.rank,
  );
}

/** Workspaces under one parent; a workspace-name prefix shared by two or more becomes a kind group. */
function workspaceChildren(input: {
  readonly entries: readonly DirectoryEntry[];
  readonly parentKey: string;
  readonly depth: number;
  readonly siblingOrder: OrganizationInput["siblingOrder"];
  readonly nativeOrder: ReadonlyMap<string, number>;
  readonly emptyWorkspaces?: readonly OrganizationWorkspace[];
}): OrganizationGroup[] {
  const workspaces = new Map<
    string,
    { label: string; prefix: string | null; entries: DirectoryEntry[] }
  >();
  for (const entry of input.entries) {
    const workspace = workspaceOf(entry);
    const existing = workspaces.get(workspace.key);
    if (existing) {
      existing.entries.push(entry);
    } else {
      workspaces.set(workspace.key, {
        label: workspace.label,
        prefix: workspaceKindPrefix(workspace.label),
        entries: [entry],
      });
    }
  }
  const prefixCounts = new Map<string, number>();
  for (const workspace of input.emptyWorkspaces ?? []) workspaces.set(`id:${workspace.id}`, { label: workspace.name, prefix: workspaceKindPrefix(workspace.name), entries: [] });
  for (const workspace of workspaces.values()) {
    if (workspace.prefix !== null) {
      const key = normalizedPrefix(workspace.prefix);
      prefixCounts.set(key, (prefixCounts.get(key) ?? 0) + 1);
    }
  }
  const kindGroups = new Map<
    string,
    { label: string; entries: DirectoryEntry[]; emptyWorkspaces: OrganizationWorkspace[] }
  >();
  const direct: DirectoryEntry[] = [];
  const directEmpty: OrganizationWorkspace[] = [];
  const empties = new Map((input.emptyWorkspaces ?? []).map((workspace) => [`id:${workspace.id}`, workspace]));
  for (const [workspaceKey, workspace] of workspaces) {
    if (
      workspace.prefix !== null &&
      (prefixCounts.get(normalizedPrefix(workspace.prefix)) ?? 0) >= 2
    ) {
      const key = normalizedPrefix(workspace.prefix);
      const existing = kindGroups.get(key);
      if (existing) {
        existing.entries.push(...workspace.entries);
        if (!workspace.entries.length && empties.has(workspaceKey)) existing.emptyWorkspaces.push(empties.get(workspaceKey)!);
      } else {
        kindGroups.set(key, {
          label: workspace.prefix,
          entries: [...workspace.entries],
          emptyWorkspaces: !workspace.entries.length && empties.has(workspaceKey) ? [empties.get(workspaceKey)!] : [],
        });
      }
    } else {
      direct.push(...workspace.entries);
      if (!workspace.entries.length && empties.has(workspaceKey)) directEmpty.push(empties.get(workspaceKey)!);
    }
  }
  const groups: OrganizationGroup[] = [];
  for (const [key, value] of kindGroups) {
    const code = shortCode(value.label);
    const kindKey = `${input.parentKey}/kind:${key}`;
    groups.push(
      group({
        key: kindKey,
        kind: "workspace-kind",
        label: code,
        shortCode: code,
        parentKey: input.parentKey,
        depth: input.depth,
        sessions: [],
        groups: buildWorkspaceGroups({
          entries: value.entries,
          parentKey: kindKey,
          depth: input.depth + 1,
          siblingOrder: input.siblingOrder,
          nativeOrder: input.nativeOrder,
          emptyWorkspaces: value.emptyWorkspaces,
        }),
      }),
    );
  }
  groups.push(
    ...buildWorkspaceGroups({
      entries: direct,
      parentKey: input.parentKey,
      depth: input.depth,
      siblingOrder: input.siblingOrder,
      nativeOrder: input.nativeOrder,
      emptyWorkspaces: directEmpty,
    }),
  );
  return sortGroups(groups, input.parentKey, input.siblingOrder, (value) =>
    value.label === UNASSIGNED_EPIC ? 1 : 0,
  );
}

function buildEpicGroup(input: {
  readonly entries: readonly DirectoryEntry[];
  readonly workstreamKey: string;
  readonly epic: string;
  readonly depth: number;
  readonly siblingOrder: OrganizationInput["siblingOrder"];
  readonly nativeOrder: ReadonlyMap<string, number>;
  readonly emptyWorkspaces?: readonly OrganizationWorkspace[];
  readonly projectKey?: string;
  readonly displayLabel?: string;
  /** Kept for an epic row; a session without one says what it is instead. */
  readonly association?: SessionEpic;
  readonly context?: string | null;
}): OrganizationGroup {
  // An unlinked row keeps its original key, so saved disclosure still applies; other kinds of work get their own.
  const kind = input.association && input.association.association !== "epic" && input.association.association !== "unlinked" ? `/${input.association.association}${input.association.ticket ? `:${segment(input.association.ticket)}` : ""}` : "";
  const epicKey = `${input.workstreamKey}/project:${segment(input.projectKey ?? "unknown")}/epic:${segment(normalizedPrefix(input.epic))}${kind}`;
  // A workspace carries no labels: without a session nothing can name its epic, so say so rather than leave
  // Epic unknown beside the project's known epic looking like a contradiction.
  const sessionless = input.epic === UNASSIGNED_EPIC && !input.entries.length ? input.emptyWorkspaces?.length ?? 0 : 0;
  return group({
    key: epicKey,
    kind: "epic",
    label: input.displayLabel ?? input.epic,
    shortCode: null,
    parentKey: input.workstreamKey,
    depth: input.depth,
    detail: sessionless ? `${sessionless} workspace${sessionless === 1 ? "" : "s"} without sessions` : null,
    sessions: [],
    groups: workspaceChildren({
      entries: input.entries,
      parentKey: epicKey,
      depth: input.depth + 1,
      siblingOrder: input.siblingOrder,
      nativeOrder: input.nativeOrder,
      emptyWorkspaces: input.emptyWorkspaces,
    }),
    epic: input.epic === UNASSIGNED_EPIC ? null : input.epic,
    association: input.epic === UNASSIGNED_EPIC ? input.association?.association ?? "unlinked" : "epic",
    context: input.context ?? null,
  });
}

/** Lead workspaces show first under every desk, in this order, whatever the saved order. */
const LEAD_WORKSPACES: readonly string[] = ["lsa", "tpm", "adhoc"];

function leadWorkspaceRank(label: string): number {
  const index = LEAD_WORKSPACES.indexOf(label.trim().toLocaleLowerCase());
  return index < 0 ? LEAD_WORKSPACES.length : index;
}

/** Native desk projects keep one real workspace branch regardless of their sessions' associations. */
function buildNativeDesks(input: OrganizationInput, nativeOrder: ReadonlyMap<string, number>): OrganizationGroup[] {
  const scopes = deriveDeskScopes(input.entries, input.workspaces, input.projects);
  return scopes.map(({ projectId, label }) => {
    const entries = input.entries.filter((entry) => entry.projectKey === projectId);
    const occupied = new Set(entries.map((entry) => entry.workspaceId));
    const empty = (input.workspaces ?? []).filter((workspace) => workspace.projectKey === projectId && !occupied.has(workspace.id));
    const key = `project:${segment(projectId)}`;
    const children = buildWorkspaceGroups({ entries, parentKey: key, depth: 1,
      siblingOrder: input.siblingOrder, nativeOrder, emptyWorkspaces: empty,
      rank: (workspace) => leadWorkspaceRank(workspace.label) });
    const workspaces = children.length;
    return group({ key, kind: "project", label, shortCode: null, parentKey: null, depth: 0,
      sessions: [], groups: children, desk: true, project: { id: projectId, name: label },
      detail: `${workspaces} workspace${workspaces === 1 ? "" : "s"}` });
  });
}

export function organizationGroupRank(value: OrganizationGroup): number {
  return value.desk ? 0 : workstreamRank(value.label);
}

/** The project key of an epic grouped across projects under a workstream filter. */
const ACROSS_PROJECTS = "*";

function buildHierarchy(input: {
  readonly entries: readonly DirectoryEntry[];
  readonly projects?: readonly OrganizationProject[];
  readonly siblingOrder: OrganizationInput["siblingOrder"];
  readonly displayMappings: OrganizationInput["displayMappings"];
  readonly nativeOrder: ReadonlyMap<string, number>;
  readonly workspaces?: readonly OrganizationWorkspace[];
  readonly byWorkstream?: boolean;
}): OrganizationGroup[] {
  // Under a workstream filter, a desk session filed under another workstream leaves the desk, and a known epic is one group across projects.
  const filed = (entry: DirectoryEntry) => !!input.byWorkstream && nativeDesk(entry.projectName) !== null
    && normalizedPrefix(organizationScope(entry, input.displayMappings).workstream) !== nativeDesk(entry.projectName);
  const across = (epic: string) => !!input.byWorkstream && epic !== UNASSIGNED_EPIC;
  const nativeDesks = buildNativeDesks({ ...input, entries: input.entries.filter((entry) => !filed(entry)) }, input.nativeOrder);
  const nativeIds = new Set(nativeDesks.map((desk) => desk.project!.id));
  const workstreams = new Map<
    string,
    {
      label: string;
      epics: Map<string, { label: string; projectKey: string; projectName: string; entries: DirectoryEntry[]; emptyWorkspaces?: OrganizationWorkspace[]; association?: SessionEpic }>;
      /** Desk work with no linked epic: its workspaces sit directly under the desk. */
      desk: DirectoryEntry[];
      deskEmpty: OrganizationWorkspace[];
      /** Holds desk work, with or without an epic, or an empty desk workspace. */
      isDesk: boolean;
    }
  >();
  for (const entry of input.entries) {
    if (entry.projectKey && nativeIds.has(entry.projectKey) && !filed(entry)) continue;
    const scope = organizationScope(entry, input.displayMappings);
    const workstreamKey = normalizedPrefix(scope.workstream);
    let workstream = workstreams.get(workstreamKey);
    if (!workstream) {
      workstream = { label: scope.workstream, epics: new Map(), desk: [], deskEmpty: [], isDesk: false };
      workstreams.set(workstreamKey, workstream);
    }
    const deskWork = isDeskWork(entry, input.displayMappings);
    workstream.isDesk ||= deskWork;
    if (scope.epic === UNASSIGNED_EPIC && deskWork) {
      workstream.desk.push(entry);
      continue;
    }
    const projectKey = entry.projectKey ?? `unknown:${entry.workspaceId ?? entry.cwd ?? entry.id}`;
    // Sessions without an epic part by what they are: ad hoc, a verified ticket, conflicting sources or unlinked.
    const association = scope.epic === UNASSIGNED_EPIC ? sessionEpic(entry, input.displayMappings) : undefined;
    const kind = association && association.association !== "unlinked" ? [association.association, association.ticket ?? ""] : [];
    const together = across(scope.epic) || (!!input.byWorkstream && association?.association === "ticket");
    const epicKey = JSON.stringify([together ? ACROSS_PROJECTS : projectKey, normalizedPrefix(scope.epic), ...kind]);
    const epic = workstream.epics.get(epicKey);
    if (epic) {
      epic.entries.push(entry);
    } else {
      workstream.epics.set(epicKey, { label: scope.epic, projectKey: together ? ACROSS_PROJECTS : projectKey, projectName: entry.projectName ?? "Project unknown", entries: [entry], association });
    }
  }
  const groups: OrganizationGroup[] = [];
  const occupied = new Set(input.entries.map((entry) => entry.workspaceId));
  for (const workspace of input.workspaces ?? []) {
    if (workspace.projectKey && nativeIds.has(workspace.projectKey)) continue;
    if (occupied.has(workspace.id)) continue;
    const mapping = input.displayMappings?.[workspaceMappingKey(workspace.id)];
    const desk = mapping?.workstream ? null : nativeDesk(workspace.projectName);
    const stream = mapping?.workstream ?? desk ?? OTHER_WORKSTREAM;
    const epic = mapping?.epic ?? UNASSIGNED_EPIC;
    const streamKey = normalizedPrefix(stream);
    let parent = workstreams.get(streamKey);
    if (!parent) { parent = { label: stream, epics: new Map(), desk: [], deskEmpty: [], isDesk: false }; workstreams.set(streamKey, parent); }
    // A workspace carries no desk label, so a desk workstream or its native desk project makes it desk work.
    if (epic === UNASSIGNED_EPIC && (workstreamRank(stream) === 0 || desk !== null)) { parent.deskEmpty.push(workspace); parent.isDesk = true; continue; }
    const projectKey = workspace.projectKey ?? `unknown:${workspace.id}`;
    const epicKey = JSON.stringify([across(epic) ? ACROSS_PROJECTS : projectKey, normalizedPrefix(epic)]);
    let target = parent.epics.get(epicKey);
    if (!target) { target = { label: epic, projectKey: across(epic) ? ACROSS_PROJECTS : projectKey, projectName: workspace.projectName ?? "Project unknown", entries: [], emptyWorkspaces: [] }; parent.epics.set(epicKey, target); }
    target.emptyWorkspaces = [...(target.emptyWorkspaces ?? []), workspace];
  }
  for (const [key, workstream] of workstreams) {
    const workstreamKey = `workstream:${key}`;
    const multipleProjects = new Set([...workstream.epics.values()].map((epic) => epic.projectKey)).size > 1;
    const epics = [...workstream.epics.values()].map((epic) =>
      buildEpicGroup({
        entries: epic.entries,
        workstreamKey,
        epic: epic.label,
        depth: 1,
        siblingOrder: input.siblingOrder,
        nativeOrder: input.nativeOrder,
        emptyWorkspaces: epic.emptyWorkspaces,
        projectKey: epic.projectKey,
        displayLabel: epic.association ? associationLabel(epic.association) : epicLabel(epic.label),
        association: epic.association,
        context: multipleProjects && epic.projectKey !== ACROSS_PROJECTS ? epic.projectName : null,
      }),
    );
    const deskWorkspaces = workspaceChildren({
      entries: workstream.desk,
      parentKey: workstreamKey,
      depth: 1,
      siblingOrder: input.siblingOrder,
      nativeOrder: input.nativeOrder,
      emptyWorkspaces: workstream.deskEmpty,
    });
    groups.push(
      group({
        key: workstreamKey,
        kind: "workstream",
        label: workstream.label,
        shortCode: null,
        parentKey: null,
        depth: 0,
        sessions: [],
        groups: sortGroups([...epics, ...deskWorkspaces], workstreamKey, input.siblingOrder, (child) =>
          child.kind !== "epic" ? 1 : child.epic === null ? 2 : 0,
        ),
        detail: epicCount(epics),
        desk: workstream.isDesk,
      }),
    );
  }
  return sortGroups([...nativeDesks, ...groups], "root", input.siblingOrder, organizationGroupRank,
  );
}

function compareText(left: string, right: string): number {
  return left < right ? -1 : left > right ? 1 : 0;
}

function roleRank(code: string): number {
  const index = ROLE_ORDER.indexOf(code);
  return index >= 0 ? index : ROLE_ORDER.length;
}

/**
 * One header per role across the scope, singletons included, and No role last; each session sits
 * under exactly one. Within a role, state comes first, then placement and identity, so an update
 * alone never moves a row.
 */
function buildRoleView(input: {
  readonly entries: readonly DirectoryEntry[];
  readonly siblingOrder: OrganizationInput["siblingOrder"];
  readonly displayMappings: OrganizationInput["displayMappings"];
  readonly leafOrder?: ReadonlyMap<string, number>;
}): OrganizationGroup[] {
  const roles = new Map<string | null, DirectoryEntry[]>();
  for (const entry of input.entries) {
    const code = sessionRole(entry).code;
    const members = roles.get(code);
    if (members) members.push(entry);
    else roles.set(code, [entry]);
  }
  const keys = new Map(input.entries.map((entry) => {
    const scope = organizationScope(entry, input.displayMappings);
    return [entry.id, { state: STATE_PRIORITY.indexOf(sessionState(entry)), place: [scope.workstream, scope.epic, workspaceOf(entry).label] }];
  }));
  const steady = input.leafOrder ?? new Map([...input.entries].sort((left, right) => {
    const leftKey = keys.get(left.id)!;
    const rightKey = keys.get(right.id)!;
    return leftKey.state - rightKey.state
      || leftKey.place.reduce((order, part, index) => order || part.localeCompare(rightKey.place[index]!), 0)
      || compareText(left.createdAt, right.createdAt) || compareText(left.id, right.id);
  }).map((entry, index) => [entry.id, index]));
  const groups = [...roles].map(([code, entries]) => {
    const key = code === null ? NO_ROLE_KEY : `${ROLE_ROOT_KEY}/role:${segment(code)}`;
    return group({
      key,
      kind: "role",
      label: code ?? NO_ROLE,
      shortCode: code,
      parentKey: ROLE_ROOT_KEY,
      depth: 0,
      sessions: sortSessions(entries, key, input.siblingOrder, steady),
      groups: [],
    });
  });
  return sortGroups(groups, ROLE_ROOT_KEY, input.siblingOrder, (role) => role.shortCode === null ? 1 : 0,
    (left, right) => roleRank(left.label) - roleRank(right.label));
}

function countWorkspaces(groups: readonly OrganizationGroup[]): number {
  return groups.reduce(
    (count, child) => count + (child.kind === "workspace" ? 1 : countWorkspaces(child.groups)),
    0,
  );
}

/** Native project → workspace kind → workspace → role, as Paseo places the sessions. */
function buildPlacement(input: {
  readonly entries: readonly DirectoryEntry[];
  readonly projects?: readonly OrganizationProject[];
  readonly siblingOrder: OrganizationInput["siblingOrder"];
  readonly nativeOrder: ReadonlyMap<string, number>;
  readonly workspaces?: readonly OrganizationWorkspace[];
}): OrganizationGroup[] {
  const nativeDesks = buildNativeDesks(input, input.nativeOrder);
  const nativeIds = new Set(nativeDesks.map((desk) => desk.project!.id));
  const projects = new Map<string, { label: string; entries: DirectoryEntry[]; empty: OrganizationWorkspace[] }>();
  const project = (key: string, label: string) => {
    let current = projects.get(key);
    if (!current) {
      current = { label, entries: [], empty: [] };
      projects.set(key, current);
    }
    return current;
  };
  for (const entry of input.entries) {
    if (entry.projectKey && nativeIds.has(entry.projectKey)) continue;
    project(entry.projectKey ?? `unknown:${entry.workspaceId ?? entry.cwd ?? entry.id}`, entry.projectName ?? "Project unknown").entries.push(entry);
  }
  const occupied = new Set(input.entries.map((entry) => entry.workspaceId));
  for (const workspace of input.workspaces ?? []) {
    if (workspace.projectKey && nativeIds.has(workspace.projectKey)) continue;
    if (!occupied.has(workspace.id)) project(workspace.projectKey ?? `unknown:${workspace.id}`, workspace.projectName ?? "Project unknown").empty.push(workspace);
  }
  const groups = [...projects].map(([key, value]) => {
    const projectKey = `project:${segment(key)}`;
    const children = workspaceChildren({
      entries: value.entries,
      parentKey: projectKey,
      depth: 1,
      siblingOrder: input.siblingOrder,
      nativeOrder: input.nativeOrder,
      emptyWorkspaces: value.empty,
    });
    const workspaces = countWorkspaces(children);
    return group({
      key: projectKey,
      kind: "project",
      label: value.label,
      shortCode: null,
      parentKey: null,
      depth: 0,
      sessions: [],
      groups: children,
      detail: `${workspaces} workspace${workspaces === 1 ? "" : "s"}`,
    });
  });
  return sortGroups([...nativeDesks, ...groups], "root", input.siblingOrder, (value) => value.desk ? 0 : 1,
  );
}

function buildFlatRoot(input: {
  readonly entries: readonly DirectoryEntry[];
  readonly siblingOrder: OrganizationInput["siblingOrder"];
  readonly nativeOrder: ReadonlyMap<string, number>;
}): OrganizationGroup[] {
  const rootKey = "flat";
  return [
    group({
      key: rootKey,
      kind: "flat",
      label: "All sessions",
      shortCode: null,
      parentKey: null,
      depth: 0,
      sessions: sortSessions(
        input.entries,
        rootKey,
        input.siblingOrder,
        input.nativeOrder,
      ),
      groups: [],
    }),
  ];
}

export function buildOrganizationTree(organization: OrganizationInput): OrganizationGroup[] {
  if (organization.grouping === "folders") {
    return buildKontorSessionTree(organization);
  }
  const leafOrder = organization.leafOrder;
  // An explicit sort ignores saved session positions without rewriting them; saved group order still applies.
  const input = leafOrder && organization.siblingOrder
    ? { ...organization, siblingOrder: Object.fromEntries(Object.entries(organization.siblingOrder)
      .map(([parent, keys]) => [parent, keys.filter((key) => !key.startsWith(sessionKey("")))])) }
    : organization;
  const nativeOrder = leafOrder ?? new Map(input.entries.map((entry, index) => [entry.id, index]));
  if (input.grouping === "flat") {
    return buildFlatRoot({
      entries: input.entries,
      siblingOrder: input.siblingOrder,
      nativeOrder,
    });
  }
  if (input.labelsComplete === false) {
    // A label-derived role, workstream or epic group would turn missing labels
    // into known membership. Keep only the independently known native placement.
    return buildPlacement({
      entries: input.entries,
      siblingOrder: input.siblingOrder,
      nativeOrder,
      workspaces: input.workspaces,
      projects: input.projects,
    });
  }
  if (input.grouping === "role") {
    return buildRoleView({
      entries: input.entries,
      siblingOrder: input.siblingOrder,
      displayMappings: input.displayMappings,
      leafOrder,
    });
  }
  if (input.grouping === "placement") {
    return buildPlacement({
      entries: input.entries,
      siblingOrder: input.siblingOrder,
      nativeOrder,
      workspaces: input.workspaces,
      projects: input.projects,
    });
  }
  return buildHierarchy({
    entries: input.entries,
    siblingOrder: input.siblingOrder,
    displayMappings: input.displayMappings,
    nativeOrder,
    workspaces: input.workspaces,
    projects: input.projects,
    byWorkstream: input.byWorkstream,
  });
}

/** Distinct epics among a workstream's children; one epic in several projects is still one epic. */
function epicCount(children: readonly OrganizationGroup[]): string | null {
  const count = new Set(children.flatMap((child) => child.kind !== "epic" || child.epic === null ? [] : [normalizedPrefix(child.epic)])).size;
  return count > 0 ? `${count} epic${count === 1 ? "" : "s"}` : null;
}

function filterGroup(
  current: OrganizationGroup,
  predicate: (entry: DirectoryEntry) => boolean,
  matchesGroup: (group: OrganizationGroup) => boolean,
  matchesDescendant: (entry: DirectoryEntry) => boolean,
  ancestorMatched = false,
): { readonly group: OrganizationGroup; readonly visible: readonly DirectoryEntry[] } | null {
  const matched = ancestorMatched || matchesGroup(current);
  const sessions = current.sessions.filter(matched ? matchesDescendant : predicate);
  const references = current.references?.filter((reference) => matched ? matchesDescendant(reference.entry) : predicate(reference.entry));
  const children = current.groups
    .map((child) => filterGroup(child, predicate, matchesGroup, matchesDescendant, matched))
    .filter((child): child is NonNullable<typeof child> => child !== null);
  const groups = children.map((child) => child.group);
  const visible = [...children.flatMap((child) => child.visible), ...sessions];
  if (visible.length === 0 && groups.length === 0 && !(references && references.length > 0)
    && !((current.kind === "workspace" || current.project !== undefined || current.alwaysVisible === true) && current.totalCount === 0 && matched)) {
    return null;
  }
  return {
    group: {
      ...current,
      sessions,
      groups,
      ...(references && references.length ? { references } : references ? { references: [] } : {}),
      // A filtered workstream counts the epics it still shows.
      detail: current.kind === "workstream" ? epicCount(groups) : current.detail,
      visibleCount: visible.length,
      aggregate: aggregateValues(visible),
      unitVisible: current.unit === "workspaces" ? groups.length : visible.length,
    },
    visible,
  };
}

export function filterOrganizationTree(
  groups: readonly OrganizationGroup[],
  predicate: (entry: DirectoryEntry) => boolean,
  matchesGroup: (group: OrganizationGroup) => boolean = () => false,
  matchesDescendant: (entry: DirectoryEntry) => boolean = () => true,
): OrganizationGroup[] {
  return groups
    .map((group) => filterGroup(group, predicate, matchesGroup, matchesDescendant)?.group ?? null)
    .filter((group): group is OrganizationGroup => group !== null);
}

/**
 * First-visit disclosure, following the prototype: workstreams, kind and role
 * groups open; epics and workspaces start closed; desk projects open. Role view
 * headers start closed, so the first screen is an overview of the roles.
 */
export function defaultGroupExpanded(group: OrganizationGroup): boolean {
  if (group.defaultExpanded !== undefined) return group.defaultExpanded;
  switch (group.kind) {
    case "epic":
    case "workspace":
      return false;
    case "role":
      return group.parentKey !== ROLE_ROOT_KEY;
    case "project":
      return group.label.toLocaleUpperCase().startsWith("DESK");
    default:
      return true;
  }
}

/** Sessions a filtered tree still contains, whether or not their branch is expanded. */
export function visibleSessions(groups: readonly OrganizationGroup[]): DirectoryEntry[] {
  return groups.flatMap((group) => [...visibleSessions(group.groups), ...group.sessions]);
}

/** Workspace IDs count once across splits; native desks also count their empty workspaces. */
export function organizationWorkspaceCount(groups: readonly OrganizationGroup[]): number {
  const keys = new Set<string>();
  const visit = (groups: readonly OrganizationGroup[], nativeDesk = false) => {
    for (const group of groups) {
      const native = nativeDesk || group.project !== undefined;
      if (native && group.workspace) keys.add(`id:${group.workspace.id}`);
      for (const entry of group.sessions) keys.add(workspaceOf(entry).key);
      visit(group.groups, native);
    }
  };
  visit(groups);
  return keys.size;
}

export function allGroupKeys(groups: readonly OrganizationGroup[]): string[] {
  return groups.flatMap((group) => [group.key, ...allGroupKeys(group.groups)]);
}

/**
 * Saved or local disclosure wins over the default; `forceExpand` reveals every
 * match during a search or state filter without changing what is saved.
 */
export function flattenOrganizationTree(
  groups: readonly OrganizationGroup[],
  expandedGroups: Readonly<Record<string, boolean>> = {},
  forceExpand = false,
  defaultExpanded: (group: OrganizationGroup) => boolean = () => true,
): OrganizationRow[] {
  const rows: OrganizationRow[] = [];
  function visit(current: OrganizationGroup): void {
    const expanded = forceExpand || (expandedGroups[current.key] ?? defaultExpanded(current));
    rows.push({
      kind: "group",
      group: current,
      depth: current.depth,
      expanded,
    });
    if (!expanded) {
      return;
    }
    for (const child of current.groups) {
      visit(child);
    }
    for (const entry of current.sessions) {
      rows.push({
        kind: "session",
        entry,
        depth: current.depth + 1,
        parentKey: current.key,
      });
    }
    for (const reference of current.references ?? []) {
      rows.push({
        kind: "reference",
        entry: reference.entry,
        depth: current.depth + 1,
        parentKey: current.key,
        referenceKey: reference.key,
        association: reference.association,
      });
    }
    if ((current.kind === "workspace" || current.project !== undefined || current.alwaysVisible || current.defaultExpanded !== undefined) && current.groups.length === 0 && current.sessions.length === 0 && !(current.references && current.references.length > 0)) {
      rows.push({ kind: "empty", depth: current.depth + 1, parentKey: current.key, ...(current.project ? { entity: "project" as const } : {}), ...(current.emptyNote ? { note: current.emptyNote } : {}) });
    }
  }
  for (const group of groups) {
    visit(group);
  }
  return rows;
}

/** The display-scope resolver the tree uses, so a selected epic shows the same members. */
export function inEpicScope(
  entry: DirectoryEntry,
  mappings: OrganizationInput["displayMappings"],
  epic: string,
): boolean {
  return normalizedPrefix(organizationScope(entry, mappings).epic) === normalizedPrefix(epic);
}

/**
 * Desk work is a desk workstream (PR Review, Adam, QA, Tickets), a native desk label without a
 * workstream mapping, or a native desk project's session that nothing assigns a workstream.
 */
export function isDeskWork(
  entry: DirectoryEntry,
  mappings: OrganizationInput["displayMappings"],
): boolean {
  return (
    workstreamRank(organizationScope(entry, mappings).workstream) === 0 ||
    (mappedValue(mappings, entry, "workstream") === null && clean(entry.labels.desk) !== null) ||
    (declaredScope(entry, mappings).workstream === null && nativeDesk(entry.projectName) !== null)
  );
}

/**
 * A session in a scope context. A desk context counts every member of its native desk project,
 * whatever workstream it is filed under, plus the sessions a label or mapping files under the desk;
 * Other work is everything no desk context holds. Any other value names a workstream.
 */
export function matchesScope(
  entry: DirectoryEntry,
  scope: string | null,
  mappings: OrganizationInput["displayMappings"],
): boolean {
  return matchesDeskScope(scope, entry.projectKey, entry.projectName, organizationScope(entry, mappings).workstream, isDeskWork(entry, mappings));
}

function matchesDeskScope(scope: string | null, projectId: string | null | undefined, projectName: string | null | undefined, workstream: string, deskWork: boolean): boolean {
  if (scope?.startsWith(DESK_PROJECT_SCOPE)) return !!projectId && scope === deskProjectScope(projectId);
  const stream = normalizedPrefix(workstream);
  const desk = nativeDesk(projectName);
  switch (scope) {
    case null:
      return true;
    case "PR Review":
      return desk !== null ? desk === "pr-review" : stream === "pr review" || stream === "pr-review";
    case "Adam":
      return desk !== null ? desk === "adam" : stream === "adam";
    case "Tickets":
      return desk !== null ? desk === "tickets" : stream === "tickets";
    case "Desks":
      return desk !== null || deskWork;
    case "Other work":
      return desk === null && !deskWork;
    default:
      return stream === normalizedPrefix(scope);
  }
}

/** Keep empty workspaces by native membership as well as display placement, without admitting siblings. */
export function scopeKeepsGroup(group: OrganizationGroup, scope: string | null, mappings?: OrganizationInput["displayMappings"]): boolean {
  if (scope === null) return group.kind === "workspace" || group.project !== undefined;
  if (group.project && group.totalCount === 0 && group.groups.length === 0) {
    return matchesDeskScope(scope, group.project.id, group.project.name, nativeDesk(group.project.name) ?? OTHER_WORKSTREAM, true);
  }
  if (!["PR Review", "Adam", "Tickets", "Desks"].includes(scope) && !scope.startsWith(DESK_PROJECT_SCOPE)) return false;
  if (group.kind !== "workspace" || group.totalCount !== 0 || !group.workspace) return false;
  const workspace = group.workspace;
  const stream = clean(mappings?.[workspaceMappingKey(workspace.id)]?.workstream) ?? nativeDesk(workspace.projectName) ?? OTHER_WORKSTREAM;
  return matchesDeskScope(scope, workspace.projectKey, workspace.projectName, stream, workstreamRank(stream) === 0);
}

export function isFavoriteSession(
  entry: DirectoryEntry,
  favorites: readonly string[],
): boolean {
  return favorites.includes(entry.id);
}

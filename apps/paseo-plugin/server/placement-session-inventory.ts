import type { PaseoAgentListOptions, PaseoApi } from "@getpaseo/client";

/**
 * Server-side directory and placement read used by placement reconciliation.
 *
 * The client session-directory and Kontor session-tree modules are bundled only for the plugin
 * client. The server bundle must not import them, so this module owns the small, pure subset of
 * the native directory walk and placement classification needed by the read-only cleanup dry run.
 * The classification mirrors the client projection for the fields reconciliation reports:
 * resolved, unresolved or uncertain, plus the resolved desk (used to keep desk roots durable).
 */

export type ReconciliationBackgroundWork = { readonly count: number; readonly runningCount?: number };
export type ReconciliationGoal = { readonly question?: boolean; readonly waitingFor?: unknown };

export type ReconciliationDirectoryEntry = {
  readonly id: string;
  readonly title: string;
  readonly status: string;
  readonly requiresAttention: boolean;
  readonly attentionReason: string | null;
  readonly attentionTimestamp: string | null;
  readonly pendingPermissionCount: number;
  readonly needsInput: boolean;
  readonly goal?: ReconciliationGoal;
  readonly archivedAt: string | null;
  readonly createdAt: string;
  readonly updatedAt: string;
  readonly lastUserMessageAt?: string | null;
  readonly activeTurn?: boolean;
  readonly activeTurnStartedAt?: string | null;
  readonly backgroundWork?: ReconciliationBackgroundWork;
  readonly cwd: string;
  readonly workspaceId: string | null;
  readonly parentAgentId: string | null;
  readonly labels: Readonly<Record<string, string>>;
  readonly projectKey: string | null;
  readonly projectName: string | null;
  readonly workspaceName: string | null;
};

export type ReconciliationPlacementVerdict = {
  readonly desk: string | null;
  readonly uncertainReason: string | null;
  readonly uncertainDetail: string | null;
  readonly unmatchedReason: string | null;
};

const DIRECTORY_PAGE_LIMIT = 200;
const DIRECTORY_MAX_PAGES = 1_000;
const AGENT_SORT: NonNullable<PaseoAgentListOptions["sort"]> = [{ key: "updated_at", direction: "desc" }];

function taskCount(value: unknown): value is number {
  return Number.isSafeInteger(value) && (value as number) >= 0;
}

function readBackgroundWork(agent: unknown): ReconciliationBackgroundWork | undefined {
  const reported = (agent as { backgroundWork?: unknown }).backgroundWork;
  if (reported === null || typeof reported !== "object") return undefined;
  const { count, runningCount } = reported as { count?: unknown; runningCount?: unknown };
  if (!taskCount(count)) return undefined;
  if (runningCount === undefined) return { count };
  return taskCount(runningCount) && runningCount <= count ? { count, runningCount } : undefined;
}

function trimmed(value: string | null | undefined): string | null {
  if (typeof value !== "string") return null;
  const text = value.trim();
  return text.length > 0 ? text : null;
}

type RawPageEntry = {
  readonly agent: Record<string, unknown>;
  readonly project: { readonly projectKey?: string | null; readonly projectName?: string | null; readonly workspaceName?: string | null } | null;
};

function toEntry(page: RawPageEntry, previous?: ReconciliationDirectoryEntry): ReconciliationDirectoryEntry {
  const agent = page.agent;
  const project = page.project;
  const title = trimmed(typeof agent.title === "string" ? agent.title : null) ?? "Untitled session";
  const workspaceName = trimmed(project?.workspaceName) ?? previous?.workspaceName ?? null;
  const projectName = trimmed(project?.projectName) ?? previous?.projectName ?? null;
  const projectKey = trimmed(project?.projectKey) ?? previous?.projectKey ?? null;
  const pendingPermissionCount = Array.isArray(agent.pendingPermissions) ? agent.pendingPermissions.length : 0;
  const attentionReason = typeof agent.attentionReason === "string" ? agent.attentionReason : null;
  const backgroundWork = readBackgroundWork(agent);
  const activeTurn = agent.activeTurn !== null && agent.activeTurn !== undefined;
  const rawGoal = agent.goal && typeof agent.goal === "object" ? agent.goal as Record<string, unknown> : null;
  const goal: ReconciliationGoal | undefined = rawGoal ? {
    ...(typeof rawGoal.question === "boolean" ? { question: rawGoal.question } : {}),
    ...(rawGoal.waitingFor !== undefined ? { waitingFor: rawGoal.waitingFor } : {}),
  } : undefined;
  return {
    id: String(agent.id),
    title,
    status: typeof agent.status === "string" ? agent.status : "idle",
    requiresAttention: agent.requiresAttention === true,
    attentionReason,
    attentionTimestamp: typeof agent.attentionTimestamp === "string" ? agent.attentionTimestamp : null,
    pendingPermissionCount,
    needsInput: pendingPermissionCount > 0 || attentionReason === "permission",
    ...(goal ? { goal } : {}),
    archivedAt: typeof agent.archivedAt === "string" ? agent.archivedAt : null,
    createdAt: typeof agent.createdAt === "string" ? agent.createdAt : "",
    updatedAt: typeof agent.updatedAt === "string" ? agent.updatedAt : "",
    lastUserMessageAt: typeof agent.lastUserMessageAt === "string" ? agent.lastUserMessageAt : null,
    activeTurn,
    activeTurnStartedAt: activeTurn && agent.activeTurn && typeof agent.activeTurn === "object"
      ? (typeof (agent.activeTurn as { startedAt?: unknown }).startedAt === "string" ? (agent.activeTurn as { startedAt: string }).startedAt : null)
      : null,
    ...(backgroundWork === undefined ? {} : { backgroundWork }),
    cwd: typeof agent.cwd === "string" ? agent.cwd : previous?.cwd ?? "",
    workspaceId: typeof agent.workspaceId === "string" ? agent.workspaceId : null,
    parentAgentId: typeof agent.parentAgentId === "string" ? agent.parentAgentId : null,
    labels: agent.labels && typeof agent.labels === "object" ? agent.labels as Record<string, string> : {},
    projectKey,
    projectName,
    workspaceName,
  };
}

/**
 * Reads every page of the native agent directory through the same cursor contract as the client
 * directory. A repeated or malformed cursor or an overlong walk rejects the inventory instead of
 * returning a silently partial list.
 */
export async function collectReconciliationEntries(client: Pick<PaseoApi, "agents">, signal?: AbortSignal): Promise<{ readonly entries: ReconciliationDirectoryEntry[]; readonly pages: number }> {
  const entries = new Map<string, ReconciliationDirectoryEntry>();
  const seenCursors = new Set<string>();
  let cursor: string | undefined;
  let pages = 0;
  for (;;) {
    if (signal?.aborted) throw new Error("Directory walk aborted.");
    const result = await client.agents.list({
      filter: { includeArchived: true },
      sort: AGENT_SORT,
      page: {
        limit: DIRECTORY_PAGE_LIMIT,
        ...(cursor === undefined ? {} : { cursor }),
      },
      signal,
      timeout: 30_000,
    });
    pages += 1;
    for (const page of result.entries as unknown as RawPageEntry[]) {
      if (!page?.agent || typeof page.agent.id !== "string") continue;
      entries.set(page.agent.id, toEntry(page, entries.get(page.agent.id)));
    }
    if (!result.pageInfo.hasMore) return { entries: [...entries.values()], pages };
    const nextCursor = result.pageInfo.nextCursor;
    if (nextCursor === null || nextCursor.trim().length === 0) {
      throw new Error("Paseo reported more sessions but returned no next cursor.");
    }
    if (seenCursors.has(nextCursor)) {
      throw new Error("Paseo returned a repeated page cursor; the inventory is incomplete.");
    }
    if (pages >= DIRECTORY_MAX_PAGES) {
      throw new Error(`Paseo still reports more sessions after ${DIRECTORY_MAX_PAGES} pages.`);
    }
    seenCursors.add(nextCursor);
    cursor = nextCursor;
  }
}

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

function clean(value: string | null | undefined): string | null {
  if (typeof value !== "string") return null;
  const trimmedValue = value.trim();
  return trimmedValue.length > 0 ? trimmedValue : null;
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

function titleParts(title: string): { readonly role: string | null; readonly middleKey: string | null; readonly adhoc: boolean; readonly topic: string | null } {
  const segments = splitSegments(title);
  const first = segments[0] ?? "";
  const normalizedFirst = normalizeRole(first);
  const role = ROLE_PATTERN.test(normalizedFirst) ? normalizedFirst : null;
  const middleRaw = clean(segments[1]);
  const middleKey = keyToken(middleRaw);
  const adhoc = middleRaw !== null && middleRaw.toUpperCase() === "ADHOC";
  const topic = segments.length > 2 ? clean(segments.slice(2).join(` ${SEPARATOR} `)) : null;
  return { role, middleKey, adhoc, topic };
}

type WorkspaceContext = {
  readonly id: string;
  readonly name: string | null;
  readonly projectId: string | null;
  readonly projectName: string | null;
  readonly projectMissing: boolean;
  readonly workspaceMissing: boolean;
  readonly present: boolean;
};

function buildContexts(entries: readonly ReconciliationDirectoryEntry[]): { readonly workspaces: Map<string, WorkspaceContext> } {
  const projects = new Map<string, { id: string; name: string }>();
  const providedProjects = new Set<string>();
  const workspaces = new Map<string, WorkspaceContext>();
  for (const entry of entries) {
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
    if (entry.projectKey && entry.projectName && !projects.has(entry.projectKey)) {
      projects.set(entry.projectKey, { id: entry.projectKey, name: entry.projectName });
    }
    if (entry.workspaceId && !workspaces.has(entry.workspaceId)) {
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
  return { workspaces };
}

function classifyEntry(entry: ReconciliationDirectoryEntry, context: WorkspaceContext | undefined): ReconciliationPlacementVerdict {
  const workspace = context && !context.workspaceMissing ? context : undefined;
  const original = (() => {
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
      if (entry.workspaceName || entry.projectName || entry.projectKey) {
        return {
          projectId: entry.projectKey ?? null,
          projectName: entry.projectName ?? null,
          workspaceId: entry.workspaceId,
          workspaceName: entry.workspaceName ?? null,
          workspaceMissing: false,
          projectMissing: false,
          projectMissingId: null,
        };
      }
      return {
        projectId: null,
        projectName: null,
        workspaceId: entry.workspaceId,
        workspaceName: null,
        workspaceMissing: true,
        projectMissing: false,
        projectMissingId: null,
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
  })();
  const labels = entry.labels ?? {};
  const labelRole = clean(labels.role) ?? clean(labels["kontor.role"]);
  const title = titleParts(entry.title);
  const role = labelRole ? normalizeRole(labelRole) : title.role;
  const roleKind = roleCategory(role);
  const deskLabel = clean(labels.desk);
  const explicitDesk = deskLabel ? deskLabelFromValue(deskLabel) : null;
  const ticketLabelRaw = clean(labels["jira.issue"]);
  const taskLabelRaw = clean(labels.task);
  const ticketLabel = keyToken(ticketLabelRaw, true);
  const taskLabel = keyToken(taskLabelRaw, true);
  const conflictingTicketLabels = ticketLabel !== null && taskLabel !== null && ticketLabel !== taskLabel;

  const epicAliases = new Map<string, string>();
  for (const [key, source] of [["epic", "epic label"], ["jira.epic", "jira.epic label"], ["origin.epic", "origin.epic label"]] as const) {
    const token = keyToken(clean(labels[key]), true);
    if (token && !epicAliases.has(token)) epicAliases.set(token, `${source} "${clean(labels[key]) ?? ""}"`);
  }
  const conflictingEpicLabels = epicAliases.size > 1;
  const epicLabel = epicAliases.size === 1 ? [...epicAliases.keys()][0]! : null;
  const workspaceSegments = workspacePrefix(original.workspaceName);
  const workspacePrefixKey = workspaceSegments.segments.length > 1 && workspaceSegments.prefix === "TSW" ? keyToken(workspaceSegments.segments[1]) : null;
  const workspaceEpicKey = workspaceSegments.prefix === "ECP" && workspaceSegments.segments.length > 1
    ? keyToken(workspaceSegments.segments[1])
    : workspaceSegments.prefix === "ESW" && workspaceSegments.segments.length > 1 ? keyToken(workspaceSegments.segments[1]) : null;
  const projectEpic = projectEpicKey(original.projectName);
  const epicKey = epicLabel ?? projectEpic ?? workspaceEpicKey;
  let ticketKey: string | null = null;
  if (conflictingTicketLabels) ticketKey = null;
  else ticketKey = ticketLabel ?? taskLabel ?? workspacePrefixKey ?? (title.middleKey && title.middleKey !== epicKey ? title.middleKey : null);

  const fixedPrimary: { readonly desk: FixedProjectId; readonly source: string }[] = [];
  let unknownDeskLabel: string | null = null;
  const sharedKinds = new Set<SharedKind>();
  if (deskLabel) {
    if (explicitDesk === "unknown" || explicitDesk === null) unknownDeskLabel = deskLabel;
    else if (isSharedCategory(explicitDesk)) sharedKinds.add(explicitDesk);
    else fixedPrimary.push({ desk: explicitDesk, source: `desk label "${deskLabel}"` });
  }
  const projectDesk = projectDeskSignal(original.projectName);
  if (projectDesk) fixedPrimary.push({ desk: projectDesk, source: `project name "${original.projectName ?? ""}"` });
  const projectShared = projectSharedKind(original.projectName);
  if (projectShared) sharedKinds.add(projectShared);
  const workspaceShared = workspaceSharedKind(original.workspaceName);
  if (workspaceShared) sharedKinds.add(workspaceShared);

  const distinctDesks = [...new Set(fixedPrimary.map((signal) => signal.desk))];
  const deskConflict = distinctDesks.length > 1;
  const sharedKindValues = [...sharedKinds];
  const sharedConflict = sharedKindValues.length > 1;
  const sharedKind = sharedConflict ? null : sharedKindValues[0] ?? null;

  let uncertainReason: string | null = null;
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
      const workspaceHint = workspaceDeskHint(original.workspaceName);
      if (roleKind === "lead") desk = "adam";
      else if (workspaceHint) desk = workspaceHint;
      else if (ticketKey || epicKey || isTicketsWorkspace(original.workspaceName)) desk = "tickets";
      else if (roleKind === "review") desk = "pr-review";
      else if (!entry.workspaceId) {
        unmatchedReason = "No workspace reference and no confirmed desk, role, ticket or epic signal";
      } else if (!original.projectMissing && !original.workspaceMissing) {
        desk = null;
      }
    }
  }
  return {
    desk: uncertainReason !== null || unmatchedReason !== null ? null : desk,
    uncertainReason,
    uncertainDetail,
    unmatchedReason,
  };
}

/** Classify each entry's placement conservatively, mirroring the shared Kontor projection. */
export function analyzeReconciliationPlacements(entries: readonly ReconciliationDirectoryEntry[]): {
  readonly byId: ReadonlyMap<string, ReconciliationPlacementVerdict>;
} {
  const contexts = buildContexts(entries);
  const seen = new Set<string>();
  const unique = entries.filter((entry) => {
    if (!entry.id || seen.has(entry.id)) return false;
    seen.add(entry.id);
    return true;
  });
  return {
    byId: new Map(unique.map((entry) => [
      entry.id,
      classifyEntry(entry, entry.workspaceId ? contexts.workspaces.get(entry.workspaceId) : undefined),
    ])),
  };
}

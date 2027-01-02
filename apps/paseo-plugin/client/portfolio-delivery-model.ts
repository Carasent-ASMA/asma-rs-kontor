import type { JiraHistory, SourceRead } from "../shared/read-sources";
import type { PortfolioBucket, PortfolioPeriodSelection, ResolvedPortfolioPeriod } from "../shared/portfolio-period";
import { bucketIndexAt, formatInstantShort } from "../shared/portfolio-period";
import { recordedDecisionId } from "../shared/live-dashboard";
import { confirmedEpic } from "./page-data";
import { capturedWorkstreams, declaredPlanWorkstream } from "./plan-workstreams";
import { isArchivedSession, type DirectoryEntry, knownWhen } from "./session-directory";

/**
 * Production Portfolio Delivery model. It joins the already-read plan, Jira,
 * decision and delivery sources with an optional typed live-dashboard delivery
 * evidence snapshot. Every missing or conflicting observation stays unknown,
 * partial, stale or unavailable; merged, qualified, released and deployed are
 * separate facts, item deployments stay item evidence, and a goal closes only
 * with its own complete epic, task list, delivery coverage and linked-item proof.
 */

export type PortfolioDeliveryEvidenceScope = {
  projectKey?: string | null;
  workstream?: string | null;
  epic?: string | null;
};

export type PortfolioDeliveryStageState = {
  readonly state: "proven" | "unknown";
  readonly at: string | null;
};

export type PortfolioDeliveryMergedState = {
  readonly state: "merged" | "not_merged" | "unknown";
  readonly at: string | null;
};

export type PortfolioDeliveryEvidenceItem = {
  id: string;
  ref?: string | null;
  title?: string | null;
  state?: string | null;
  scope?: PortfolioDeliveryEvidenceScope | null;
  goalId?: string | null;
  goalIds?: readonly string[];
  issueKeys?: readonly string[];
  openedAt?: string | null;
  merged?: PortfolioDeliveryMergedState | null;
  qualified?: PortfolioDeliveryStageState | null;
  released?: PortfolioDeliveryStageState | null;
  deployed?: PortfolioDeliveryStageState | null;
};

export type PortfolioDeliveryEvidenceRecord = {
  id: string;
  title?: string | null;
  kind: "pull request" | "check" | "release" | string;
  state?: string | null;
  recordedAt?: string | null;
  scope?: PortfolioDeliveryEvidenceScope | null;
  goalId?: string | null;
  goalIds?: readonly string[];
  issueKeys?: readonly string[];
  prRef?: string | null;
  url?: string | null;
};

export type PortfolioDeliveryEvidenceDecision = {
  id: string;
  source?: string;
  kind?: string;
  title: string;
  detail?: string | null;
  state: "open" | "closed" | "unknown" | string;
  owner?: string | null;
  sourceTime?: string | null;
  sourceRevision?: string | null;
  deadlineAt?: string | null;
  confidence?: string;
  goalId?: string | null;
  goalIds?: readonly string[];
  chatId?: string | null;
  chatIds?: readonly string[];
  issueKeys?: readonly string[];
  prRef?: string | null;
  url?: string | null;
};

export type PortfolioDeliveryEvidenceGoal = {
  id: string;
  kind?: string;
  key?: string | null;
  title?: string | null;
  status?: string | null;
  state?: string | null;
  scope?: PortfolioDeliveryEvidenceScope | null;
  parentGoalId?: string | null;
  source?: string;
  sourceTime?: string | null;
  revision?: string | null;
  chatIds?: readonly string[];
  prRefs?: readonly string[];
};

export type PortfolioDeliveryCoverageGap = {
  from: string | null;
  to: string | null;
  reason: string;
};

export type PortfolioDeliveryCoverage = {
  basis: "snapshot" | "history" | "none" | string;
  from: string | null;
  to: string | null;
  complete: boolean;
  truncated: boolean;
  gaps: readonly PortfolioDeliveryCoverageGap[];
};

export type PortfolioDeliverySourceState = {
  id: string;
  status: "ready" | "partial" | "stale" | "absent" | "unavailable" | "invalid" | string;
  confidence?: string;
  stale?: boolean;
  partial?: boolean;
  asOf?: string | null;
  checkedAt?: string | null;
  coverage?: PortfolioDeliveryCoverage | null;
  detail?: string | null;
};

export type PortfolioDeliveryEffortTotals = {
  activeSeconds: number | null;
  tokens: number;
  requests: number;
  cost: number;
  unpricedTokens: number;
};

export type PortfolioDeliveryEffortRole = PortfolioDeliveryEffortTotals & { role: string };

export type PortfolioDeliveryEffort = {
  available: boolean;
  timed?: boolean;
  roles?: readonly PortfolioDeliveryEffortRole[];
  totals?: PortfolioDeliveryEffortTotals | null;
};

export type PortfolioDeliveryEvidence = {
  schema?: string;
  hostId?: string;
  readAt?: string;
  window?: { from: string; to: string; hours: number };
  /** Exact effort window when delivery evidence spans an adjacent previous period for trend comparison. */
  effortWindow?: { from: string; to: string } | null;
  sources?: PortfolioDeliverySourceState[];
  goals?: readonly PortfolioDeliveryEvidenceGoal[];
  decisions?: readonly PortfolioDeliveryEvidenceDecision[];
  delivery?: {
    items?: readonly PortfolioDeliveryEvidenceItem[];
    truncated?: boolean;
    records?: readonly PortfolioDeliveryEvidenceRecord[] | null;
  } | null;
  effort?: PortfolioDeliveryEffort | null;
};

export type PortfolioDeliveryDirectoryState = {
  readonly labelsComplete?: boolean;
  readonly inventoryComplete?: boolean;
};

export type PortfolioDeliveryInput = {
  entries: readonly DirectoryEntry[];
  reads: Readonly<Record<string, SourceRead>>;
  directory: PortfolioDeliveryDirectoryState;
  workstreamLabels?: Readonly<Record<string, string>>;
  registry?: { readonly workstreams: Readonly<Record<string, { readonly name: string }>> } | undefined;
  now: number;
  timeZone: string;
  evidence?: PortfolioDeliveryEvidence | undefined;
};

export type PortfolioDeliveryGoalFilter = "all" | "active" | "open" | "decisions" | "delivered";
export type DeliveryGoalFilter = PortfolioDeliveryGoalFilter;

export type DeliveryStageKey = "plan" | "build" | "qualify" | "merge" | "deploy";
export type DeliveryStageValue = "done" | "current" | "pending" | "unknown";
export type DeliveryStage = { key: DeliveryStageKey; label: string; state: DeliveryStageValue };

export type DeliveryEvidenceStepKey = "merged" | "qualified" | "released" | "deployed";
export type DeliveryEvidenceStep = {
  key: DeliveryEvidenceStepKey;
  label: string;
  state: "proven" | "unknown";
  at: string | null;
  detail: string;
};

export type DeliveryDependency = {
  taskId: string;
  taskTitle: string;
  dependsOnId: string;
  dependsOnTitle: string;
  status: "open" | "done" | "unknown";
  jira: string | null;
};

export type DeliveryDependencies = {
  state: "blocked" | "none" | "unknown";
  total: number;
  blocked: DeliveryDependency[];
  unknown: number;
  detail: string;
};

export type DeliveryProgress = {
  total: number | null;
  done: number | null;
  excluded: number;
  known: boolean;
  detail: string;
};

export type DeliveryDecision = {
  id: string;
  title: string;
  owner: string | null;
  state: string;
  deadlineAt: string | null;
  url: string | null;
};

export type DeliveryRecord = {
  id: string;
  title: string;
  kind: string;
  state: string;
  recordedAt: string | null;
  url: string | null;
};

export type DeliveryMilestoneCategory = "deployed" | "released" | "qualified" | "merged" | "earlier";

export type DeliveryGoal = {
  id: string;
  title: string;
  status: string | null;
  workstreamKey: string | null;
  workstreamLabel: string;
  workstreamConflict: boolean;
  workstreamSignals: string[];
  progress: DeliveryProgress;
  dependencies: DeliveryDependencies;
  stages: DeliveryStage[];
  milestonesDone: number;
  milestonesTotal: number;
  evidenceSteps: DeliveryEvidenceStep[];
  evidenceProven: number;
  evidenceTotal: number;
  delivered: boolean;
  milestoneCategory: DeliveryMilestoneCategory;
  openDecisions: number;
  /** False when no live decision capture or ready recorded decision source covers this goal. */
  decisionsKnown: boolean;
  decisions: DeliveryDecision[];
  sessionCount: number | null;
  runningSessions: number | null;
  records: DeliveryRecord[];
  planCount: number;
};

export type DeliveryWorkstream = { key: string; label: string };

export type DeliveryNeedDecision = {
  goalId: string;
  title: string;
  owner: string | null;
  deadlineAt: string | null;
  decisions: number;
};

export type PortfolioDeliveryBase = {
  goals: DeliveryGoal[];
  workstreams: DeliveryWorkstream[];
  totalGoals: number;
  needsDecision: DeliveryNeedDecision[];
  evidence: PortfolioDeliveryEvidence | undefined;
};

export type DeliveryStateTotals = {
  total: number;
  delivered: number;
  open: number;
  decisions: number;
  categories: Record<"deployed" | "released" | "qualified" | "merged" | "earlier", number>;
};

export type DeliveryScope = {
  goalFilter: PortfolioDeliveryGoalFilter;
  workstream: string;
  visibleGoals: DeliveryGoal[];
  scopedGoals: DeliveryGoal[];
  banner: string | null;
  trendScope: string;
  stateTotals: DeliveryStateTotals;
  selectedGoal: DeliveryGoal | null;
};

export type DeliveryTrendState = "complete" | "partial" | "stale" | "unavailable" | "unknown" | "unsupported";

export type DeliveryTrendCount = { state: DeliveryTrendState; count: number | null };

export type DeliveryTrend = {
  status: DeliveryTrendState;
  label: string;
  detail: string;
  current: DeliveryTrendCount;
  previous: DeliveryTrendCount;
  currentBuckets: number[] | null;
  previousBuckets: number[] | null;
  delta: number | null;
  deltaPercent: number | null;
  comparisonLabel: string;
  provenWithoutTime: number;
  conflicts: number;
  window: { from: number; to: number };
  previousWindow: { from: number; to: number };
  /** Observation instant of the evidence; later times were not observed. */
  asOf: number | null;
  /** True while the selected period extends beyond the observation instant (or is the rolling 24h current period). */
  inProgress: boolean;
  /** The interval actually counted for the current period; never extends past `asOf`. */
  coveredWindow: { from: number; to: number };
};

export type DeliveryInvestment = {
  status: "available" | "unavailable" | "unknown";
  activeSeconds: number | null;
  tokens: number | null;
  requests: number | null;
  cost: number | null;
  unpricedTokens: number | null;
  timed: boolean;
  lines: string[];
  detail: string;
  roles: DeliveryInvestmentRole[];
  /** Effort read window end used for attribution; null when unavailable/unknown. */
  asOf: number | null;
  /** True when effort covers the elapsed part of a period still in progress. */
  inProgress: boolean;
};

export type DeliveryInvestmentRole = {
  role: string;
  activeSeconds: number | null;
  tokens: number;
  requests: number;
  cost: number;
  unpricedTokens: number;
};

export type PortfolioDeliveryViewState = {
  period: PortfolioPeriodSelection;
  compare: boolean;
  goalFilter: PortfolioDeliveryGoalFilter;
  workstream: string;
  selectedGoalId: string | null;
};

export const ALL_WORKSTREAM = "all";
export const UNASSIGNED_WORKSTREAM = "__unassigned__";
export const DELIVERY_STAGE_LABELS: Readonly<Record<DeliveryStageKey, string>> = {
  plan: "Plan",
  build: "Build",
  qualify: "Qualify",
  merge: "Merge",
  deploy: "Deploy",
};
const EVIDENCE_STEP_LABELS: Readonly<Record<DeliveryEvidenceStepKey, string>> = {
  merged: "Merged",
  qualified: "Qualified",
  released: "Released",
  deployed: "Deployed",
};
const STAGE_KEYS: readonly DeliveryStageKey[] = ["plan", "build", "qualify", "merge", "deploy"];
const EVIDENCE_STEP_KEYS: readonly DeliveryEvidenceStepKey[] = ["merged", "qualified", "released", "deployed"];
const EPIC_KEY = /^ASMA-[1-9]\d*$/;
const WONT_DO = /^won[’']?t do$/i;

function sourceEpicOf(read: SourceRead): string | null {
  return read.graph?.epic.jira ?? read.source.epic ?? null;
}

function parseInstant(value: string | null | undefined): number | null {
  if (typeof value !== "string" || value.trim() === "") return null;
  const parsed = Date.parse(value);
  return Number.isFinite(parsed) ? parsed : null;
}

function normalizedWorkstream(value: string | null | undefined): string | null {
  if (typeof value !== "string") return null;
  const normalized = value.trim().toLowerCase();
  return normalized.length > 0 ? normalized : null;
}

type JiraEpicObservation = {
  generated: string;
  epic: JiraHistory["epics"][number];
};

type JiraCaptureIndex = {
  epics: Map<string, JiraEpicObservation[]>;
  childStatus: Map<string, "new" | "indeterminate" | "done" | "unknown">;
};

function indexJira(reads: Readonly<Record<string, SourceRead>>): JiraCaptureIndex {
  const epics = new Map<string, JiraEpicObservation[]>();
  const childStatus = new Map<string, "new" | "indeterminate" | "done" | "unknown">();
  for (const read of Object.values(reads)) {
    if (read.source.kind !== "jira" || read.status !== "ready" || !read.jiraHistory) continue;
    const history = read.jiraHistory;
    for (const epic of history.epics) {
      const list = epics.get(epic.key) ?? [];
      list.push({ generated: history.generated, epic });
      epics.set(epic.key, list);
      for (const child of epic.children) {
        const current = childStatus.get(child.key);
        if (current === undefined) childStatus.set(child.key, child.cat);
        else if (current !== child.cat) childStatus.set(child.key, "unknown");
      }
    }
  }
  return { epics, childStatus };
}

function epicCaptureConflict(observations: readonly JiraEpicObservation[]): boolean {
  if (observations.length < 2) return false;
  const signatures = new Set(observations.map(({ epic }) => JSON.stringify({
    status: epic.status,
    cat: epic.cat,
    ws: epic.ws ?? null,
    children: epic.children.map((child) => `${child.key}:${child.status}:${child.cat}`).sort(),
  })));
  return signatures.size > 1;
}

type GoalSeed = {
  id: string;
  evidenceGoal: PortfolioDeliveryEvidenceGoal | null;
  evidenceGoalIds: string[];
};

function collectGoals(
  input: PortfolioDeliveryInput,
  captures: JiraCaptureIndex,
): { seeds: GoalSeed[]; evidenceGoalCanonical: Map<string, string> } {
  const staticKeys = new Map<string, { evidenceGoal: PortfolioDeliveryEvidenceGoal | null; evidenceGoalIds: string[] }>();
  const ensure = (id: string) => {
    let value = staticKeys.get(id);
    if (!value) {
      value = { evidenceGoal: null, evidenceGoalIds: [] };
      staticKeys.set(id, value);
    }
    return value;
  };
  for (const entry of input.entries) {
    if (isArchivedSession(entry)) continue;
    const epic = confirmedEpic(entry);
    if (epic) ensure(epic);
  }
  for (const read of Object.values(input.reads)) {
    if (read.source.kind === "jira") continue;
    const epic = sourceEpicOf(read);
    if (epic && EPIC_KEY.test(epic)) ensure(epic);
    if (read.source.kind === "plan" && epic === null && read.status !== "unavailable") ensure(`plan:${read.source.id}`);
  }
  for (const key of captures.epics.keys()) {
    if (EPIC_KEY.test(key)) ensure(key);
  }

  const evidenceGoalCanonical = new Map<string, string>();
  for (const goal of input.evidence?.goals ?? []) {
    const key = typeof goal.key === "string" ? goal.key.trim().toUpperCase() : "";
    const scopeEpic = typeof goal.scope?.epic === "string" ? goal.scope.epic.trim().toUpperCase() : "";
    const id = goal.id.trim();
    // A goal's own id or key names its own card. The epic scope is only a
    // fallback for linking child and plan-task associations to that card.
    const own = [id, key].find((candidate) => candidate.length > 0 && staticKeys.has(candidate));
    const canonical = own ?? (scopeEpic && staticKeys.has(scopeEpic) ? scopeEpic : undefined)
      ?? (key && EPIC_KEY.test(key) ? key : key || id);
    const slot = ensure(canonical);
    // Only a goal whose exact key or id is this slot can describe its title,
    // status and workstream. A child issue or plan task keeps its link to the
    // epic without replacing the canonical epic metadata.
    const exactIdentity = canonical === id || (EPIC_KEY.test(canonical) && canonical === key);
    if (exactIdentity) slot.evidenceGoal = goal;
    slot.evidenceGoalIds.push(goal.id);
    evidenceGoalCanonical.set(goal.id, canonical);
  }

  const epicSeeds: GoalSeed[] = [];
  const otherSeeds: GoalSeed[] = [];
  for (const [id, slot] of staticKeys) {
    const seed = { id, evidenceGoal: slot.evidenceGoal, evidenceGoalIds: slot.evidenceGoalIds };
    if (id.startsWith("plan:")) otherSeeds.push(seed);
    else epicSeeds.push(seed);
  }
  const order = (id: string) => {
    const match = /^ASMA-(\d+)$/.exec(id);
    return match ? [0, Number(match[1]), id] as const : [1, 0, id] as const;
  };
  epicSeeds.sort((left, right) => {
    const a = order(left.id), b = order(right.id);
    return a[0] - b[0] || a[1] - b[1] || a[2].localeCompare(b[2]);
  });
  otherSeeds.sort((left, right) => left.id.localeCompare(right.id));
  return { seeds: [...epicSeeds, ...otherSeeds], evidenceGoalCanonical };
}

function linkEvidence(
  entity: { goalId?: string | null; goalIds?: readonly string[]; issueKeys?: readonly string[]; scope?: PortfolioDeliveryEvidenceScope | null },
  goalIds: ReadonlySet<string>,
  evidenceGoalCanonical: ReadonlyMap<string, string>,
): string[] {
  const explicit = [
    ...(entity.goalIds ?? []),
    ...(entity.goalId ? [entity.goalId] : []),
  ].filter((value): value is string => typeof value === "string" && value.length > 0);
  if (explicit.length > 0) {
    const resolved = new Set<string>();
    for (const id of explicit) {
      const mapped = evidenceGoalCanonical.get(id) ?? (goalIds.has(id) ? id : null);
      if (mapped && goalIds.has(mapped)) resolved.add(mapped);
    }
    return [...resolved];
  }
  const issueKeys = new Set<string>();
  for (const key of entity.issueKeys ?? []) issueKeys.add(key.trim().toUpperCase());
  if (entity.scope?.epic) issueKeys.add(entity.scope.epic.trim().toUpperCase());
  const resolved: string[] = [];
  for (const key of issueKeys) if (goalIds.has(key)) resolved.push(key);
  return resolved;
}

function resolveDependencies(
  plans: readonly SourceRead[],
  jira: JiraCaptureIndex,
): { dependencies: DeliveryDependencies; graphAvailable: boolean } {
  if (plans.length === 0) {
    return {
      graphAvailable: false,
      dependencies: {
        state: "unknown",
        total: 0,
        blocked: [],
        unknown: 0,
        detail: "No plan graph is configured for this goal.",
      },
    };
  }
  const graphs = plans.flatMap((read) => read.graph ? [read.graph] : []);
  if (graphs.length === 0) {
    return {
      graphAvailable: false,
      dependencies: {
        state: "unknown",
        total: 0,
        blocked: [],
        unknown: 0,
        detail: "Plan graph unavailable; dependencies are unknown.",
      },
    };
  }
  let total = 0;
  let unknown = 0;
  const blocked: DeliveryDependency[] = [];
  const unresolved: string[] = [];
  for (const graph of graphs) {
    const byId = new Map(graph.nodes.map((node) => [node.id, node]));
    for (const node of graph.nodes) {
      for (const dependsOnId of node.depends_on) {
        total++;
        const target = byId.get(dependsOnId);
        if (!target) {
          unknown++;
          unresolved.push(dependsOnId);
          continue;
        }
        const targetCat = target.jira ? jira.childStatus.get(target.jira) : undefined;
        const nodeCat = node.jira ? jira.childStatus.get(node.jira) : undefined;
        if (targetCat === "done") continue;
        if (nodeCat === "done") continue;
        if (targetCat === "new" || targetCat === "indeterminate") {
          blocked.push({
            taskId: node.id,
            taskTitle: node.title,
            dependsOnId: target.id,
            dependsOnTitle: target.title,
            status: "open",
            jira: target.jira,
          });
        } else {
          unknown++;
          unresolved.push(target.jira ?? target.id);
        }
      }
    }
  }
  const missingGraphs = plans.length - graphs.length;
  if (missingGraphs > 0) {
    return {
      graphAvailable: true,
      dependencies: {
        state: "unknown",
        total,
        blocked,
        unknown: unknown + missingGraphs,
        detail: "One or more plan graphs are unavailable; dependency risk may be incomplete.",
      },
    };
  }
  if (unknown > 0) {
    return {
      graphAvailable: true,
      dependencies: {
        state: "unknown",
        total,
        blocked,
        unknown,
        detail: `Dependency ${unresolved[0] ?? "target"} is not resolved by the plan graph or Jira capture.`,
      },
    };
  }
  if (blocked.length > 0) {
    return {
      graphAvailable: true,
      dependencies: {
        state: "blocked",
        total,
        blocked,
        unknown: 0,
        detail: `${blocked.length} task${blocked.length === 1 ? "" : "s"} blocked by an open dependency.`,
      },
    };
  }
  return {
    graphAvailable: true,
    dependencies: {
      state: "none",
      total,
      blocked,
      unknown: 0,
      detail: total === 0 ? "The plan graph declares no task dependencies." : "No open dependencies in the plan graph.",
    },
  };
}

function computeBuildStage(
  plans: readonly SourceRead[],
  graphAvailable: boolean,
  jira: JiraCaptureIndex,
): DeliveryStageValue {
  if (!graphAvailable) return "unknown";
  const graphs = plans.flatMap((read) => read.graph ? [read.graph] : []);
  const nodes = graphs.flatMap((graph) => graph.nodes);
  if (nodes.length === 0) return "unknown";
  let done = 0, open = 0, unknown = 0;
  for (const node of nodes) {
    const cat = node.jira ? jira.childStatus.get(node.jira) : undefined;
    if (cat === "done") done++;
    else if (cat === "new" || cat === "indeterminate") open++;
    else unknown++;
  }
  if (unknown > 0 && done === 0) return "unknown";
  if (unknown === 0 && open === 0) return "done";
  if (done > 0) return "current";
  return open > 0 ? "pending" : "unknown";
}

function mergeTimestamp(candidates: readonly { at: string | null }[]): string | null {
  let best: string | null = null;
  let bestAt = -Infinity;
  for (const candidate of candidates) {
    const at = parseInstant(candidate.at);
    if (at !== null && at >= bestAt) {
      bestAt = at;
      best = candidate.at;
    } else if (at === null && best === null) {
      best = candidate.at;
    }
  }
  return best;
}

type EvidenceRecordSource = {
  record: DeliveryRecord;
  linkedGoals: string[];
};

const DECISION_LIVE_SOURCE_IDS = ["issues", "desk", "keeper"] as const;

function liveDecisionCaptureComplete(evidence: PortfolioDeliveryEvidence | undefined): boolean {
  if (!evidence || !Array.isArray(evidence.sources)) return false;
  for (const id of DECISION_LIVE_SOURCE_IDS) {
    const state = evidence.sources.find((entry) => entry.id === id);
    if (!state) return false;
    if (state.stale === true || state.partial === true) return false;
    if (state.status === "ready" || state.status === "absent") continue;
    return false;
  }
  return true;
}

function normalizeDecisionText(value: string | null | undefined): string {
  return (value ?? "").trim().replace(/\s+/g, " ").toLowerCase();
}

function normalizedDecisionState(value: string | null | undefined): string {
  return normalizeDecisionText(value) || "unknown";
}

/** The reader's stable id for a recorded decision projected into a live snapshot. */
function liveRecordedDecisionId(sourceId: string, recordId: string): string {
  return recordedDecisionId(sourceId, recordId);
}

type DecisionCandidate = {
  decision: DeliveryDecision;
  live: boolean;
  recorded: boolean;
  liveSource: string | null;
  liveKind: string | null;
  recordedSourceId: string | null;
};

/** Merge facts for one proven decision identity; disagreeing facts stay unknown and mark coverage unknown. */
function mergeDecisionCandidate(target: DecisionCandidate, incoming: DecisionCandidate): boolean {
  let conflict = false;
  const targetState = normalizedDecisionState(target.decision.state);
  const incomingState = normalizedDecisionState(incoming.decision.state);
  if (targetState !== incomingState) {
    conflict = true;
    target.decision.state = "unknown";
  }
  const targetOwner = normalizeDecisionText(target.decision.owner);
  const incomingOwner = normalizeDecisionText(incoming.decision.owner);
  if (targetOwner && incomingOwner && targetOwner !== incomingOwner) conflict = true;
  const targetTitle = normalizeDecisionText(target.decision.title);
  const incomingTitle = normalizeDecisionText(incoming.decision.title);
  if (targetTitle && incomingTitle && targetTitle !== incomingTitle) conflict = true;
  if (!target.decision.owner && incoming.decision.owner) target.decision.owner = incoming.decision.owner;
  if (!target.decision.deadlineAt && incoming.decision.deadlineAt) target.decision.deadlineAt = incoming.decision.deadlineAt;
  if (!target.decision.url && incoming.decision.url) target.decision.url = incoming.decision.url;
  if (!target.decision.title && incoming.decision.title) target.decision.title = incoming.decision.title;
  target.live = target.live || incoming.live;
  target.recorded = target.recorded || incoming.recorded;
  if (!target.liveSource && incoming.liveSource) target.liveSource = incoming.liveSource;
  if (!target.liveKind && incoming.liveKind) target.liveKind = incoming.liveKind;
  if (!target.recordedSourceId && incoming.recordedSourceId) target.recordedSourceId = incoming.recordedSourceId;
  return conflict;
}

export function buildPortfolioDelivery(input: PortfolioDeliveryInput): PortfolioDeliveryBase {
  const captures = indexJira(input.reads);
  const { seeds, evidenceGoalCanonical } = collectGoals(input, captures);
  const goalIdSet = new Set(seeds.map((seed) => seed.id));
  const evidence = input.evidence;
  const deliveryItems = evidence?.delivery?.items ?? [];
  const evidenceRecords: EvidenceRecordSource[] = (evidence?.delivery?.records ?? []).map((record) => ({
    record: {
      id: record.id,
      title: record.title ?? record.id,
      kind: String(record.kind ?? "record"),
      state: String(record.state ?? "unknown"),
      recordedAt: record.recordedAt ?? null,
      url: record.url ?? null,
    },
    linkedGoals: linkEvidence(record, goalIdSet, evidenceGoalCanonical),
  }));
  const liveDecisions = evidence && Array.isArray(evidence.decisions) ? evidence.decisions : null;
  const liveDecisionComplete = liveDecisions !== null && liveDecisionCaptureComplete(evidence);
  const capturedWorkstreamMap = capturedWorkstreams(Object.values(input.reads));
  const labelsComplete = input.directory?.labelsComplete === true;
  const workstreamLabels: Record<string, string> = { ...(input.registry ? Object.fromEntries(Object.entries(input.registry.workstreams).map(([key, value]) => [key, value.name])) : {}), ...(input.workstreamLabels ?? {}) };

  const goals: DeliveryGoal[] = seeds.map((seed) => {
    const isPlanOnly = seed.id.startsWith("plan:");
    const planSourceId = isPlanOnly ? seed.id.slice("plan:".length) : null;
    const plans = Object.values(input.reads).filter((read) => read.source.kind === "plan" && (planSourceId ? read.source.id === planSourceId : sourceEpicOf(read) === seed.id));
    const deliverySources = Object.values(input.reads).filter((read) => read.source.kind === "delivery" && read.status === "ready" && sourceEpicOf(read) === seed.id && read.records);
    const decisionReadsForGoal = Object.values(input.reads).filter((read) => read.source.kind === "decisions" && sourceEpicOf(read) === seed.id);
    const decisionSources = decisionReadsForGoal.filter((read) => read.records !== null);
    const recordedReady = decisionReadsForGoal.some((read) => read.status === "ready" && read.records !== null);
    const recordedIncomplete = decisionReadsForGoal.some((read) => read.status !== "ready" || read.records === null);

    // ----- Jira task progress and conflict checks -----
    const epicObservations = !isPlanOnly ? captures.epics.get(seed.id) ?? [] : [];
    const epicConflict = epicCaptureConflict(epicObservations);
    const firstEpic = epicObservations[0]?.epic;
    const children = firstEpic?.children ?? [];
    const counted = children.filter((child) => !WONT_DO.test(child.status));
    const excluded = children.length - counted.length;
    const progress: DeliveryProgress = epicObservations.length === 0
      ? { total: null, done: null, excluded: 0, known: false, detail: "No Jira capture is available for this goal." }
      : epicConflict
        ? { total: null, done: null, excluded: 0, known: false, detail: `Jira captures disagree on ${seed.id}; task progress is unknown.` }
        : {
            total: counted.length,
            done: counted.filter((child) => child.cat === "done").length,
            excluded,
            known: true,
            detail: `${counted.filter((child) => child.cat === "done").length} of ${counted.length} captured tasks done${excluded > 0 ? ` · ${excluded} Won’t Do excluded` : ""}`,
          };

    // ----- Workstream signals -----
    const signals = new Set<string>();
    for (const read of plans) {
      const key = normalizedWorkstream(declaredPlanWorkstream(read.source, read));
      if (key) signals.add(key);
    }
    if (!isPlanOnly) {
      const captured = capturedWorkstreamMap.get(seed.id);
      const normalizedCaptured = normalizedWorkstream(captured ?? null);
      if (normalizedCaptured) signals.add(normalizedCaptured);
    }
    const evidenceStream = normalizedWorkstream(seed.evidenceGoal?.scope?.workstream);
    if (evidenceStream) signals.add(evidenceStream);
    const workstreamSignals = [...signals].sort();
    const workstreamConflict = workstreamSignals.length > 1;
    const workstreamKey = workstreamSignals.length === 1 ? workstreamSignals[0]! : null;
    const workstreamLabel = workstreamConflict
      ? "Workstream conflict"
      : workstreamKey
        ? workstreamLabels[workstreamKey] ?? workstreamKey
        : "Unassigned";

    // ----- Dependencies -----
    const { dependencies, graphAvailable } = resolveDependencies(plans, captures);

    // ----- Records -----
    const recordsById = new Map<string, DeliveryRecord>();
    for (const read of deliverySources) {
      for (const record of read.records!.delivery) {
        const normalized: DeliveryRecord = {
          id: record.id,
          title: record.title,
          kind: record.kind,
          state: record.state,
          recordedAt: record.recordedAt ?? null,
          url: record.url ?? null,
        };
        if (!recordsById.has(normalized.id)) recordsById.set(normalized.id, normalized);
      }
    }
    for (const entry of evidenceRecords) {
      if (entry.linkedGoals.includes(seed.id) && !recordsById.has(entry.record.id)) recordsById.set(entry.record.id, entry.record);
    }
    const records = [...recordsById.values()];

    // ----- Linked live delivery items -----
    const linkedItems = deliveryItems.filter((item) => linkEvidence(item, goalIdSet, evidenceGoalCanonical).includes(seed.id));

    const candidates: Record<DeliveryEvidenceStepKey, { at: string | null; label: string }[]> = {
      merged: [], qualified: [], released: [], deployed: [],
    };
    for (const item of linkedItems) {
      const label = item.ref ?? item.title ?? item.id;
      if (item.merged?.state === "merged") candidates.merged.push({ at: item.merged.at ?? null, label });
      if (item.qualified?.state === "proven") candidates.qualified.push({ at: item.qualified.at ?? null, label });
      if (item.released?.state === "proven") candidates.released.push({ at: item.released.at ?? null, label });
      if (item.deployed?.state === "proven") candidates.deployed.push({ at: item.deployed.at ?? null, label });
    }
    for (const record of records) {
      if (record.kind === "pull request" && record.state === "merged") {
        candidates.merged.push({ at: record.recordedAt, label: record.title });
      }
    }
    const evidenceSteps: DeliveryEvidenceStep[] = EVIDENCE_STEP_KEYS.map((key) => {
      const found = candidates[key];
      if (found.length > 0) {
        const details = [...new Set(found.map((entry) => entry.label))];
        return {
          key,
          label: EVIDENCE_STEP_LABELS[key],
          state: "proven",
          at: mergeTimestamp(found),
          detail: found.length === 1 ? details[0]! : `${found.length} verified items · ${details.join(", ")}`,
        };
      }
      return {
        key,
        label: EVIDENCE_STEP_LABELS[key],
        state: "unknown",
        at: null,
        detail: `No verified ${EVIDENCE_STEP_LABELS[key].toLowerCase()} evidence.`,
      };
    });
    const stepByKey = Object.fromEntries(evidenceSteps.map((step) => [step.key, step])) as Record<DeliveryEvidenceStepKey, DeliveryEvidenceStep>;
    const linkedItemsById = new Map<string, PortfolioDeliveryEvidenceItem[]>();
    for (const linked of linkedItems) {
      const list = linkedItemsById.get(linked.id) ?? [];
      list.push(linked);
      linkedItemsById.set(linked.id, list);
    }
    let everyLinkedItemDeployed = linkedItems.length > 0;
    for (const entries of linkedItemsById.values()) {
      const signatures = new Set(entries.map((entry) => JSON.stringify(entry)));
      if (signatures.size > 1 || entries.some((entry) => entry.deployed?.state !== "proven")) {
        everyLinkedItemDeployed = false;
      }
    }
    const epicComplete = epicObservations.length > 0
      && !epicConflict
      && firstEpic?.cat === "done"
      && progress.known
      && progress.total !== null
      && progress.total > 0
      && progress.done === progress.total;
    const gitSource = evidence?.sources?.find((entry) => entry.id === "git");
    const deliveryEvidenceReady = gitSource !== undefined
      && gitSource.status === "ready"
      && gitSource.stale !== true
      && gitSource.partial !== true
      && gitSource.coverage?.basis === "history"
      && gitSource.coverage?.truncated !== true;
    // Item deployment events and trends stay item facts; a goal closes only
    // when its epic, its complete captured task list, the delivery source
    // coverage and every linked delivery item have their own proof.
    const delivered = stepByKey.deployed.state === "proven"
      && everyLinkedItemDeployed
      && epicComplete
      && deliveryEvidenceReady
      && evidence?.delivery?.truncated !== true;
    const evidenceProven = evidenceSteps.filter((step) => step.state === "proven").length;
    const milestoneCategory: DeliveryMilestoneCategory = stepByKey.deployed.state === "proven"
      ? "deployed"
      : stepByKey.released.state === "proven"
        ? "released"
        : stepByKey.qualified.state === "proven"
          ? "qualified"
          : stepByKey.merged.state === "proven"
            ? "merged"
            : "earlier";

    const stages: DeliveryStage[] = STAGE_KEYS.map((key) => {
      if (key === "plan") {
        const state: DeliveryStageValue = plans.length === 0 ? "unknown" : plans.some((plan) => plan.status === "ready") ? "done" : "unknown";
        return { key, label: DELIVERY_STAGE_LABELS[key], state };
      }
      if (key === "build") {
        return { key, label: DELIVERY_STAGE_LABELS[key], state: computeBuildStage(plans, graphAvailable, captures) };
      }
      if (key === "qualify") {
        return { key, label: DELIVERY_STAGE_LABELS[key], state: stepByKey.qualified.state === "proven" ? "done" : "unknown" };
      }
      if (key === "merge") {
        return { key, label: DELIVERY_STAGE_LABELS[key], state: stepByKey.merged.state === "proven" ? "done" : "unknown" };
      }
      const deployState: DeliveryStageValue = stepByKey.deployed.state === "proven"
        ? "done"
        : stepByKey.released.state === "proven"
          ? "current"
          : "unknown";
      return { key, label: DELIVERY_STAGE_LABELS[key], state: deployState };
    });

    // ----- Decisions -----
    const decisionCandidates: DecisionCandidate[] = [];
    const decisionByKey = new Map<string, DecisionCandidate>();
    const recordedByProjection = new Map<string, DecisionCandidate>();
    let decisionConflict = false;
    const addRecordedDecision = (candidate: DecisionCandidate, key: string, projectionId: string) => {
      const existing = decisionByKey.get(key);
      if (existing) {
        decisionConflict = mergeDecisionCandidate(existing, candidate) || decisionConflict;
        return;
      }
      decisionByKey.set(key, candidate);
      recordedByProjection.set(projectionId, candidate);
      decisionCandidates.push(candidate);
    };
    for (const read of decisionSources) {
      for (const decision of read.records!.decisions) {
        addRecordedDecision({
          decision: {
            id: decision.id,
            title: decision.title,
            owner: decision.owner ?? null,
            state: decision.state,
            deadlineAt: null,
            url: decision.url ?? null,
          },
          live: false,
          recorded: true,
          liveSource: null,
          liveKind: null,
          recordedSourceId: read.source.id,
        }, `recorded:${read.source.id}:${decision.id}`, liveRecordedDecisionId(read.source.id, decision.id));
      }
    }
    if (liveDecisions !== null) {
      for (const decision of liveDecisions) {
        if (!linkEvidence(decision, goalIdSet, evidenceGoalCanonical).includes(seed.id)) continue;
        const candidate: DecisionCandidate = {
          decision: {
            id: decision.id,
            title: decision.title,
            owner: decision.owner ?? null,
            state: String(decision.state ?? "unknown"),
            deadlineAt: decision.deadlineAt ?? null,
            url: decision.url ?? null,
          },
          live: true,
          recorded: false,
          liveSource: decision.source ?? null,
          liveKind: decision.kind ?? null,
          recordedSourceId: null,
        };
        // A projected live copy is proven only by the reader's stable
        // source-and-record id, never by a matching title.
        const target = decision.source === "issues" && decision.kind === "recorded"
          ? recordedByProjection.get(decision.id)
          : undefined;
        if (target) {
          decisionConflict = mergeDecisionCandidate(target, candidate) || decisionConflict;
          continue;
        }
        const key = `live:${decision.source ?? ""}:${decision.kind ?? ""}:${decision.id}`;
        const existing = decisionByKey.get(key);
        if (existing) {
          decisionConflict = mergeDecisionCandidate(existing, candidate) || decisionConflict;
          continue;
        }
        decisionByKey.set(key, candidate);
        decisionCandidates.push(candidate);
      }
    }
    const baseIdCounts = new Map<string, number>();
    for (const candidate of decisionCandidates) {
      baseIdCounts.set(candidate.decision.id, (baseIdCounts.get(candidate.decision.id) ?? 0) + 1);
    }
    const decisions = decisionCandidates.map((candidate) => {
      const baseId = candidate.decision.id;
      const duplicateBase = (baseIdCounts.get(baseId) ?? 0) > 1;
      if (!duplicateBase) return candidate.decision;
      const qualified = candidate.recordedSourceId
        ? `${candidate.recordedSourceId}:${baseId}`
        : `${candidate.liveSource ?? "live"}${candidate.liveKind ? `:${candidate.liveKind}` : ""}:${baseId}`;
      return { ...candidate.decision, id: qualified };
    }).sort((left, right) => {
      const leftOpen = left.state === "open" ? 0 : 1;
      const rightOpen = right.state === "open" ? 0 : 1;
      return leftOpen - rightOpen || left.id.localeCompare(right.id);
    });
    const openDecisions = decisions.filter((decision) => decision.state === "open").length;
    const decisionsKnown = !decisionConflict && (liveDecisions !== null
      ? liveDecisionComplete && !recordedIncomplete
      : recordedReady && !recordedIncomplete);

    // ----- Session counts -----
    const sessionKnown = knownWhen<{ total: number; running: number }>(
      labelsComplete,
      (() => {
        if (isPlanOnly) return { total: 0, running: 0 };
        const sessions = input.entries.filter((entry) => !isArchivedSession(entry) && confirmedEpic(entry) === seed.id);
        return { total: sessions.length, running: sessions.filter((entry) => entry.status === "running").length };
      })(),
    );
    const sessionCount = sessionKnown.known ? sessionKnown.value.total : null;
    const runningSessions = sessionKnown.known ? sessionKnown.value.running : null;

    const defaultTitle = plans[0]?.source.title ?? seed.id;
    const title = seed.evidenceGoal?.title?.trim() || defaultTitle;
    const status = seed.evidenceGoal?.status ?? firstEpic?.status ?? null;

    return {
      id: seed.id,
      title,
      status,
      workstreamKey,
      workstreamLabel,
      workstreamConflict,
      workstreamSignals,
      progress,
      dependencies,
      stages,
      milestonesDone: stages.filter((stage) => stage.state === "done").length,
      milestonesTotal: stages.length,
      evidenceSteps,
      evidenceProven,
      evidenceTotal: evidenceSteps.length,
      delivered,
      milestoneCategory,
      openDecisions,
      decisionsKnown,
      decisions,
      sessionCount,
      runningSessions,
      records,
      planCount: plans.length,
    };
  });

  const workstreams: DeliveryWorkstream[] = [...new Set(goals.flatMap((goal) => goal.workstreamKey ? [goal.workstreamKey] : []))]
    .map((key) => ({ key, label: workstreamLabels[key] ?? key }))
    .sort((left, right) => left.label.localeCompare(right.label) || left.key.localeCompare(right.key));

  const needsDecision: DeliveryNeedDecision[] = goals
    .filter((goal) => goal.openDecisions > 0)
    .map((goal) => {
      const open = goal.decisions.filter((decision) => decision.state === "open");
      const deadlines = open
        .map((decision) => ({ raw: decision.deadlineAt, ms: parseInstant(decision.deadlineAt) }))
        .filter((entry): entry is { raw: string; ms: number } => entry.raw !== null && entry.ms !== null)
        .sort((left, right) => left.ms - right.ms);
      return {
        goalId: goal.id,
        title: goal.title,
        owner: open.find((decision) => decision.owner)?.owner ?? null,
        deadlineAt: deadlines[0]?.raw ?? null,
        decisions: goal.openDecisions,
      };
    });

  return { goals, workstreams, totalGoals: goals.length, needsDecision, evidence };
}

function workstreamLabelFor(base: PortfolioDeliveryBase, key: string): string {
  if (key === UNASSIGNED_WORKSTREAM) return "Unassigned";
  return base.workstreams.find((workstream) => workstream.key === key)?.label ?? key;
}

function goalFilterLabel(filter: PortfolioDeliveryGoalFilter): string {
  switch (filter) {
    case "all": return "All";
    case "active": return "Active";
    case "open": return "Open";
    case "decisions": return "Decisions";
    case "delivered": return "Delivered";
  }
}

export function filterDeliveryGoals(
  goals: readonly DeliveryGoal[],
  filter: PortfolioDeliveryGoalFilter,
  workstream: string,
): DeliveryGoal[] {
  const stream = workstream.trim();
  return goals.filter((goal) => {
    if (stream !== ALL_WORKSTREAM && stream !== "") {
      if (stream === UNASSIGNED_WORKSTREAM) {
        if (goal.workstreamKey !== null) return false;
      } else if (goal.workstreamKey !== stream.toLowerCase()) {
        return false;
      }
    }
    if (filter === "all") return true;
    if (filter === "open" || filter === "active") return !goal.delivered;
    if (filter === "decisions") return goal.openDecisions > 0;
    if (filter === "delivered") return goal.delivered;
    return true;
  });
}

export function resolveSelectedGoal(goals: readonly DeliveryGoal[], selectedGoalId: string | null | undefined): DeliveryGoal | null {
  if (!selectedGoalId) return null;
  return goals.find((goal) => goal.id === selectedGoalId) ?? null;
}

export function selectDeliveryScope(
  base: PortfolioDeliveryBase,
  goalFilter: PortfolioDeliveryGoalFilter,
  workstream: string,
): DeliveryScope {
  const stream = workstream.trim() === "" ? ALL_WORKSTREAM : workstream.trim();
  const scopedByWorkstream = filterDeliveryGoals(base.goals, "all", stream);
  const visibleGoals = filterDeliveryGoals(base.goals, goalFilter, stream);
  const filtering = stream !== ALL_WORKSTREAM || goalFilter !== "all";
  const streamLabel = stream === UNASSIGNED_WORKSTREAM ? "Unassigned" : workstreamLabelFor(base, stream);
  const filterLabel = goalFilterLabel(goalFilter);
  let banner: string | null = null;
  if (filtering) {
    const parts = ["List filter"];
    if (stream !== ALL_WORKSTREAM) parts.push(streamLabel);
    if (goalFilter !== "all") parts.push(filterLabel);
    banner = `${parts.join(" · ")} · ${visibleGoals.length} of ${base.totalGoals} goals. Only the list and its state totals follow this filter; the trend above stays portfolio-wide.`;
  }
  const filteredTargets: string[] = [];
  if (stream !== ALL_WORKSTREAM) filteredTargets.push(streamLabel);
  if (goalFilter !== "all") filteredTargets.push(filterLabel);
  const trendScope = `Whole portfolio · all ${base.workstreams.length} workstream${base.workstreams.length === 1 ? "" : "s"} · ${filteredTargets.length === 0 ? "all work" : `not filtered to ${filteredTargets.join(" or ")}`} · delivery history`;
  const categories = { deployed: 0, released: 0, qualified: 0, merged: 0, earlier: 0 };
  for (const goal of visibleGoals) categories[goal.milestoneCategory]++;
  const delivered = visibleGoals.filter((goal) => goal.delivered).length;
  const stateTotals: DeliveryStateTotals = {
    total: visibleGoals.length,
    delivered,
    open: visibleGoals.length - delivered,
    decisions: visibleGoals.reduce((sum, goal) => sum + goal.openDecisions, 0),
    categories,
  };
  return {
    goalFilter,
    workstream: stream,
    visibleGoals,
    scopedGoals: scopedByWorkstream,
    banner,
    trendScope,
    stateTotals,
    selectedGoal: null,
  };
}

// ---------------------------------------------------------------------------
// Trend and period comparison
// ---------------------------------------------------------------------------

type CountedDeployment = { id: string; at: number };

function dedupeDeployments(items: readonly PortfolioDeliveryEvidenceItem[]): {
  events: CountedDeployment[];
  conflicts: number;
  provenWithoutTime: number;
} {
  const grouped = new Map<string, PortfolioDeliveryEvidenceItem[]>();
  for (const item of items) {
    if (item.deployed?.state !== "proven") continue;
    const list = grouped.get(item.id) ?? [];
    list.push(item);
    grouped.set(item.id, list);
  }
  const events: CountedDeployment[] = [];
  let conflicts = 0;
  let provenWithoutTime = 0;
  for (const [id, entries] of grouped) {
    const signatures = new Set(entries.map((entry) => JSON.stringify(entry)));
    if (signatures.size > 1) {
      conflicts++;
      continue;
    }
    const chosen = entries[0]!;
    const at = parseInstant(chosen.deployed?.at ?? null);
    if (at === null) provenWithoutTime++;
    else events.push({ id, at });
  }
  return { events, conflicts, provenWithoutTime };
}

type DeliveryReadWindow = {
  from: number;
  to: number;
  /** Latest instant the read observed: never later than read time or the read window end. */
  observedEnd: number;
};

function evidenceReadWindow(evidence: PortfolioDeliveryEvidence | undefined): DeliveryReadWindow | null {
  const from = parseInstant(evidence?.window?.from);
  const to = parseInstant(evidence?.window?.to);
  if (from === null || to === null || to <= from) return null;
  const readAt = parseInstant(evidence?.readAt);
  const observedEnd = readAt !== null ? Math.min(to, readAt) : to;
  if (observedEnd <= from) return null;
  return { from, to, observedEnd };
}

type WindowCountResult = {
  state: DeliveryTrendState;
  count: number | null;
  buckets: number[] | null;
  detail: string;
};

function computeWindowCount(
  window: { from: number; to: number },
  buckets: readonly PortfolioBucket[],
  events: readonly CountedDeployment[],
  source: PortfolioDeliverySourceState,
  evidence: PortfolioDeliveryEvidence,
  read: DeliveryReadWindow | null,
): WindowCountResult {
  const coverage = source.coverage;
  if (!coverage || coverage.basis === "none" || source.status === "absent" || source.status === "unavailable" || source.status === "invalid") {
    return { state: "unavailable", count: null, buckets: null, detail: source.detail ?? "Delivery history is unavailable." };
  }
  if (coverage.basis === "snapshot") {
    return { state: "unsupported", count: null, buckets: null, detail: "Delivery history is snapshot-only and cannot cover a period." };
  }
  if (coverage.basis !== "history") {
    return { state: "unknown", count: null, buckets: null, detail: "Delivery history coverage is unknown." };
  }
  const covFrom = parseInstant(coverage.from);
  const covTo = parseInstant(coverage.to);
  if (covFrom === null && covTo === null) {
    return { state: "unknown", count: null, buckets: null, detail: "Delivery history start and end are unknown." };
  }
  const stale = source.stale === true || source.status === "stale";
  if (covFrom !== null && covFrom >= window.to) {
    return { state: stale ? "stale" : "unsupported", count: null, buckets: null, detail: "History starts after the requested window." };
  }
  if (covTo !== null && covTo <= window.from) {
    return { state: stale ? "stale" : "unsupported", count: null, buckets: null, detail: "History ends before the requested window." };
  }
  const readFrom = read ? read.from : window.from;
  const readTo = read ? read.observedEnd : window.to;
  if (readTo <= window.from) {
    return { state: stale ? "stale" : "unsupported", count: null, buckets: null, detail: "Delivery evidence read ends before the requested window." };
  }
  if (readFrom >= window.to) {
    return { state: stale ? "stale" : "unsupported", count: null, buckets: null, detail: "Delivery evidence read starts after the requested window." };
  }
  const coveragePartialStart = covFrom === null || covFrom > window.from;
  const coveragePartialEnd = covTo !== null && covTo < window.to && coverage.complete !== true;
  const readPartialStart = readFrom > window.from;
  const readPartialEnd = readTo < window.to;
  const partialSource = source.partial === true || source.status === "partial" || coverage.complete !== true
    || coverage.truncated === true || evidence.delivery?.truncated === true;
  const partialReason = coveragePartialStart
    ? "History starts after the requested window."
    : coveragePartialEnd
      ? "History does not cover the rest of the requested window."
      : readPartialStart
        ? "Delivery evidence starts after the requested period."
        : readPartialEnd
          ? "Delivery evidence does not cover the rest of the requested period."
          : null;
  const state: DeliveryTrendState = stale
    ? "stale"
    : partialReason || partialSource
      ? "partial"
      : "complete";
  const effectiveFrom = Math.max(window.from, covFrom ?? window.from, readFrom);
  const effectiveTo = Math.min(window.to, covTo ?? window.to, readTo);
  const inRange = effectiveTo > effectiveFrom
    ? events.filter((event) => event.at >= effectiveFrom && event.at < effectiveTo)
    : [];
  const bucketCounts = buckets.map(() => 0);
  for (const event of inRange) {
    const index = bucketIndexAt(buckets, event.at);
    if (index >= 0) bucketCounts[index]!++;
  }
  const detail = state === "stale"
    ? source.detail ?? "Delivery history is stale; counts may be incomplete."
    : partialReason ?? (source.detail && partialSource ? source.detail : partialSource ? "Delivery collection is incomplete; counts are an observed lower bound." : "Delivery history covers this period.");
  return { state, count: inRange.length, buckets: bucketCounts, detail };
}

export function selectDeliveryTrend(input: PortfolioDeliveryInput, period: ResolvedPortfolioPeriod): DeliveryTrend {
  const evidence = input.evidence;
  const window = { from: period.from, to: period.to };
  const previousWindow = { from: period.previous.from, to: period.previous.to };
  if (!evidence) {
    return {
      status: "unavailable",
      label: "Delivery history unavailable",
      detail: "No live delivery evidence is available for this period.",
      current: { state: "unavailable", count: null },
      previous: { state: "unavailable", count: null },
      currentBuckets: null,
      previousBuckets: null,
      delta: null,
      deltaPercent: null,
      comparisonLabel: "Comparison unavailable · no delivery history",
      provenWithoutTime: 0,
      conflicts: 0,
      window,
      previousWindow,
      asOf: null,
      inProgress: false,
      coveredWindow: window,
    };
  }
  const read = evidenceReadWindow(evidence);
  if (!read) {
    return {
      status: "unknown",
      label: "Delivery period unknown",
      detail: "Delivery evidence has no readable observation window, so this period's trend is unknown.",
      current: { state: "unknown", count: null },
      previous: { state: "unknown", count: null },
      currentBuckets: null,
      previousBuckets: null,
      delta: null,
      deltaPercent: null,
      comparisonLabel: "Comparison unavailable · evidence window unknown",
      provenWithoutTime: 0,
      conflicts: 0,
      window,
      previousWindow,
      asOf: null,
      inProgress: false,
      coveredWindow: window,
    };
  }
  const anotherPeriod = (): DeliveryTrend => ({
    status: "unknown",
    label: "Delivery evidence read for another period",
    detail: "Delivery evidence was read for another period, so this period's trend is unknown.",
    current: { state: "unknown", count: null },
    previous: { state: "unknown", count: null },
    currentBuckets: null,
    previousBuckets: null,
    delta: null,
    deltaPercent: null,
    comparisonLabel: "Comparison unavailable · evidence for another period",
    provenWithoutTime: 0,
    conflicts: 0,
    window,
    previousWindow,
    asOf: read.observedEnd,
    inProgress: false,
    coveredWindow: { from: period.from, to: Math.max(period.from, Math.min(period.to, read.observedEnd)) },
  });
  if (read.observedEnd <= period.from || read.from >= period.to) return anotherPeriod();
  const periodOpen = period.kind === "hours" || period.to > input.now;
  const countWindow = periodOpen
    ? { from: period.from, to: Math.min(period.to, read.observedEnd) }
    : window;
  if (countWindow.to <= countWindow.from) return anotherPeriod();
  const inProgress = periodOpen && period.to > read.observedEnd;
  const countedFrom = Math.max(countWindow.from, read.from);
  const countedTo = Math.min(countWindow.to, read.observedEnd);
  const coveredWindow = countedTo > countedFrom ? { from: countedFrom, to: countedTo } : countWindow;
  const source = evidence.sources?.find((entry) => entry.id === "git");
  const { events, conflicts, provenWithoutTime } = dedupeDeployments(evidence.delivery?.items ?? []);
  if (!source) {
    return {
      status: "unavailable",
      label: "Delivery history unavailable",
      detail: "The live report has no Git delivery source state.",
      current: { state: "unavailable", count: null },
      previous: { state: "unavailable", count: null },
      currentBuckets: null,
      previousBuckets: null,
      delta: null,
      deltaPercent: null,
      comparisonLabel: "Comparison unavailable · no delivery history source",
      provenWithoutTime,
      conflicts,
      window,
      previousWindow,
      asOf: read.observedEnd,
      inProgress,
      coveredWindow,
    };
  }
  const currentResult = computeWindowCount(countWindow, period.buckets, events, source, evidence, read);
  const readCoversPrevious = read.from <= previousWindow.from && read.observedEnd >= previousWindow.to;
  let previousResult: WindowCountResult;
  if (readCoversPrevious) {
    previousResult = computeWindowCount(previousWindow, period.previousBuckets, events, source, evidence, read);
  } else {
    const sourceProbe = computeWindowCount(previousWindow, period.previousBuckets, events, source, evidence, null);
    const stale = source.stale === true || source.status === "stale";
    previousResult = sourceProbe.state === "unavailable" || sourceProbe.state === "unsupported" || sourceProbe.state === "stale" || sourceProbe.state === "unknown"
      ? sourceProbe
      : { state: stale ? "stale" : "unsupported", count: null, buckets: null, detail: "Delivery evidence read does not cover the previous period." };
  }
  const current: DeliveryTrendCount = { state: currentResult.state, count: currentResult.count };
  const previous: DeliveryTrendCount = { state: previousResult.state, count: previousResult.count };
  const stale = source.stale === true || source.status === "stale";
  const unavailable = currentResult.state === "unavailable";
  const status: DeliveryTrendState = stale
    ? "stale"
    : unavailable
      ? "unavailable"
      : currentResult.state === "partial" || previousResult.state === "partial"
        ? "partial"
        : currentResult.state === "complete" && previousResult.state === "complete"
          ? "complete"
          : currentResult.state === "unknown" || previousResult.state === "unknown"
            ? "unknown"
            : currentResult.state;
  const delta = current.count !== null && previous.count !== null ? current.count - previous.count : null;
  const deltaPercent = delta !== null && previous.count !== null && previous.count > 0
    ? Math.round((delta / previous.count) * 100)
    : null;
  let comparisonLabel: string;
  if (current.count === null || previous.count === null) {
    const reason = previous.state === "unsupported"
      ? "previous period unsupported"
      : previous.state === "unavailable"
        ? "previous period unavailable"
        : previous.state === "unknown"
          ? "previous period unknown"
          : current.state === "unknown"
            ? "current period unknown"
            : "coverage incomplete";
    comparisonLabel = `Comparison unavailable · ${reason}`;
  } else {
    comparisonLabel = `${current.count} vs ${previous.count} previously`;
    if (status === "stale") comparisonLabel += " · stale history";
    else if (current.state === "partial" || previous.state === "partial") comparisonLabel += " · partial coverage";
  }
  const label = status === "stale"
    ? "Stale delivery history"
    : status === "unavailable"
      ? "Delivery history unavailable"
      : status === "partial"
        ? previous.state === "unsupported"
          ? "Partial coverage · comparison unsupported"
          : "Partial coverage"
        : status === "unknown"
          ? "Delivery period unknown"
          : "Verified deployments";
  const baseDetail = currentResult.detail || previousResult.detail;
  const detail = inProgress
    ? `${baseDetail} Current period in progress; evidence as of ${formatInstantShort(read.observedEnd, period.timeZone)} does not cover later times.`
    : baseDetail;
  return {
    status,
    label,
    detail,
    current,
    previous,
    currentBuckets: currentResult.buckets,
    previousBuckets: previousResult.buckets,
    delta,
    deltaPercent,
    comparisonLabel,
    provenWithoutTime,
    conflicts,
    window,
    previousWindow,
    asOf: read.observedEnd,
    inProgress,
    coveredWindow,
  };
}

// ---------------------------------------------------------------------------
// Investment
// ---------------------------------------------------------------------------

export function formatDurationSeconds(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds < 0) return "Unknown";
  const rounded = Math.round(seconds);
  if (rounded < 60) return `${rounded}s`;
  const minutes = Math.floor(rounded / 60);
  if (minutes < 60) return `${minutes}m`;
  const hours = Math.floor(minutes / 60);
  const remainder = minutes % 60;
  return remainder > 0 ? `${hours}h ${remainder}m` : `${hours}h`;
}

export function formatTokenCount(tokens: number): string {
  if (!Number.isFinite(tokens) || tokens < 0) return "Unknown";
  if (tokens >= 1_000_000_000) return `${parseFloat((tokens / 1_000_000_000).toFixed(2))}B`;
  if (tokens >= 1_000_000) return `${parseFloat((tokens / 1_000_000).toFixed(2))}M`;
  if (tokens >= 1_000) return `${parseFloat((tokens / 1_000).toFixed(2))}K`;
  return String(Math.round(tokens));
}

export function formatCost(cost: number): string {
  if (!Number.isFinite(cost) || cost < 0) return "Unknown";
  return `$${cost.toFixed(2)}`;
}

const EFFORT_BOUNDARY_TOLERANCE_MS = 1000;
const USAGE_STALE_MS = 48 * 3600_000;
const USAGE_FUTURE_TOLERANCE_MS = 300_000;

function sentenceWithPeriod(detail: string): string {
  const trimmed = detail.trim();
  return /[.!?]$/.test(trimmed) ? trimmed : `${trimmed}.`;
}

function emptyInvestment(status: "unavailable" | "unknown", detail: string): DeliveryInvestment {
  return {
    status,
    activeSeconds: null,
    tokens: null,
    requests: null,
    cost: null,
    unpricedTokens: null,
    timed: false,
    lines: [],
    detail: `${sentenceWithPeriod(detail)} Per-goal attribution is unknown.`,
    roles: [],
    asOf: null,
    inProgress: false,
  };
}

type EffortAttribution =
  | { ok: true; asOf: number; inProgress: boolean; detail: string }
  | { ok: false; detail: string };

function effortAttribution(
  evidence: PortfolioDeliveryEvidence,
  period: ResolvedPortfolioPeriod,
): EffortAttribution {
  const effortWindow = evidence.effortWindow ?? evidence.window;
  const from = parseInstant(effortWindow?.from);
  const to = parseInstant(effortWindow?.to);
  if (from === null || to === null || to <= from) {
    return { ok: false, detail: "Effort has no readable read window, so this period's investment is unknown." };
  }
  const readAt = parseInstant(evidence.readAt);
  const observed = readAt !== null ? readAt : to;
  if (to > observed + 300_000) {
    return { ok: false, detail: "Effort was read for a window ending after its observation time, so this period's investment is unknown." };
  }
  if (from < period.from - EFFORT_BOUNDARY_TOLERANCE_MS) {
    return { ok: false, detail: "Effort was read for a wider window that includes an earlier period, so this period's investment is unknown." };
  }
  if (from > period.from + EFFORT_BOUNDARY_TOLERANCE_MS) {
    return { ok: false, detail: "Effort was read for only part of this period, so this period's investment is unknown." };
  }
  if (to > period.to + EFFORT_BOUNDARY_TOLERANCE_MS) {
    return { ok: false, detail: "Effort was read for a wider window that includes a later period, so this period's investment is unknown." };
  }
  const effectiveTo = Math.min(to, period.to);
  const periodOpen = period.kind === "hours" || period.to > observed;
  if (!periodOpen) {
    if (effectiveTo < period.to - EFFORT_BOUNDARY_TOLERANCE_MS) {
      return { ok: false, detail: "Effort was read for only part of this period, so this period's investment is unknown." };
    }
    return {
      ok: true,
      asOf: Math.min(observed, period.to),
      inProgress: false,
      detail: "Whole-portfolio effort for the selected period; per-goal attribution is unknown.",
    };
  }
  if (effectiveTo <= period.from) {
    return { ok: false, detail: "Effort was read for only part of this period, so this period's investment is unknown." };
  }
  const asOf = Math.min(effectiveTo, observed, period.to);
  const inProgress = period.to > asOf;
  return {
    ok: true,
    asOf,
    inProgress,
    detail: inProgress
      ? `Whole-portfolio effort for the selected period as of ${formatInstantShort(asOf, period.timeZone)} (period in progress); per-goal attribution is unknown.`
      : "Whole-portfolio effort for the selected period; per-goal attribution is unknown.",
  };
}

type UsageCoverageValidation =
  | { ok: true }
  | { ok: false; status: "unavailable" | "unknown"; detail: string };

function validateUsageCoverage(
  evidence: PortfolioDeliveryEvidence,
  window: { from: number; to: number },
): UsageCoverageValidation {
  const source = evidence.sources?.find((entry) => entry.id === "usage");
  if (!source) {
    return { ok: false, status: "unknown", detail: "The usage source state is missing, so effort coverage cannot be verified." };
  }
  if (source.status === "absent" || source.status === "unavailable" || source.status === "invalid") {
    return { ok: false, status: "unavailable", detail: `Usage source is ${source.status}, so effort coverage is unavailable.` };
  }
  if (source.stale === true || source.status === "stale") {
    return { ok: false, status: "unknown", detail: "Usage ledger is stale, so effort coverage is incomplete." };
  }
  const coverage = source.coverage;
  if (!coverage) {
    return { ok: false, status: "unknown", detail: "Usage source has no coverage state, so effort coverage is incomplete." };
  }
  if (coverage.basis === "snapshot") {
    return { ok: false, status: "unknown", detail: "Usage coverage is snapshot-only, so it cannot establish period effort." };
  }
  if (coverage.basis !== "history") {
    return { ok: false, status: "unknown", detail: "Usage coverage is not historical, so effort coverage is incomplete." };
  }
  const coverageFrom = parseInstant(coverage.from);
  const coverageTo = parseInstant(coverage.to);
  if (coverageFrom === null || coverageTo === null || coverageTo <= coverageFrom) {
    return { ok: false, status: "unknown", detail: "Usage coverage boundaries are unknown, so effort coverage is incomplete." };
  }
  for (const gap of coverage.gaps ?? []) {
    const gapFrom = parseInstant(gap.from);
    const gapTo = parseInstant(gap.to);
    if (gapFrom === null || gapTo === null) {
      return { ok: false, status: "unknown", detail: "Usage coverage contains an unbounded gap, so continuity is unknown." };
    }
    if (gapTo > window.from && gapFrom < window.to) {
      return { ok: false, status: "unknown", detail: "Usage coverage has a gap within the requested period." };
    }
  }
  if (coverage.complete !== true) {
    return { ok: false, status: "unknown", detail: "Usage coverage is incomplete for the requested period." };
  }
  if (coverage.truncated === true) {
    return { ok: false, status: "unknown", detail: "Usage coverage was truncated, so effort coverage is incomplete." };
  }
  if (coverageFrom > window.from) {
    return { ok: false, status: "unknown", detail: "Usage ledger starts after the requested read window, so effort coverage is incomplete." };
  }
  if (coverageTo < window.to) {
    return { ok: false, status: "unknown", detail: "Usage coverage ends before the requested read window, so effort coverage is incomplete." };
  }
  const observation = parseInstant(evidence.readAt) ?? parseInstant(source.checkedAt) ?? window.to;
  const asOf = parseInstant(source.asOf) ?? coverageTo;
  if (asOf > observation + USAGE_FUTURE_TOLERANCE_MS || coverageTo > observation + USAGE_FUTURE_TOLERANCE_MS) {
    return { ok: false, status: "unknown", detail: "Usage observation is later than the read time, so effort coverage cannot be verified." };
  }
  if (observation - Math.min(asOf, coverageTo) > USAGE_STALE_MS) {
    return { ok: false, status: "unknown", detail: "Usage ledger is stale, so effort coverage is incomplete." };
  }
  if (source.status === "partial" || source.partial === true) {
    return { ok: false, status: "unknown", detail: "Usage ledger is partial, so effort coverage is incomplete." };
  }
  if (source.status !== "ready") {
    return { ok: false, status: "unknown", detail: "Usage source readiness is not ready, so effort coverage is incomplete." };
  }
  return { ok: true };
}

export function selectDeliveryInvestment(evidence: PortfolioDeliveryEvidence | undefined, period: ResolvedPortfolioPeriod): DeliveryInvestment {
  if (!evidence || !evidence.effort || !evidence.effort.available || !evidence.effort.totals) {
    return emptyInvestment("unavailable", "Effort for this period is unavailable.");
  }
  const attribution = effortAttribution(evidence, period);
  if (!attribution.ok) return emptyInvestment("unknown", attribution.detail);
  const effortWindow = evidence.effortWindow ?? evidence.window;
  const windowFrom = parseInstant(effortWindow?.from);
  const windowTo = parseInstant(effortWindow?.to);
  if (windowFrom === null || windowTo === null || windowTo <= windowFrom) {
    return emptyInvestment("unknown", "Effort has no readable read window, so this period's investment is unknown.");
  }
  const coverage = validateUsageCoverage(evidence, { from: windowFrom, to: windowTo });
  if (!coverage.ok) return emptyInvestment(coverage.status, coverage.detail);
  if (evidence.effort.timed === false) {
    return emptyInvestment("unknown", "Active time is not recorded, so effort coverage is incomplete.");
  }
  const totals = evidence.effort.totals;
  const validCount = (value: unknown): value is number => typeof value === "number" && Number.isFinite(value) && value >= 0;
  if (!validCount(totals.tokens) || !validCount(totals.requests) || !validCount(totals.cost) || !validCount(totals.unpricedTokens)) {
    return emptyInvestment("unknown", "Effort totals are incomplete or invalid, so this period's investment is unknown.");
  }
  if (!validCount(totals.activeSeconds)) {
    return emptyInvestment("unknown", "Active time is missing or invalid, so this period's investment is unknown.");
  }
  const activeSeconds = totals.activeSeconds;
  const tokens = totals.tokens;
  const requests = totals.requests;
  const cost = totals.cost;
  const unpricedTokens = totals.unpricedTokens;
  const lines: string[] = [
    `Agent time · ${formatDurationSeconds(activeSeconds)}`,
    `Tokens · ${formatTokenCount(tokens)}`,
    `API-equivalent cost · ${formatCost(cost)}${unpricedTokens > 0 ? ` · ${unpricedTokens} unpriced tokens excluded from cost` : ""}`,
    `Requests · ${formatTokenCount(requests)}`,
  ];
  const roles: DeliveryInvestmentRole[] = (evidence.effort.roles ?? []).map((role) => ({
    role: role.role,
    activeSeconds: role.activeSeconds ?? null,
    tokens: role.tokens,
    requests: role.requests,
    cost: role.cost,
    unpricedTokens: role.unpricedTokens,
  }));
  return {
    status: "available",
    activeSeconds,
    tokens,
    requests,
    cost,
    unpricedTokens,
    timed: true,
    lines,
    detail: attribution.detail,
    roles,
    asOf: attribution.asOf,
    inProgress: attribution.inProgress,
  };
}

// ---------------------------------------------------------------------------
// Combined view
// ---------------------------------------------------------------------------

export type PortfolioDeliveryView = {
  base: PortfolioDeliveryBase;
  period: ResolvedPortfolioPeriod;
  trend: DeliveryTrend;
  investment: DeliveryInvestment;
  scope: DeliveryScope;
  selectedGoal: DeliveryGoal | null;
  goalFilter: PortfolioDeliveryGoalFilter;
  workstream: string;
};

export function selectPortfolioDelivery(
  input: PortfolioDeliveryInput,
  period: ResolvedPortfolioPeriod,
  view: Partial<PortfolioDeliveryViewState> = {},
): PortfolioDeliveryView {
  const goalFilter = view.goalFilter ?? "all";
  const workstream = view.workstream ?? ALL_WORKSTREAM;
  const base = buildPortfolioDelivery(input);
  const scope = selectDeliveryScope(base, goalFilter, workstream);
  const selectedGoal = resolveSelectedGoal(scope.visibleGoals, view.selectedGoalId ?? null);
  return {
    base,
    period,
    trend: selectDeliveryTrend(input, period),
    investment: selectDeliveryInvestment(input.evidence, period),
    scope: { ...scope, selectedGoal },
    selectedGoal,
    goalFilter,
    workstream,
  };
}

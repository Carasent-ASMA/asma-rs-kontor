import type { ResolvedPortfolioPeriod } from "../shared/portfolio-period";
import { bucketIndexAt } from "../shared/portfolio-period";

/**
 * Effort and effectiveness projection over the live dashboard evidence.
 *
 * The usage ledger is the single denominator for every grouping. Unattributed
 * or unlisted use stays visible as its own row instead of being dropped or
 * treated as zero. Outcomes are counted only from proven linked evidence;
 * missing outcome or account evidence stays unknown.
 */
export type EffortMetric = "tokens" | "agentSeconds";
export type EffortDimensionKey = "role" | "desk" | "goal" | "activity" | "account";

export type EffortAccumulator = {
  tokens: number;
  activeSeconds: number | null;
  requests: number;
  cost: number;
  unpricedTokens: number;
};

export type EffortRoleEvidence = EffortAccumulator & { role: string };
export type EffortAttributionEvidence = EffortAccumulator & { key: string };
export type EffortScopeEvidence = EffortAccumulator & {
  workstream: string | null;
  epic: string | null;
  ticket: string | null;
  activity: string | null;
  role: string;
};
export type EffortSeriesEvidence = EffortAccumulator & { at: string };
export type EffortSourceEvidence = {
  id?: string;
  status?: string;
  stale?: boolean;
  partial?: boolean;
  asOf?: string | null;
  checkedAt?: string | null;
  coverage?: { basis?: string; from?: string | null; to?: string | null; complete?: boolean; truncated?: boolean; gaps?: readonly { from?: string | null; to?: string | null; reason?: string }[] } | null;
  detail?: string | null;
};
export type EffortGoalEvidence = {
  id: string;
  key?: string | null;
  title?: string;
  state?: string | null;
  status?: string | null;
  scope?: { workstream?: string | null; epic?: string | null; projectKey?: string | null } | null;
};
export type EffortDecisionEvidence = {
  id: string;
  source?: string;
  kind?: string;
  title: string;
  state?: string | null;
  sourceTime?: string | null;
  goalId?: string | null;
  goalIds?: readonly string[];
  prRef?: string | null;
};
export type EffortDeliveryItemEvidence = {
  id: string;
  ref?: string | null;
  title?: string | null;
  state?: string | null;
  goalId?: string | null;
  goalIds?: readonly string[];
  issueKeys?: readonly string[];
  merged?: { state?: string; at?: string | null } | null;
  qualified?: { state?: string; at?: string | null } | null;
  released?: { state?: string; at?: string | null } | null;
  deployed?: { state?: string; at?: string | null } | null;
};
export type EffortReviewEvidence = {
  id?: string;
  ref?: string;
  goalId?: string | null;
  goalIds?: readonly string[];
  findings?: { total?: number; open?: number; fixed?: number } | null;
  fixes?: number;
};
export type EffortDeskRowEvidence = {
  ref: string;
  stage?: string;
  ready?: boolean;
  takeover?: boolean;
  reviewExhausted?: boolean;
  correctionExhausted?: boolean;
  changed?: boolean;
  key?: string | null;
  goalId?: string | null;
  goalIds?: readonly string[];
};
export type EffortKeeperPrEvidence = {
  ref: string;
  chatId?: string | null;
  goalId?: string | null;
  goalIds?: readonly string[];
  ownerAsk?: { reason?: string; at?: string | null } | null;
  started?: boolean;
  trouble?: boolean;
  pending?: { kind?: string; at?: string | null; refused?: boolean } | null;
};
export type EffortAccountExportEvidence = {
  available?: boolean;
  asOf?: string | null;
  denominator?: { tokens?: number; from?: string | null; to?: string | null } | null;
  rows?: readonly { key: string; label?: string; tokens: number; activeSeconds?: number | null }[];
  note?: string | null;
};
export type EffortEvidence = {
  readAt?: string | null;
  window?: { from?: string | null; to?: string | null; hours?: number } | null;
  sources?: readonly EffortSourceEvidence[];
  goals?: readonly EffortGoalEvidence[];
  decisions?: readonly EffortDecisionEvidence[];
  delivery?: { items?: readonly EffortDeliveryItemEvidence[]; truncated?: boolean } | null;
  review?: { asOf?: string | null; items?: readonly EffortReviewEvidence[]; truncated?: boolean } | null;
  desk?: { available?: boolean; asOf?: string | null; stale?: boolean; rows?: readonly EffortDeskRowEvidence[] } | null;
  keeper?: { available?: boolean; stateTime?: string | null; prs?: readonly EffortKeeperPrEvidence[] } | null;
  events?: readonly EffortEventEvidence[];
  effort?: {
    available?: boolean;
    timed?: boolean;
    roles?: readonly EffortRoleEvidence[];
    totals?: EffortAccumulator | null;
    attribution?: readonly EffortAttributionEvidence[];
    scopes?: readonly EffortScopeEvidence[];
    scopesTruncated?: boolean;
    series?: readonly EffortSeriesEvidence[];
  } | null;
  accountExport?: EffortAccountExportEvidence | null;
};

export type EffortComparison = {
  available: boolean;
  value: number | null;
  delta: number | null;
  deltaPct: number | null;
  label: string;
};

export type EffortOutcomeCount = {
  /** null means outcome evidence is unavailable or unknown, never zero. */
  merged: number | null;
  deployed: number | null;
  released: number | null;
  qualified: number | null;
  /** Separate event-identity counts; attempts and recoveries never replace merges or deployments. */
  attempts: number | null;
  recoveries: number | null;
  status: "available" | "partial" | "stale" | "unavailable" | "unknown";
  detail: string;
};

export type EffortEventEvidence = {
  id: string;
  source?: string;
  kind?: string;
  type: string;
  at: string;
  subject?: { kind?: string; id?: string } | null;
  goalId?: string | null;
  goalIds?: readonly string[];
  title?: string;
  detail?: string | null;
};

export type EffortOutcomeItem = {
  id: string;
  ref: string;
  title: string | null;
  mergedAt: string | null;
  deployedAt: string | null;
  linkedGoalIds: string[];
};

export type EffortDrilldown = {
  summary: string;
  goals: Array<{ id: string; key: string | null; title: string; state: string | null; outcomes: number }>;
  decisions: Array<{ id: string; title: string; state: string; source: string; kind: string; at: string | null }>;
  outcomes: EffortOutcomeItem[];
  deskRows: Array<{ ref: string; key: string | null; stage: string; ready: boolean; takeover: boolean; reviewExhausted: boolean; correctionExhausted: boolean; changed: boolean }>;
  keeper: Array<{ ref: string; ownerAsked: boolean; started: boolean; trouble: boolean; pending: boolean; refused: boolean }>;
  review: Array<{ ref: string; fixes: number; findings: number; open: number }>;
  note: string | null;
};

export type EffortRow = {
  key: string;
  label: string;
  detail: string | null;
  tokens: number;
  activeSeconds: number | null;
  requests: number;
  cost: number;
  unpricedTokens: number;
  tokenSharePct: number | null;
  activeSharePct: number | null;
  previousTokens: number | null;
  previousActiveSeconds: number | null;
  tokenDelta: number | null;
  tokenDeltaPct: number | null;
  activeDeltaSeconds: number | null;
  activeDeltaPct: number | null;
  unknownAttribution: boolean;
  linkedGoalIds: string[];
  outcomeCount: EffortOutcomeCount;
  outcomeItems: EffortOutcomeItem[];
  drilldown: EffortDrilldown;
};

export type EffortDimension = {
  key: EffortDimensionKey;
  label: string;
  rows: EffortRow[];
  tokensReconcileDelta: number;
  activeReconcileDelta: number | null;
  derivedFromRoles?: boolean;
  note: string | null;
};

export type EffortView = {
  status: "loading" | "ready" | "unavailable" | "unknown";
  detail: string | null;
  timed: boolean;
  source: {
    id: "usage";
    status: string;
    stale: boolean;
    partial: boolean;
    asOf: string | null;
    gaps: readonly string[];
    detail: string | null;
  };
  window: { from: string | null; to: string | null } | null;
  readAt: string | null;
  totals: EffortAccumulator | null;
  previousTotals: EffortAccumulator | null;
  tokenComparison: EffortComparison;
  activeComparison: EffortComparison;
  attributionUnknownTokens: number;
  attributionUnknownSharePct: number | null;
  dimensions: Record<EffortDimensionKey, EffortDimension>;
  series: {
    available: boolean;
    points: Array<{ at: string; label: string; tokens: number; activeSeconds: number | null; requests: number }>;
    maxTokens: number;
    maxActiveSeconds: number;
  };
  outcomes: {
    available: boolean;
    status: "available" | "partial" | "stale" | "unavailable" | "unknown";
    merged: number | null;
    deployed: number | null;
    attempts: number | null;
    recoveries: number | null;
    linked: EffortOutcomeItem[];
    unlinked: EffortOutcomeItem[];
    detail: string;
  };
  accountNote: string;
  accountExport: {
    available: boolean;
    asOf: string | null;
    denominatorTokens: number | null;
    rows: Array<{ key: string; label: string; tokens: number; activeSeconds: number | null }>;
    note: string | null;
  };
};

const ZERO: EffortAccumulator = { tokens: 0, activeSeconds: 0, requests: 0, cost: 0, unpricedTokens: 0 };

function finiteNonNegative(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value) && value >= 0;
}

function emptyAccumulator(timed: boolean): EffortAccumulator {
  return { tokens: 0, activeSeconds: timed ? 0 : null, requests: 0, cost: 0, unpricedTokens: 0 };
}

function addAccumulator(target: EffortAccumulator, value: Partial<EffortAccumulator>) {
  if (finiteNonNegative(value.tokens)) target.tokens += value.tokens;
  if (finiteNonNegative(value.requests)) target.requests += value.requests;
  if (finiteNonNegative(value.cost)) target.cost += value.cost;
  if (finiteNonNegative(value.unpricedTokens)) target.unpricedTokens += value.unpricedTokens;
  if (target.activeSeconds !== null && finiteNonNegative(value.activeSeconds)) target.activeSeconds += value.activeSeconds;
}

function safeAccumulator(input: Partial<EffortAccumulator> | null | undefined, timed: boolean): EffortAccumulator | null {
  if (!input) return null;
  if (!finiteNonNegative(input.tokens) || !finiteNonNegative(input.requests) || !finiteNonNegative(input.cost) || !finiteNonNegative(input.unpricedTokens)) return null;
  if (timed) {
    if (!finiteNonNegative(input.activeSeconds)) return null;
    return { tokens: input.tokens, activeSeconds: input.activeSeconds, requests: input.requests, cost: input.cost, unpricedTokens: input.unpricedTokens };
  }
  return { tokens: input.tokens, activeSeconds: null, requests: input.requests, cost: input.cost, unpricedTokens: input.unpricedTokens };
}

function validAccumulator(input: EffortAccumulator): boolean {
  return finiteNonNegative(input.tokens) && finiteNonNegative(input.requests) && finiteNonNegative(input.cost)
    && finiteNonNegative(input.unpricedTokens) && (input.activeSeconds === null || finiteNonNegative(input.activeSeconds));
}

export function effortSharePct(value: number, total: number | null): number | null {
  if (!finiteNonNegative(value) || total === null || !finiteNonNegative(total) || total <= 0) return null;
  return Math.round((value / total) * 1000) / 10;
}

export function formatEffortShare(pct: number | null): string {
  if (pct === null || !Number.isFinite(pct)) return "Share unknown";
  return `${Number.isInteger(pct) ? pct : pct.toFixed(1)}%`;
}

function compareValue(current: number | null, previous: number | null, unit: "count" | "percent"): EffortComparison {
  if (current === null) return { available: false, value: null, delta: null, deltaPct: null, label: "Current value unavailable" };
  if (previous === null) return { available: false, value: current, delta: null, deltaPct: null, label: "Previous period unavailable" };
  const delta = current - previous;
  if (previous === 0) {
    if (current === 0) return { available: true, value: current, delta: 0, deltaPct: 0, label: "No change from an empty previous period" };
    return { available: true, value: current, delta, deltaPct: null, label: "No previous-period baseline; growth rate not calculated" };
  }
  const deltaPct = Math.round((delta / previous) * 1000) / 10;
  return {
    available: true, value: current, delta, deltaPct,
    label: `${delta >= 0 ? "+" : ""}${unit === "percent" ? `${deltaPct}%` : `${delta}`} vs previous period`,
  };
}

export function formatEffortDelta(comparison: EffortComparison): string {
  if (comparison.delta === null) return comparison.label;
  if (comparison.delta === 0) return "0% vs previous period";
  if (comparison.deltaPct === null) return "New vs empty previous period";
  return `${comparison.deltaPct >= 0 ? "+" : ""}${comparison.deltaPct}% vs previous period`;
}

export function formatEffortActive(seconds: number | null): string {
  if (seconds === null || !Number.isFinite(seconds) || seconds < 0) return "Agent time unknown";
  const rounded = Math.round(seconds);
  if (rounded < 60) return `${rounded}s agent time`;
  const minutes = Math.floor(rounded / 60);
  if (minutes < 60) return `${minutes}m agent time`;
  const hours = Math.floor(minutes / 60);
  const remainder = minutes % 60;
  return remainder ? `${hours}h ${remainder}m agent time` : `${hours}h agent time`;
}

function goalKeyForScope(scope: EffortScopeEvidence): string | null {
  const ticket = scope.ticket?.trim().toUpperCase();
  if (ticket) return ticket;
  const epic = scope.epic?.trim().toUpperCase();
  return epic || null;
}

function goalIdsForScope(scope: EffortScopeEvidence, goalIdsByKey: ReadonlyMap<string, string[]>): string[] {
  const ids = new Set<string>();
  for (const key of [scope.ticket, scope.epic]) {
    const normalized = key?.trim().toUpperCase();
    if (!normalized) continue;
    for (const id of goalIdsByKey.get(normalized) ?? []) ids.add(id);
  }
  return [...ids];
}

function rowOutcomeStatus(source: EffortSourceEvidence | undefined): { status: EffortOutcomeCount["status"]; available: boolean; detail: string } {
  if (!source) return { status: "unavailable", available: false, detail: "Git delivery source is missing, so linked outcomes are unknown." };
  if (source.stale === true || source.status === "stale") return { status: "stale", available: true, detail: "Git delivery evidence is stale; outcome counts may be incomplete." };
  if (source.status === "absent" || source.status === "unavailable" || source.status === "invalid") {
    return { status: "unavailable", available: false, detail: `Git delivery source is ${source.status ?? "unavailable"}, so linked outcomes are unknown.` };
  }
  if (source.partial === true || source.status === "partial") return { status: "partial", available: true, detail: "Git delivery evidence is partial; linked outcomes are a lower bound." };
  return { status: "available", available: true, detail: "Linked proven delivery milestones." };
}

function buildOutcomeItems(evidence: EffortEvidence | null | undefined): { items: EffortOutcomeItem[]; status: ReturnType<typeof rowOutcomeStatus>; source: EffortSourceEvidence | undefined } {
  const source = evidence?.sources?.find((entry) => entry.id === "git");
  const status = rowOutcomeStatus(source);
  if (!evidence?.delivery?.items || !status.available) return { items: [], status, source };
  const grouped = new Map<string, EffortDeliveryItemEvidence[]>();
  for (const item of evidence.delivery.items) {
    const id = item.id || item.ref || "";
    if (!id) continue;
    const list = grouped.get(id) ?? [];
    list.push(item);
    grouped.set(id, list);
  }
  const items: EffortOutcomeItem[] = [];
  for (const [id, entries] of grouped) {
    if (new Set(entries.map((entry) => JSON.stringify(entry))).size > 1) continue;
    const item = entries[0]!;
    const mergedProven = item.merged?.state === "merged";
    const deployedProven = item.deployed?.state === "proven";
    const releasedProven = item.released?.state === "proven";
    const qualifiedProven = item.qualified?.state === "proven";
    if (!mergedProven && !deployedProven && !releasedProven && !qualifiedProven) continue;
    items.push({
      id, ref: item.ref ?? id, title: item.title ?? null,
      mergedAt: mergedProven ? item.merged?.at ?? null : null,
      deployedAt: deployedProven ? item.deployed?.at ?? null : null,
      linkedGoalIds: [...new Set([...(item.goalIds ?? []), ...(item.goalId ? [item.goalId] : [])])].sort(),
    });
  }
  items.sort((left, right) => left.ref.localeCompare(right.ref) || left.id.localeCompare(right.id));
  return { items, status, source };
}

function makeOutcomes(evidence: EffortEvidence | null | undefined, goalIds: ReadonlySet<string>): { count: EffortOutcomeCount; items: EffortOutcomeItem[]; built: ReturnType<typeof buildOutcomeItems> } {
  const built = buildOutcomeItems(evidence);
  const status = built.status;
  if (!status.available) {
    return { built, items: [], count: { merged: null, deployed: null, released: null, qualified: null, attempts: null, recoveries: null, status: status.status, detail: status.detail } };
  }
  if (goalIds.size === 0) {
    return {
      built, items: [],
      count: { merged: null, deployed: null, released: null, qualified: null, attempts: null, recoveries: null, status: "unknown", detail: "No linked goal evidence for this row; outcomes stay unknown." },
    };
  }
  // Skip duplicate delivery entries whose payloads disagree so a conflict never counts as an outcome.
  const unique = new Map<string, EffortDeliveryItemEvidence>();
  const conflictGoalIds = new Set<string>();
  const grouped = new Map<string, EffortDeliveryItemEvidence[]>();
  for (const item of evidence?.delivery?.items ?? []) {
    const id = item.id || item.ref || "";
    if (!id) continue;
    const list = grouped.get(id) ?? [];
    list.push(item);
    grouped.set(id, list);
  }
  for (const [id, entries] of grouped) {
    if (new Set(entries.map((entry) => JSON.stringify(entry))).size > 1) {
      for (const entry of entries) for (const linked of [...(entry.goalIds ?? []), ...(entry.goalId ? [entry.goalId] : [])]) conflictGoalIds.add(linked);
      continue;
    }
    unique.set(id, entries[0]!);
  }
  if ([...conflictGoalIds].some((id) => goalIds.has(id))) {
    return {
      built, items: [],
      count: { merged: null, deployed: null, released: null, qualified: null, attempts: null, recoveries: null, status: "unknown", detail: "Conflicting duplicate delivery evidence for a linked item; outcomes stay unknown." },
    };
  }
  const linkedItems = [...unique.values()].filter((item) => {
    const linkedGoals = new Set([...(item.goalIds ?? []), ...(item.goalId ? [item.goalId] : [])]);
    return [...linkedGoals].some((id) => goalIds.has(id));
  });
  const countOf = (kind: "merged" | "qualified" | "released" | "deployed") => new Set(linkedItems.filter((item) =>
    kind === "merged" ? item.merged?.state === "merged" : item[kind]?.state === "proven",
  ).map((item) => item.id || item.ref || "")).size;
  const linked = built.items.filter((item) => item.linkedGoalIds.some((id) => goalIds.has(id)));
  const eventCounts = countEffortEvents(evidence?.events ?? [], goalIds);
  return {
    built,
    items: linked,
    count: {
      merged: countOf("merged"), deployed: countOf("deployed"), released: countOf("released"), qualified: countOf("qualified"),
      attempts: eventCounts.attempts, recoveries: eventCounts.recoveries,
      status: status.status, detail: status.detail,
    },
  };
}

function countEffortEvents(events: readonly EffortEventEvidence[], goalIds?: ReadonlySet<string>): { attempts: number | null; recoveries: number | null } {
  if (!events.length) return { attempts: null, recoveries: null };
  if (goalIds && goalIds.size === 0) return { attempts: null, recoveries: null };
  const byId = new Map<string, string>();
  const conflict = new Set<string>();
  for (const event of events) {
    if (!event.id) continue;
    const signature = JSON.stringify(event);
    const existing = byId.get(event.id);
    if (existing !== undefined && existing !== signature) { conflict.add(event.id); continue; }
    byId.set(event.id, signature);
  }
  const chosen = events.filter((event) => event.id && !conflict.has(event.id) && byId.get(event.id) === JSON.stringify(event));
  const unique = [...new Map(chosen.map((event) => [event.id, event])).values()];
  const relevant = goalIds ? unique.filter((event) => {
    const ids = [...(event.goalIds ?? []), ...(event.goalId ? [event.goalId] : [])];
    return ids.some((id) => goalIds.has(id));
  }) : unique;
  const isAttempt = (event: EffortEventEvidence) => /attempt/i.test(event.type) || /\battempt\b/i.test(event.title ?? "");
  const isRecovery = (event: EffortEventEvidence) => /recover/i.test(event.type) || /\brecover/i.test(event.title ?? "");
  const attempts = goalIds ? relevant.filter(isAttempt).length : unique.filter(isAttempt).length;
  const recoveries = goalIds ? relevant.filter(isRecovery).length : unique.filter(isRecovery).length;
  return { attempts, recoveries };
}

function buildDrilldown(input: {
  summary: string;
  goalIds: ReadonlySet<string>;
  evidence: EffortEvidence | null | undefined;
  outcomes: readonly EffortOutcomeItem[];
  note?: string | null;
}): EffortDrilldown {
  const { evidence } = input;
  const goalMap = new Map((evidence?.goals ?? []).map((goal) => [goal.id, goal]));
  const goals = [...input.goalIds].map((id) => {
    const goal = goalMap.get(id);
    const itemCount = input.outcomes.filter((item) => item.linkedGoalIds.includes(id)).length;
    return {
      id, key: goal?.key ?? null, title: goal?.title ?? id,
      state: goal?.state ?? goal?.status ?? null, outcomes: itemCount,
    };
  }).sort((left, right) => (left.key ?? left.id).localeCompare(right.key ?? right.id));
  const decisions = (evidence?.decisions ?? [])
    .filter((decision) => {
      if (input.goalIds.size === 0) return false;
      const ids = new Set([...(decision.goalIds ?? []), ...(decision.goalId ? [decision.goalId] : [])]);
      return [...ids].some((id) => input.goalIds.has(id));
    })
    .map((decision) => ({ id: decision.id, title: decision.title, state: String(decision.state ?? "unknown"), source: decision.source ?? "unknown", kind: decision.kind ?? "unknown", at: decision.sourceTime ?? null }))
    .sort((left, right) => (right.at ?? "").localeCompare(left.at ?? "") || left.id.localeCompare(right.id));
  const goalMatches = (entity: { goalId?: string | null; goalIds?: readonly string[]; key?: string | null }) => {
    const ids = [...(entity.goalIds ?? []), ...(entity.goalId ? [entity.goalId] : [])];
    if (ids.some((id) => input.goalIds.has(id))) return true;
    if (entity.key) {
      const key = entity.key.toUpperCase();
      return goals.some((goal) => goal.key?.toUpperCase() === key || goal.id.toUpperCase() === key);
    }
    return false;
  };
  const deskRows = (evidence?.desk?.rows ?? []).filter(goalMatches).map((row) => ({
    ref: row.ref, key: row.key ?? null, stage: row.stage ?? "unknown", ready: row.ready === true,
    takeover: row.takeover === true, reviewExhausted: row.reviewExhausted === true,
    correctionExhausted: row.correctionExhausted === true, changed: row.changed === true,
  }));
  const keeper = (evidence?.keeper?.prs ?? []).filter(goalMatches).map((pr) => ({
    ref: pr.ref, ownerAsked: !!pr.ownerAsk, started: pr.started === true, trouble: pr.trouble === true,
    pending: !!pr.pending, refused: pr.pending?.refused === true,
  }));
  const review = (evidence?.review?.items ?? []).filter((item) => goalMatches({ goalId: item.goalId, goalIds: item.goalIds })).map((item) => ({
    ref: item.ref ?? item.id ?? "PR", fixes: item.fixes ?? 0,
    findings: item.findings?.total ?? 0, open: item.findings?.open ?? 0,
  }));
  return { summary: input.summary, goals, decisions, outcomes: [...input.outcomes], deskRows, keeper, review, note: input.note ?? null };
}

function rowsToDimension(key: EffortDimensionKey, label: string, rawRows: Array<{
  key: string; label: string; detail?: string | null; tokens: number; activeSeconds: number | null;
  requests: number; cost: number; unpricedTokens: number; previousTokens?: number | null; previousActiveSeconds?: number | null;
  unknownAttribution?: boolean; goalIds?: ReadonlySet<string>; drilldown: EffortDrilldown;
}>, totals: EffortAccumulator, previousTotals: EffortAccumulator | null, evidence: EffortEvidence | null | undefined, extra?: { derivedFromRoles?: boolean; note?: string | null }): EffortDimension {
  const rows: EffortRow[] = rawRows.map((entry) => {
    const goalIds = entry.goalIds ?? new Set<string>();
    const outcomes = makeOutcomes(evidence, goalIds);
    const previousTokens = previousTotals ? entry.previousTokens ?? 0 : null;
    const previousActiveSeconds = previousTotals && entry.previousActiveSeconds !== undefined ? entry.previousActiveSeconds : null;
    const tokenComparison = compareValue(entry.tokens, previousTokens, "percent");
    const activeComparison = entry.activeSeconds !== null && previousActiveSeconds !== null
      ? compareValue(entry.activeSeconds, previousActiveSeconds, "percent") : null;
    return {
      key: entry.key, label: entry.label, detail: entry.detail ?? null,
      tokens: entry.tokens, activeSeconds: entry.activeSeconds, requests: entry.requests, cost: entry.cost, unpricedTokens: entry.unpricedTokens,
      tokenSharePct: effortSharePct(entry.tokens, totals.tokens),
      activeSharePct: entry.activeSeconds !== null ? effortSharePct(entry.activeSeconds, totals.activeSeconds) : null,
      previousTokens, previousActiveSeconds,
      tokenDelta: tokenComparison.delta, tokenDeltaPct: tokenComparison.deltaPct,
      activeDeltaSeconds: activeComparison?.delta ?? null, activeDeltaPct: activeComparison?.deltaPct ?? null,
      unknownAttribution: entry.unknownAttribution === true || entry.key === "unattributed" || entry.key === "unknown",
      linkedGoalIds: [...goalIds].sort(),
      outcomeCount: outcomes.count, outcomeItems: outcomes.items,
      drilldown: {
        ...entry.drilldown,
        outcomes: outcomes.items,
      },
    };
  }).sort((left, right) => right.tokens - left.tokens || right.requests - left.requests || left.label.localeCompare(right.label));
  return {
    key, label, rows,
    tokensReconcileDelta: totals.tokens - rows.reduce((sum, row) => sum + row.tokens, 0),
    activeReconcileDelta: totals.activeSeconds === null ? null : totals.activeSeconds - rows.reduce((sum, row) => sum + (row.activeSeconds ?? 0), 0),
    ...(extra?.derivedFromRoles === undefined ? {} : { derivedFromRoles: extra.derivedFromRoles }),
    note: extra?.note ?? null,
  };
}

function roleGoalIds(roleLabel: string, scopes: readonly EffortScopeEvidence[], goalIdsByKey: ReadonlyMap<string, string[]>): { goalIds: Set<string>; scoped: boolean } {
  const goalIds = new Set<string>();
  let scoped = false;
  for (const scope of scopes) {
    if (scope.role !== roleLabel) continue;
    const linked = goalIdsForScope(scope, goalIdsByKey);
    if (!goalKeyForScope(scope)) continue;
    scoped = true;
    for (const id of linked) goalIds.add(id);
  }
  return { goalIds, scoped };
}

function buildRoleDimension(evidence: EffortEvidence, previous: EffortEvidence | null, totals: EffortAccumulator, previousTotals: EffortAccumulator | null, goalIdsByKey: ReadonlyMap<string, string[]>): EffortDimension {
  const effort = evidence.effort!;
  const previousRoles = new Map((previous?.effort?.roles ?? []).map((role) => [role.role, role]));
  const scopes = effort.scopes ?? [];
  const rows = (effort.roles ?? []).map((role) => {
    const prev = previousRoles.get(role.role);
    const link = roleGoalIds(role.role, scopes, goalIdsByKey);
    const goalIds = link.goalIds;
    return {
      key: role.role, label: role.role,
      detail: role.unpricedTokens > 0 ? `${role.unpricedTokens} tokens without a price` : null,
      tokens: role.tokens, activeSeconds: role.activeSeconds, requests: role.requests, cost: role.cost, unpricedTokens: role.unpricedTokens,
      previousTokens: prev ? prev.tokens : null, previousActiveSeconds: prev ? prev.activeSeconds : null,
      unknownAttribution: /^(no role|unknown|unattributed|other|none)$/i.test(role.role),
      goalIds,
      drilldown: buildDrilldown({
        summary: `${role.role} · ${role.tokens} tokens${role.activeSeconds !== null ? ` · ${formatEffortActive(role.activeSeconds)}` : ""}`,
        goalIds, evidence, outcomes: [], note: link.scoped ? null : "No goal-labelled usage was recorded for this role; outcome attribution is unknown.",
      }),
    };
  });
  const sum = rows.reduce((value, row) => value + row.tokens, 0);
  if (rows.length === 0 && totals.tokens > 0) {
    rows.push({
      key: "unknown", label: "Unknown role", detail: "The ledger has no role breakdown for these tokens.", tokens: totals.tokens,
      activeSeconds: totals.activeSeconds, requests: totals.requests, cost: totals.cost, unpricedTokens: totals.unpricedTokens,
      previousTokens: previousTotals ? previousTotals.tokens : null, previousActiveSeconds: previousTotals ? previousTotals.activeSeconds : null,
      unknownAttribution: true, goalIds: new Set<string>(),
      drilldown: buildDrilldown({ summary: "Unknown role attribution", goalIds: new Set<string>(), evidence, outcomes: [], note: "Role attribution is unknown." }),
    });
  } else if (sum < totals.tokens) {
    const remainder = totals.tokens - sum;
    const prevSum = [...previousRoles.values()].reduce((value, role) => value + role.tokens, 0);
    rows.push({
      key: "unlisted", label: "Unlisted roles", detail: "Tokens not present in the bounded role list; kept in the denominator.",
      tokens: remainder, activeSeconds: totals.activeSeconds === null ? null : Math.max(0, totals.activeSeconds - rows.reduce((value, row) => value + (row.activeSeconds ?? 0), 0)),
      requests: 0, cost: 0, unpricedTokens: 0,
      previousTokens: previousTotals ? Math.max(0, previousTotals.tokens - prevSum) : null,
      previousActiveSeconds: null, unknownAttribution: true, goalIds: new Set<string>(),
      drilldown: buildDrilldown({ summary: "Unlisted role usage", goalIds: new Set<string>(), evidence, outcomes: [], note: "The bounded role list omitted this remainder; totals still reconcile." }),
    });
  }
  return rowsToDimension("role", "Role", rows, totals, previousTotals, evidence);
}

const DESK_LABELS: Record<string, string> = { keeper: "Keeper", pr_desk: "PR Desk", unattributed: "Unattributed", other: "Other" };
const DESK_KEYS = ["keeper", "pr_desk", "unattributed", "other"] as const;

function deriveAttributionFromRoles(roles: readonly EffortRoleEvidence[]): EffortAttributionEvidence[] {
  const result = new Map<string, EffortAccumulator>(DESK_KEYS.map((key) => [key, emptyAccumulator(false)]));
  for (const role of roles) {
    const lower = role.role.trim().toLowerCase();
    const key = lower.includes("keeper") ? "keeper"
      : lower.includes("pr desk") || lower.includes("pr-desk") || lower.includes("pr_desk") || lower === "pr reviewer" || lower === "rev" || lower === "review" || lower.includes("review") ? "pr_desk"
        : ["no role", "other", "unknown", "unattributed", "none", ""].includes(lower) ? "unattributed" : "other";
    const target = result.get(key)!;
    addAccumulator(target, { ...role, activeSeconds: role.activeSeconds });
  }
  return [...result.entries()].map(([key, value]) => ({ key, ...value }));
}

function deskDrilldown(key: string, evidence: EffortEvidence, goalIds: ReadonlySet<string>): EffortDrilldown {
  const note = key === "keeper" ? "Keeper records are shown only when recorded; they are not inferred from tokens."
    : key === "pr_desk" ? "PR Desk records are shown only when recorded; they are not inferred from tokens."
      : key === "unattributed" ? "These tokens have no recorded role or work attribution; they stay in the same denominator."
        : null;
  return buildDrilldown({
    summary: `${DESK_LABELS[key] ?? key} effort`, goalIds, evidence, outcomes: [], note,
  });
}

function buildDeskDimension(evidence: EffortEvidence, previous: EffortEvidence | null, totals: EffortAccumulator, previousTotals: EffortAccumulator | null, goalIdsByKey: ReadonlyMap<string, string[]>, scopes: readonly EffortScopeEvidence[]): EffortDimension {
  const effort = evidence.effort!;
  const derived = !effort.attribution || effort.attribution.length === 0;
  const attribution = derived ? deriveAttributionFromRoles(effort.roles ?? []) : effort.attribution!;
  const previousAttribution = previous?.effort?.attribution;
  const byKey = new Map(attribution.map((entry) => [entry.key, entry]));
  const previousByKey = new Map((previousAttribution ?? []).map((entry) => [entry.key, entry]));
  // Keeper and PR Desk stay visible when recorded even if this period has no tokens for them.
  const recordedDesk = evidence.desk?.available === true || (evidence.desk?.rows?.length ?? 0) > 0;
  const recordedKeeper = evidence.keeper?.available === true || (evidence.keeper?.prs?.length ?? 0) > 0;
  const keys: string[] = [...DESK_KEYS];
  const rows = keys.map((key) => {
    const entry = byKey.get(key) ?? { key, tokens: 0, activeSeconds: totals.activeSeconds === null ? null : 0, requests: 0, cost: 0, unpricedTokens: 0 };
    const prev = previousByKey.get(key);
    const goalIds = new Set<string>();
    for (const scope of scopes) {
      const scopeKey = scopeRoleDeskKey(scope.role, scope);
      if (scopeKey !== key) continue;
      if (!goalKeyForScope(scope)) continue;
      for (const id of goalIdsForScope(scope, goalIdsByKey)) goalIds.add(id);
    }
    return {
      key, label: DESK_LABELS[key]!, detail: key === "keeper" && !recordedKeeper ? "Keeper not recorded on this host" : key === "pr_desk" && !recordedDesk ? "PR Desk not recorded on this host" : null,
      tokens: entry.tokens, activeSeconds: entry.activeSeconds, requests: entry.requests, cost: entry.cost, unpricedTokens: entry.unpricedTokens,
      previousTokens: prev ? prev.tokens : derived ? null : 0,
      previousActiveSeconds: prev ? prev.activeSeconds : derived ? null : 0,
      unknownAttribution: key === "unattributed", goalIds,
      drilldown: deskDrilldown(key, evidence, goalIds),
    };
  });
  const sum = rows.reduce((value, row) => value + row.tokens, 0);
  if (sum < totals.tokens) {
    rows.push({
      key: "unknown", label: "Unknown attribution", detail: "Tokens missing from the attribution breakdown; kept in the denominator.",
      tokens: totals.tokens - sum, activeSeconds: totals.activeSeconds === null ? null : Math.max(0, totals.activeSeconds - rows.reduce((value, row) => value + (row.activeSeconds ?? 0), 0)),
      requests: 0, cost: 0, unpricedTokens: 0, previousTokens: null, previousActiveSeconds: null,
      unknownAttribution: true, goalIds: new Set<string>(),
      drilldown: buildDrilldown({ summary: "Unknown attribution", goalIds: new Set<string>(), evidence, outcomes: [], note: "Attribution is incomplete; the remainder stays visible." }),
    });
  }
  return rowsToDimension("desk", "Desk", rows, totals, previousTotals, evidence, {
    derivedFromRoles: derived,
    note: derived ? "Desk attribution was derived from role labels because detailed attribution was not recorded." : null,
  });
}

function scopeRoleDeskKey(roleLabel: string, scope: EffortScopeEvidence): string {
  const lower = roleLabel.trim().toLowerCase();
  if (lower.includes("keeper")) return "keeper";
  if (lower === "pr desk" || lower.includes("pr desk") || lower.includes("pr-desk") || lower.includes("pr_desk") || lower === "pr reviewer" || lower === "rev" || lower === "review" || lower.includes("reviewer") || lower.includes("pr review")) return "pr_desk";
  const hasWork = Boolean(scope.workstream || scope.epic || scope.ticket);
  if (!hasWork || ["no role", "other", "unknown", "unattributed", "none", ""].includes(lower)) return "unattributed";
  return "other";
}

function scopeAccumulatorList(scopes: readonly EffortScopeEvidence[], group: (scope: EffortScopeEvidence) => string, timed: boolean): Map<string, EffortAccumulator & { goalKey: string | null; sample?: EffortScopeEvidence }> {
  const map = new Map<string, EffortAccumulator & { goalKey: string | null; sample?: EffortScopeEvidence }>();
  for (const scope of scopes) {
    const key = group(scope);
    let acc = map.get(key);
    if (!acc) { acc = { ...emptyAccumulator(timed), goalKey: goalKeyForScope(scope), sample: scope }; map.set(key, acc); }
    addAccumulator(acc, scope);
  }
  return map;
}

function scopeGroupLabel(kind: "goal" | "activity", key: string): string {
  if (kind === "goal") return key === "__unattributed__" ? "No goal attributed" : key;
  if (key === "__unattributed__") return "Activity unknown";
  const names: Record<string, string> = {
    work: "Work", chat: "Chat", review: "Review", desk: "PR Desk", keeper: "Keeper", direct: "Direct chat",
    planning: "Planning", delivery: "Delivery", maintenance: "Maintenance", research: "Research",
  };
  return names[key.toLowerCase()] ?? key;
}

function buildScopedDimension(kind: "goal" | "activity" | "account", evidence: EffortEvidence, previous: EffortEvidence | null, totals: EffortAccumulator, previousTotals: EffortAccumulator | null, goalIdsByKey: ReadonlyMap<string, string[]>, scopes: readonly EffortScopeEvidence[], accountExport?: EffortAccountExportEvidence | null): EffortDimension {
  if (kind === "account") {
    const rows: Array<{
      key: string; label: string; detail?: string | null; tokens: number; activeSeconds: number | null;
      requests: number; cost: number; unpricedTokens: number; previousTokens?: number | null; previousActiveSeconds?: number | null;
      unknownAttribution?: boolean; goalIds?: ReadonlySet<string>; drilldown: EffortDrilldown;
    }> = [];
    if (totals.tokens > 0 || totals.requests > 0 || (totals.activeSeconds ?? 0) > 0) {
      rows.push({
        key: "unlinked", label: "Unlinked ledger total",
        detail: "Account attribution is unknown: no shared request key joins the ledger to an account export.",
        tokens: totals.tokens, activeSeconds: totals.activeSeconds, requests: totals.requests, cost: totals.cost, unpricedTokens: totals.unpricedTokens,
        previousTokens: previousTotals ? previousTotals.tokens : null,
        previousActiveSeconds: previousTotals ? previousTotals.activeSeconds : null,
        unknownAttribution: true, goalIds: new Set<string>(),
        drilldown: buildDrilldown({
          summary: "Unlinked ledger total", goalIds: new Set<string>(), evidence, outcomes: [],
          note: "No independently verified account identity links ledger facts to an account; the total stays unallocated.",
        }),
      });
    }
    const exportNote = accountExport?.available
      ? `Account export (separate denominator${accountExport.asOf ? `, as of ${accountExport.asOf}` : ""}${accountExport.denominator?.tokens !== undefined ? `, ${accountExport.denominator.tokens} tokens` : ""}): kept separate and never added to ledger totals.`
      : "Account export is not linked to ledger facts; no ledger tokens are allocated to an account.";
    return rowsToDimension("account", "Account", rows, totals, previousTotals, evidence, {
      note: exportNote,
    });
  }
  const timed = totals.activeSeconds !== null;
  const previousTimed = previous?.effort?.timed === true && previous?.effort?.totals?.activeSeconds !== null;
  const groupOf = (scope: EffortScopeEvidence) => kind === "goal"
    ? goalKeyForScope(scope) ?? "__unattributed__"
    : (scope.activity?.trim() || "__unattributed__");
  const grouped = scopeAccumulatorList(scopes, groupOf, timed);
  const previousGrouped = scopeAccumulatorList(previous?.effort?.scopes ?? [], groupOf, previousTimed);
  const groupGoalIds = new Map<string, Set<string>>();
  for (const scope of scopes) {
    const group = groupOf(scope);
    if (group === "__unattributed__") continue;
    const ids = goalIdsForScope(scope, goalIdsByKey);
    if (!ids.length) continue;
    const set = groupGoalIds.get(group) ?? new Set<string>();
    for (const id of ids) set.add(id);
    groupGoalIds.set(group, set);
  }
  const goalById = new Map((evidence.goals ?? []).map((goal) => [goal.id, goal]));
  const rows = [...grouped.entries()].map(([key, acc]) => {
    const goalIds = new Set<string>(key !== "__unattributed__" ? [...(groupGoalIds.get(key) ?? [])] : []);
    const firstGoal = kind === "goal" ? [...goalIds].map((id) => goalById.get(id)).find(Boolean) : undefined;
    const prev = previousGrouped.get(key);
    const baseLabel = scopeGroupLabel(kind, key);
    const label = kind === "goal" && key !== "__unattributed__" && firstGoal?.key === key ? `${key} · ${firstGoal.title ?? ""}`.trim() : baseLabel;
    const note = key === "__unattributed__"
      ? (kind === "goal" ? "No ticket or epic was recorded on these ledger rows." : "No activity label was recorded on these ledger rows.")
      : null;
    return {
      key, label: label || baseLabel, detail: key === "__unattributed__" ? (kind === "goal" ? "Usage without a ticket or epic link; kept in the denominator." : "Usage without an activity label; kept in the denominator.") : null,
      tokens: acc.tokens, activeSeconds: acc.activeSeconds, requests: acc.requests, cost: acc.cost, unpricedTokens: acc.unpricedTokens,
      previousTokens: prev ? prev.tokens : null, previousActiveSeconds: prev ? prev.activeSeconds : null,
      unknownAttribution: key === "__unattributed__", goalIds,
      drilldown: buildDrilldown({
        summary: kind === "goal" ? (key === "__unattributed__" ? "Usage without goal attribution" : `Goal ${key}`) : `${label} effort`,
        goalIds, evidence, outcomes: [], note,
      }),
    };
  });
  const sum = rows.reduce((value, row) => value + row.tokens, 0);
  if (scopes.length === 0 && totals.tokens > 0) {
    rows.push({
      key: "unknown", label: kind === "goal" ? "Attribution unknown" : "Activity unknown", detail: "No scoped usage rows were recorded for these tokens.",
      tokens: totals.tokens, activeSeconds: totals.activeSeconds, requests: totals.requests, cost: totals.cost, unpricedTokens: totals.unpricedTokens,
      previousTokens: previousTotals ? previousTotals.tokens : null, previousActiveSeconds: previousTotals ? previousTotals.activeSeconds : null,
      unknownAttribution: true, goalIds: new Set<string>(),
      drilldown: buildDrilldown({ summary: kind === "goal" ? "Goal attribution unknown" : "Activity attribution unknown", goalIds: new Set<string>(), evidence, outcomes: [], note: "Usage was recorded without scoped rows." }),
    });
  } else if (effortTruncated(evidence) || sum < totals.tokens) {
    const remainder = Math.max(0, totals.tokens - sum);
    if (remainder > 0 || effortTruncated(evidence)) {
      rows.push({
        key: "unlisted", label: "Unlisted / unknown scope", detail: "Usage not present in the bounded scope breakdown; kept in the denominator.",
        tokens: remainder, activeSeconds: totals.activeSeconds === null ? null : Math.max(0, totals.activeSeconds - rows.reduce((value, row) => value + (row.activeSeconds ?? 0), 0)),
        requests: 0, cost: 0, unpricedTokens: 0, previousTokens: null, previousActiveSeconds: null,
        unknownAttribution: true, goalIds: new Set<string>(),
        drilldown: buildDrilldown({ summary: "Unlisted scope usage", goalIds: new Set<string>(), evidence, outcomes: [], note: "The bounded scope list was truncated; the remainder stays in the denominator." }),
      });
    }
  }
  const title = kind === "goal" ? "Goal" : "Activity";
  return rowsToDimension(kind, title, rows, totals, previousTotals, evidence);
}

function effortTruncated(evidence: EffortEvidence): boolean {
  return evidence.effort?.scopesTruncated === true;
}



function goalIdsByKeyFor(goals: readonly EffortGoalEvidence[] | undefined): Map<string, string[]> {
  const map = new Map<string, string[]>();
  const add = (key: string | null | undefined, id: string) => {
    if (!key) return;
    const normalized = key.trim().toUpperCase();
    if (!normalized) return;
    const list = map.get(normalized) ?? [];
    if (!list.includes(id)) list.push(id);
    map.set(normalized, list);
  };
  for (const goal of goals ?? []) {
    add(goal.id, goal.id);
    add(goal.key, goal.id);
  }
  return map;
}

function buildSeries(evidence: EffortEvidence | null | undefined, timed: boolean): EffortView["series"] {
  const points = (evidence?.effort?.series ?? []).map((entry) => ({
    at: entry.at,
    label: entry.at.slice(11, 16) + "Z",
    tokens: finiteNonNegative(entry.tokens) ? entry.tokens : 0,
    activeSeconds: timed && finiteNonNegative(entry.activeSeconds) ? entry.activeSeconds : null,
    requests: finiteNonNegative(entry.requests) ? entry.requests : 0,
  }));
  return {
    available: points.length > 0,
    points,
    maxTokens: points.reduce((max, point) => Math.max(max, point.tokens), 0),
    maxActiveSeconds: points.reduce((max, point) => Math.max(max, point.activeSeconds ?? 0), 0),
  };
}

/**
 * Project one read (and optionally the adjacent previous-period read) into the
 * Effort & effectiveness view. Callers pass `evidence === undefined` while the
 * first read is pending, `null` when the read failed, and the parsed read once
 * available. Missing evidence is never coerced to zero.
 */
export function buildEffortView(input: {
  evidence?: EffortEvidence | null;
  previous?: EffortEvidence | null;
  period?: ResolvedPortfolioPeriod | null;
  loading?: boolean;
  error?: string | null;
}): EffortView {
  const { evidence, previous } = input;
  const source = evidence?.sources?.find((entry) => entry.id === "usage");
  const baseSource = {
    id: "usage" as const,
    status: source?.status ?? "absent",
    stale: source?.stale === true || source?.status === "stale",
    partial: source?.partial === true || source?.status === "partial",
    asOf: source?.asOf ?? null,
    gaps: (source?.coverage?.gaps ?? []).map((gap) => gap.reason ?? "Coverage gap"),
    detail: source?.detail ?? null,
  };
  const window = evidence?.window ? { from: evidence.window.from ?? null, to: evidence.window.to ?? null } : null;
  const readAt = evidence?.readAt ?? null;
  const loading = input.loading === true || (evidence === undefined && input.loading !== false);
  const evidenceError = input.error ?? null;
  const unavailableReason = !evidence
    ? loading ? "Reading usage and delivery evidence…" : evidenceError ?? (input.evidence === null ? "Usage evidence could not be read." : "Usage evidence has not been read.")
    : source && source.status && ["absent", "unavailable", "invalid"].includes(source.status)
      ? source.detail ?? `Usage source is ${source.status}.`
      : null;
  const effort = evidence?.effort;
  const effortUsable = !!evidence && !unavailableReason && effort?.available === true;
  const rawTimed = effort?.timed === true;
  const totals = effortUsable ? safeAccumulator(effort?.totals, rawTimed) : null;
  const timed = rawTimed && totals?.activeSeconds !== null && totals !== null;
  const effectiveTotals = totals && !timed ? { ...totals, activeSeconds: null } : totals;

  if (loading || unavailableReason || !effortUsable || !effectiveTotals) {
    const status: EffortView["status"] = loading ? "loading" : unavailableReason ? "unavailable" : "unknown";
    const detail = loading ? null : unavailableReason ?? "Usage totals are missing or invalid; effort is unknown.";
    const empty = (key: EffortDimensionKey, label: string): EffortDimension => ({
      key, label, rows: [], tokensReconcileDelta: 0, activeReconcileDelta: null, note: null,
    });
    return {
      status, detail, timed: false, source: baseSource, window, readAt,
      totals: null, previousTotals: null,
      tokenComparison: { available: false, value: null, delta: null, deltaPct: null, label: detail ?? "Current value unavailable" },
      activeComparison: { available: false, value: null, delta: null, deltaPct: null, label: "Agent time unavailable" },
      attributionUnknownTokens: 0, attributionUnknownSharePct: null,
      dimensions: {
        role: empty("role", "Role"), desk: empty("desk", "Desk"), goal: empty("goal", "Goal"),
        activity: empty("activity", "Activity"), account: empty("account", "Account"),
      },
      series: { available: false, points: [], maxTokens: 0, maxActiveSeconds: 0 },
      outcomes: { available: false, status: "unavailable", merged: null, deployed: null, attempts: null, recoveries: null, linked: [], unlinked: [], detail: detail ?? "Outcome evidence is unavailable." },
      accountNote: "Account attribution is unknown: no shared request key joins the ledger to an account export.",
      accountExport: { available: false, asOf: null, denominatorTokens: null, rows: [], note: null },
    };
  }

  const previousSource = previous?.sources?.find((entry) => entry.id === "usage");
  const previousEffort = previous?.effort;
  const previousWindowFrom = previous?.window?.from ? Date.parse(previous.window.from) : NaN;
  const previousWindowTo = previous?.window?.to ? Date.parse(previous.window.to) : NaN;
  let previousCoverageOk = false;
  if (Number.isFinite(previousWindowFrom) && Number.isFinite(previousWindowTo) && previousWindowTo > previousWindowFrom && previousSource?.coverage) {
    const coverage = previousSource.coverage;
    const covFrom = coverage.from ? Date.parse(coverage.from) : NaN;
    const covTo = coverage.to ? Date.parse(coverage.to) : NaN;
    const previousReadAt = previous?.readAt ? Date.parse(previous.readAt) : NaN;
    const effectiveWindowTo = Number.isFinite(previousReadAt) ? Math.min(previousWindowTo, previousReadAt) : previousWindowTo;
    if (effectiveWindowTo > previousWindowFrom && coverage.basis === "history" && Number.isFinite(covFrom) && Number.isFinite(covTo) && coverage.truncated !== true
      && covFrom <= previousWindowFrom + 1000 && covTo >= effectiveWindowTo - 1000) {
      previousCoverageOk = !(coverage.gaps ?? []).some((gap) => {
        const gapFrom = gap.from ? Date.parse(gap.from) : NaN;
        const gapTo = gap.to ? Date.parse(gap.to) : NaN;
        return Number.isFinite(gapFrom) && Number.isFinite(gapTo) && gapTo > previousWindowFrom && gapFrom < effectiveWindowTo;
      });
    }
  }
  const previousUsable = !!previous && previousSource?.status !== "absent" && previousSource?.status !== "unavailable"
    && previousSource?.status !== "invalid" && previousEffort?.available === true && previousCoverageOk;
  const previousTimed = previousUsable && previousEffort?.timed === true;
  const previousTotals = previousUsable ? safeAccumulator(previousEffort?.totals, previousTimed) : null;
  const effectivePrevious = previousTotals && !previousTimed ? { ...previousTotals, activeSeconds: null } : previousTotals;

  const currentEvidence: EffortEvidence = {
    ...evidence!,
    effort: { ...effort, totals: effectiveTotals, timed },
  };
  const goalIdsByKey = goalIdsByKeyFor(currentEvidence.goals);
  const scopes = effort?.scopes ?? [];
  const tokenComparison = compareValue(effectiveTotals.tokens, effectivePrevious ? effectivePrevious.tokens : null, "percent");
  const activeComparison = timed
    ? compareValue(effectiveTotals.activeSeconds, effectivePrevious && effectivePrevious.activeSeconds !== null ? effectivePrevious.activeSeconds : null, "percent")
    : { available: false, value: null, delta: null, deltaPct: null, label: "Agent time unknown: the ledger has no recorded active seconds." };

  const dimensions: Record<EffortDimensionKey, EffortDimension> = {
    role: buildRoleDimension(currentEvidence, previousUsable ? previous! : null, effectiveTotals, effectivePrevious, goalIdsByKey),
    desk: buildDeskDimension(currentEvidence, previousUsable ? previous! : null, effectiveTotals, effectivePrevious, goalIdsByKey, scopes),
    goal: buildScopedDimension("goal", currentEvidence, previousUsable ? previous! : null, effectiveTotals, effectivePrevious, goalIdsByKey, scopes),
    activity: buildScopedDimension("activity", currentEvidence, previousUsable ? previous! : null, effectiveTotals, effectivePrevious, goalIdsByKey, scopes),
    account: buildScopedDimension("account", currentEvidence, previousUsable ? previous! : null, effectiveTotals, effectivePrevious, goalIdsByKey, scopes, currentEvidence.accountExport),
  };

  // Unknown attribution is the missing-role/unknown bucket (plus any remainder kept in the denominator).
  const deskRows = dimensions.desk.rows.filter((row) => row.key === "unattributed" || row.key === "unknown");
  const unknownTokens = deskRows.reduce((sum, row) => sum + row.tokens, 0);
  const built = buildOutcomeItems(currentEvidence);
  const status = built.status.available ? built.status.status : "unavailable";
  const conflictIds = new Set<string>();
  {
    const grouped = new Map<string, string[]>();
    for (const item of currentEvidence.delivery?.items ?? []) {
      const id = item.id || item.ref || "";
      if (!id) continue;
      const list = grouped.get(id) ?? [];
      list.push(JSON.stringify(item));
      grouped.set(id, list);
    }
    for (const [id, signatures] of grouped) if (new Set(signatures).size > 1) conflictIds.add(id);
  }
  const proven = (kind: "merged" | "qualified" | "released" | "deployed") => {
    if (!built.status.available) return null;
    const ids = new Set<string>();
    for (const item of currentEvidence.delivery?.items ?? []) {
      const id = item.id || item.ref || "";
      if (!id || conflictIds.has(id)) continue;
      if (kind === "merged" ? item.merged?.state === "merged" : item[kind]?.state === "proven") ids.add(id);
    }
    return ids.size;
  };
  const linked = built.items.filter((item) => item.linkedGoalIds.length > 0);
  const unlinked = built.items.filter((item) => item.linkedGoalIds.length === 0);
  const allEventCounts = countEffortEvents(currentEvidence.events ?? []);
  const accountExportRaw = currentEvidence.accountExport;
  const accountExport = {
    available: accountExportRaw?.available === true,
    asOf: accountExportRaw?.asOf ?? null,
    denominatorTokens: typeof accountExportRaw?.denominator?.tokens === "number" && Number.isFinite(accountExportRaw.denominator.tokens) ? accountExportRaw.denominator.tokens : null,
    rows: (accountExportRaw?.rows ?? []).map((row) => ({
      key: row.key, label: row.label ?? row.key, tokens: finiteNonNegative(row.tokens) ? row.tokens : 0,
      activeSeconds: finiteNonNegative(row.activeSeconds) ? row.activeSeconds : null,
    })),
    note: accountExportRaw?.note ?? null,
  };

  return {
    status: "ready",
    detail: baseSource.detail ?? (timed ? null : "Agent time is unknown because the ledger has no recorded active seconds."),
    timed,
    source: baseSource,
    window,
    readAt,
    totals: effectiveTotals,
    previousTotals: effectivePrevious,
    tokenComparison,
    activeComparison,
    attributionUnknownTokens: unknownTokens,
    attributionUnknownSharePct: effortSharePct(unknownTokens, effectiveTotals.tokens),
    dimensions,
    series: buildSeries(currentEvidence, timed),
    outcomes: {
      available: built.status.available,
      status: built.status.available ? built.status.status : "unavailable",
      merged: proven("merged"), deployed: proven("deployed"),
      attempts: built.status.available ? allEventCounts.attempts : null,
      recoveries: built.status.available ? allEventCounts.recoveries : null,
      linked, unlinked,
      detail: built.status.detail,
    },
    accountNote: "Account attribution is unknown: no shared request key joins the ledger to an account export. Account tokens are not quota.",
    accountExport,
  };
}

/** Rows whose period movement can be inspected; empty baseline growth is never shown as infinite. */
export function effortGrowthRows(dimension: EffortDimension, metric: EffortMetric): EffortRow[] {
  return dimension.rows.filter((row) => {
    const previous = metric === "tokens" ? row.previousTokens : row.previousActiveSeconds;
    const current = metric === "tokens" ? row.tokens : row.activeSeconds;
    return previous !== null && current !== null && previous > 0 && current > previous;
  }).sort((left, right) => {
    const a = metric === "tokens" ? (left.tokens / (left.previousTokens ?? 1)) : ((left.activeSeconds ?? 0) / (left.previousActiveSeconds ?? 1));
    const b = metric === "tokens" ? (right.tokens / (right.previousTokens ?? 1)) : ((right.activeSeconds ?? 0) / (right.previousActiveSeconds ?? 1));
    return b - a;
  });
}

import { describe, expect, it } from "vitest";
import type { CanonicalGraph, JiraHistory, SourceRead } from "../shared/read-sources";
import { resolvePortfolioPeriod } from "../shared/portfolio-period";
import {
  ALL_WORKSTREAM,
  UNASSIGNED_WORKSTREAM,
  buildPortfolioDelivery,
  filterDeliveryGoals,
  formatCost,
  formatDurationSeconds,
  formatTokenCount,
  resolveSelectedGoal,
  selectDeliveryInvestment,
  selectDeliveryScope,
  selectDeliveryTrend,
  selectPortfolioDelivery,
  type PortfolioDeliveryEvidence,
  type PortfolioDeliveryInput,
  type PortfolioDeliveryViewState,
} from "../client/portfolio-delivery-model";
import { sessionEntry } from "./session-fixtures";

const OSLO = "Europe/Oslo";
const NOW = Date.parse("2026-12-29T11:00:00Z"); // 12:00 Oslo, 29 Dec 2026
const hash = (char: string) => char.repeat(64);
const source = (id: string, title: string, kind: SourceRead["source"]["kind"], epic: string | null, workstream: string | null = null) => ({
  id, title, kind, path: `/configured/${id}.json`, epic, workstream, projectId: "prj_test", revisionKind: "working copy" as const,
});
const deliveryRecordsRead = (id: string, epic: string, records: NonNullable<NonNullable<SourceRead["records"]>["delivery"]>, workstream: string | null = null): SourceRead => ({
  source: source(id, id, "delivery", epic, workstream), status: "ready", revision: hash("1"), readAt: "2026-12-29T10:00:00Z", modifiedAt: "2026-12-29T09:00:00Z",
  content: null, graph: null, records: { teams: [], decisions: [], delivery: records }, diagnostics: [],
});
const decisionsRead = (id: string, epic: string, decisions: NonNullable<NonNullable<SourceRead["records"]>["decisions"]>): SourceRead => ({
  source: source(id, id, "decisions", epic), status: "ready", revision: hash("2"), readAt: "2026-12-29T10:00:00Z", modifiedAt: "2026-12-29T09:00:00Z",
  content: null, graph: null, records: { teams: [], decisions, delivery: [] }, diagnostics: [],
});
function planRead(id: string, title: string, epic: string, workstream: string, nodes: CanonicalGraph["nodes"], graphAvailable = true): SourceRead {
  const graph: CanonicalGraph = {
    schema_version: 1, source: `/plans/${id}.md`, source_sha256: hash("3"), graph_sha256: hash("4"),
    epic: { jira: epic, kontor_id: null }, nodes,
    edges: nodes.flatMap((node) => node.depends_on.map((from) => ({ from, to: node.id }))),
    waves: [{ wave: 0, tasks: nodes.map((node) => node.id) }], external_fences: [],
  };
  return {
    source: source(id, title, "plan", epic, workstream), status: graphAvailable ? "ready" : "partial",
    revision: hash("3"), readAt: "2026-12-29T10:00:00Z", modifiedAt: "2026-12-29T09:00:00Z", content: `# ${title}`,
    graph: graphAvailable ? graph : null, records: null, diagnostics: [],
  };
}
function jiraRead(epics: JiraHistory["epics"]): SourceRead {
  const history: JiraHistory = {
    schema: "consumption/data@2", generated: "2026-12-29T10:00:00Z",
    provenance: { path: "/jira/history.json", sha256: hash("5"), capturedEpics: epics.length },
    selection: epics.map((epic) => epic.key), epics,
  };
  return {
    source: source("jira", "Jira capture", "jira", null), status: "ready", revision: hash("5"), readAt: "2026-12-29T10:00:00Z",
    modifiedAt: "2026-12-29T09:30:00Z", content: null, graph: null, records: null, diagnostics: [], jiraHistory: history,
  };
}
const node = (id: string, title: string, jira: string | null, depends: string[] = []): CanonicalGraph["nodes"][number] => ({
  id, title, phase: "Phase 1", jira, kontor_id: null, depends_on: depends, wave: 0,
});
const labels = { alpha: "Alpha", beta: "Beta" };
const readBase = (): Record<string, SourceRead> => ({
  "plan-a": planRead("plan-a", "Alpha release", "ASMA-100", "alpha", [
    node("n1", "Draft", "ASMA-101"),
    node("n2", "Build", "ASMA-102", ["n1"]),
    node("n3", "Ship", "ASMA-103", ["n2"]),
  ]),
  "plan-b": planRead("plan-b", "Beta release", "ASMA-200", "beta", [
    node("b1", "Draft", "ASMA-201"),
    node("b2", "Build", "ASMA-202", ["b1"]),
  ]),
  "plan-c": planRead("plan-c", "Gamma release", "ASMA-300", "alpha", [
    node("g1", "Ship", "ASMA-301", ["missing-node"]),
  ]),
  jira: jiraRead([
    { key: "ASMA-100", status: "In Progress", cat: "indeterminate", children: [
      { key: "ASMA-101", status: "Done", cat: "done" },
      { key: "ASMA-102", status: "In Progress", cat: "indeterminate" },
      { key: "ASMA-103", status: "To Do", cat: "new" },
      { key: "ASMA-104", status: "Won't Do", cat: "done" },
    ] },
    { key: "ASMA-200", status: "In Progress", cat: "indeterminate", children: [
      { key: "ASMA-201", status: "Done", cat: "done" },
      { key: "ASMA-202", status: "Done", cat: "done" },
    ] },
    { key: "ASMA-300", status: "In Progress", cat: "indeterminate", children: [
      { key: "ASMA-301", status: "To Do", cat: "new" },
    ] },
  ]),
  "delivery-alpha": deliveryRecordsRead("delivery-alpha", "ASMA-100", [
    { id: "pr-alpha", title: "Alpha pull request", kind: "pull request", state: "merged", recordedAt: "2026-12-20T10:00:00Z" },
    { id: "check-alpha", title: "Publication check", kind: "check", state: "Captured COMPLETED: SUCCESS", recordedAt: "2026-12-20T09:00:00Z" },
    { id: "release-alpha", title: "Release record", kind: "release", state: "Captured release", recordedAt: "2026-12-21T10:00:00Z" },
  ]),
  decisions: decisionsRead("decisions", "ASMA-200", [
    { id: "dec-open", title: "Choose beta rollout", state: "open", owner: "TPM" },
    { id: "dec-closed", title: "Earlier decision", state: "closed" },
  ]),
});
const entries = () => [
  sessionEntry("s1", { labels: { epic: "ASMA-100" }, status: "running" }),
  sessionEntry("s2", { labels: { epic: "ASMA-100" }, status: "idle" }),
  sessionEntry("s3", { labels: { epic: "ASMA-200" }, status: "idle" }),
];
const directory = { labelsComplete: true, inventoryComplete: true } as never;
const baseInput = (overrides: Partial<PortfolioDeliveryInput> = {}): PortfolioDeliveryInput => ({
  entries: entries(), reads: readBase(), directory, workstreamLabels: labels, now: NOW, timeZone: OSLO, ...overrides,
});
const period30 = () => resolvePortfolioPeriod({ kind: "preset", preset: "30d" }, NOW, { timeZone: OSLO });
const stage = (state: "proven" | "unknown" = "unknown", at: string | null = null) => ({ state, at }) as const;
const item = (id: string, overrides: Partial<NonNullable<NonNullable<PortfolioDeliveryEvidence["delivery"]>["items"]>[number]> = {}) => ({
  id, ref: `repo#${id}`, title: id, state: "merged",
  merged: { state: "unknown" as const, at: null }, qualified: stage(), released: stage(), deployed: stage(),
  ...overrides,
});
function decisionSourceStates(readAt: string = new Date(NOW).toISOString()) {
  return [
    { id: "issues", status: "ready", stale: false, partial: false, asOf: readAt, checkedAt: readAt,
      coverage: { basis: "snapshot", from: readAt, to: readAt, complete: false, truncated: false, gaps: [] }, detail: null },
    { id: "desk", status: "absent", stale: false, partial: false, asOf: null, checkedAt: readAt,
      coverage: { basis: "none", from: null, to: null, complete: false, truncated: false, gaps: [] }, detail: null },
    { id: "keeper", status: "absent", stale: false, partial: false, asOf: null, checkedAt: readAt,
      coverage: { basis: "none", from: null, to: null, complete: false, truncated: false, gaps: [] }, detail: null },
  ];
}
function cover(period: ReturnType<typeof period30>, extra: Partial<PortfolioDeliveryEvidence> = {}): PortfolioDeliveryEvidence {
  const from = new Date(period.previous.from).toISOString();
  const to = new Date(NOW).toISOString();
  const hours = Math.ceil((Date.parse(to) - Date.parse(from)) / 3600_000);
  return {
    schema: "kontor/live-dashboard@1", hostId: "srv_test", readAt: new Date(NOW).toISOString(),
    window: { from, to, hours },
    sources: [
      { id: "git", status: "ready", stale: false, partial: false, asOf: new Date(NOW).toISOString(), checkedAt: new Date(NOW).toISOString(),
        coverage: { basis: "history", from: "2025-01-01T00:00:00Z", to: new Date(NOW).toISOString(), complete: true, truncated: false, gaps: [] }, detail: null },
      ...decisionSourceStates(),
    ],
    delivery: { items: [], truncated: false, records: [] },
    effort: { available: true, timed: true, roles: [{ role: "SWE", activeSeconds: 4500, tokens: 1_240_000, requests: 52, cost: 12.5, unpricedTokens: 0 }],
      totals: { activeSeconds: 4500, tokens: 1_240_000, requests: 52, cost: 12.5, unpricedTokens: 0 } },
    ...extra,
  };
}
function effortCover(period: ReturnType<typeof period30>, extra: Partial<PortfolioDeliveryEvidence> = {}): PortfolioDeliveryEvidence {
  const from = new Date(period.from).toISOString();
  const to = new Date(Math.min(period.to, NOW)).toISOString();
  const hours = Math.ceil((Date.parse(to) - Date.parse(from)) / 3600_000);
  const evidence = cover(period, extra);
  return { ...evidence, window: { from, to, hours } };
}

describe("portfolio delivery goals from existing epic, plan and delivery inputs", () => {
  it("builds goals, workstream scope, denominators and dependency risk from real reads", () => {
    const base = buildPortfolioDelivery(baseInput());
    expect(base.goals.map((goal) => goal.id)).toEqual(["ASMA-100", "ASMA-200", "ASMA-300"]);
    expect(base.workstreams).toEqual([{ key: "alpha", label: "Alpha" }, { key: "beta", label: "Beta" }]);
    expect(base.totalGoals).toBe(3);

    const alpha = base.goals.find((goal) => goal.id === "ASMA-100")!;
    expect(alpha.workstreamKey).toBe("alpha");
    expect(alpha.workstreamLabel).toBe("Alpha");
    expect(alpha.workstreamConflict).toBe(false);
    expect(alpha.progress).toMatchObject({ total: 3, done: 1, excluded: 1, known: true });
    expect(alpha.progress.detail).toBe("1 of 3 captured tasks done · 1 Won’t Do excluded");
    expect(alpha.dependencies.state).toBe("blocked");
    expect(alpha.dependencies.total).toBe(2);
    expect(alpha.dependencies.blocked).toEqual([
      { taskId: "n3", taskTitle: "Ship", dependsOnId: "n2", dependsOnTitle: "Build", status: "open", jira: "ASMA-102" },
    ]);
    expect(alpha.stages.map((entry) => [entry.key, entry.state])).toEqual([
      ["plan", "done"], ["build", "current"], ["qualify", "unknown"], ["merge", "done"], ["deploy", "unknown"],
    ]);
    expect(alpha.milestonesDone).toBe(2);
    expect(alpha.milestonesTotal).toBe(5);
    expect(alpha.evidenceProven).toBe(1);
    expect(alpha.evidenceTotal).toBe(4);
    expect(alpha.delivered).toBe(false);
    expect(alpha.milestoneCategory).toBe("merged");
    expect(alpha.openDecisions).toBe(0);
    expect(alpha.decisionsKnown).toBe(false);
    expect([alpha.sessionCount, alpha.runningSessions]).toEqual([2, 1]);
    expect(alpha.records.map((record) => record.id).sort()).toEqual(["check-alpha", "pr-alpha", "release-alpha"]);

    const beta = base.goals.find((goal) => goal.id === "ASMA-200")!;
    expect(beta.progress).toMatchObject({ total: 2, done: 2, excluded: 0, known: true });
    expect(beta.stages.map((entry) => entry.state)).toEqual(["done", "done", "unknown", "unknown", "unknown"]);
    expect(beta.dependencies.state).toBe("none");
    expect(beta.openDecisions).toBe(1);
    expect(beta.decisionsKnown).toBe(true);
    expect(beta.decisions[0]).toMatchObject({ title: "Choose beta rollout", owner: "TPM", state: "open" });
    expect(base.needsDecision).toEqual([{ goalId: "ASMA-200", title: "Beta release", owner: "TPM", deadlineAt: null, decisions: 1 }]);

    const gamma = base.goals.find((goal) => goal.id === "ASMA-300")!;
    expect(gamma.progress).toMatchObject({ total: 1, done: 0, known: true });
    expect(gamma.dependencies).toMatchObject({ state: "unknown", total: 1, unknown: 1 });
    expect(gamma.stages.find((entry) => entry.key === "build")!.state).toBe("pending");
  });

  it("never promotes a merged pull request, passed check or release record to qualified, released or deployed", () => {
    const goal = buildPortfolioDelivery(baseInput()).goals.find((entry) => entry.id === "ASMA-100")!;
    const steps = Object.fromEntries(goal.evidenceSteps.map((step) => [step.key, step]));
    expect(steps.merged).toMatchObject({ state: "proven", at: "2026-12-20T10:00:00Z" });
    expect(steps.qualified!.state).toBe("unknown");
    expect(steps.released!.state).toBe("unknown");
    expect(steps.deployed!.state).toBe("unknown");
    expect(goal.delivered).toBe(false);
  });

  it("keeps conflicting workstream signals out of every named workstream filter", () => {
    const reads = readBase();
    reads.jira = jiraRead([
      { key: "ASMA-100", status: "In Progress", cat: "indeterminate", ws: "beta", children: [{ key: "ASMA-101", status: "Done", cat: "done" }] },
    ]);
    reads["plan-a"] = { ...reads["plan-a"]!, source: { ...reads["plan-a"]!.source, epic: "ASMA-100", workstream: "alpha" } };
    const base = buildPortfolioDelivery(baseInput({ reads }));
    const conflict = base.goals.find((goal) => goal.id === "ASMA-100")!;
    expect(conflict.workstreamConflict).toBe(true);
    expect(conflict.workstreamKey).toBeNull();
    expect(conflict.workstreamLabel).toBe("Workstream conflict");
    expect(filterDeliveryGoals(base.goals, "all", "alpha").map((goal) => goal.id)).not.toContain("ASMA-100");
    expect(filterDeliveryGoals(base.goals, "all", "beta").map((goal) => goal.id)).not.toContain("ASMA-100");
    expect(filterDeliveryGoals(base.goals, "all", UNASSIGNED_WORKSTREAM).map((goal) => goal.id)).toContain("ASMA-100");
    expect(filterDeliveryGoals(base.goals, "all", ALL_WORKSTREAM).map((goal) => goal.id)).toContain("ASMA-100");
    expect(conflict.workstreamSignals).toEqual(["alpha", "beta"]);
  });

  it("marks conflicting Jira captures and unavailable plan graphs as unknown instead of guessing", () => {
    const reads = readBase();
    const history = reads.jira!.jiraHistory!;
    reads.jira = { ...reads.jira!, jiraHistory: { ...history, epics: [...history.epics, {
      key: "ASMA-100", status: "Done", cat: "done", children: [{ key: "ASMA-101", status: "To Do", cat: "new" }],
    }] } };
    reads["plan-b"] = planRead("plan-b", "Beta release", "ASMA-200", "beta", [node("b1", "Draft", "ASMA-201"), node("b2", "Build", "ASMA-202", ["b1"])], false);
    const base = buildPortfolioDelivery(baseInput({ reads }));
    const alpha = base.goals.find((goal) => goal.id === "ASMA-100")!;
    expect(alpha.progress.known).toBe(false);
    expect(alpha.progress.detail).toContain("Jira captures disagree");
    const beta = base.goals.find((goal) => goal.id === "ASMA-200")!;
    expect(beta.dependencies.state).toBe("unknown");
    expect(beta.dependencies.detail).toContain("Plan graph unavailable");
    expect(beta.stages.find((entry) => entry.key === "build")!.state).toBe("unknown");
  });

  it("marks session counts unknown when the shared catalog carries no labels", () => {
    const base = buildPortfolioDelivery(baseInput({ directory: { labelsComplete: false, inventoryComplete: true } as never, entries: [] }));
    expect(base.goals.every((goal) => goal.sessionCount === null && goal.runningSessions === null)).toBe(true);
  });

  it("links delivery items and decisions by stable goal identity, preferring an explicit goal over a conflicting issue key", () => {
    const period = period30();
    const evidence = cover(period, {
      goals: [
        { id: "goal-alpha", kind: "issue", key: "ASMA-100", title: "Alpha live", status: "In Progress", state: "active", scope: { projectKey: "prj_test", workstream: "alpha", epic: "ASMA-100" }, sourceTime: null, revision: null, parentGoalId: null },
        { id: "goal-beta", kind: "issue", key: "ASMA-200", title: "Beta live", status: "In Progress", state: "active", scope: { projectKey: "prj_test", workstream: "beta", epic: "ASMA-200" }, sourceTime: null, revision: null, parentGoalId: null },
      ],
      delivery: { items: [
        item("a-item", { issueKeys: ["ASMA-100"], merged: { state: "merged", at: "2026-12-20T10:00:00Z" }, qualified: stage("proven", "2026-12-20T11:00:00Z"), released: stage("proven", "2026-12-21T10:00:00Z") }),
        item("b-item", { goalIds: ["goal-beta"], issueKeys: ["ASMA-100"], merged: { state: "merged", at: "2026-12-22T10:00:00Z" } }),
        item("deployed", { issueKeys: ["ASMA-300"], merged: { state: "merged", at: "2026-12-20T10:00:00Z" }, qualified: stage("proven", "2026-12-20T11:00:00Z"), released: stage("proven", "2026-12-21T10:00:00Z"), deployed: stage("proven", "2026-12-28T12:00:00Z") }),
      ], truncated: false, records: [] },
      decisions: [
        { id: "live-dec", source: "issues", kind: "recorded", title: "Choose beta rollout", detail: null, state: "open", owner: "TPM", sourceTime: null, sourceRevision: null,
          deadlineAt: "2026-12-30T08:00:00Z", confidence: "confirmed", goalId: "goal-beta", goalIds: ["goal-beta"], chatId: null, chatIds: [], issueKeys: ["ASMA-200"], prRef: null },
        { id: "closed-dec", source: "issues", kind: "recorded", title: "Earlier decision", detail: null, state: "closed", owner: null, sourceTime: null, sourceRevision: null,
          deadlineAt: null, confidence: "confirmed", goalId: "goal-beta", goalIds: ["goal-beta"], chatId: null, chatIds: [], issueKeys: [], prRef: null },
      ],
    });
    const base = buildPortfolioDelivery(baseInput({ evidence }));
    const alpha = base.goals.find((goal) => goal.id === "ASMA-100")!;
    const beta = base.goals.find((goal) => goal.id === "ASMA-200")!;
    const gamma = base.goals.find((goal) => goal.id === "ASMA-300")!;
    expect(alpha.title).toBe("Alpha live");
    expect(alpha.evidenceSteps.map((step) => [step.key, step.state])).toEqual([
      ["merged", "proven"], ["qualified", "proven"], ["released", "proven"], ["deployed", "unknown"],
    ]);
    expect(alpha.delivered).toBe(false);
    expect(alpha.milestoneCategory).toBe("released");
    // The conflicting item belongs only to the explicitly named beta goal.
    expect(beta.evidenceSteps.find((step) => step.key === "merged")!.state).toBe("proven");
    expect(alpha.evidenceSteps.find((step) => step.key === "merged")!.detail).not.toContain("repo#b-item");
    expect(beta.openDecisions).toBe(1);
    expect(beta.decisionsKnown).toBe(true);
    expect(alpha.decisionsKnown).toBe(true);
    expect(beta.decisions[0]).toMatchObject({ id: "live-dec", deadlineAt: "2026-12-30T08:00:00Z" });
    expect(base.needsDecision[0]).toMatchObject({ goalId: "ASMA-200", deadlineAt: "2026-12-30T08:00:00Z" });
    expect(gamma.delivered).toBe(true);
    expect(gamma.milestoneCategory).toBe("deployed");
    expect(gamma.stages.map((entry) => [entry.key, entry.state])).toEqual([
      ["plan", "done"], ["build", "pending"], ["qualify", "done"], ["merge", "done"], ["deploy", "done"],
    ]);
    expect(gamma.milestonesDone).toBe(4);
    expect(gamma.evidenceSteps.map((step) => step.state)).toEqual(["proven", "proven", "proven", "proven"]);
  });
});

describe("portfolio delivery trend, comparison, coverage and investment", () => {
  const period = period30();
  const baseEvidence = () => cover(period, {
    delivery: { items: [
      item("from-boundary", { deployed: stage("proven", "2026-11-29T23:00:00Z") }),
      item("observed-last", { deployed: stage("proven", new Date(NOW - 1).toISOString()) }),
      item("at-end", { deployed: stage("proven", "2026-12-29T23:00:00Z") }),
      item("prev-from", { deployed: stage("proven", "2026-10-30T23:00:00Z") }),
      item("prev-last", { deployed: stage("proven", "2026-11-29T22:59:59.999Z") }),
      item("mid", { deployed: stage("proven", "2026-12-10T12:00:00Z") }),
      item("no-time", { deployed: stage("proven", null) }),
      item("merged-only", { merged: { state: "merged", at: "2026-12-10T10:00:00Z" } }),
      item("dup-a", { deployed: stage("proven", "2026-12-11T12:00:00Z") }),
      item("dup-a", { deployed: stage("proven", "2026-12-11T12:00:00Z") }),
      item("conflict", { deployed: stage("proven", "2026-12-12T12:00:00Z") }),
      item("conflict", { deployed: stage("proven", "2026-12-13T12:00:00Z") }),
    ], truncated: false, records: [] },
  });

  it("counts only proven deployments inside the half-open window and deduplicates conflicts conservatively", () => {
    const trend = selectDeliveryTrend(baseInput({ evidence: baseEvidence() }), period);
    expect(trend.status).toBe("complete");
    expect(trend.current).toEqual({ state: "complete", count: 4 });
    expect(trend.previous).toEqual({ state: "complete", count: 2 });
    expect(trend.provenWithoutTime).toBe(1);
    expect(trend.conflicts).toBe(1);
    expect(trend.delta).toBe(2);
    expect(trend.deltaPercent).toBe(100);
    expect(trend.comparisonLabel).toBe("4 vs 2 previously");
    expect(trend.currentBuckets).toHaveLength(10);
    expect(trend.previousBuckets).toHaveLength(10);
    expect(trend.currentBuckets!.reduce((sum, value) => sum + value, 0)).toBe(4);
    expect(trend.previousBuckets!.reduce((sum, value) => sum + value, 0)).toBe(2);
    // The deployment at `from` is current; one after the observation time is not fabricated into the current period.
    expect(trend.currentBuckets![0]).toBe(1);
    expect(trend.currentBuckets![9]).toBe(1);
    expect(trend.currentBuckets![3]).toBe(2);
    expect(trend.asOf).toBe(NOW);
    expect(trend.inProgress).toBe(true);
    expect(trend.coveredWindow.to).toBe(NOW);
  });

  it("keeps the half-open boundary exact for a completed custom period", () => {
    const custom = resolvePortfolioPeriod({ kind: "custom", from: "2026-12-01", to: "2026-12-10" }, NOW, { timeZone: OSLO });
    const evidence = cover(period, {
      window: {
        from: new Date(custom.previous.from).toISOString(),
        to: new Date(NOW).toISOString(),
        hours: Math.ceil((NOW - custom.previous.from) / 3600_000),
      },
      delivery: { items: [
        item("at-from", { deployed: stage("proven", new Date(custom.from).toISOString()) }),
        item("before-to", { deployed: stage("proven", new Date(custom.to - 1).toISOString()) }),
        item("at-to", { deployed: stage("proven", new Date(custom.to).toISOString()) }),
        item("previous-from", { deployed: stage("proven", new Date(custom.previous.from).toISOString()) }),
        item("previous-to", { deployed: stage("proven", new Date(custom.previous.to).toISOString()) }),
      ], truncated: false, records: [] },
    });
    const trend = selectDeliveryTrend(baseInput({ evidence }), custom);
    expect(trend.status).toBe("complete");
    expect(trend.current).toEqual({ state: "complete", count: 3 });
    expect(trend.previous).toEqual({ state: "complete", count: 1 });
  });

  it("never equates a merged pull request with a verified deployment", () => {
    const evidence = cover(period, { delivery: { items: [item("merged", { merged: { state: "merged", at: "2026-12-20T10:00:00Z" }, qualified: stage("proven", "2026-12-20T11:00:00Z") })], truncated: false, records: [] } });
    const trend = selectDeliveryTrend(baseInput({ evidence }), period);
    expect(trend.current).toEqual({ state: "complete", count: 0 });
    expect(trend.previous).toEqual({ state: "complete", count: 0 });
  });

  it("compares to an empty previous period without an infinite growth claim", () => {
    const evidence = cover(period, { delivery: { items: [item("only", { deployed: stage("proven", "2026-12-28T12:00:00Z") })], truncated: false, records: [] } });
    const trend = selectDeliveryTrend(baseInput({ evidence }), period);
    expect(trend.previous).toEqual({ state: "complete", count: 0 });
    expect(trend.delta).toBe(1);
    expect(trend.deltaPercent).toBeNull();
    expect(trend.comparisonLabel).toContain("1 vs 0 previously");
    expect(trend.comparisonLabel).not.toMatch(/infinity|∞|NaN/i);
  });

  it("reports partial, unsupported, stale and unavailable histories without inventing a zero total", () => {
    const missing = selectDeliveryTrend(baseInput({ evidence: undefined }), period);
    expect(missing.status).toBe("unavailable");
    expect(missing.current).toEqual({ state: "unavailable", count: null });
    expect(missing.previous).toEqual({ state: "unavailable", count: null });
    expect(missing.currentBuckets).toBeNull();
    expect(missing.comparisonLabel).not.toMatch(/^0\b/);

    const partialEvidence = baseEvidence();
    partialEvidence.sources = [{ ...partialEvidence.sources![0]!, status: "partial", partial: true,
      coverage: { basis: "history", from: "2026-12-11T00:00:00Z", to: new Date(period.to).toISOString(), complete: false, truncated: false, gaps: [] } }];
    const partial = selectDeliveryTrend(baseInput({ evidence: partialEvidence }), period);
    expect(partial.status).toBe("partial");
    expect(partial.current.state).toBe("partial");
    expect(partial.current.count).toBe(2); // observed lower bound after 11 Dec: last-ms and dup-a
    expect(partial.detail).toContain("History starts after the requested window");
    expect(partial.label).toContain("Partial coverage");
    expect(partial.previous.state).toBe("unsupported");
    expect(partial.previous.count).toBeNull();
    expect(partial.comparisonLabel).toContain("Comparison unavailable");

    const staleEvidence = baseEvidence();
    staleEvidence.sources = [{ ...staleEvidence.sources![0]!, status: "stale", stale: true }];
    const stale = selectDeliveryTrend(baseInput({ evidence: staleEvidence }), period);
    expect(stale.status).toBe("stale");
    expect(stale.label).toBe("Stale delivery history");
    expect(stale.comparisonLabel).toContain("stale");

    const absentEvidence = baseEvidence();
    absentEvidence.sources = [{ ...absentEvidence.sources![0]!, status: "absent", stale: false, partial: false,
      coverage: { basis: "none", from: null, to: null, complete: false, truncated: false, gaps: [] } }];
    const absent = selectDeliveryTrend(baseInput({ evidence: absentEvidence }), period);
    expect(absent.status).toBe("unavailable");
    expect(absent.current).toEqual({ state: "unavailable", count: null });
  });

  it("marks a one-year window unsupported where recorded history does not reach it", () => {
    const year = resolvePortfolioPeriod({ kind: "preset", preset: "1y" }, NOW, { timeZone: OSLO });
    const evidence = cover(period);
    evidence.window = {
      from: new Date(year.from).toISOString(),
      to: new Date(NOW).toISOString(),
      hours: Math.round((NOW - year.from) / 3600_000),
    };
    evidence.sources = [
      { ...evidence.sources![0]!, coverage: { basis: "history", from: "2026-06-01T00:00:00Z", to: new Date(NOW).toISOString(), complete: false, truncated: false, gaps: [] } },
      ...evidence.sources!.slice(1),
    ];
    const trend = selectDeliveryTrend(baseInput({ evidence }), year);
    expect(trend.status).toBe("partial");
    expect(trend.label).toContain("unsupported");
    expect(trend.current.state).toBe("partial");
    expect(trend.detail).toContain("History starts after the requested window");
    expect(trend.comparisonLabel).toContain("Comparison unavailable");
  });

  it("marks evidence read for another window as unknown for this period", () => {
    const week = resolvePortfolioPeriod({ kind: "preset", preset: "7d" }, NOW, { timeZone: OSLO });
    const evidence = cover(period);
    evidence.window = { from: "2026-12-20T00:00:00Z", to: "2026-12-22T00:00:00Z", hours: 48 };
    const trend = selectDeliveryTrend(baseInput({ evidence }), week);
    expect(trend.status).toBe("unknown");
    expect(trend.current.count).toBeNull();
    expect(trend.detail).toContain("another period");
  });

  it("keeps workstream filtering on the list only while the trend stays portfolio-wide", () => {
    const evidence = cover(period, {
      goals: [
        { id: "goal-alpha", kind: "issue", key: "ASMA-100", title: "Alpha live", status: null, state: "active", scope: { projectKey: "prj_test", workstream: "alpha", epic: "ASMA-100" }, parentGoalId: null },
        { id: "goal-beta", kind: "issue", key: "ASMA-200", title: "Beta live", status: null, state: "active", scope: { projectKey: "prj_test", workstream: "beta", epic: "ASMA-200" }, parentGoalId: null },
      ],
      delivery: { items: [
        item("alpha-ship", { issueKeys: ["ASMA-100"], deployed: stage("proven", "2026-12-28T12:00:00Z") }),
        item("other-history", { deployed: stage("proven", "2026-12-27T12:00:00Z") }),
      ], truncated: false, records: [] },
    });
    const input = baseInput({ evidence });
    const base = buildPortfolioDelivery(input);
    const alphaScope = selectDeliveryScope(base, "all", "alpha");
    expect(alphaScope.visibleGoals.map((goal) => goal.id)).toEqual(["ASMA-100", "ASMA-300"]);
    expect(alphaScope.scopedGoals).toHaveLength(2);
    expect(alphaScope.banner).toBe("List filter · Alpha · 2 of 3 goals. Only the list and its state totals follow this filter; the trend above stays portfolio-wide.");
    expect(alphaScope.trendScope).toBe("Whole portfolio · all 2 workstreams · not filtered to Alpha · delivery history");
    expect(alphaScope.stateTotals).toEqual({ total: 2, delivered: 1, open: 1, decisions: 0, categories: { deployed: 1, released: 0, qualified: 0, merged: 0, earlier: 1 } });

    const allScope = selectDeliveryScope(base, "all", ALL_WORKSTREAM);
    expect(allScope.visibleGoals).toHaveLength(3);
    expect(allScope.banner).toBeNull();
    expect(allScope.trendScope).toBe("Whole portfolio · all 2 workstreams · all work · delivery history");

    const view = selectPortfolioDelivery(input, period, { goalFilter: "all", workstream: "alpha", selectedGoalId: "ASMA-100" });
    expect(view.trend.current).toEqual({ state: "complete", count: 2 });
    expect(view.scope.trendScope).toContain("not filtered to Alpha");
    expect(view.selectedGoal?.id).toBe("ASMA-100");

    // The same trend result is returned regardless of the workstream filter.
    const betaTrend = selectDeliveryTrend(input, period);
    expect(betaTrend.current).toEqual(view.trend.current);
    expect(filterDeliveryGoals(base.goals, "delivered", ALPHA_WORKSTREAM()).map((goal) => goal.id)).toEqual(["ASMA-100"]);
    expect(filterDeliveryGoals(base.goals, "delivered", ALL_WORKSTREAM).map((goal) => goal.id)).toEqual(["ASMA-100"]);
    expect(filterDeliveryGoals(base.goals, "decisions", ALL_WORKSTREAM).map((goal) => goal.id)).toEqual(["ASMA-200"]);
    const betaScope = selectDeliveryScope(base, "decisions", "beta");
    expect(betaScope.visibleGoals.map((goal) => goal.id)).toEqual(["ASMA-200"]);
    expect(betaScope.stateTotals.total).toBe(1);
    expect(betaScope.stateTotals.decisions).toBe(1);
    expect(selectDeliveryScope(base, "all", "missing").visibleGoals).toEqual([]);
    expect(selectDeliveryScope(base, "all", "missing").banner).toContain("0 of 3 goals");
    expect(selectDeliveryScope(base, "all", "missing").trendScope).toContain("not filtered to missing");
  });

  it("never returns a selected goal that the current workstream or state filter hides", () => {
    const base = buildPortfolioDelivery(baseInput());
    expect(resolveSelectedGoal(base.goals, "ASMA-200")?.id).toBe("ASMA-200");
    expect(resolveSelectedGoal(base.goals, "not-a-goal")).toBeNull();
    expect(resolveSelectedGoal(base.goals, null)).toBeNull();
    const betaAll = filterDeliveryGoals(base.goals, "all", "beta");
    expect(resolveSelectedGoal(betaAll, "ASMA-300")).toBeNull();
    const alphaDelivered = filterDeliveryGoals(base.goals, "delivered", "alpha");
    expect(resolveSelectedGoal(alphaDelivered, "ASMA-100")).toBeNull();
    expect(selectDeliveryScope(base, "delivered", "alpha").selectedGoal).toBeNull();
    expect(resolveSelectedGoal(betaAll, "ASMA-200")?.id).toBe("ASMA-200");
  });

  it("reports investment with the same period only, and leaves unavailable values unknown", () => {
    const evidence = effortCover(period);
    expect(formatDurationSeconds(4500)).toBe("1h 15m");
    expect(formatTokenCount(1_240_000)).toBe("1.24M");
    expect(formatCost(12.5)).toBe("$12.50");
    const investment = selectDeliveryInvestment(evidence, period);
    expect(investment).toMatchObject({ status: "available", activeSeconds: 4500, tokens: 1_240_000, requests: 52, cost: 12.5, unpricedTokens: 0, timed: true });
    expect(investment.lines).toEqual([
      "Agent time · 1h 15m",
      "Tokens · 1.24M",
      "API-equivalent cost · $12.50",
      "Requests · 52",
    ]);

    const unavailable = selectDeliveryInvestment(undefined, period);
    expect(unavailable.status).toBe("unavailable");
    expect(unavailable.tokens).toBeNull();
    expect(unavailable.cost).toBeNull();
    expect(unavailable.activeSeconds).toBeNull();
    expect(unavailable.lines).toEqual([]);

    const notAvailable = selectDeliveryInvestment({ ...evidence, effort: { available: false, timed: false, roles: [], totals: null } }, period);
    expect(notAvailable.status).toBe("unavailable");
    expect(notAvailable.tokens).toBeNull();

    const untimed = selectDeliveryInvestment({ ...evidence, effort: { available: true, timed: false, roles: [], totals: { activeSeconds: null, tokens: 10, requests: 1, cost: 0, unpricedTokens: 3 } } }, period);
    expect(untimed.status).toBe("available");
    expect(untimed.activeSeconds).toBeNull();
    expect(untimed.tokens).toBe(10);
    expect(untimed.lines).toContain("Tokens · 10");
    expect(untimed.lines.join(" ")).toContain("3 unpriced tokens excluded from cost");

    const week = resolvePortfolioPeriod({ kind: "preset", preset: "7d" }, NOW, { timeZone: OSLO });
    const mismatch = selectDeliveryInvestment(evidence, week);
    expect(["unknown", "unavailable"]).toContain(mismatch.status);
    expect(mismatch.tokens).toBeNull();
  });

  it("restores a saved view including period, filter and linked goal selection", () => {
    const view: PortfolioDeliveryViewState = {
      period: { kind: "preset", preset: "7d" }, compare: false, goalFilter: "decisions", workstream: "beta", selectedGoalId: "ASMA-200",
    };
    const restoredPeriod = resolvePortfolioPeriod(view.period, NOW, { timeZone: OSLO });
    const result = selectPortfolioDelivery(baseInput(), restoredPeriod, view);
    expect(result.scope.workstream).toBe("beta");
    expect(result.scope.goalFilter).toBe("decisions");
    expect(result.scope.visibleGoals.map((goal) => goal.id)).toEqual(["ASMA-200"]);
    expect(result.selectedGoal?.id).toBe("ASMA-200");
    const staleSelection = selectPortfolioDelivery(baseInput(), restoredPeriod, { ...view, workstream: "alpha" });
    expect(staleSelection.scope.visibleGoals.map((goal) => goal.id)).not.toContain("ASMA-200");
    expect(staleSelection.selectedGoal).toBeNull();
  });
});

describe("audit 491 period, evidence and decision truthfulness", () => {
  const iso = (ms: number) => new Date(ms).toISOString();
  const gitState = (from: string, to: string) => ({
    id: "git", status: "ready", stale: false, partial: false, asOf: to, checkedAt: to,
    coverage: { basis: "history", from, to, complete: true, truncated: false, gaps: [] }, detail: null,
  });
  const decisionSourcesReady = [
    { id: "issues", status: "ready", stale: false, partial: false, asOf: iso(NOW), checkedAt: iso(NOW),
      coverage: { basis: "snapshot", from: iso(NOW), to: iso(NOW), complete: false, truncated: false, gaps: [] }, detail: null },
    { id: "desk", status: "absent", stale: false, partial: false, asOf: null, checkedAt: iso(NOW),
      coverage: { basis: "none", from: null, to: null, complete: false, truncated: false, gaps: [] }, detail: null },
    { id: "keeper", status: "absent", stale: false, partial: false, asOf: null, checkedAt: iso(NOW),
      coverage: { basis: "none", from: null, to: null, complete: false, truncated: false, gaps: [] }, detail: null },
  ];
  const truthful = (fromMs: number, toMs: number, extra: Partial<PortfolioDeliveryEvidence> = {}): PortfolioDeliveryEvidence => ({
    schema: "kontor/live-dashboard@1", readAt: iso(NOW),
    window: { from: iso(fromMs), to: iso(toMs), hours: Math.round((toMs - fromMs) / 3600_000) },
    sources: [gitState("2025-01-01T00:00:00Z", iso(toMs)), ...decisionSourcesReady],
    decisions: [], goals: [], delivery: { items: [], truncated: false, records: [] },
    effort: { available: true, timed: true, roles: [], totals: { activeSeconds: 7200, tokens: 2000, requests: 20, cost: 20, unpricedTokens: 0 } },
    ...extra,
  });

  it("counts truthful reads ending at observation time for current periods and tolerates 24h drift", () => {
    const evidence = truthful(NOW - 8760 * 3600_000, NOW, {
      delivery: { items: [item("d1", { issueKeys: ["ASMA-100"], deployed: stage("proven", "2026-12-27T10:00:00Z") })], truncated: false, records: [] },
    });
    for (const [selection, now] of [
      [{ kind: "preset", preset: "7d" }, NOW],
      [{ kind: "preset", preset: "30d" }, NOW],
      [{ kind: "preset", preset: "90d" }, NOW],
      [{ kind: "preset", preset: "1y" }, NOW],
      [{ kind: "custom", from: "2026-12-01", to: "2026-12-29" }, NOW],
      [{ kind: "preset", preset: "24h" }, NOW],
      [{ kind: "preset", preset: "24h" }, NOW + 1000],
    ] as const) {
      const period = resolvePortfolioPeriod(selection, now, { timeZone: OSLO });
      const trend = selectDeliveryTrend(baseInput({ now, evidence }), period);
      expect(trend.status, JSON.stringify(selection)).toBe("complete");
      expect(trend.current.count, JSON.stringify(selection)).toBe(selection.preset === "24h" ? 0 : 1);
    }
    const period = resolvePortfolioPeriod({ kind: "preset", preset: "30d" }, NOW, { timeZone: OSLO });
    const trend = selectDeliveryTrend(baseInput({ evidence }), period) as ReturnType<typeof selectDeliveryTrend> & { asOf?: number | null; inProgress?: boolean };
    expect(trend.inProgress).toBe(true);
    expect(trend.asOf).toBe(NOW);
    expect(trend.detail).toMatch(/as of/i);
    expect(trend.coveredWindow?.to).toBe(NOW);
  });

  it("marks a completed period whose read stops early as partial rather than current or complete", () => {
    const custom = resolvePortfolioPeriod({ kind: "custom", from: "2026-12-08", to: "2026-12-14" }, NOW, { timeZone: OSLO });
    const early = Date.parse("2026-12-10T12:00:00Z");
    const evidence = truthful(custom.from, early, {
      readAt: iso(early),
      sources: [gitState("2025-01-01T00:00:00Z", iso(early)), ...decisionSourcesReady],
      delivery: { items: [item("d1", { issueKeys: ["ASMA-100"], deployed: stage("proven", "2026-12-09T10:00:00Z") })], truncated: false, records: [] },
    });
    const trend = selectDeliveryTrend(baseInput({ evidence }), custom);
    expect(trend.status).toBe("partial");
    expect(trend.current.state).toBe("partial");
    expect(trend.inProgress).toBe(false);
    expect(trend.detail).toContain("does not cover the rest of the requested period");
    expect(trend.coveredWindow.to).toBe(early);
  });

  it("does not present a wider read window's effort as the selected period's investment", () => {
    const period = resolvePortfolioPeriod({ kind: "custom", from: "2026-12-08", to: "2026-12-14" }, NOW, { timeZone: OSLO });
    const wider = truthful(period.previous.from, period.to, {
      sources: [gitState("2025-01-01T00:00:00Z", iso(period.to)), ...decisionSourcesReady],
    });
    const widerInvestment = selectDeliveryInvestment(wider, period);
    expect(widerInvestment.status).toBe("unknown");
    expect(widerInvestment.tokens).toBeNull();
    expect(widerInvestment.cost).toBeNull();
    expect(widerInvestment.lines).toEqual([]);
    expect(widerInvestment.detail).toMatch(/wider/i);

    const exact = truthful(period.from, period.to, {
      sources: [gitState("2025-01-01T00:00:00Z", iso(period.to)), ...decisionSourcesReady],
    });
    const exactInvestment = selectDeliveryInvestment(exact, period);
    expect(exactInvestment).toMatchObject({ status: "available", tokens: 2000, cost: 20, inProgress: false });
  });

  it("keeps effort available for an exact in-progress read with an as-of disclosure", () => {
    const period = resolvePortfolioPeriod({ kind: "preset", preset: "30d" }, NOW, { timeZone: OSLO });
    const exactCurrent = truthful(period.from, NOW, {
      sources: [gitState("2025-01-01T00:00:00Z", iso(NOW)), ...decisionSourcesReady],
    });
    const investment = selectDeliveryInvestment(exactCurrent, period);
    expect(investment).toMatchObject({ status: "available", tokens: 2000, cost: 20, inProgress: true, asOf: NOW });
    expect(investment.detail).toMatch(/as of/i);
  });

  it("derives each stage only from its own proof instead of marking every stage done on deployment", () => {
    const jira = jiraRead([{
      key: "ASMA-100", status: "In Progress", cat: "indeterminate", children: [
        { key: "ASMA-101", status: "Done", cat: "done" },
        { key: "ASMA-102", status: "To Do", cat: "new" },
        { key: "ASMA-103", status: "To Do", cat: "new" },
      ],
    }]);
    const evidence = truthful(NOW - 86_400_000, NOW, {
      delivery: { items: [item("d1", { issueKeys: ["ASMA-100"], deployed: stage("proven", iso(NOW - 3600_000)) })], truncated: false, records: [] },
    });
    const goal = buildPortfolioDelivery(baseInput({ reads: { jira }, evidence })).goals.find((entry) => entry.id === "ASMA-100")!;
    expect(goal.delivered).toBe(true);
    expect(goal.progress.detail).toBe("1 of 3 captured tasks done");
    expect(goal.evidenceSteps.map((step) => [step.key, step.state])).toEqual([
      ["merged", "unknown"], ["qualified", "unknown"], ["released", "unknown"], ["deployed", "proven"],
    ]);
    expect(goal.stages.map((entry) => [entry.key, entry.state])).toEqual([
      ["plan", "unknown"], ["build", "unknown"], ["qualify", "unknown"], ["merge", "unknown"], ["deploy", "done"],
    ]);
    expect(goal.milestonesDone).toBe(1);
    expect(goal.milestonesTotal).toBe(5);
  });

  it("preserves recorded open decisions when a live source is unavailable and never claims a known zero", () => {
    const decisions: SourceRead = decisionsRead("dec", "ASMA-100", [
      { id: "x", title: "Choose rollout", state: "open", owner: "Lead" },
    ]);
    const base = baseInput({ reads: { jira: readBase().jira!, dec: decisions } });
    const without = buildPortfolioDelivery(base).goals.find((goal) => goal.id === "ASMA-100")!;
    expect(without.openDecisions).toBe(1);
    expect(without.decisionsKnown).toBe(true);
    const withSnapshot = buildPortfolioDelivery({
      ...base,
      evidence: truthful(NOW - 86_400_000, NOW, {
        sources: [{ id: "issues", status: "unavailable", stale: false, partial: true, asOf: null, checkedAt: iso(NOW), coverage: null, detail: "Unavailable" }],
        decisions: [],
      }),
    }).goals.find((goal) => goal.id === "ASMA-100")!;
    expect(withSnapshot.openDecisions).toBe(1);
    expect(withSnapshot.decisionsKnown).toBe(false);
  });

  it("deduplicates equivalent live and recorded decisions, preserves URLs, and keeps conflicts unknown", () => {
    const deliveryRead: SourceRead = {
      ...deliveryRecordsRead("delivery-alpha", "ASMA-100", [
        { id: "pr-alpha", title: "Alpha pull request", kind: "pull request", state: "merged", recordedAt: "2026-12-20T10:00:00Z", url: "https://example.com/pr/1" },
      ]),
    };
    const decisions: SourceRead = decisionsRead("dec", "ASMA-100", [
      { id: "rec-open", title: "Choose rollout", state: "open", owner: "Lead", url: "https://example.com/dec/1" },
      { id: "rec-conflict", title: "Conflict", state: "closed", owner: "Lead" },
    ]);
    const evidence = truthful(NOW - 86_400_000, NOW, {
      decisions: [
        { id: "live-open", source: "issues", kind: "recorded", title: "Choose rollout", state: "open", owner: "Lead", deadlineAt: "2026-12-30T08:00:00Z", goalId: "ASMA-100", goalIds: ["ASMA-100"], issueKeys: ["ASMA-100"] },
        { id: "rec-conflict", source: "issues", kind: "recorded", title: "Conflict", state: "open", owner: "Lead", goalId: "ASMA-100", goalIds: ["ASMA-100"], issueKeys: ["ASMA-100"] },
      ],
    });
    const goal = buildPortfolioDelivery(baseInput({ reads: { ...readBase(), "delivery-alpha": deliveryRead, decisions }, evidence }))
      .goals.find((entry) => entry.id === "ASMA-100")!;
    expect(goal.records.find((record) => record.id === "pr-alpha")?.url).toBe("https://example.com/pr/1");
    expect(goal.decisions.filter((decision) => decision.title === "Choose rollout")).toEqual([
      expect.objectContaining({ id: "live-open", state: "open", deadlineAt: "2026-12-30T08:00:00Z", url: "https://example.com/dec/1" }),
    ]);
    expect(goal.decisions.find((decision) => decision.title === "Conflict")?.state).toBe("unknown");
    expect(goal.openDecisions).toBe(1);
    expect(goal.decisionsKnown).toBe(false);
  });
});

function ALPHA_WORKSTREAM() { return "alpha"; }

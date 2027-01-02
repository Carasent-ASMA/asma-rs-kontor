import { describe, expect, it } from "vitest";
import { resolvePortfolioPeriod } from "../shared/portfolio-period";
import {
  buildEffortView,
  effortGrowthRows,
  formatEffortActive,
  formatEffortDelta,
  formatEffortShare,
  type EffortEvidence,
} from "../client/effort-model";

const NOW = Date.parse("2026-12-29T11:00:00Z");
const OSLO = "Europe/Oslo";
const READY = "2026-12-29T10:59:00Z";

type Acc = { tokens: number; activeSeconds: number | null; requests: number; cost: number; unpricedTokens: number };
const acc = (tokens: number, activeSeconds: number | null = 0): Acc => ({ tokens, activeSeconds, requests: 1, cost: 1, unpricedTokens: 0 });

function source(id: string, status = "ready", over: Record<string, unknown> = {}) {
  return {
    id, status, stale: status === "stale", partial: status === "partial", asOf: READY,
    coverage: { basis: "history", from: "2026-01-01T00:00:00Z", to: READY, complete: true, truncated: false, gaps: [] },
    ...over,
  };
}

function evidence(over: Partial<EffortEvidence> = {}): EffortEvidence {
  const period = resolvePortfolioPeriod({ kind: "preset", preset: "30d" }, NOW, { timeZone: OSLO });
  return {
    readAt: READY,
    window: { from: new Date(period.from).toISOString(), to: new Date(period.to).toISOString() },
    sources: [source("usage"), source("git"), source("desk"), source("keeper")],
    goals: [
      { id: "goal-1", key: "ASMA-101", title: "Live reader", state: "active", scope: { epic: "ASMA-100" } },
      { id: "goal-2", key: "ASMA-102", title: "Dashboard", state: "active", scope: { epic: "ASMA-100" } },
    ],
    decisions: [
      { id: "d1", source: "decisions", kind: "recorded", title: "Approve rollout", state: "open", sourceTime: READY, goalId: "goal-1" },
    ],
    delivery: {
      items: [
        { id: "del-1", ref: "repo#1", title: "Ship reader", merged: { state: "merged", at: READY }, qualified: { state: "proven", at: READY }, released: { state: "unknown" }, deployed: { state: "proven", at: READY }, goalId: "goal-1" },
        { id: "del-2", ref: "repo#2", title: "Unlinked deploy", merged: { state: "merged", at: READY }, qualified: { state: "unknown" }, released: { state: "unknown" }, deployed: { state: "proven", at: READY }, goalIds: [] },
      ],
      truncated: false,
    },
    desk: { available: true, asOf: READY, stale: false, rows: [{ ref: "repo#1", key: "ASMA-101", stage: "awaiting review", ready: true, takeover: true }] },
    keeper: { available: true, stateTime: READY, prs: [{ ref: "repo#1", goalId: "goal-1", started: true, ownerAsk: { reason: "missing_answers", at: READY } }] },
    review: { asOf: READY, items: [{ ref: "repo#1", goalId: "goal-1", findings: { total: 3, open: 1, fixed: 2 }, fixes: 1 }], truncated: false },
    effort: {
      available: true,
      timed: true,
      totals: acc(1000, 7200),
      roles: [
        { role: "Keeper", ...acc(300, 1800) },
        { role: "PR Desk", ...acc(100, 900) },
        { role: "Builder (SWE)", ...acc(400, 3600) },
        { role: "No role", ...acc(200, 900) },
      ],
      attribution: [
        { key: "keeper", ...acc(300, 1800) },
        { key: "pr_desk", ...acc(100, 900) },
        { key: "unattributed", ...acc(200, 900) },
        { key: "other", ...acc(400, 3600) },
      ],
      scopes: [
        { workstream: "kontor", epic: "ASMA-100", ticket: "ASMA-101", activity: "review", role: "Keeper", ...acc(300, 1800) },
        { workstream: "kontor", epic: "ASMA-100", ticket: "ASMA-101", activity: "review", role: "PR Desk", ...acc(100, 900) },
        { workstream: "kontor", epic: "ASMA-100", ticket: "ASMA-101", activity: "work", role: "Builder (SWE)", ...acc(250, 1800) },
        { workstream: "kontor", epic: "ASMA-100", ticket: "ASMA-102", activity: "work", role: "Builder (SWE)", ...acc(150, 1800) },
        { workstream: null, epic: null, ticket: null, activity: "direct", role: "No role", ...acc(200, 900) },
      ],
      scopesTruncated: false,
      series: [{ at: "2026-12-29T09:00:00Z", ...acc(1000, 7200) }],
    },
    ...over,
  };
}

describe("effort and effectiveness model", () => {
  it("keeps 1,000 tokens across Role, Desk, Goal and Activity with 20/30/10/40% shares and an unlinked Account", () => {
    const view = buildEffortView({ evidence: evidence(), previous: null, loading: false });
    expect(view.status).toBe("ready");
    expect(view.totals?.tokens).toBe(1000);
    for (const key of ["role", "desk", "goal", "activity", "account"] as const) {
      const dimension = view.dimensions[key];
      expect(dimension.rows.reduce((sum, row) => sum + row.tokens, 0), key).toBe(1000);
      expect(dimension.tokensReconcileDelta, key).toBe(0);
    }
    const desk = Object.fromEntries(view.dimensions.desk.rows.map((row) => [row.key, row]));
    expect(desk.keeper?.tokens).toBe(300);
    expect(desk.pr_desk?.tokens).toBe(100);
    expect(desk.unattributed?.tokens).toBe(200);
    expect(desk.other?.tokens).toBe(400);
    expect([desk.keeper!.tokenSharePct, desk.pr_desk!.tokenSharePct, desk.unattributed!.tokenSharePct, desk.other!.tokenSharePct]).toEqual([30, 10, 20, 40]);
    expect(formatEffortShare(desk.unattributed!.tokenSharePct)).toBe("20%");
    expect(view.attributionUnknownTokens).toBe(200);
    expect(view.attributionUnknownSharePct).toBe(20);
    // An overlapping account export never changes the headline ledger total.
    const withExport = buildEffortView({ evidence: evidence({ accountExport: { available: true, asOf: READY, denominator: { tokens: 600 }, rows: [{ key: "acct-1", tokens: 600 }] } }), loading: false });
    expect(withExport.totals?.tokens).toBe(1000);
    expect(withExport.dimensions.account.rows.reduce((sum, row) => sum + row.tokens, 0)).toBe(1000);
    expect(withExport.accountExport.rows).toEqual([{ key: "acct-1", label: "acct-1", tokens: 600, activeSeconds: null }]);
    expect(withExport.dimensions.account.note).toContain("separate");
    expect(view.dimensions.account.note).toContain("not linked");
  });

  it("sums parallel active time as agent time, never as elapsed wait", () => {
    const parallel = evidence();
    parallel.effort = { ...parallel.effort!, timed: true, totals: acc(100, 3600), roles: [{ role: "Builder (SWE)", ...acc(100, 3600) }], attribution: [{ key: "other", ...acc(100, 3600) }], scopes: [], series: [] };
    const view = buildEffortView({ evidence: parallel, loading: false });
    expect(view.totals?.activeSeconds).toBe(3600);
    const label = formatEffortActive(view.totals!.activeSeconds);
    expect(label).toBe("1h agent time");
    expect(label).not.toContain("elapsed");
    expect(view.timed).toBe(true);
  });

  it("keeps token totals valid and agent hours unknown when the ledger has no active seconds", () => {
    const untimed = evidence();
    untimed.effort = {
      ...untimed.effort!, timed: false, totals: acc(1000, null),
      roles: [{ role: "Builder (SWE)", ...acc(400, null) }], attribution: [{ key: "other", ...acc(400, null) }],
      scopes: [{ workstream: null, epic: null, ticket: null, activity: "work", role: "Builder (SWE)", ...acc(400, null) }],
      series: [{ at: READY, ...acc(400, null) }],
    };
    const view = buildEffortView({ evidence: untimed, loading: false });
    expect(view.status).toBe("ready");
    expect(view.totals?.tokens).toBe(1000);
    expect(view.timed).toBe(false);
    expect(view.totals?.activeSeconds).toBeNull();
    expect(view.activeComparison.available).toBe(false);
    expect(view.activeComparison.label).toContain("Agent time unknown");
    expect(view.dimensions.role.rows.every((row) => row.activeSeconds === null)).toBe(true);
    expect(view.dimensions.role.rows.reduce((sum, row) => sum + row.tokens, 0)).toBe(1000);
    expect(view.dimensions.role.activeReconcileDelta).toBeNull();
  });

  it("compares with an empty previous period without an infinite growth claim, and leaves a missing previous period unavailable", () => {
    const emptyPrevious = evidence({ effort: { ...evidence().effort!, totals: acc(0, 0), roles: [], attribution: [], scopes: [], series: [] } });
    const view = buildEffortView({ evidence: evidence(), previous: emptyPrevious, loading: false });
    expect(view.tokenComparison.delta).toBe(1000);
    expect(view.tokenComparison.deltaPct).toBeNull();
    expect(view.tokenComparison.label).toContain("No previous-period baseline");
    expect(formatEffortDelta(view.tokenComparison)).toBe("New vs empty previous period");
    expect(formatEffortDelta(view.tokenComparison)).not.toContain("Infinity");
    expect(formatEffortDelta(view.tokenComparison)).not.toContain("%");
    const missing = buildEffortView({ evidence: evidence(), previous: null, loading: false });
    expect(missing.previousTotals).toBeNull();
    expect(missing.tokenComparison.label).toBe("Previous period unavailable");
    expect(missing.tokenComparison.available).toBe(false);
  });

  it("treats a previous period outside usage coverage as missing, not as an empty baseline", () => {
    const evidenceBeforeCoverage = evidence();
    const uncovered = {
      ...evidenceBeforeCoverage,
      window: { from: "2026-10-01T00:00:00Z", to: "2026-10-31T00:00:00Z" },
      sources: [source("usage", "partial", { coverage: { basis: "history", from: "2026-11-01T00:00:00Z", to: READY, complete: false, truncated: false, gaps: [{ from: "2026-10-01T00:00:00Z", to: "2026-11-01T00:00:00Z", reason: "Usage ledger starts after the requested window." }] } }), source("git")],
      effort: { ...evidenceBeforeCoverage.effort!, totals: acc(0, 0), roles: [], attribution: [], scopes: [], series: [] },
    };
    const view = buildEffortView({ evidence: evidence(), previous: uncovered, loading: false });
    expect(view.previousTotals).toBeNull();
    expect(view.tokenComparison.available).toBe(false);
    expect(view.tokenComparison.label).toBe("Previous period unavailable");
    expect(formatEffortDelta(view.tokenComparison)).toBe("Previous period unavailable");
    expect(formatEffortDelta(view.tokenComparison)).not.toContain("empty previous period");
  });

  it("counts each proven delivery outcome once by stable identity and ignores conflicting duplicates", () => {
    const base = evidence();
    const duplicated = evidence({
      delivery: {
        items: [
          ...base.delivery!.items!,
          { ...base.delivery!.items![0]! },
          { ...base.delivery!.items![0]!, title: "Conflicting duplicate title" },
        ],
        truncated: false,
      },
    });
    const view = buildEffortView({ evidence: duplicated, loading: false });
    // del-1 has conflicting duplicates and is not counted; del-2 remains once.
    expect(view.outcomes.available).toBe(true);
    expect(view.outcomes.merged).toBe(1);
    expect(view.outcomes.deployed).toBe(1);
    const goalRow = view.dimensions.goal.rows.find((row) => row.key === "ASMA-101")!;
    expect(goalRow.outcomeCount.merged).toBeNull();
    expect(goalRow.outcomeCount.detail.toLowerCase()).toContain("conflict");
    const clean = buildEffortView({ evidence: evidence(), loading: false });
    expect(clean.outcomes.merged).toBe(2);
    expect(clean.outcomes.deployed).toBe(2);
    expect(clean.outcomes.linked).toHaveLength(1);
    expect(clean.outcomes.unlinked).toHaveLength(1);
    const goal101 = clean.dimensions.goal.rows.find((row) => row.key === "ASMA-101")!;
    expect(goal101.linkedGoalIds).toEqual(["goal-1"]);
    expect(goal101.outcomeCount).toMatchObject({ merged: 1, deployed: 1, qualified: 1, released: 0, status: "available" });
    expect(goal101.drilldown.decisions.map((decision) => decision.id)).toEqual(["d1"]);
    expect(goal101.drilldown.deskRows.map((row) => row.ref)).toEqual(["repo#1"]);
    expect(goal101.drilldown.keeper.map((row) => row.ref)).toEqual(["repo#1"]);
    expect(goal101.drilldown.review[0]).toMatchObject({ ref: "repo#1", fixes: 1, findings: 3, open: 1 });
  });

  it("counts attempts and recoveries once by stable event identity, separately from merges and deployments", () => {
    const withEvents = evidence({
      events: [
        { id: "evt-1", source: "desk", kind: "desk", type: "desk.attempt", at: READY, goalId: "goal-1", goalIds: ["goal-1"], title: "Attempt 1" },
        { id: "evt-1", source: "desk", kind: "desk", type: "desk.attempt", at: READY, goalId: "goal-1", goalIds: ["goal-1"], title: "Attempt 1" },
        { id: "evt-2", source: "desk", kind: "desk", type: "desk.recovered", at: READY, goalId: "goal-1", goalIds: ["goal-1"], title: "Recovered" },
        { id: "evt-3", source: "desk", kind: "desk", type: "desk.recovered", at: READY, goalId: "goal-2", goalIds: ["goal-2"], title: "Recovered 2" },
        { id: "evt-4", source: "desk", kind: "desk", type: "desk.attempt", at: READY, title: "Conflicting duplicate attempt" },
        { id: "evt-4", source: "desk", kind: "desk", type: "desk.attempt", at: READY, title: "Conflicting duplicate attempt (changed)" },
      ],
    });
    const view = buildEffortView({ evidence: withEvents, loading: false });
    expect(view.outcomes.attempts).toBe(1);
    expect(view.outcomes.recoveries).toBe(2);
    expect(view.outcomes.merged).toBe(2);
    expect(view.outcomes.deployed).toBe(2);
    const goal101 = view.dimensions.goal.rows.find((row) => row.key === "ASMA-101")!;
    expect(goal101.outcomeCount.attempts).toBe(1);
    expect(goal101.outcomeCount.recoveries).toBe(1);
    expect(goal101.outcomeCount.merged).toBe(1);
  });

  it("keeps outcomes unknown without linked goal evidence or when the git source is missing", () => {
    const noLinks = evidence({ goals: [], delivery: { items: evidence().delivery!.items!.map((item) => ({ ...item, goalId: null, goalIds: [] })), truncated: false } });
    const view = buildEffortView({ evidence: noLinks, loading: false });
    const row = view.dimensions.goal.rows.find((row) => row.key === "ASMA-101")!;
    expect(row.linkedGoalIds).toEqual([]);
    expect(row.outcomeCount.merged).toBeNull();
    expect(row.outcomeCount.status).toBe("unknown");
    const missingGit = evidence({ sources: [source("usage")] });
    const unavailable = buildEffortView({ evidence: missingGit, loading: false });
    expect(unavailable.outcomes.available).toBe(false);
    expect(unavailable.outcomes.merged).toBeNull();
    expect(unavailable.outcomes.detail).toContain("Git delivery source is missing");
    expect(unavailable.dimensions.goal.rows.find((row) => row.key === "ASMA-101")!.outcomeCount.merged).toBeNull();
  });

  it("surfaces stale/partial usage state before drawing comparisons", () => {
    const stale = evidence({ sources: [source("usage", "stale", { partial: true, detail: "Usage ledger is stale." }), source("git")] });
    const view = buildEffortView({ evidence: stale, loading: false });
    expect(view.status).toBe("ready");
    expect(view.source.stale).toBe(true);
    expect(view.source.partial).toBe(true);
    expect(view.detail).toContain("stale");
    expect(view.outcomes.available).toBe(true);
  });

  it("keeps a truncated scope remainder in the same denominator", () => {
    const truncated = evidence();
    truncated.effort = { ...truncated.effort!, scopes: truncated.effort!.scopes!.slice(0, 3), scopesTruncated: true };
    const view = buildEffortView({ evidence: truncated, loading: false });
    const goalRows = view.dimensions.goal.rows;
    expect(goalRows.reduce((sum, row) => sum + row.tokens, 0)).toBe(1000);
    expect(goalRows.find((row) => row.key === "unlisted")?.tokens).toBe(350);
    expect(goalRows.find((row) => row.key === "unlisted")?.unknownAttribution).toBe(true);
    expect(goalRows.find((row) => row.key === "unlisted")?.detail).toContain("bounded scope");
    const activityRows = view.dimensions.activity.rows;
    expect(activityRows.reduce((sum, row) => sum + row.tokens, 0)).toBe(1000);
  });

  it("uses the same period boundaries across DST and reports no growth when the previous period is empty", () => {
    const spring = resolvePortfolioPeriod({ kind: "custom", from: "2026-03-28", to: "2026-03-29" }, Date.parse("2026-03-30T10:00:00Z"), { timeZone: OSLO });
    expect(spring.to - spring.from).toBe(47 * 3600_000);
    expect(spring.previous.to - spring.previous.from).toBe(48 * 3600_000);
    const current = evidence({ window: { from: new Date(spring.from).toISOString(), to: new Date(spring.to).toISOString() } });
    const prior = evidence({
      window: { from: new Date(spring.previous.from).toISOString(), to: new Date(spring.previous.to).toISOString() },
      effort: { ...evidence().effort!, totals: acc(0, 0), roles: [], attribution: [], scopes: [], series: [] },
    });
    const view = buildEffortView({ evidence: current, previous: prior, period: spring, loading: false });
    expect(view.window).toEqual({ from: new Date(spring.from).toISOString(), to: new Date(spring.to).toISOString() });
    expect(view.tokenComparison.delta).toBe(1000);
    expect(view.tokenComparison.deltaPct).toBeNull();
    expect(effortGrowthRows(view.dimensions.desk, "tokens")).toEqual([]);
  });

  it("does not coerce loading or failed evidence to zero", () => {
    const loading = buildEffortView({ loading: true });
    expect(loading.status).toBe("loading");
    expect(loading.totals).toBeNull();
    expect(loading.dimensions.role.rows).toEqual([]);
    const failed = buildEffortView({ evidence: null, loading: false, error: "Read failed" });
    expect(failed.status).toBe("unavailable");
    expect(failed.detail).toBe("Read failed");
    expect(failed.tokenComparison.value).toBeNull();
  });
});

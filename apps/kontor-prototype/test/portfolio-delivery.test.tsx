import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { PortfolioDelivery } from "../../paseo-plugin/client/portfolio-delivery";
import {
  buildPortfolioDelivery,
  selectDeliveryInvestment,
  selectDeliveryScope,
  selectDeliveryTrend,
  type PortfolioDeliveryInput,
} from "../../paseo-plugin/client/portfolio-delivery-model";
import { resolvePortfolioPeriod } from "../../paseo-plugin/shared/portfolio-period";
import { portfolioDeliverySample, PORTFOLIO_DELIVERY_NOW, PORTFOLIO_DELIVERY_ZONE } from "../src/fixtures/portfolio-delivery-sample";
import { PASEO_DARK } from "../src/host/theme";

function period() {
  return resolvePortfolioPeriod({ kind: "preset", preset: "30d" }, PORTFOLIO_DELIVERY_NOW, { timeZone: PORTFOLIO_DELIVERY_ZONE });
}
function asInput(state: "complete" | "partial" | "stale" | "unavailable" = "complete"): PortfolioDeliveryInput {
  const sample = portfolioDeliverySample(state);
  return {
    entries: sample.entries,
    reads: sample.reads,
    directory: sample.directory,
    workstreamLabels: sample.workstreamLabels,
    evidence: sample.evidence,
    now: sample.now,
    timeZone: sample.timeZone,
  };
}

describe("synthetic Portfolio Delivery fixture oracle", () => {
  it("separates deployed, released, qualified and merged facts across six fictional goals", () => {
    const base = buildPortfolioDelivery(asInput());
    expect(base.goals.map((goal) => goal.id)).toEqual(["ASMA-4101", "ASMA-4102", "ASMA-4103", "ASMA-4104", "ASMA-4105", "ASMA-4106"]);
    expect(base.workstreams).toEqual([
      { key: "harbor", label: "Harbor" },
      { key: "lumen", label: "Lumen" },
      { key: "quarry", label: "Quarry" },
      { key: "signal", label: "Signal" },
    ]);
    const byId = (id: string) => base.goals.find((goal) => goal.id === id)!;
    expect(byId("ASMA-4101")).toMatchObject({ delivered: true, milestoneCategory: "deployed", evidenceProven: 4, milestonesDone: 5, workstreamLabel: "Harbor" });
    expect(byId("ASMA-4101").stages.every((stage) => stage.state === "done")).toBe(true);
    expect(byId("ASMA-4101").progress).toMatchObject({ total: 4, done: 4, excluded: 1, known: true });
    expect(byId("ASMA-4102")).toMatchObject({ delivered: false, milestoneCategory: "earlier", openDecisions: 1 });
    expect(byId("ASMA-4102").dependencies).toMatchObject({ state: "blocked", total: 2 });
    expect(byId("ASMA-4102").dependencies.blocked[0]).toMatchObject({ taskId: "s3", dependsOnId: "s2", jira: "ASMA-5202" });
    expect(byId("ASMA-4103")).toMatchObject({ delivered: false, milestoneCategory: "qualified", evidenceProven: 2, openDecisions: 1, decisionsKnown: true });
    expect(byId("ASMA-4103").decisions.filter((decision) => decision.title === "Allow retry cap on shared queue?")).toEqual([
      expect.objectContaining({ id: "synthetic-decision-invoice-record", state: "open", url: "https://example.invalid/synthetic/decisions/retry-cap" }),
    ]);
    expect(byId("ASMA-4102")).toMatchObject({ openDecisions: 1, decisionsKnown: true });
    expect(byId("ASMA-4104").decisions.filter((decision) => decision.title === "Earlier rollout note")).toEqual([
      expect.objectContaining({ id: "synthetic-decision-closed-record", state: "closed", url: "https://example.invalid/synthetic/decisions/earlier-rollout" }),
    ]);
    expect(byId("ASMA-4105").records.find((record) => record.id === "record-account-pr")?.url).toBe("https://example.invalid/synthetic/evidence/account-pr");
    expect(byId("ASMA-4104").milestoneCategory).toBe("released");
    expect(byId("ASMA-4104").evidenceSteps.find((step) => step.key === "deployed")?.state).toBe("unknown");
    expect(byId("ASMA-4104").stages.find((stage) => stage.key === "deploy")?.state).toBe("current");
    expect(byId("ASMA-4105")).toMatchObject({ delivered: false, milestoneCategory: "merged", evidenceProven: 1 });
    expect(byId("ASMA-4105").records.map((record) => record.id)).toContain("record-account-release");
    expect(byId("ASMA-4106")).toMatchObject({ delivered: false, milestoneCategory: "earlier" });
    expect(byId("ASMA-4106").progress.known).toBe(false);
    expect(byId("ASMA-4106").dependencies.state).toBe("unknown");
    expect(byId("ASMA-4106").dependencies.detail).toContain("Plan graph unavailable");
    // A release record and passed check never promote the later steps.
    expect(byId("ASMA-4104").evidenceSteps.map((step) => step.state)).toEqual(["proven", "proven", "proven", "unknown"]);

    const delivered = selectDeliveryScope(base, "delivered", "all");
    expect(delivered.visibleGoals.map((goal) => goal.id)).toEqual(["ASMA-4101"]);
    expect(delivered.stateTotals).toMatchObject({
      total: 1, delivered: 1, open: 0,
      categories: { deployed: 1, released: 0, qualified: 0, merged: 0, earlier: 0 },
    });
    const open = selectDeliveryScope(base, "open", "all");
    expect(open.visibleGoals.map((goal) => goal.id)).toEqual(["ASMA-4102", "ASMA-4103", "ASMA-4104", "ASMA-4105", "ASMA-4106"]);
    expect(open.stateTotals).toMatchObject({
      total: 5, delivered: 0, open: 5,
      categories: { deployed: 0, released: 1, qualified: 1, merged: 1, earlier: 2 },
    });
  });

  it("uses a truthful read window ending at observation time and never overstates investment", () => {
    const sample = portfolioDeliverySample("complete");
    const readAt = Date.parse(sample.evidence!.readAt!);
    expect(Date.parse(sample.evidence!.window!.to)).toBeLessThanOrEqual(readAt);
    expect(Date.parse(sample.evidence!.window!.from)).toBeLessThanOrEqual(period().previous.from + 1000);
    expect(selectDeliveryInvestment(sample.evidence, period()).status).toBe("unknown");
  });

  it("computes independent trend, coverage and investment oracles", () => {
    const resolved = period();
    const complete = asInput("complete");
    const trend = selectDeliveryTrend(complete, resolved);
    expect(trend.status).toBe("complete");
    expect(trend.current).toEqual({ state: "complete", count: 10 });
    expect(trend.previous).toEqual({ state: "complete", count: 6 });
    expect(trend.delta).toBe(4);
    expect(trend.deltaPercent).toBe(67);
    expect(trend.comparisonLabel).toBe("10 vs 6 previously");
    expect(trend.conflicts).toBe(0);
    expect(trend.provenWithoutTime).toBe(0);
    expect(trend.currentBuckets!.reduce((sum, value) => sum + value, 0)).toBe(10);
    expect(trend.previousBuckets!.reduce((sum, value) => sum + value, 0)).toBe(6);

    const partial = selectDeliveryTrend(asInput("partial"), resolved);
    expect(partial.status).toBe("partial");
    expect(partial.current).toEqual({ state: "partial", count: 5 });
    expect(partial.previous).toEqual({ state: "unsupported", count: null });
    expect(partial.detail).toContain("History starts after the requested window");
    expect(partial.label).toBe("Partial coverage · comparison unsupported");
    expect(partial.comparisonLabel).toContain("Comparison unavailable");

    const stale = selectDeliveryTrend(asInput("stale"), resolved);
    expect(stale.status).toBe("stale");
    expect(stale.label).toBe("Stale delivery history");
    expect(stale.comparisonLabel).toContain("stale");

    const unavailable = selectDeliveryTrend(asInput("unavailable"), resolved);
    expect(unavailable.status).toBe("unavailable");
    expect(unavailable.current).toEqual({ state: "unavailable", count: null });
    expect(unavailable.previous).toEqual({ state: "unavailable", count: null });
    expect(unavailable.currentBuckets).toBeNull();

    expect(complete.evidence!.sources!.find((source) => source.id === "usage")).toMatchObject({
      status: "ready", stale: false, partial: false,
      coverage: { basis: "history", complete: true, truncated: false, gaps: [] },
    });
    const investment = selectDeliveryInvestment(complete.evidence, resolved);
    expect(investment.status).toBe("unknown");
    expect(investment.lines).toEqual([]);
    expect(investment.tokens).toBeNull();
    expect(investment.detail).toContain("wider window");
    const exactWindow = {
      from: new Date(resolved.from).toISOString(),
      to: new Date(PORTFOLIO_DELIVERY_NOW).toISOString(),
      hours: Math.round((PORTFOLIO_DELIVERY_NOW - resolved.from) / 3600_000),
    };
    const exactEvidence = { ...complete.evidence!, window: exactWindow };
    const exactInvestment = selectDeliveryInvestment(exactEvidence, resolved);
    expect(exactInvestment.status).toBe("available");
    expect(exactInvestment.lines).toEqual([
      "Agent time · 35h",
      "Tokens · 12.4M",
      "API-equivalent cost · $128.40",
      "Requests · 540",
    ]);
    expect(exactInvestment.inProgress).toBe(true);
    expect(exactInvestment.detail).toContain("as of");
    for (const state of ["partial", "stale", "unavailable"] as const) {
      const stateEvidence = { ...portfolioDeliverySample(state).evidence!, window: exactWindow };
      const unavailable = selectDeliveryInvestment(stateEvidence, resolved);
      expect(unavailable.status, state).not.toBe("available");
      expect(unavailable, state).toMatchObject({ tokens: null, cost: null, activeSeconds: null, requests: null, lines: [] });
      expect(unavailable.detail, state).toMatch(/gap|partial|incomplete|stale|unavailable|absent/i);
      expect(unavailable.detail, state).not.toContain("Tokens ·");
    }
    const week = resolvePortfolioPeriod({ kind: "preset", preset: "7d" }, PORTFOLIO_DELIVERY_NOW, { timeZone: PORTFOLIO_DELIVERY_ZONE });
    expect(selectDeliveryInvestment(complete.evidence, week).status).toBe("unknown");
  });

  it("keeps workstream scope on the list and state totals while the trend stays portfolio-wide", () => {
    const base = buildPortfolioDelivery(asInput());
    const signal = selectDeliveryScope(base, "all", "signal");
    expect(signal.visibleGoals.map((goal) => goal.id)).toEqual(["ASMA-4102", "ASMA-4105"]);
    expect(signal.banner).toBe("List filter · Signal · 2 of 6 goals. Only the list and its state totals follow this filter; the trend above stays portfolio-wide.");
    expect(signal.trendScope).toBe("Whole portfolio · all 4 workstreams · not filtered to Signal · delivery history");
    expect(signal.stateTotals.total).toBe(2);
    expect(signal.stateTotals.delivered).toBe(0);
    expect(selectDeliveryTrend(asInput(), period()).current.count).toBe(10);
  });

  it("renders the production component markup with the synthetic fixture and selected goal detail", () => {
    const sample = portfolioDeliverySample("complete");
    const html = renderToStaticMarkup(createElement(PortfolioDelivery, {
      colors: PASEO_DARK,
      entries: sample.entries,
      reads: sample.reads,
      directory: sample.directory,
      workstreamLabels: sample.workstreamLabels,
      evidence: sample.evidence,
      now: sample.now,
      timeZone: sample.timeZone,
      wide: true,
      initialView: { selectedGoalId: "ASMA-4104" },
      onExternalLink: () => {},
      onOpenTools: { capacity: () => {}, tokenomics: () => {} },
    }));
    expect(html).toContain("Where work stands");
    expect(html).toContain("Whole portfolio · all 4 workstreams · all work · delivery history");
    expect(html).toContain("10 vs 6 previously");
    expect(html).toContain("Verified deployments");
    expect(html).toContain("Current period in progress · evidence as of 29 Dec 12:00");
    expect(html).toContain("Current milestones");
    expect(html).toContain("Goals today");
    expect(html).toContain("Evidence milestones");
    expect(html).toContain("Search latency");
    expect(html).toContain("Released");
    expect(html).toContain("Unknown");
    expect(html).toContain("Investment");
    expect(html).toContain("wider window");
    expect(html).toContain("unknown. Per-goal attribution is unknown.");
    expect(html).toContain("Open decision source: Earlier rollout note");
    expect(html).toContain("Back to goals");
    expect(html).toContain("Related tools");
    expect(html).toContain("role=\"progressbar\"");
    expect(html).toContain("role=\"img\"");
    expect(html).not.toContain("undefined");
  });
});

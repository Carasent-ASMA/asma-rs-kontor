import { afterEach, describe, expect, it, vi } from "vitest";
import type { CanonicalGraph, JiraHistory, SourceRead } from "../shared/read-sources";
import { resolvePortfolioPeriod } from "../shared/portfolio-period";
import type { PortfolioDeliveryEvidence, PortfolioDeliveryInput } from "../client/portfolio-delivery-model";
import { sessionEntry } from "./session-fixtures";

const runtime = await vi.hoisted(async () => {
  const { createRequire } = await import("node:module");
  const { resolve } = await import("node:path");
  const renderer = createRequire(resolve(process.env.RENDERER_PACKAGE_JSON ?? "../kontor-prototype/package.json"));
  const tools = createRequire(resolve(process.env.JSDOM_PACKAGE_JSON ?? "../console/package.json"));
  const React = renderer("react");
  if (React.version !== "19.1.0" || renderer("react-dom/package.json").version !== "19.1.0") throw new Error("Use the pinned React 19.1 renderer");
  const dom = new (tools("jsdom").JSDOM)("<!doctype html><div id='root'></div>", { pretendToBeVisual: true });
  for (const name of ["window", "document", "Node", "ShadowRoot", "requestAnimationFrame", "cancelAnimationFrame"]) {
    vi.stubGlobal(name, name === "window" ? dom.window : dom.window[name]);
  }
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  return { React, dom, createRoot: renderer("react-dom/client").createRoot, native: renderer("react-native-web") };
});
vi.mock("react", () => ({ ...runtime.React, default: runtime.React }));
vi.mock("react-native", () => runtime.native);
vi.mock("@getpaseo/plugin/client/react-native", () => ({ Icon: () => null, TextInput: runtime.native.TextInput, ScrollView: runtime.native.ScrollView, Modal: () => null }));
vi.mock("../client/control-help", () => {
  const help = () => ({ bindings: {}, dismiss: () => {}, hold: () => {}, forget: () => {} });
  return { useControlHelp: help, useActionHelp: help };
});

import { PortfolioDelivery } from "../client/portfolio-delivery";
import { PortfolioPeriodControl } from "../client/portfolio-period";

const NOW = Date.parse("2026-12-29T11:00:00Z");
const OSLO = "Europe/Oslo";
const COLORS = {
  surface0: "#181B1A", surface1: "#1E2120", surface2: "#272A29", border: "#252B2A",
  foreground: "#fafafa", foregroundMuted: "#A1A5A4", accent: "#20744A", accentForeground: "#ffffff",
  statusSuccess: "#6cb17b", statusWarning: "#c09664", statusDanger: "#d8847b",
} as never;
const hash = (char: string) => char.repeat(64);
const source = (id: string, title: string, kind: SourceRead["source"]["kind"], epic: string | null, workstream: string | null = null) => ({
  id, title, kind, path: `/configured/${id}.json`, epic, workstream, projectId: "prj_test", revisionKind: "working copy" as const,
});
const node = (id: string, title: string, jira: string | null, dependsOn: string[] = []): CanonicalGraph["nodes"][number] => ({
  id, title, phase: "Phase 1", jira, kontor_id: null, depends_on: dependsOn, wave: 0,
});
function planRead(id: string, title: string, epic: string, workstream: string, nodes: CanonicalGraph["nodes"]): SourceRead {
  const graph: CanonicalGraph = {
    schema_version: 1, source: `/plans/${id}.md`, source_sha256: hash("3"), graph_sha256: hash("4"),
    epic: { jira: epic, kontor_id: null }, nodes,
    edges: nodes.flatMap((entry) => entry.depends_on.map((from) => ({ from, to: entry.id }))),
    waves: [{ wave: 0, tasks: nodes.map((entry) => entry.id) }], external_fences: [],
  };
  return {
    source: source(id, title, "plan", epic, workstream), status: "ready", revision: hash("3"), readAt: "2026-12-29T10:00:00Z",
    modifiedAt: "2026-12-29T09:00:00Z", content: `# ${title}`, graph, records: null, diagnostics: [],
  };
}
function deliveryRead(epic: string, records: NonNullable<NonNullable<SourceRead["records"]>["delivery"]>): SourceRead {
  return {
    source: source(`delivery-${epic}`, `Delivery ${epic}`, "delivery", epic), status: "ready", revision: hash("1"),
    readAt: "2026-12-29T10:00:00Z", modifiedAt: "2026-12-29T09:00:00Z", content: null, graph: null,
    records: { teams: [], decisions: [], delivery: records }, diagnostics: [],
  };
}
function decisionsRead(epic: string, records: NonNullable<NonNullable<SourceRead["records"]>["decisions"]>): SourceRead {
  return {
    source: source(`decisions-${epic}`, `Decisions ${epic}`, "decisions", epic), status: "ready", revision: hash("2"),
    readAt: "2026-12-29T10:00:00Z", modifiedAt: "2026-12-29T09:00:00Z", content: null, graph: null,
    records: { teams: [], decisions: records, delivery: [] }, diagnostics: [],
  };
}
function jiraRead(): SourceRead {
  const history: JiraHistory = {
    schema: "consumption/data@2", generated: "2026-12-29T10:00:00Z",
    provenance: { path: "/jira/history.json", sha256: hash("5"), capturedEpics: 3 },
    selection: ["ASMA-100", "ASMA-200", "ASMA-300"],
    epics: [
      { key: "ASMA-100", status: "Done", cat: "done", children: [
        { key: "ASMA-101", status: "Done", cat: "done" },
        { key: "ASMA-102", status: "Done", cat: "done" },
      ] },
      { key: "ASMA-200", status: "In Progress", cat: "indeterminate", children: [
        { key: "ASMA-201", status: "Done", cat: "done" },
        { key: "ASMA-202", status: "Done", cat: "done" },
      ] },
      { key: "ASMA-300", status: "In Progress", cat: "indeterminate", children: [
        { key: "ASMA-301", status: "To Do", cat: "new" },
      ] },
    ],
  };
  return {
    source: source("jira", "Jira capture", "jira", null), status: "ready", revision: hash("5"), readAt: "2026-12-29T10:00:00Z",
    modifiedAt: "2026-12-29T09:30:00Z", content: null, graph: null, records: null, diagnostics: [], jiraHistory: history,
  };
}
function reads(): Record<string, SourceRead> {
  return {
    "plan-alpha": planRead("plan-alpha", "Alpha live", "ASMA-100", "alpha", [
      node("n1", "Draft", "ASMA-101"),
      node("n2", "Build", "ASMA-102", ["n1"]),
    ]),
    "plan-beta": planRead("plan-beta", "Beta live", "ASMA-200", "beta", [
      node("b1", "Draft", "ASMA-201"),
      node("b2", "Build", "ASMA-202", ["b1"]),
    ]),
    "plan-gamma": planRead("plan-gamma", "Gamma live", "ASMA-300", "alpha", [
      node("g1", "Ship", "ASMA-301"),
    ]),
    jira: jiraRead(),
    "delivery-beta": deliveryRead("ASMA-200", [
      { id: "pr-beta", title: "Beta pull request", kind: "pull request", state: "merged", recordedAt: "2026-12-20T10:00:00Z" },
    ]),
  };
}
function evidence(options: { exact?: boolean } = {}): PortfolioDeliveryEvidence {
  const period = resolvePortfolioPeriod({ kind: "preset", preset: "30d" }, NOW, { timeZone: OSLO });
  const stage = (state: "proven" | "unknown", at: string | null = null) => ({ state, at });
  const from = options.exact ? period.from : period.previous.from;
  const to = NOW;
  const readAt = new Date(NOW).toISOString();
  return {
    schema: "kontor/live-dashboard@1", hostId: "srv_test", readAt,
    window: { from: new Date(from).toISOString(), to: new Date(to).toISOString(), hours: Math.ceil((to - from) / 3600_000) },
    sources: [
      {
        id: "git", status: "ready", stale: false, partial: false, asOf: readAt, checkedAt: readAt,
        coverage: { basis: "history", from: "2025-01-01T00:00:00Z", to: readAt, complete: true, truncated: false, gaps: [] }, detail: null,
      },
      {
        id: "usage", status: "ready", stale: false, partial: false, asOf: readAt, checkedAt: readAt,
        coverage: { basis: "history", from: "2025-01-01T00:00:00Z", to: readAt, complete: true, truncated: false, gaps: [] }, detail: null,
      },
      { id: "issues", status: "ready", stale: false, partial: false, asOf: readAt, checkedAt: readAt,
        coverage: { basis: "snapshot", from: readAt, to: readAt, complete: false, truncated: false, gaps: [] }, detail: null },
      { id: "desk", status: "absent", stale: false, partial: false, asOf: null, checkedAt: readAt,
        coverage: { basis: "none", from: null, to: null, complete: false, truncated: false, gaps: [] }, detail: null },
      { id: "keeper", status: "absent", stale: false, partial: false, asOf: null, checkedAt: readAt,
        coverage: { basis: "none", from: null, to: null, complete: false, truncated: false, gaps: [] }, detail: null },
    ],
    delivery: {
      items: [
        {
          id: "delivery-alpha", ref: "repo#alpha", title: "Alpha delivery", state: "deployed", issueKeys: ["ASMA-100"], goalIds: [],
          merged: { state: "merged", at: "2026-12-27T10:00:00Z" }, qualified: stage("proven", "2026-12-27T11:00:00Z"),
          released: stage("proven", "2026-12-27T12:00:00Z"), deployed: stage("proven", "2026-12-28T12:00:00Z"),
        },
        {
          id: "delivery-beta", ref: "repo#beta", title: "Beta merge", state: "merged", issueKeys: ["ASMA-200"], goalIds: [],
          merged: { state: "merged", at: "2026-12-20T10:00:00Z" }, qualified: stage("unknown"), released: stage("unknown"), deployed: stage("unknown"),
        },
        {
          id: "delivery-other", ref: "repo#other", title: "Unlinked deployment", state: "deployed", issueKeys: [], goalIds: [],
          merged: { state: "merged", at: "2026-12-19T10:00:00Z" }, qualified: stage("proven", "2026-12-19T10:00:00Z"),
          released: stage("proven", "2026-12-19T10:00:00Z"), deployed: stage("proven", "2026-12-20T12:00:00Z"),
        },
        {
          id: "delivery-previous", ref: "repo#previous", title: "Previous deployment", state: "deployed", issueKeys: [], goalIds: [],
          merged: { state: "merged", at: "2026-11-14T10:00:00Z" }, qualified: stage("proven", "2026-11-14T10:00:00Z"),
          released: stage("proven", "2026-11-14T10:00:00Z"), deployed: stage("proven", "2026-11-15T12:00:00Z"),
        },
      ],
      truncated: false, records: [],
    },
    decisions: [{
      id: "dec-terminology", source: "desk", kind: "recorded", title: "Confirm beta rollout wording", detail: null, state: "open",
      owner: "TPM", sourceTime: null, sourceRevision: null, deadlineAt: "2026-12-30T08:00:00Z", confidence: "confirmed",
      goalId: "ASMA-200", goalIds: ["ASMA-200"], chatId: null, chatIds: [], issueKeys: ["ASMA-200"], prRef: null,
    }],
    effort: {
      available: true, timed: true, roles: [{ role: "SWE", activeSeconds: 4500, tokens: 1_240_000, requests: 52, cost: 12.5, unpricedTokens: 0 }],
      totals: { activeSeconds: 4500, tokens: 1_240_000, requests: 52, cost: 12.5, unpricedTokens: 0 },
    },
  };
}
function input(overrides: Partial<PortfolioDeliveryInput> = {}): PortfolioDeliveryInput {
  return {
    entries: [
      sessionEntry("s1", { labels: { epic: "ASMA-100" }, status: "running" }),
      sessionEntry("s2", { labels: { epic: "ASMA-200" }, status: "idle" }),
    ],
    reads: reads(),
    directory: { labelsComplete: true, inventoryComplete: true },
    workstreamLabels: { alpha: "Alpha", beta: "Beta" },
    now: NOW,
    timeZone: OSLO,
    evidence: evidence(),
    ...overrides,
  };
}

type Root = ReturnType<typeof runtime.createRoot>;
let mounted: { root: Root; doc: any } | null = null;
async function mount(element: Parameters<Root["render"]>[0]) {
  const doc = runtime.dom.window.document;
  doc.body.innerHTML = "<div id='root'></div>";
  const root = runtime.createRoot(doc.getElementById("root"));
  await runtime.React.act(async () => { root.render(element); });
  mounted = { root, doc };
  return doc;
}
async function click(doc: any, element: any | null) {
  expect(element, "element to click").toBeTruthy();
  await runtime.React.act(async () => {
    element.dispatchEvent(new runtime.dom.window.MouseEvent("click", { bubbles: true, cancelable: true }));
  });
  return doc;
}
function byLabel(doc: any, prefix: string): any | null {
  const nodes = Array.from(doc.querySelectorAll("[aria-label]") as ArrayLike<any>);
  return nodes.find((element) => (element.getAttribute("aria-label") ?? "").startsWith(prefix)) ?? null;
}
function byTestId(doc: any, id: string): any | null {
  return doc.querySelector(`[data-testid="${id}"]`);
}
function setInput(doc: any, element: any, value: string) {
  const setter = Object.getOwnPropertyDescriptor(runtime.dom.window.HTMLInputElement.prototype, "value")?.set;
  setter?.call(element, value);
  element.dispatchEvent(new runtime.dom.window.Event("input", { bubbles: true }));
  element.dispatchEvent(new runtime.dom.window.Event("change", { bubbles: true }));
}
const text = (doc: any) => doc.body.textContent ?? "";

afterEach(async () => {
  if (mounted) {
    await runtime.React.act(async () => { mounted!.root.unmount(); });
    mounted = null;
  }
});

describe("PortfolioDelivery production component", () => {
  it("renders a portfolio-wide trend, separate milestone states, accessible chart and linked goal detail", async () => {
    const data = input();
    const doc = await mount(<PortfolioDelivery {...data} colors={COLORS} wide />);
    const content = text(doc);
    expect(content).toContain("Where work stands");
    expect(content).toContain("Whole portfolio · all 2 workstreams · all work · delivery history");
    expect(content).toContain("2 vs 1 previously");
    expect(content).toContain("3 of 3");
    expect(content).toContain("Delivered");
    expect(content).toContain("Merged only");
    expect(content).toContain("In Progress");
    const chart = byTestId(doc, "portfolio-trend-chart");
    expect(chart?.getAttribute("role")).toBe("img");
    expect(chart?.getAttribute("aria-label")).toContain("Current period 30 Nov – 29 Dec: 2");
    expect(chart?.getAttribute("aria-label")).toContain("Previous period 31 Oct – 29 Nov: 1");
    const bars = [...doc.querySelectorAll('[role="progressbar"]')];
    expect(bars).toHaveLength(3);
    expect(bars[0]?.getAttribute("aria-label")).toContain("5 of 5 milestones done");
    expect(bars[0]?.getAttribute("aria-valuenow")).toBe("5");
    // Selecting a goal opens its evidence, dependency, decision, investment and inventory detail.
    await click(doc, byTestId(doc, "portfolio-goal-ASMA-100"));
    const detail = byTestId(doc, "portfolio-goal-detail");
    expect(detail).toBeTruthy();
    const detailText = detail?.textContent ?? "";
    expect(detailText).toContain("Evidence milestones");
    expect(detailText).toContain("Merged");
    expect(detailText).toContain("Qualified");
    expect(detailText).toContain("Released");
    expect(detailText).toContain("Deployed");
    expect(detailText).toContain("Verified · 28 Dec 13:00");
    expect(detailText).toContain("Captured tasks: 2 of 2 captured tasks done");
    expect(detailText).toContain("Dependencies: No open dependencies in the plan graph.");
    expect(detailText).toContain("wider window");
    expect(detailText).toContain("unknown. Per-goal attribution is unknown.");
    expect(detailText).toContain("1 session · 1 running");
    // A merged-only goal never claims deployed.
    await click(doc, byTestId(doc, "portfolio-goal-ASMA-200"));
    const betaDetail = byTestId(doc, "portfolio-goal-detail")?.textContent ?? "";
    expect(betaDetail).toContain("Merged only");
    expect(betaDetail).toContain("No verified deployed evidence.");
    expect(betaDetail).toContain("Confirm beta rollout wording");
    // Back clears the selection.
    await click(doc, byLabel(doc, "Back to goals, close detail"));
    expect(byTestId(doc, "portfolio-goal-detail")).toBeNull();
  });

  it("narrows only the list and state totals by workstream and never shows a hidden selected goal", async () => {
    const data = input();
    const doc = await mount(<PortfolioDelivery {...data} colors={COLORS} wide />);
    await click(doc, byLabel(doc, "Workstream Alpha, 2 of 3 goals"));
    expect(byTestId(doc, "portfolio-scope-banner")?.textContent).toBe("List filter · Alpha · 2 of 3 goals. Only the list and its state totals follow this filter; the trend above stays portfolio-wide.");
    expect(byTestId(doc, "portfolio-goal-ASMA-100")).toBeTruthy();
    expect(byTestId(doc, "portfolio-goal-ASMA-300")).toBeTruthy();
    expect(byTestId(doc, "portfolio-goal-ASMA-200")).toBeNull();
    expect(byTestId(doc, "portfolio-trend-scope")?.textContent).toBe("Whole portfolio · all 2 workstreams · not filtered to Alpha · delivery history");
    expect(text(doc)).toContain("2 vs 1 previously");
    expect(text(doc)).toContain("2 listed goals · 1 delivered · 1 open");
    // Select Beta's goal in All, then filter to Alpha: the conflicting selection must disappear.
    await click(doc, byLabel(doc, "Workstream All"));
    await click(doc, byLabel(doc, "Decisions goals"));
    expect(byTestId(doc, "portfolio-goal-ASMA-200")).toBeTruthy();
    await click(doc, byTestId(doc, "portfolio-goal-ASMA-200"));
    expect(byTestId(doc, "portfolio-goal-detail")?.textContent).toContain("Beta live");
    await click(doc, byLabel(doc, "Workstream Alpha"));
    expect(byTestId(doc, "portfolio-goal-detail")).toBeNull();
    expect(byTestId(doc, "portfolio-goal-ASMA-200")).toBeNull();
    // Clearing the filter returns to the full list without resurrecting the hidden selection.
    await click(doc, byLabel(doc, "All goals"));
    await click(doc, byLabel(doc, "Workstream All"));
    expect(byTestId(doc, "portfolio-goal-ASMA-200")).toBeTruthy();
    expect(byTestId(doc, "portfolio-goal-detail")).toBeNull();
  });

  it("keeps missing live evidence unavailable instead of reporting zero deployments", async () => {
    const doc = await mount(<PortfolioDelivery {...input({ evidence: undefined })} colors={COLORS} wide />);
    const content = text(doc);
    expect(content).toContain("Delivery history unavailable");
    expect(content).not.toContain("0 vs 0 previously");
    expect(content).toContain("0 delivered");
    expect(content).toContain("Merged only");
    expect(content).toContain("open decisions unknown");
    expect(content).not.toContain("0 open decisions");
    const trends = byTestId(doc, "portfolio-trend-empty");
    expect(trends?.textContent).toContain("No live delivery evidence is available for this period.");
  });

  it("supports controlled period selection, comparison toggle and custom validation", async () => {
    const onChange = vi.fn();
    const onCompareChange = vi.fn();
    const selection = { kind: "preset", preset: "30d" } as const;
    const doc = await mount(<PortfolioPeriodControl colors={COLORS} selection={selection} onChange={onChange} compare={false} onCompareChange={onCompareChange} now={NOW} timeZone={OSLO} />);
    const thirty = byLabel(doc, "Last 30 days, selected");
    expect(thirty?.getAttribute("aria-pressed")).toBe("true");
    expect(byLabel(doc, "Last 7 days, selected")).toBeNull();
    await click(doc, byLabel(doc, "Last 7 days"));
    expect(onChange).toHaveBeenCalledWith({ kind: "preset", preset: "7d" });
    await click(doc, byLabel(doc, "Compare with previous period"));
    expect(onCompareChange).toHaveBeenCalledWith(true);
    await click(doc, byLabel(doc, "Custom period"));
    const inputs = Array.from(doc.querySelectorAll("input") as ArrayLike<any>);
    expect(inputs).toHaveLength(2);
    expect(doc.body.textContent).toContain("Inclusive local dates · max 366 days · Oslo");
    setInput(doc, inputs[0]!, "2026-12-10");
    setInput(doc, inputs[1]!, "2026-12-01");
    await runtime.React.act(async () => { byLabel(doc, "Apply custom period")!.click(); });
    expect(doc.body.textContent).toContain("Start date must be on or before the end date.");
    expect(onChange).toHaveBeenCalledTimes(1);
    setInput(doc, inputs[0]!, "2026-12-01");
    setInput(doc, inputs[1]!, "2026-12-10");
    await runtime.React.act(async () => { byLabel(doc, "Apply custom period")!.click(); });
    expect(onChange).toHaveBeenLastCalledWith({ kind: "custom", from: "2026-12-01", to: "2026-12-10" });
  });

  it("updates the controlled period range and comparison in the full view", async () => {
    const doc = await mount(<PortfolioDelivery {...input()} colors={COLORS} wide />);
    expect(doc.body.textContent).toContain("30 Nov – 29 Dec · Oslo");
    await click(doc, byLabel(doc, "Last 7 days"));
    expect(doc.body.textContent).toContain("23 Dec – 29 Dec · Oslo");
    expect(byLabel(doc, "Comparing with previous period 16 Dec – 22 Dec. Turn off comparison")?.getAttribute("aria-pressed")).toBe("true");
    await click(doc, byLabel(doc, "Comparing with previous period"));
    expect(doc.body.textContent).toContain("23 Dec – 29 Dec");
    expect(doc.body.textContent).not.toContain("vs 16 Dec – 22 Dec");
  });

  it("keeps the proven evidence count once per row while preserving accessible summaries", async () => {
    const doc = await mount(<PortfolioDelivery {...input()} colors={COLORS} wide />);
    const rows = Array.from(doc.querySelectorAll('[data-testid^="portfolio-goal-ASMA-"]') as ArrayLike<any>);
    expect(rows).toHaveLength(3);
    for (const row of rows) {
      expect(row.textContent.match(/Evidence \d+ of \d+ proven/g) ?? []).toHaveLength(1);
      expect(row.getAttribute("aria-label")).toContain("Evidence ");
    }
  });

  it("puts the complete portfolio-wide trend below the list on compact screens", async () => {
    const doc = await mount(<PortfolioDelivery {...input()} colors={COLORS} />);
    const goals = byTestId(doc, "portfolio-goals-card");
    const trend = byTestId(doc, "portfolio-trend-card");
    expect(goals).toBeTruthy();
    expect(trend).toBeTruthy();
    expect(goals.compareDocumentPosition(trend) & runtime.dom.window.Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(byTestId(doc, "portfolio-trend-scope")?.textContent).toContain("Whole portfolio");
    expect(trend?.textContent).toContain("2 vs 1 previously");
  });

  it("keeps the desktop trend in the left column before the goal list", async () => {
    const doc = await mount(<PortfolioDelivery {...input()} colors={COLORS} wide />);
    const goals = byTestId(doc, "portfolio-goals-card");
    const trend = byTestId(doc, "portfolio-trend-card");
    expect(trend.compareDocumentPosition(goals) & runtime.dom.window.Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(byTestId(doc, "portfolio-trend-scope")?.textContent).toContain("Whole portfolio");
  });

  it("shows exact-period investment with an as-of disclosure and does not claim later coverage", async () => {
    const data = input({ evidence: evidence({ exact: true }) });
    const doc = await mount(<PortfolioDelivery {...data} colors={COLORS} wide />);
    expect(byTestId(doc, "portfolio-trend-asof")?.textContent).toContain("Current period in progress · evidence as of 29 Dec 12:00");
    expect(byTestId(doc, "portfolio-trend-card")?.textContent).toContain("Current period in progress");
    await click(doc, byTestId(doc, "portfolio-goal-ASMA-100"));
    const detail = byTestId(doc, "portfolio-goal-detail")?.textContent ?? "";
    expect(detail).toContain("Tokens · 1.24M");
    expect(detail).toContain("API-equivalent cost · $12.50");
    expect(detail).toContain("as of 29 Dec 12:00");
  });

  it("preserves a restored goal selection while initial data is still loading", async () => {
    const doc = await mount(<PortfolioDelivery
      colors={COLORS}
      entries={[]}
      reads={{}}
      directory={{ labelsComplete: false, inventoryComplete: false }}
      now={NOW}
      timeZone={OSLO}
      wide
      initialView={{ selectedGoalId: "ASMA-200" }}
    />);
    expect(byTestId(doc, "portfolio-goal-detail")).toBeNull();
    await runtime.React.act(async () => {
      mounted!.root.render(<PortfolioDelivery {...input()} colors={COLORS} wide initialView={{ selectedGoalId: "ASMA-200" }} />);
    });
    expect(byTestId(doc, "portfolio-goal-detail")?.textContent).toContain("Beta live");
  });

  it("exposes validated evidence and decision source actions only in their goal detail", async () => {
    const data = input();
    const readsMap = data.reads as Record<string, SourceRead>;
    readsMap["delivery-beta"] = deliveryRead("ASMA-200", [
      { id: "pr-beta", title: "Beta pull request", kind: "pull request", state: "merged", recordedAt: "2026-12-20T10:00:00Z", url: "https://example.com/evidence/beta" },
    ]);
    readsMap["decisions-beta"] = decisionsRead("ASMA-200", [
      { id: "dec-beta", title: "Recorded beta decision", state: "open", owner: "TPM", url: "https://example.com/decision/beta" },
    ]);
    const onExternalLink = vi.fn();
    const doc = await mount(<PortfolioDelivery {...data} colors={COLORS} wide onExternalLink={onExternalLink} />);
    await click(doc, byTestId(doc, "portfolio-goal-ASMA-200"));
    const evidenceAction = byLabel(doc, "Open evidence: Beta pull request");
    const decisionAction = byLabel(doc, "Open decision source: Recorded beta decision");
    expect(evidenceAction).toBeTruthy();
    expect(decisionAction).toBeTruthy();
    await click(doc, evidenceAction);
    expect(onExternalLink).toHaveBeenCalledWith("https://example.com/evidence/beta");
    await click(doc, decisionAction);
    expect(onExternalLink).toHaveBeenCalledWith("https://example.com/decision/beta");
    await click(doc, byTestId(doc, "portfolio-goal-ASMA-100"));
    expect(byLabel(doc, "Open evidence: Beta pull request")).toBeNull();
    expect(byLabel(doc, "Open decision source: Recorded beta decision")).toBeNull();
    expect(onExternalLink).toHaveBeenCalledTimes(2);
  });

  it("never opens absent or unsafe source URLs and reports unavailable opening", async () => {
    for (const url of ["http://example.com/evidence", "javascript:alert(1)", "https://user:secret@example.com/x", "https://example..com/x", "https:/malformed", "https://example.com:99999"]) {
      const data = input();
      const readsMap = data.reads as Record<string, SourceRead>;
      readsMap["delivery-beta"] = deliveryRead("ASMA-200", [
        { id: "pr-beta", title: "Beta pull request", kind: "pull request", state: "merged", recordedAt: "2026-12-20T10:00:00Z", url },
      ]);
      readsMap["decisions-beta"] = decisionsRead("ASMA-200", [
        { id: "dec-beta", title: "Recorded beta decision", state: "open", owner: "TPM", url },
      ]);
      const onExternalLink = vi.fn();
      const doc = await mount(<PortfolioDelivery {...data} colors={COLORS} wide onExternalLink={onExternalLink} />);
      await click(doc, byTestId(doc, "portfolio-goal-ASMA-200"));
      expect(byLabel(doc, "Open evidence: Beta pull request")).toBeNull();
      expect(byLabel(doc, "Open decision source: Recorded beta decision")).toBeNull();
      expect(text(doc)).toContain("Source link unavailable: a valid HTTPS URL without credentials is required.");
      expect(onExternalLink).not.toHaveBeenCalled();
    }
    const data = input();
    const readsMap = data.reads as Record<string, SourceRead>;
    readsMap["delivery-beta"] = deliveryRead("ASMA-200", [
      { id: "pr-beta", title: "Beta pull request", kind: "pull request", state: "merged", recordedAt: "2026-12-20T10:00:00Z", url: "https://example.com/evidence/beta" },
    ]);
    const doc = await mount(<PortfolioDelivery {...data} colors={COLORS} wide />);
    await click(doc, byTestId(doc, "portfolio-goal-ASMA-200"));
    const disabled = byLabel(doc, "Open evidence: Beta pull request");
    expect(disabled?.getAttribute("aria-disabled")).toBe("true");
    expect(text(doc)).toContain("Source link opening is unavailable on this host.");
  });

  it("aligns the five stage headings with the five milestone columns", async () => {
    const doc = await mount(<PortfolioDelivery {...input()} colors={COLORS} wide />);
    expect(byTestId(doc, "portfolio-stage-headings")).toBeTruthy();
    for (const label of ["plan", "build", "qualify", "merge", "deploy"]) {
      expect(byTestId(doc, `portfolio-stage-heading-${label}`)?.textContent).toBe(label[0]!.toUpperCase() + label.slice(1));
      expect(byTestId(doc, `portfolio-stage-bar-${label}`)).toBeTruthy();
    }
  });

  it("preserves a recorded open decision in the UI when the live decision source is unavailable", async () => {
    const data = input();
    const readsMap = data.reads as Record<string, SourceRead>;
    readsMap["decisions-alpha"] = decisionsRead("ASMA-100", [
      { id: "dec-alpha", title: "Choose rollout", state: "open", owner: "Lead" },
    ]);
    const snapshot = evidence();
    snapshot.sources = [{ id: "issues", status: "unavailable", stale: false, partial: true, asOf: null, checkedAt: new Date(NOW).toISOString(), coverage: null, detail: "Unavailable" }];
    snapshot.decisions = [];
    const doc = await mount(<PortfolioDelivery {...data} evidence={snapshot} colors={COLORS} wide />);
    expect(text(doc)).toContain("1 recorded open decision · coverage unknown");
    expect(text(doc)).not.toContain("0 open decisions");
    await click(doc, byTestId(doc, "portfolio-goal-ASMA-100"));
    const detail = byTestId(doc, "portfolio-goal-detail")?.textContent ?? "";
    expect(detail).toContain("Choose rollout · open");
    expect(detail).toContain("Owner Lead");
  });

  it("keeps a partly delivered goal open and labels its milestone category as deployed evidence", async () => {
    const data = input();
    const jira = data.reads.jira!;
    data.reads = {
      ...data.reads,
      jira: {
        ...jira,
        jiraHistory: {
          ...jira.jiraHistory!,
          epics: jira.jiraHistory!.epics.map((epic) => epic.key === "ASMA-100"
            ? { ...epic, status: "In Progress", cat: "indeterminate", children: [
              { key: "ASMA-101", status: "Done", cat: "done" },
              { key: "ASMA-102", status: "To Do", cat: "new" },
            ] }
            : epic),
        },
      },
    };
    const doc = await mount(<PortfolioDelivery {...data} colors={COLORS} wide />);
    expect(text(doc)).toContain("3 listed goals · 0 delivered · 3 open");
    expect(text(doc)).toContain("Deployed 1");
    const row = byTestId(doc, "portfolio-goal-ASMA-100");
    expect(row?.getAttribute("aria-label")).toContain("Deployed evidence");
    expect(row?.getAttribute("aria-label")).not.toContain("Delivered");
    await click(doc, byLabel(doc, "Open goals"));
    expect(byTestId(doc, "portfolio-goal-ASMA-100")).toBeTruthy();
    await click(doc, byLabel(doc, "Delivered goals"));
    expect(byTestId(doc, "portfolio-goal-ASMA-100")).toBeNull();
    expect(byTestId(doc, "portfolio-goals-card")?.textContent).toContain("No goals match this list filter");
    await click(doc, byLabel(doc, "All goals"));
    await click(doc, byTestId(doc, "portfolio-goal-ASMA-100"));
    const detail = byTestId(doc, "portfolio-goal-detail")?.textContent ?? "";
    expect(detail).toContain("Captured tasks: 1 of 2 captured tasks done");
    expect(detail).toContain("Deployed");
    expect(detail).not.toContain("Only a proven deployment counts as delivered");
  });

  it("hides unverified effort totals for a stale usage source and uses a complete sentence", async () => {
    const exact = evidence({ exact: true });
    const stale: PortfolioDeliveryEvidence = {
      ...exact,
      sources: exact.sources!.map((entry) => entry.id === "usage"
        ? {
            ...entry, status: "stale", stale: true, partial: true, asOf: "2026-12-25T10:00:00Z",
            coverage: {
              basis: "history", from: "2025-01-01T00:00:00Z", to: "2026-12-25T10:00:00Z", complete: false, truncated: false,
              gaps: [{ from: "2026-12-25T10:00:00Z", to: new Date(NOW).toISOString(), reason: "Usage ledger has not checked the rest of the requested window." }],
            },
          }
        : entry),
      effort: { available: true, timed: true, roles: [], totals: { activeSeconds: 0, tokens: 0, requests: 0, cost: 0, unpricedTokens: 0 } },
    };
    const doc = await mount(<PortfolioDelivery {...input({ evidence: stale })} colors={COLORS} wide />);
    await click(doc, byTestId(doc, "portfolio-goal-ASMA-100"));
    const detail = byTestId(doc, "portfolio-goal-detail")?.textContent ?? "";
    expect(detail).not.toContain("Tokens ·");
    expect(detail).not.toContain("API-equivalent cost");
    expect(detail).not.toContain("Agent time ·");
    expect(detail).toContain("Usage ledger is stale, so effort coverage is incomplete. Per-goal attribution is unknown.");
    expect(detail).not.toContain(". per-goal attribution");
  });

  it("keeps the five stage headings without mid-word breaking styles", async () => {
    const doc = await mount(<PortfolioDelivery {...input()} colors={COLORS} wide />);
    for (const label of ["plan", "build", "qualify", "merge", "deploy"]) {
      const heading = byTestId(doc, `portfolio-stage-heading-${label}`);
      expect(heading?.textContent).toBe(label[0]!.toUpperCase() + label.slice(1));
      expect(heading?.style.wordBreak).not.toBe("break-word");
      expect(heading?.style.overflowWrap).not.toBe("anywhere");
      expect(heading?.getAttribute("style") ?? "").not.toContain("break-word");
      expect(heading?.getAttribute("style") ?? "").not.toContain("anywhere");
    }
  });

  it("includes the past year in custom period labels", async () => {
    const onClick = vi.fn();
    const doc = await mount(<PortfolioPeriodControl
      colors={COLORS}
      selection={{ kind: "custom", from: "2025-12-01", to: "2025-12-10" }}
      onChange={onClick}
      now={NOW}
      timeZone={OSLO}
    />);
    expect(text(doc)).toContain("1 Dec 2025 – 10 Dec 2025 · Oslo");
  });
});

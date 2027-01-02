import { afterEach, describe, expect, it, vi } from "vitest";
import { resolvePortfolioPeriod } from "../shared/portfolio-period";
import type { EffortEvidence } from "../client/effort-model";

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

import { EffortView } from "../client/effort-view";

const NOW = Date.parse("2026-12-29T11:00:00Z");
const OSLO = "Europe/Oslo";
const COLORS = {
  surface0: "#181B1A", surface1: "#1E2120", surface2: "#272A29", border: "#252B2A",
  foreground: "#fafafa", foregroundMuted: "#A1A5A4", accent: "#20744A", accentForeground: "#ffffff",
  statusSuccess: "#6cb17b", statusWarning: "#c09664", statusDanger: "#d8847b",
} as never;
const READY = "2026-12-29T10:59:00Z";
type Acc = { tokens: number; activeSeconds: number | null; requests: number; cost: number; unpricedTokens: number };
const acc = (tokens: number, activeSeconds: number | null = 0): Acc => ({ tokens, activeSeconds, requests: 1, cost: 1, unpricedTokens: 0 });
const period = resolvePortfolioPeriod({ kind: "preset", preset: "30d" }, NOW, { timeZone: OSLO });

function source(id: string, status = "ready", over: Record<string, unknown> = {}) {
  return { id, status, stale: status === "stale", partial: status === "partial", asOf: READY,
    coverage: { basis: "history", from: "2026-01-01T00:00:00Z", to: READY, complete: true, truncated: false, gaps: [] }, ...over };
}
function evidence(over: Partial<EffortEvidence> = {}): EffortEvidence {
  return {
    readAt: READY,
    window: { from: new Date(period.from).toISOString(), to: new Date(period.to).toISOString() },
    sources: [source("usage"), source("git"), source("desk"), source("keeper")],
    goals: [
      { id: "goal-1", key: "ASMA-101", title: "Live reader", state: "active", scope: { epic: "ASMA-100" } },
      { id: "goal-2", key: "ASMA-102", title: "Dashboard", state: "active", scope: { epic: "ASMA-100" } },
    ],
    decisions: [{ id: "d1", source: "decisions", kind: "recorded", title: "Approve rollout", state: "open", sourceTime: READY, goalId: "goal-1" }],
    delivery: { items: [
      { id: "del-1", ref: "repo#1", title: "Ship reader", merged: { state: "merged", at: READY }, qualified: { state: "proven", at: READY }, released: { state: "unknown" }, deployed: { state: "proven", at: READY }, goalId: "goal-1" },
      { id: "del-2", ref: "repo#2", title: "Unlinked deploy", merged: { state: "merged", at: READY }, qualified: { state: "unknown" }, released: { state: "unknown" }, deployed: { state: "proven", at: READY } },
    ], truncated: false },
    desk: { available: true, asOf: READY, stale: false, rows: [{ ref: "repo#1", key: "ASMA-101", stage: "awaiting review", ready: true, takeover: true }] },
    keeper: { available: true, stateTime: READY, prs: [{ ref: "repo#1", goalId: "goal-1", started: true, ownerAsk: { reason: "missing_answers", at: READY } }] },
    review: { asOf: READY, items: [{ ref: "repo#1", goalId: "goal-1", findings: { total: 3, open: 1, fixed: 2 }, fixes: 1 }], truncated: false },
    effort: {
      available: true, timed: true, totals: acc(1000, 7200),
      roles: [{ role: "Keeper", ...acc(300, 1800) }, { role: "PR Desk", ...acc(100, 900) }, { role: "Builder (SWE)", ...acc(400, 3600) }, { role: "No role", ...acc(200, 900) }],
      attribution: [{ key: "keeper", ...acc(300, 1800) }, { key: "pr_desk", ...acc(100, 900) }, { key: "unattributed", ...acc(200, 900) }, { key: "other", ...acc(400, 3600) }],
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
function emptyPrevious(): EffortEvidence {
  return { ...evidence(), effort: { ...evidence().effort!, totals: acc(0, 0), roles: [], attribution: [], scopes: [], series: [] } };
}

async function mount(element: ReturnType<typeof runtime.React.createElement>) {
  const container = runtime.dom.window.document.createElement("div");
  runtime.dom.window.document.body.appendChild(container);
  const root = runtime.createRoot(container);
  await runtime.React.act(async () => { root.render(element); });
  return { container, root, unmount: async () => { await runtime.React.act(async () => { root.unmount(); }); container.remove(); } };
}
const byLabel = (container: any, label: string) => container.querySelector(`[aria-label="${label.replace(/"/g, '\\"')}"]`) as any;
const byLabelPrefix = (container: any, prefix: string) => [...container.querySelectorAll("[aria-label]")].find((element: any) => (element.getAttribute("aria-label") ?? "").startsWith(prefix)) as any;
async function click(container: any, element: any) {
  if (!element) throw new Error("Missing clickable control");
  await runtime.React.act(async () => { element.dispatchEvent(new runtime.dom.window.MouseEvent("click", { bubbles: true, cancelable: true })); });
}
const cleanups: Array<() => Promise<void>> = [];
afterEach(async () => { await Promise.all(cleanups.splice(0).map((cleanup) => cleanup())); });

describe("Effort & effectiveness view", () => {
  it("shows the total, unknown attribution and data age before comparisons, and keeps 20/30/10/40% on the same denominator", async () => {
    const view = await mount(<EffortView colors={COLORS} period={period} evidence={evidence()} previousEvidence={emptyPrevious()} loading={false} />);
    cleanups.push(view.unmount);
    const container = view.container;
    expect(container.textContent).toContain("Effort & effectiveness");
    expect(byLabel(container, "Total 1,000 tokens")).toBeTruthy();
    expect(container.textContent).toContain("1,000 tokens");
    expect(container.textContent).toContain("Attribution unknown: 200 tokens (20%)");
    expect(container.textContent).toContain("New vs empty previous period");
    expect(container.textContent).not.toContain("Infinity");
    expect(container.textContent).toContain("Agent hours sum recorded active time across parallel sessions; they are not elapsed wait time.");
    const unknown = container.querySelector('[data-testid="effort-unknown"]') ?? container.querySelector("[aria-label*='Attribution unknown']")?.parentElement;
    const comparison = container.querySelector('[data-testid="effort-comparison"]');
    expect(unknown).toBeTruthy();
    expect(comparison).toBeTruthy();
    // Unknown attribution and source age render before the comparison line in document order.
    expect(unknown!.compareDocumentPosition(comparison!) & runtime.dom.window.Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(byLabel(container, "Effort & effectiveness")).toBeNull();
    await click(container, byLabelPrefix(container, "Desk effort grouping"));
    const text = container.textContent!;
    for (const expected of ["Keeper", "PR Desk", "Unattributed", "Other", "30%", "10%", "20%", "40%"]) expect(text).toContain(expected);
    const inspectKeeper = byLabelPrefix(container, "Inspect Keeper:");
    expect(inspectKeeper).toBeTruthy();
    await click(container, inspectKeeper);
    expect(container.textContent).toContain("Keeper · linked work and outcome evidence");
    expect(container.textContent).toContain("ASMA-101 · Live reader");
    expect(container.textContent).toContain("Approve rollout · open · decisions");
    expect(container.textContent).toContain("repo#1 (ASMA-101) · awaiting review · takeover needed");
    expect(container.textContent).toContain("repo#1 · owner asked · started");
    expect(container.textContent).toContain("repo#1 · 3 findings · 1 open · 1 fix");
    expect(container.textContent).toContain("Merged 1 · Qualified 1 · Released 0 · Deployed 1");
  });

  it("switches metric to agent hours, keeps parallel agent time additive and shows unknown when untimed", async () => {
    const view = await mount(<EffortView colors={COLORS} period={period} evidence={evidence()} previousEvidence={null} loading={false} />);
    cleanups.push(view.unmount);
    await click(view.container, byLabelPrefix(view.container, "Show agent hours"));
    expect(byLabel(view.container, "Total 2h agent time")).toBeTruthy();
    expect(view.container.textContent).toContain("Previous period unavailable");
    await view.unmount();
    cleanups.pop();
    const untimedEvidence = evidence();
    untimedEvidence.effort = { ...untimedEvidence.effort!, timed: false, totals: acc(1000, null), roles: [{ role: "Builder (SWE)", ...acc(400, null) }], attribution: [{ key: "other", ...acc(400, null) }], scopes: [{ workstream: null, epic: null, ticket: null, activity: "work", role: "Builder (SWE)", ...acc(400, null) }], series: [] };
    const untimed = await mount(<EffortView colors={COLORS} period={period} evidence={untimedEvidence} loading={false} initialView={{ metric: "agentSeconds" }} />);
    cleanups.push(untimed.unmount);
    expect(byLabel(untimed.container, "Total Agent time unknown")).toBeTruthy();
    expect(untimed.container.textContent).toContain("Agent hours are unavailable because this usage ledger has no recorded active seconds.");
    expect(untimed.container.textContent).toContain("1,000 tokens");
    expect(untimed.container.textContent).toContain("Effort per outcome unavailable");
  });

  it("keeps the account export separate from ledger totals and labels its own denominator and date", async () => {
    const withExport = evidence({ accountExport: { available: true, asOf: READY, denominator: { tokens: 600 }, rows: [{ key: "acct-1", label: "Account 1", tokens: 600 }] } });
    const view = await mount(<EffortView colors={COLORS} period={period} evidence={withExport} loading={false} initialView={{ dimension: "account" }} />);
    cleanups.push(view.unmount);
    const text = view.container.textContent!;
    expect(text).toContain("Account attribution");
    expect(text).toContain("Unlinked ledger total");
    expect(text).toContain("Account export · separate denominator");
    expect(text).toContain("600 tokens");
    expect(text).toContain("Not added to ledger totals.");
    expect(text).toContain("Account tokens are not quota.");
    expect(byLabel(view.container, "Total 1,000 tokens")).toBeTruthy();
  });

  it("surfaces stale partial usage before comparisons and never renders zero totals while loading", async () => {
    const staleEvidence = evidence({ sources: [source("usage", "stale", { partial: true, detail: "Usage ledger is stale." }), source("git", "partial")] });
    const view = await mount(<EffortView colors={COLORS} period={period} evidence={staleEvidence} loading={false} />);
    cleanups.push(view.unmount);
    expect(view.container.textContent).toContain("Usage stale");
    expect(view.container.textContent).toContain("as of");
    expect(view.container.textContent).toContain("Git delivery evidence is partial");
    await view.unmount();
    cleanups.pop();
    const loading = await mount(<EffortView colors={COLORS} period={period} loading />);
    cleanups.push(loading.unmount);
    expect(loading.container.textContent).toContain("Reading effort evidence");
    expect(loading.container.textContent).not.toContain("Total 0 tokens");
    expect(loading.container.textContent).toContain("Usage totals are unavailable; no zero values are shown.");
  });
});

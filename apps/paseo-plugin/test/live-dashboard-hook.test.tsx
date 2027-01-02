import { afterEach, describe, expect, it, vi } from "vitest";
import { LIVE_DASHBOARD_SCHEMA, LIVE_DASHBOARD_SOURCE_IDS, liveDashboardReadSchema, type LiveDashboardQuery, type LiveDashboardRead } from "../shared/live-dashboard";
import { resolvePortfolioPeriod, type PortfolioPeriodSelection } from "../shared/portfolio-period";

const runtime = await vi.hoisted(async () => {
  const { createRequire } = await import("node:module");
  const { resolve } = await import("node:path");
  const renderer = createRequire(resolve(process.env.RENDERER_PACKAGE_JSON ?? "../kontor-prototype/package.json"));
  const tools = createRequire(resolve(process.env.JSDOM_PACKAGE_JSON ?? "../console/package.json"));
  const React = renderer("react");
  const dom = new (tools("jsdom").JSDOM)("<!doctype html><div id='root'></div>", { pretendToBeVisual: true });
  for (const name of ["window", "document", "Node", "ShadowRoot", "requestAnimationFrame", "cancelAnimationFrame"]) {
    vi.stubGlobal(name, name === "window" ? dom.window : dom.window[name]);
  }
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  return { React, dom, createRoot: renderer("react-dom/client").createRoot, native: renderer("react-native-web"), read: null as null | ((input: LiveDashboardQuery) => Promise<unknown>) };
});
vi.mock("react", () => ({ ...runtime.React, default: runtime.React }));
vi.mock("react-native", () => runtime.native);
vi.mock("@getpaseo/plugin/client", () => ({ useRpc: () => (input: LiveDashboardQuery) => runtime.read!(input) }));

import { useLiveDashboardEvidence, toPortfolioEvidence, toPortfolioDeliveryEvidence } from "../client/use-live-dashboard";
import { selectDeliveryInvestment, selectDeliveryTrend } from "../client/portfolio-delivery-model";

const NOW = Date.parse("2026-12-29T11:00:00Z");
const OSLO = "Europe/Oslo";
const AT = new Date(NOW).toISOString().replace(".000Z", "Z");
function readFor(input: LiveDashboardQuery, hostId = input.hostId): LiveDashboardRead {
  const from = input.from ?? new Date(Date.parse(input.to!) - input.hours * 3600_000).toISOString().replace(".000Z", "Z");
  return liveDashboardReadSchema.parse({
    schema: LIVE_DASHBOARD_SCHEMA, hostId, readAt: AT,
    window: { from, to: input.to!, hours: input.hours },
    scope: { project: { key: "ASMA", organization: "Carasent-ASMA", site: "https://carasent.atlassian.net" } },
    sources: LIVE_DASHBOARD_SOURCE_IDS.map((id) => ({
      id, status: "absent", confidence: "unknown", stale: false, partial: false, asOf: null, checkedAt: AT,
      coverage: { basis: "none", from: null, to: null, complete: false, truncated: false, gaps: [] }, detail: null,
    })),
    goals: [], chats: [], decisions: [], events: [], goalsTruncated: false, chatsTruncated: false, decisionsTruncated: false,
    eventsTruncated: false, gapsTruncated: false, gaps: [],
    delivery: { items: [], truncated: false, records: [] },
    review: { asOf: null, items: [], truncated: false },
    desk: { available: false, asOf: null, stale: false, alertsAvailable: false, rows: [] },
    keeper: { available: false, startedAt: null, lost: false, stateTime: null, truncated: false, prs: [] },
    effort: { available: false, timed: false, roles: [], totals: null },
  });
}

type State = ReturnType<typeof useLiveDashboardEvidence>;
function Probe({ selection, enabled = true, online = true, now = NOW, includePrevious = true, onState }: { selection: PortfolioPeriodSelection; enabled?: boolean; online?: boolean; now?: number; includePrevious?: boolean; onState: (state: State) => void }) {
  const state = useLiveDashboardEvidence({ hostId: "host-a", online, selection, timeZone: OSLO, now, enabled, includePrevious });
  onState(state);
  return <div data-testid="probe">{JSON.stringify({ from: state.current?.window.from ?? null, previous: state.previous?.window.from ?? null, loading: state.loading, error: state.error, offline: state.offline })}</div>;
}

async function mount(element: ReturnType<typeof runtime.React.createElement>) {
  const container = runtime.dom.window.document.createElement("div");
  runtime.dom.window.document.body.appendChild(container);
  const root = runtime.createRoot(container);
  await runtime.React.act(async () => { root.render(element); });
  return { container, root, unmount: async () => { await runtime.React.act(async () => { root.unmount(); }); container.remove(); } };
}
const settle = async () => { await runtime.React.act(async () => { await new Promise((resolve) => setTimeout(resolve, 0)); }); };
const cleanups: Array<() => Promise<void>> = [];
afterEach(async () => { await Promise.all(cleanups.splice(0).map((cleanup) => cleanup())); });

describe("live dashboard evidence hook", () => {
  it("requests the exact selected period and adjacent previous period with explicit from/to boundaries", async () => {
    const period = resolvePortfolioPeriod({ kind: "preset", preset: "30d" }, NOW, { timeZone: OSLO });
    const calls: LiveDashboardQuery[] = [];
    runtime.read = async (input) => { calls.push(input); return readFor(input); };
    let state!: State;
    const view = await mount(<Probe selection={{ kind: "preset", preset: "30d" }} onState={(next) => { state = next; }} />);
    cleanups.push(view.unmount);
    await settle();
    expect(calls).toHaveLength(2);
    expect(calls[0]).toMatchObject({ hostId: "host-a", from: new Date(period.from).toISOString(), to: new Date(NOW).toISOString() });
    expect(calls[1]).toMatchObject({ hostId: "host-a", from: new Date(period.previous.from).toISOString(), to: new Date(period.previous.to).toISOString() });
    expect(state.loading).toBe(false);
    expect(state.error).toBeNull();
    expect(state.period.from).toBe(period.from);
    expect(state.current?.window.from).toBe(new Date(period.from).toISOString());
    expect(state.previous?.window.from).toBe(new Date(period.previous.from).toISOString());
    const evidence = toPortfolioEvidence(state.current);
    expect(evidence?.window?.from).toBe(new Date(period.from).toISOString());
    expect(evidence?.sources).toHaveLength(7);
    const combined = toPortfolioDeliveryEvidence(state.current, state.previous);
    expect(combined?.window?.from).toBe(new Date(period.previous.from).toISOString());
    expect(combined?.window?.to).toBe(new Date(NOW).toISOString());
    expect(combined?.effortWindow?.from).toBe(new Date(period.from).toISOString());
    expect(combined?.effortWindow?.to).toBe(new Date(NOW).toISOString());
    await view.unmount();
    cleanups.pop();
    // Mission Control requests only the current period; no previous-period read is made.
    calls.length = 0;
    let currentOnly!: State;
    const mission = await mount(<Probe selection={{ kind: "preset", preset: "30d" }} includePrevious={false} onState={(next) => { currentOnly = next; }} />);
    cleanups.push(mission.unmount);
    await settle();
    expect(calls).toHaveLength(1);
    expect(currentOnly.current?.window.from).toBe(new Date(period.from).toISOString());
    expect(currentOnly.previous).toBeNull();
    expect(currentOnly.loading).toBe(false);
  });

  it("combines current and previous reads for delivery trend while investment uses the selected period effort window", () => {
    const period = resolvePortfolioPeriod({ kind: "preset", preset: "30d" }, NOW, { timeZone: OSLO });
    const base = readFor({ hostId: "host-a", hours: 720, from: new Date(period.from).toISOString(), to: new Date(NOW).toISOString() });
    const priorBase = readFor({ hostId: "host-a", hours: 720, from: new Date(period.previous.from).toISOString(), to: new Date(period.previous.to).toISOString() });
    const ready = (id: string, from: string, to: string) => ({
      id, status: "ready" as const, confidence: "confirmed" as const, stale: false, partial: false, asOf: AT, checkedAt: AT,
      coverage: { basis: "history" as const, from: "2025-01-01T00:00:00Z", to, complete: true, truncated: false, gaps: [] }, detail: null,
    });
    const current = liveDashboardReadSchema.parse({ ...base,
      window: { from: new Date(period.from).toISOString(), to: new Date(NOW).toISOString(), hours: 720 },
      sources: base.sources.map((source) => source.id === "git" || source.id === "usage" ? ready(source.id, "2025-01-01T00:00:00Z", new Date(NOW).toISOString()) : source),
      delivery: { truncated: false, records: [], items: [{ id: "delivery-current", ref: "repo#2", title: "Current merge", state: "merged", scope: { projectKey: null, workstream: null, epic: null }, goalId: null, goalIds: [], chatId: null, chatIds: [], issueKeys: [], openedAt: null, merged: { state: "merged", at: new Date(NOW - 3600_000).toISOString() }, qualified: { state: "unknown", at: null }, released: { state: "unknown", at: null }, deployed: { state: "proven", at: new Date(NOW - 3600_000).toISOString() } }] },
      effort: { available: true, timed: true, roles: [{ role: "Implementation", tokens: 2000, activeSeconds: 1800, requests: 2, cost: 2, unpricedTokens: 0 }], totals: { tokens: 2000, activeSeconds: 1800, requests: 2, cost: 2, unpricedTokens: 0 } },
    });
    const previous = liveDashboardReadSchema.parse({ ...priorBase,
      window: { from: new Date(period.previous.from).toISOString(), to: new Date(period.previous.to).toISOString(), hours: 720 },
      sources: priorBase.sources.map((source) => source.id === "git" ? ready(source.id, "2025-01-01T00:00:00Z", new Date(period.previous.to).toISOString()) : source),
      delivery: { truncated: false, records: [], items: [{ id: "delivery-previous", ref: "repo#1", title: "Previous merge", state: "merged", scope: { projectKey: null, workstream: null, epic: null }, goalId: null, goalIds: [], chatId: null, chatIds: [], issueKeys: [], openedAt: null, merged: { state: "merged", at: new Date(period.previous.from + 3600_000).toISOString() }, qualified: { state: "unknown", at: null }, released: { state: "unknown", at: null }, deployed: { state: "proven", at: new Date(period.previous.from + 3600_000).toISOString() } }] },
      effort: { available: false, timed: false, roles: [], totals: null },
    });
    const combined = toPortfolioDeliveryEvidence(current, previous)!;
    expect(combined.window?.from).toBe(new Date(period.previous.from).toISOString());
    expect(combined.effortWindow).toEqual({ from: new Date(period.from).toISOString(), to: new Date(NOW).toISOString() });
    expect(combined.delivery?.items?.map((item) => item.id)).toEqual(["delivery-current", "delivery-previous"]);
    const trend = selectDeliveryTrend({ entries: [], reads: {}, directory: {}, now: NOW, timeZone: OSLO, evidence: combined }, period);
    expect(trend.current.count).toBe(1);
    expect(trend.previous.count).toBe(1);
    const investment = selectDeliveryInvestment(combined, period);
    expect(investment).toMatchObject({ status: "available", tokens: 2000, activeSeconds: 1800 });
    // Without the combined effort window the wider delivery read remains unknown for investment (no false period claim).
    const withoutEffortWindow = { ...combined, effortWindow: undefined };
    expect(selectDeliveryInvestment(withoutEffortWindow, period).status).toBe("unknown");
  });

  it("discards a delayed response after the period changes and rejects mismatched host/window payloads", async () => {
    const slow = resolvePortfolioPeriod({ kind: "preset", preset: "30d" }, NOW, { timeZone: OSLO });
    let releaseSlow!: (value: LiveDashboardRead) => void;
    const slowPromise = new Promise<LiveDashboardRead>((resolve) => { releaseSlow = resolve; });
    const calls: LiveDashboardQuery[] = [];
    runtime.read = async (input) => {
      calls.push(input);
      if (input.from === new Date(slow.from).toISOString()) return slowPromise;
      return readFor(input);
    };
    let state!: State;
    const view = await mount(<Probe selection={{ kind: "preset", preset: "30d" }} onState={(next) => { state = next; }} />);
    cleanups.push(view.unmount);
    expect(state.loading).toBe(true);
    const fast = resolvePortfolioPeriod({ kind: "preset", preset: "24h" }, NOW, { timeZone: OSLO });
    await runtime.React.act(async () => { view.root.render(<Probe selection={{ kind: "preset", preset: "24h" }} onState={(next) => { state = next; }} />); });
    await settle();
    expect(state.current?.window.from).toBe(new Date(fast.from).toISOString());
    expect(state.previous?.window.from).toBe(new Date(fast.previous.from).toISOString());
    // The old 30-day response arrives late; it must not overwrite the selected 24h period.
    await runtime.React.act(async () => { releaseSlow(readFor({ hostId: "host-a", hours: 720, from: new Date(slow.from).toISOString(), to: new Date(slow.to).toISOString() })); await slowPromise; });
    await settle();
    expect(state.current?.window.from).toBe(new Date(fast.from).toISOString());

    runtime.read = async (input) => readFor(input, "another-host");
    await runtime.React.act(async () => { view.root.render(<Probe selection={{ kind: "preset", preset: "7d" }} onState={(next) => { state = next; }} />); });
    await settle();
    expect(state.current ?? null).toBeNull();
    expect(state.loading).toBe(false);
    expect(state.error).toContain("unavailable or did not match");
  });

  it("does not call the reader while disabled or offline and stays explicit without zero values", async () => {
    const calls: LiveDashboardQuery[] = [];
    runtime.read = async (input) => { calls.push(input); return readFor(input); };
    let state!: State;
    const offline = await mount(<Probe selection={{ kind: "preset", preset: "30d" }} online={false} onState={(next) => { state = next; }} />);
    cleanups.push(offline.unmount);
    await settle();
    expect(calls).toHaveLength(0);
    expect(state.offline).toBe(true);
    expect(state.loading).toBe(false);
    expect(state.current).toBeUndefined();
    await offline.unmount();
    cleanups.pop();
    const disabled = await mount(<Probe selection={{ kind: "preset", preset: "30d" }} enabled={false} onState={(next) => { state = next; }} />);
    cleanups.push(disabled.unmount);
    await settle();
    expect(calls).toHaveLength(0);
    expect(state.current).toBeUndefined();
  });


});

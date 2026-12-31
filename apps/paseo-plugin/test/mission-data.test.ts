import { describe, expect, it } from "vitest";
import { band, threads, timeline, hourly } from "../client/mission-data";
import { primaryDestinations, destinationLabel, INITIAL_ROUTE, DESTINATIONS, navigate, goBack, tabScope } from "../client/navigation-state";
import { sessionEntry } from "./session-fixtures";

describe("Mission Control and Portfolio", () => {
  it("keeps the host entry and puts both pages first at every size", () => {
    expect(destinationLabel(INITIAL_ROUTE.tab)).toBe("Mission Control");
    expect(primaryDestinations(true, 320).map(destinationLabel)).toEqual(["Mission Control", "Portfolio"]);
    expect(primaryDestinations(true, 390).map(destinationLabel)).toEqual(["Mission Control", "Portfolio", "Sessions"]);
    expect(primaryDestinations(false, 448).map(destinationLabel)).toEqual(["Mission Control", "Portfolio", "Sessions"]);
    expect(primaryDestinations(false, 1440).map(destinationLabel)).toEqual(["Mission Control", "Portfolio", "Sessions", "Plan", "Board", "Graph"]);
    expect(DESTINATIONS).toContain("Tokenomics");
    expect(DESTINATIONS).toContain("Delivery");
  });
  it("restores the correct scoped landing page when navigating back", () => {
    const host = "dashboard-test";
    const before = navigate(host, { ...INITIAL_ROUTE, projectId: "one", epicKey: "EX-7" });
    const next = navigate(host, { tab: "Portfolio", ...tabScope(host, "Portfolio") });
    expect(next).toMatchObject({ projectId: "one", epicKey: "EX-7" });
    expect(goBack(host)).toEqual(before);
  });
  it("orders by urgent child, then failure before activity, without counting duplicates or archived chats", () => {
    const lead = sessionEntry("lead");
    const child = { ...sessionEntry("qa", { pendingPermissionCount: 1 }), parentAgentId: lead.id };
    const list = threads([sessionEntry("run", { status: "running" }), child, lead, child,
      sessionEntry("broken", { status: "error" }), sessionEntry("gone", { archivedAt: "2026-12-20T12:00:00Z" })]);
    expect(list.map(t => t.root.id)).toEqual(["lead", "broken", "run"]);
    expect(list[0]?.members).toHaveLength(2);
    expect(list[0]?.next.id).toBe("qa");
    expect(list[0]?.band).toBe("Needs you");
    // An urgent child can arrive after its lead in the directory.
    expect(threads([lead, child])).toMatchObject([{ root: { id: "lead" }, next: { id: "qa" }, band: "Needs you" }]);
  });
  it("does not manufacture links for missing parents or cycles", () => {
    const child = (id: string, parentAgentId: string) => ({ ...sessionEntry(id), parentAgentId });
    const list = threads([child("a","b"), child("b","a"), child("c","gone")]);
    expect(list.map(x => x.root.id).sort()).toEqual(["a","b","c"]);
    expect(band(sessionEntry("old", { requiresAttention: true, attentionReason: "error" }))).toBe("Quiet");
  });
  it("plots each retained timestamp once, excludes metadata changes and buckets shared edges once", () => {
    const end = Date.parse("2026-12-30T12:00:00Z");
    const item = { ...sessionEntry("work", { createdAt: "2026-12-29T12:00:00Z", updatedAt: "2026-12-30T11:48:00Z",
      activeTurnStartedAt: "2026-12-30T12:00:00Z" }), lastUserMessageAt: "2026-12-30T11:00:00Z", attentionTimestamp: "2026-12-30" };
    const events = timeline([item,item],end);
    expect(events.map(x => x.label)).toEqual(["Turn started", "Latest prompt"]);
    expect(hourly(events,end).slice(-3)).toEqual([0,1,1]);
    expect(timeline([item],end,end-3600000)).toHaveLength(1);
  });
});

it("does not rank a date-only stamp as a timed intervention", () => {
  const a = { ...sessionEntry("a"), attentionTimestamp: "2026-12-28T00:03:00Z" };
  const b = { ...sessionEntry("b"), attentionTimestamp: "2026-12-30" };
  expect(threads([b, a]).map(t => t.root.id)).toEqual(["a", "b"]);
});

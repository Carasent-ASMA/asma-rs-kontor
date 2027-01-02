import { describe, expect, it } from "vitest";
import { band, bandLabel, evidenceTime, threads, timeline, hourly } from "../client/mission-data";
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

it("treats reported running background work as running, while a non-running heartbeat stays quiet", () => {
  const running = sessionEntry("bg", { status: "idle", backgroundWork: { count: 2, runningCount: 2 } });
  const waiting = sessionEntry("heartbeat", { status: "idle", backgroundWork: { count: 1, runningCount: 0 } });
  expect(band(running)).toBe("Running");
  expect(bandLabel(running)).toBe("Running");
  expect(band(waiting)).toBe("Quiet");
});

it("keeps a finished unread turn distinct from a current failure", () => {
  const finished = sessionEntry("done", { requiresAttention: true, attentionReason: "finished" });
  const failed = sessionEntry("failed", { status: "error", requiresAttention: true, attentionReason: "error" });
  expect(band(finished)).toBe("Review");
  expect(bandLabel(finished)).toBe("Turn finished");
  expect(band(failed)).toBe("Errors");
  expect(bandLabel(failed)).toBe("At risk");
  expect(bandLabel(sessionEntry("attention", { requiresAttention: true }))).toBe("Attention");
});

it("ranks the newest chats first in every band so a recent chat is not hidden behind More groups", () => {
  const running = ["a", "b", "c", "d", "e", "f", "z-newest"].map(id =>
    sessionEntry(id, { status: "running", updatedAt: id === "z-newest" ? "2026-12-31T08:00:00Z" : "2026-01-01T00:00:00Z" }));
  expect(threads(running)[0]?.root.id).toBe("z-newest");
  expect(threads(running).slice(0, 5).map(t => t.root.id)).toContain("z-newest");
  const quiet = ["a", "b", "z-newest"].map(id =>
    sessionEntry(id, { status: "idle", updatedAt: id === "z-newest" ? "2026-12-31T08:00:00Z" : "2026-01-01T00:00:00Z" }));
  expect(threads(quiet)[0]?.root.id).toBe("z-newest");
});

it("uses the newest directory or entry timestamp as evidence, including live updates after the full read", () => {
  const walked = Date.parse("2026-12-31T08:00:00Z");
  const live = { ...sessionEntry("live", { updatedAt: "2026-12-31T10:00:00Z" }), attentionTimestamp: "2026-12-31T10:00:00Z" };
  expect(evidenceTime([live], { lastUpdatedAt: walked })).toBe(Date.parse("2026-12-31T10:00:00Z"));
  expect(evidenceTime([sessionEntry("old")], { lastUpdatedAt: walked })).toBe(walked);
  expect(evidenceTime([live], { lastUpdatedAt: walked, directKnownThrough: Date.parse("2026-12-31T10:05:00Z") })).toBe(Date.parse("2026-12-31T10:05:00Z"));
  expect(evidenceTime([{ ...sessionEntry("date-only"), updatedAt: "2026-12-30", createdAt: "2026-12-29" }], { lastUpdatedAt: null })).toBeNull();
  expect(evidenceTime([{ ...sessionEntry("prompt"), lastUserMessageAt: "2026-12-31T10:10:00Z" }], { lastUpdatedAt: walked })).toBe(Date.parse("2026-12-31T10:10:00Z"));
  expect(evidenceTime([sessionEntry("turn", { activeTurnStartedAt: "2026-12-31T10:20:00Z" })], { lastUpdatedAt: walked })).toBe(Date.parse("2026-12-31T10:20:00Z"));
  expect(evidenceTime([sessionEntry("created", { createdAt: "2026-12-31T10:30:00Z" })], { lastUpdatedAt: walked })).toBe(Date.parse("2026-12-31T10:30:00Z"));
  expect(evidenceTime([], { lastUpdatedAt: walked, sourceAsOf: "2026-12-31T09:00:00Z" })).toBe(Date.parse("2026-12-31T09:00:00Z"));
});

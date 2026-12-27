import { describe, expect, it } from "vitest";
import { usageLedgerSchema, usageView, usageViewSchema } from "../shared/usage-ledger";
import { tokenomicsQuerySchema } from "../shared/tokenomics";
import {
  deriveRoleTiming,
  deriveStageTiming,
  formatElapsedSeconds,
  formatRoleSeconds,
  formatRoleShare,
  formatStageMinutes,
  formatStageRange,
  formatStageShortTime,
  formatStageTime,
  livePrOpenToMergeSeconds,
  liveRoleTimingSchema,
  liveTicketTimelineSchema,
  liveTimelinesSchema,
  medianMinutes,
  parseTimestamp,
  ROLE_TIME_OVERFLOW_KEY,
  roleTimeLabel,
  roleTimeOrder,
  STAGE_KEYS,
  stageTimingSchema,
  unionMinutes,
  type StageScope,
  type StageTiming,
} from "../shared/tokenomics-stages";
import { usageLedgerFixture } from "./fixtures/usage-ledger";
import { usageStagesFixture, usageStagesLedgerFixture } from "./fixtures/usage-stages";

const period = { from: "2026-11-01", to: "2026-11-30" };
const scope = (path: StageScope["path"] = [], range = period): StageScope => ({ path, period: range });
const derive = (path: StageScope["path"] = [], range = period, data: StageTiming = usageStagesFixture()) => deriveStageTiming(data, scope(path, range));
const stage = (summary: ReturnType<typeof derive>, key: (typeof STAGE_KEYS)[number]) => summary.ticketStages.find((row) => row.stage === key)!;
const prMetric = (summary: ReturnType<typeof derive>, key: "opened-to-merge" | "merge-to-release") => summary.prMetrics.find((row) => row.key === key)!;

describe("Time by stage accounting", () => {
  it("computes honest medians, counts and distinct scales over the full synthetic scope", () => {
    const summary = derive();
    expect(summary.unsupportedScope).toBe(false);
    expect(summary.ticketCount).toBe(5);
    expect(summary.prCount).toBe(6);
    expect(stage(summary, "lsa")).toEqual({ stage: "lsa", label: "LSA", medianMinutes: 105, count: 4, total: 5 });
    expect(stage(summary, "implementation")).toEqual({ stage: "implementation", label: "Implementation", medianMinutes: 240, count: 5, total: 5 });
    expect(stage(summary, "qa")).toEqual({ stage: "qa", label: "QA", medianMinutes: 105, count: 4, total: 5 });
    expect(prMetric(summary, "opened-to-merge")).toMatchObject({ medianMinutes: 1440, count: 5, total: 6 });
    expect(prMetric(summary, "merge-to-release")).toMatchObject({ medianMinutes: 1310, count: 4, total: 6 });
    expect(summary.ticketScaleMaxMinutes).toBe(240);
    expect(summary.prScaleMaxMinutes).toBe(1440);
    expect(summary.coverage).toEqual({ tickets: 5, lsa: 4, implementation: 5, qa: 4, prs: 6, mergedPrs: 5, verifiedReleasePrs: 4, mergedWithoutRelease: 1, unmergedPrs: 1 });
  });

  it("shows two QA rounds, an overlap and a wait without adding overlapping clocks", () => {
    const ticket = derive([{ by: "ticket", value: "DEMO-2" }]).tickets[0]!;
    expect(ticket.stageMinutes).toEqual({ lsa: 90, implementation: 240, qa: 135 });
    expect(ticket.stageSpans.filter((span) => span.stage === "qa").map((span) => span.label)).toEqual(["QA round 1", "QA round 2"]);
    expect(ticket.overlaps).toHaveLength(1);
    expect(ticket.overlaps[0]).toMatchObject({ aLabel: "Implementation fix (QA 1)", bLabel: "QA round 2", minutes: 30 });
    expect(ticket.waits).toEqual([{ startMs: Date.parse("2026-11-09T10:15:00Z"), endMs: Date.parse("2026-11-10T09:00:00Z"), minutes: 1365, activeMinutes: 30, label: "Wait between QA rounds" }]);
    expect(ticket.prs.map((pr) => [pr.ref, pr.openToMergeMinutes, pr.mergeToReleaseMinutes])).toEqual([
      ["demo-repo#14", 2600, 1480],
      ["demo-repo#15", 240, 1140],
    ]);
    expect(ticket.releases).toEqual([{ tag: "v1.8.0", verifiedAtMs: Date.parse("2026-11-14T10:00:00Z"), evidence: "Release checklist signed", prRefs: ["demo-repo#14", "demo-repo#15"] }]);
    expect(ticket.missingReleases).toEqual([]);
    expect(ticket.timelineMinMs).toBe(Date.parse("2026-11-03T09:10:00Z"));
    expect(ticket.timelineMaxMs).toBe(Date.parse("2026-11-14T10:00:00Z"));
  });

  it("unions overlapping intervals inside a stage and never sums them", () => {
    expect(unionMinutes([{ start: "2026-11-10T09:00:00Z", end: "2026-11-10T10:00:00Z" }, { start: "2026-11-10T09:30:00Z", end: "2026-11-10T10:30:00Z" }])).toBe(90);
    const data = usageStagesFixture(), hero = data.tickets.find((ticket) => ticket.key === "DEMO-2")!;
    hero.stages.qa = [
      { start: "2026-11-09T09:00:00Z", end: "2026-11-09T10:15:00Z", label: "QA round 1" },
      { start: "2026-11-09T10:00:00Z", end: "2026-11-09T11:00:00Z", label: "QA round 2" },
    ];
    const ticket = deriveStageTiming(stageTimingSchema.parse(data), scope([{ by: "ticket", value: "DEMO-2" }])).tickets[0]!;
    const naiveSum = 75 + 60;
    expect(ticket.stageMinutes.qa).toBe(120);
    expect(ticket.stageMinutes.qa).not.toBe(naiveSum);
    expect(ticket.overlaps).toEqual([expect.objectContaining({ aLabel: "QA round 1", bLabel: "QA round 2", minutes: 15 })]);
  });

  it("keeps epic-only LSA separate from every ticket stage median", () => {
    const summary = derive();
    expect(summary.epicOnlyLsa).toEqual([{ epic: "DEMO-1", ws: "build", minutes: 240, spans: 2 }]);
    expect(stage(summary, "lsa").medianMinutes).toBe(105);
    expect(stage(summary, "lsa").count).toBe(4);
    const ticket = derive([{ by: "ticket", value: "DEMO-2" }]);
    expect(ticket.epicOnlyLsa).toEqual([{ epic: "DEMO-1", ws: "build", minutes: 240, spans: 2 }]);
    expect(stage(ticket, "lsa")).toMatchObject({ medianMinutes: 90, count: 1, total: 1 });
    expect(derive([{ by: "ws", value: "review" }]).epicOnlyLsa).toEqual([]);
  });

  it("labels missing release evidence and never substitutes zero for a missing stage, merge or release", () => {
    const missing = derive([{ by: "ticket", value: "DEMO-3" }]);
    expect(stage(missing, "lsa")).toMatchObject({ medianMinutes: 60, count: 1, total: 1 });
    expect(prMetric(missing, "opened-to-merge")).toMatchObject({ medianMinutes: 1620, count: 1, total: 1 });
    expect(prMetric(missing, "merge-to-release")).toMatchObject({ medianMinutes: null, count: 0, total: 1 });
    expect(missing.prScaleMaxMinutes).toBe(1620);
    const ticket = missing.tickets[0]!;
    expect(ticket.missingReleases.map((pr) => pr.ref)).toEqual(["demo-repo#16"]);
    expect(ticket.releases).toEqual([]);
    expect(ticket.chips).toContain("No release evidence");
    expect(missing.coverage).toMatchObject({ mergedPrs: 1, verifiedReleasePrs: 0, mergedWithoutRelease: 1 });

    const recent = derive([], { from: "2026-11-24", to: "2026-11-30" });
    expect(recent.ticketCount).toBe(1);
    expect(recent.tickets[0]!.key).toBe("DEMO-6");
    expect(stage(recent, "qa")).toMatchObject({ medianMinutes: null, count: 0, total: 1 });
    expect(prMetric(recent, "opened-to-merge")).toMatchObject({ medianMinutes: null, count: 0, total: 1 });
    expect(prMetric(recent, "merge-to-release")).toMatchObject({ medianMinutes: null, count: 0, total: 1 });
    expect(recent.tickets[0]!.chips).toEqual(expect.arrayContaining(["No QA evidence", "PR not merged"]));
    expect(recent.tickets[0]!.unmergedPrs.map((pr) => pr.ref)).toEqual(["demo-repo#19"]);
    expect(recent.tickets[0]!.timelineMaxMs).toBe(Date.parse("2026-11-30T16:00:00Z"));
  });

  it("scopes to workstreams, epics and tickets and follows the Overview period", () => {
    const build = derive([{ by: "ws", value: "build" }]);
    expect(build.ticketCount).toBe(3);
    expect(stage(build, "lsa")).toMatchObject({ medianMinutes: 75, count: 2, total: 3 });
    expect(stage(build, "implementation")).toMatchObject({ medianMinutes: 240, count: 3, total: 3 });
    expect(stage(build, "qa")).toMatchObject({ medianMinutes: 120, count: 3, total: 3 });
    expect(prMetric(build, "opened-to-merge")).toMatchObject({ medianMinutes: 930, count: 4, total: 4 });
    expect(prMetric(build, "merge-to-release")).toMatchObject({ medianMinutes: 1140, count: 3, total: 4 });
    expect(build.coverage).toMatchObject({ prs: 4, mergedPrs: 4, verifiedReleasePrs: 3, mergedWithoutRelease: 1, unmergedPrs: 0 });

    const epic = derive([{ by: "ws", value: "build" }, { by: "epic", value: "DEMO-1" }]);
    expect(epic.ticketCount).toBe(3);
    expect(epic.epicOnlyLsa).toEqual([{ epic: "DEMO-1", ws: "build", minutes: 240, spans: 2 }]);

    const review = derive([{ by: "ws", value: "review" }]);
    expect(review.tickets.map((ticket) => ticket.key)).toEqual(["DEMO-5", "DEMO-6"]);
    expect(stage(review, "lsa")).toMatchObject({ medianMinutes: 150, count: 2, total: 2 });
    expect(stage(review, "qa")).toMatchObject({ medianMinutes: 90, count: 1, total: 2 });
    expect(prMetric(review, "opened-to-merge")).toMatchObject({ medianMinutes: 1440, count: 1, total: 2 });
    expect(prMetric(review, "merge-to-release")).toMatchObject({ medianMinutes: 1620, count: 1, total: 2 });
    expect(derive([{ by: "ws", value: "review" }, { by: "epic", value: "" }]).ticketCount).toBe(2);

    const view = usageView(usageLedgerFixture(), tokenomicsQuerySchema.parse({ page: "ledger", usage: { period: "30" } }), "fixture", undefined, Date.parse("2026-11-30T18:00:00Z"));
    expect(view.period).toMatchObject({ from: "2026-11-01", to: "2026-11-30" });
    expect(deriveStageTiming(usageStagesFixture(), { path: [], period: { from: view.period.from, to: view.period.to } }).ticketCount).toBe(5);
  });

  it("gives an empty state for a period without activity and leaves unsupported drilldowns explicit", () => {
    const empty = derive([], { from: "2026-11-22", to: "2026-11-22" });
    expect(empty.tickets).toEqual([]);
    expect(empty.ticketCount).toBe(0);
    expect(empty.epicOnlyLsa).toEqual([]);
    expect(empty.coverage).toEqual({ tickets: 0, lsa: 0, implementation: 0, qa: 0, prs: 0, mergedPrs: 0, verifiedReleasePrs: 0, mergedWithoutRelease: 0, unmergedPrs: 0 });
    expect(empty.ticketStages.every((row) => row.medianMinutes === null && row.total === 0)).toBe(true);
    const role = derive([{ by: "role", value: "SWE" }]);
    expect(role).toMatchObject({ unsupportedScope: true, unsupportedBy: "role", tickets: [], ticketCount: 0, epicOnlyLsa: [] });
  });

  it("formats durations and exact UTC times in text units", () => {
    expect([105, 240, 1440, 1310, 30, 1365, 0, null].map(formatStageMinutes)).toEqual(["1 h 45 m", "4 h", "24 h", "21 h 50 m", "30 m", "22 h 45 m", "0 m", "—"]);
    expect([1, 2, 3, 4].map((n) => medianMinutes([1, 2, 3, 4].slice(0, n)))).toEqual([1, 1.5, 2, 2.5]);
    expect(medianMinutes([])).toBeNull();
    expect(formatStageTime(Date.parse("2026-11-13T09:20:00Z"))).toBe("13 Nov 2026, 09:20 UTC");
    expect(formatStageShortTime(Date.parse("2026-11-13T09:20:00Z"))).toBe("13 Nov, 09:20");
    expect(formatStageRange(Date.parse("2026-11-09T09:00:00Z"), Date.parse("2026-11-09T10:15:00Z"))).toBe("9 Nov 2026, 09:00–10:15 UTC");
    expect(formatStageRange(Date.parse("2026-11-09T10:15:00Z"), Date.parse("2026-11-10T09:00:00Z"))).toBe("9 Nov 2026, 10:15 UTC → 10 Nov 2026, 09:00 UTC");
  });

  it("rejects malformed spans, release order and duplicate identities", () => {
    const data = usageStagesFixture();
    expect(stageTimingSchema.safeParse(data).success).toBe(true);
    const backwards = structuredClone(data); backwards.tickets[0]!.stages.lsa[0]!.end = "2026-11-03T09:00:00Z";
    expect(stageTimingSchema.safeParse(backwards).success).toBe(false);
    const releaseBeforeMerge = structuredClone(data); releaseBeforeMerge.tickets[0]!.prs[0]!.release!.verifiedAt = "2026-11-12T09:00:00Z";
    expect(stageTimingSchema.safeParse(releaseBeforeMerge).success).toBe(false);
    const releaseWithoutMerge = structuredClone(data); releaseWithoutMerge.tickets[2]!.prs[0]!.release = { tag: "v1", verifiedAt: "2026-11-14T10:00:00Z", evidence: "none" };
    releaseWithoutMerge.tickets[2]!.prs[0]!.mergedAt = null;
    expect(stageTimingSchema.safeParse(releaseWithoutMerge).success).toBe(false);
    const duplicatePr = structuredClone(data); duplicatePr.tickets[1]!.prs[0]!.ref = "demo-repo#14";
    expect(stageTimingSchema.safeParse(duplicatePr).success).toBe(false);
  });

  it("leaves the live usage view without stage proposal data", () => {
    const view = usageView(usageLedgerFixture(), tokenomicsQuerySchema.parse({ page: "ledger" }), "live", undefined, Date.parse("2026-11-30T18:00:00Z"));
    expect(view).not.toHaveProperty("stages");
  });
});

describe("Role time by delivery row", () => {
  const roleData = () => usageStagesFixture();
  const roleScope = (path: StageScope["path"] = [], range = period, group = "ws") => deriveRoleTiming(roleData(), { path, period: range, group });

  it("uses active seconds per role with a stable order and a shared scope scale", () => {
    const summary = roleScope();
    expect(summary).toMatchObject({ supported: true, unsupportedBy: null, rowsSupported: true, hasRoleTime: true });
    expect(summary.roleOrder).toEqual(["LSA", "SWE", "QA", "REV", "TPM", "DIRECT"]);
    expect(summary.scaleMaxSeconds).toBe(142200);
    expect(summary.scope).toMatchObject({
      totalSeconds: 142200,
      roleSeconds: { LSA: 41400, SWE: 66600, QA: 24300, REV: 8400, TPM: 900, DIRECT: 600 },
      epicOnlySeconds: 14400,
      epicOnlyRoles: { LSA: 14400 },
      unattributedSeconds: 600,
      unattributedRoles: { DIRECT: 600 },
    });
    expect(summary.rows.build).toMatchObject({
      totalSeconds: 91200,
      roleSeconds: { LSA: 23400, SWE: 43200, QA: 18900, REV: 4800, TPM: 900 },
      epicOnlySeconds: 14400,
      unattributedSeconds: 0,
    });
    expect(summary.rows.review).toMatchObject({
      totalSeconds: 50400,
      roleSeconds: { LSA: 18000, SWE: 23400, QA: 5400, REV: 3600 },
      epicOnlySeconds: 0,
      unattributedSeconds: 0,
    });
    expect(summary.rows[""]).toMatchObject({ totalSeconds: 600, roleSeconds: { DIRECT: 600 }, unattributedSeconds: 600 });
    expect(Object.values(summary.rows).reduce((total, row) => total + row.totalSeconds, 0)).toBe(summary.scope.totalSeconds);
  });

  it("keeps epic-only LSA and unattributed time at their own level without adding them to child rows", () => {
    const epics = roleScope([], period, "epic");
    expect(epics.rows["DEMO-1"]!.totalSeconds).toBe(91200);
    expect(epics.rows["DEMO-1"]!.epicOnlySeconds).toBe(14400);
    expect(epics.rows[""]!.totalSeconds).toBe(51000);
    expect(epics.rows[""]!.unattributedSeconds).toBe(600);
    const tickets = roleScope([{ by: "ws", value: "build" }, { by: "epic", value: "DEMO-1" }], period, "ticket");
    expect(tickets.rows["DEMO-2"]!.totalSeconds).toBe(30900);
    expect(tickets.rows["DEMO-3"]!.totalSeconds).toBe(19200);
    expect(tickets.rows["DEMO-4"]!.totalSeconds).toBe(26700);
    expect(tickets.rows["DEMO-4"]!.roleSeconds.LSA).toBeUndefined();
    expect(tickets.rows["DEMO-2"]!.roleSeconds.REV).toBe(2100);
    expect(tickets.rows[""]).toMatchObject({ totalSeconds: 14400, roleSeconds: { LSA: 14400 }, epicOnlySeconds: 14400 });
    expect(Object.entries(tickets.rows).filter(([key]) => key !== "").reduce((total, [, row]) => total + row.totalSeconds, 0)).toBe(91200 - 14400);
    const directTickets = roleScope([], period, "ticket");
    expect(directTickets.rows[""]).toMatchObject({ totalSeconds: 16800, epicOnlySeconds: 14400, unattributedSeconds: 600, roleSeconds: { LSA: 14400, REV: 1800, DIRECT: 600 } });
  });

  it("follows the selected period and keeps a selected ticket scope above sessions", () => {
    const week = roleScope([], { from: "2026-11-24", to: "2026-11-30" });
    expect(week.roleOrder).toEqual(["LSA", "SWE", "QA", "REV", "TPM", "DIRECT"]);
    expect(week.scope.totalSeconds).toBe(25800);
    expect(week.scope.roleSeconds).toEqual({ LSA: 10800, SWE: 14400, DIRECT: 600 });
    expect(week.rows.build).toBeUndefined();
    expect(week.rows.review).toMatchObject({ totalSeconds: 25200, roleSeconds: { LSA: 10800, SWE: 14400 } });
    expect(week.rows[""]).toMatchObject({ totalSeconds: 600, roleSeconds: { DIRECT: 600 } });
    expect(week.scaleMaxSeconds).toBe(25800);
    const today = roleScope([], { from: "2026-11-30", to: "2026-11-30" });
    expect(today.scope.totalSeconds).toBe(600);
    expect(today.scope.roleSeconds).toEqual({ DIRECT: 600 });
    expect(today.rows.review).toBeUndefined();
    const selected = roleScope([{ by: "ticket", value: "DEMO-2" }], period, "session");
    expect(selected).toMatchObject({ supported: true, rowsSupported: false, scaleMaxSeconds: 30900 });
    expect(selected.rows).toEqual({});
    expect(selected.scope.totalSeconds).toBe(30900);
    expect(selected.scope.roleSeconds).toMatchObject({ LSA: 5400, SWE: 14400, QA: 8100, REV: 2100, TPM: 900 });
    const missing = roleScope([{ by: "ticket", value: "DEMO-6" }], { from: "2026-11-24", to: "2026-11-30" }, "session");
    expect(missing.scope.roleSeconds.QA).toBeUndefined();
    expect(missing.scope.roleSeconds.REV).toBeUndefined();
  });

  it("reconciles every row and the scope with the staged ledger's Agent hours across periods and groupings", () => {
    const cases: { period: string; group: "ws" | "epic" | "ticket"; path: { by: "ws" | "epic" | "ticket"; value: string }[] }[] = [
      { period: "30", group: "ws", path: [] },
      { period: "30", group: "epic", path: [] },
      { period: "30", group: "ticket", path: [] },
      { period: "7", group: "ws", path: [] },
      { period: "1", group: "ws", path: [] },
      { period: "30", group: "ticket", path: [{ by: "ws", value: "build" }, { by: "epic", value: "DEMO-1" }] },
      { period: "30", group: "epic", path: [{ by: "ws", value: "review" }] },
      { period: "30", group: "ws", path: [{ by: "ticket", value: "DEMO-2" }] },
    ];
    for (const item of cases) {
      const query = tokenomicsQuerySchema.parse({ page: "ledger", usage: { period: item.period, measure: "act", split: "role", by: item.group, path: item.path } });
      const view = usageView(usageStagesLedgerFixture(), query, "fixture", undefined, Date.parse("2026-11-30T18:00:00Z"));
      const summary = deriveRoleTiming(usageStagesFixture(), { path: query.usage.path, period: { from: view.period.from, to: view.period.to }, group: item.group });
      expect(summary.scope.totalSeconds, `${item.period}/${item.group}`).toBe(Math.round(view.totals.hours * 3600));
      for (const row of view.rows) expect(summary.rows[row.key]?.totalSeconds, `${item.period}/${item.group}/${row.key}`).toBe(Math.round(row.totals.hours * 3600));
      const summed = Object.values(summary.rows).reduce((total, row) => total + row.totalSeconds, 0);
      if (summary.rowsSupported) expect(summed, `${item.period}/${item.group} rows sum`).toBe(summary.scope.totalSeconds);
    }
  });

  it("labels roles clearly, formats exact time and share, and marks missing roles", () => {
    expect(["LSA", "SWE", "QA", "REV", "TPM", "AUD", "ADAM", "DIRECT"].map(roleTimeLabel)).toEqual(["LSA", "Implementation", "QA", "PR review", "TPM", "Audit", "Adam", "Direct chat"]);
    expect(roleTimeOrder(["REV", "custom", "SWE", "LSA", "QA"])).toEqual(["LSA", "SWE", "QA", "REV", "custom"]);
    expect([0, 45, 60, 5400, 14400, 142200, null, undefined].map(formatRoleSeconds)).toEqual(["0 m", "45 s", "1 m", "1 h 30 m", "4 h", "39 h 30 m", "—", "—"]);
    expect([0.4, 0.9999999999999999, 1, 1.4, 59.4, 59.6, 59.99999999999999, 60, 60.00000000000001, 3599.9999999999995, 3600, Number.NaN, Number.POSITIVE_INFINITY].map(formatRoleSeconds))
      .toEqual(["<1 s", "<1 s", "1 s", "1 s", "59 s", "1 m", "1 m", "1 m", "1 m", "1 h", "1 h", "—", "—"]);
    expect(formatRoleShare(4500, 30900)).toBe("15%");
    expect(formatRoleShare(900, 91200)).toBe("<1%");
    expect(formatRoleShare(10, 10)).toBe("100%");
    expect(formatRoleShare(undefined, 100)).toBe("—");
    expect(formatRoleShare(0, 0)).toBe("—");
    expect(roleScope([{ by: "role", value: "SWE" }], period, "role")).toMatchObject({ supported: false, unsupportedBy: "role", rowsSupported: false, scope: { totalSeconds: 0 }, rows: {} });
  });

  it("scopes synthetic role detail and labels to the matched period and path when the ledger exceeds the detail cap", () => {
    const build = (roleTime: StageTiming["roleTime"]) => stageTimingSchema.parse({ ...usageStagesFixture(), roleTime });
    const outside = Array.from({ length: 512 }, (_, index) => ({
      at: "2026-10-15T10:00:00Z", ws: "build", epic: "DEMO-1", ticket: "DEMO-2", role: `outside-${String(index).padStart(3, "0")}`, seconds: 60,
    }));
    const matching = { at: "2026-11-10T10:00:00Z", ws: "build", epic: "DEMO-1", ticket: "DEMO-2", role: "zzz-matching", seconds: 73 };
    const summary = deriveRoleTiming(build([...outside, matching]), { path: [], period, group: "ws" });
    expect(summary.scope.totalSeconds).toBe(73);
    expect(summary.scope.roleSeconds).toEqual({ "zzz-matching": 73 });
    expect(summary.rows.build).toMatchObject({ totalSeconds: 73, roleSeconds: { "zzz-matching": 73 } });
    expect(summary.roleOverflow).toBe(0);
    expect(summary.roleOrder).toEqual(["zzz-matching"]);
    expect(summary.roleLabels).toEqual({ "zzz-matching": "zzz-matching" });
    expect(JSON.stringify(summary)).not.toContain("Other roles");
    const otherTicket = { at: "2026-11-10T11:00:00Z", ws: "build", epic: "DEMO-1", ticket: "DEMO-3", role: "aaa-other", seconds: 11 };
    const selectedTicket = deriveRoleTiming(build([...outside, matching, otherTicket]), { path: [{ by: "ticket", value: "DEMO-2" }], period, group: "session" });
    expect(selectedTicket.scope.totalSeconds).toBe(73);
    expect(selectedTicket.scope.roleSeconds).toEqual({ "zzz-matching": 73 });
    expect(selectedTicket.roleOrder).toEqual(["zzz-matching"]);
    expect(selectedTicket.roleLabels).toEqual({ "zzz-matching": "zzz-matching" });
    expect(selectedTicket.roleOverflow).toBe(0);
  });

  it("compares synthetic detail thresholds and preserves missing roles and empty periods within the cap", () => {
    const build = (roleTime: StageTiming["roleTime"]) => stageTimingSchema.parse({ ...usageStagesFixture(), roleTime });
    const inside = (count: number) => Array.from({ length: count }, (_, index) => ({
      at: "2026-11-10T10:00:00Z", ws: "build", epic: "DEMO-1", ticket: "DEMO-2", role: `in-${String(index).padStart(3, "0")}`, seconds: 1,
    }));
    const atCap = deriveRoleTiming(build(inside(512)), { path: [], period, group: "ws" });
    expect(atCap.roleOrder).toHaveLength(512);
    expect(atCap.roleOverflow).toBe(0);
    expect(atCap.roleOrder.at(-1)).not.toBe(ROLE_TIME_OVERFLOW_KEY);
    expect(Object.keys(atCap.roleLabels ?? {})).toHaveLength(512);
    expect(Object.values(atCap.scope.roleSeconds).reduce((total, seconds) => total + seconds, 0)).toBe(512);
    const overCap = deriveRoleTiming(build(inside(513)), { path: [], period, group: "ws" });
    expect(overCap.roleOrder).toHaveLength(512);
    expect(overCap.roleOverflow).toBe(2);
    expect(overCap.roleOrder.at(-1)).toBe(ROLE_TIME_OVERFLOW_KEY);
    expect(overCap.scope.roleSeconds[ROLE_TIME_OVERFLOW_KEY]).toBe(2);
    expect(roleTimeLabel(ROLE_TIME_OVERFLOW_KEY, overCap.roleLabels)).toBe("Other roles (2)");
    expect(Object.values(overCap.scope.roleSeconds).reduce((total, seconds) => total + seconds, 0)).toBe(513);
    const outside = (count: number) => Array.from({ length: count }, (_, index) => ({
      at: "2026-10-15T10:00:00Z", ws: "build", epic: "DEMO-1", ticket: "DEMO-2", role: `outside-${String(index).padStart(3, "0")}`, seconds: 60,
    }));
    const matching = { at: "2026-11-10T10:00:00Z", ws: "build", epic: "DEMO-1", ticket: "DEMO-2", role: "zzz-matching", seconds: 73 };
    const within = deriveRoleTiming(build([...outside(511), matching]), { path: [], period, group: "ws" });
    expect(within.roleOverflow).toBe(0);
    expect(within.roleOrder).toHaveLength(512);
    expect(within.roleOrder).toContain("zzz-matching");
    expect(within.roleLabels?.["zzz-matching"]).toBe("zzz-matching");
    expect(within.scope.roleSeconds).toEqual({ "zzz-matching": 73 });
    const beyond = deriveRoleTiming(build([...outside(512), matching]), { path: [], period, group: "ws" });
    expect(beyond.roleOverflow).toBe(0);
    expect(beyond.roleOrder).toEqual(["zzz-matching"]);
    expect(beyond.roleLabels).toEqual({ "zzz-matching": "zzz-matching" });
    expect(beyond.scope.roleSeconds).toEqual({ "zzz-matching": 73 });
    const regularEmpty = deriveRoleTiming(usageStagesFixture(), { path: [], period: { from: "2026-11-22", to: "2026-11-22" }, group: "ws" });
    expect(regularEmpty.hasRoleTime).toBe(true);
    expect(regularEmpty.scope.totalSeconds).toBe(0);
    expect(regularEmpty.roleOrder).toEqual(["LSA", "SWE", "QA", "REV", "TPM", "DIRECT"]);
    expect(regularEmpty.roleOverflow).toBe(0);
    const oversizedEmpty = deriveRoleTiming(build([...outside(512), matching]), { path: [], period: { from: "2026-10-01", to: "2026-10-01" }, group: "ws" });
    expect(oversizedEmpty.hasRoleTime).toBe(true);
    expect(oversizedEmpty.scope.totalSeconds).toBe(0);
    expect(oversizedEmpty.roleOverflow).toBe(0);
    expect(oversizedEmpty.roleOrder).toEqual([]);
    expect(oversizedEmpty.roleLabels).toEqual({});
  });

  it("rejects seeded role-time defects in the schema and ignores out-of-period records", () => {
    const data = usageStagesFixture();
    expect(stageTimingSchema.safeParse(data).success).toBe(true);
    const withoutRoleTime = { ...data }; delete (withoutRoleTime as Partial<StageTiming>).roleTime;
    expect(stageTimingSchema.parse(withoutRoleTime).roleTime).toEqual([]);
    const defects: Record<string, unknown>[] = [{ seconds: 0 }, { seconds: -60 }, { seconds: 1.5 }, { at: "not-a-date" }, { role: "" }];
    for (const defect of defects) {
      const broken = { ...data, roleTime: [{ ...data.roleTime[0]!, ...defect }] };
      expect(stageTimingSchema.safeParse(broken).success, JSON.stringify(defect)).toBe(false);
    }
    const outside = { ...data, roleTime: [{ ...data.roleTime[0]!, at: "2026-10-20T09:00:00Z", seconds: 9999 }] };
    expect(roleScope([], period, "ws").scope.totalSeconds).not.toBe(9999);
    expect(deriveRoleTiming(stageTimingSchema.parse(outside), { path: [], period, group: "ws" }).scope.totalSeconds).toBe(0);
    expect(deriveRoleTiming(stageTimingSchema.parse(outside), { path: [], period, group: "ws" }).scope.roleSeconds.LSA).toBeUndefined();
  });
});

describe("Live role timing aggregates", () => {
  const NOW = Date.parse("2026-11-30T18:00:00Z");

  it("derives role time from ledger active seconds without stage records and reconciles with the synthetic stage reference", () => {
    expect(tokenomicsQuerySchema.parse({ page: "ledger" }).usage).toMatchObject({ measure: "act", split: "role" });
    const cases: { period: string; group: "ws" | "epic" | "ticket"; path: { by: "ws" | "epic" | "ticket"; value: string }[] }[] = [
      { period: "30", group: "ws", path: [] },
      { period: "30", group: "epic", path: [] },
      { period: "30", group: "ticket", path: [] },
      { period: "7", group: "ws", path: [] },
      { period: "1", group: "ws", path: [] },
      { period: "30", group: "ticket", path: [{ by: "ws", value: "build" }, { by: "epic", value: "DEMO-1" }] },
      { period: "30", group: "epic", path: [{ by: "ws", value: "review" }] },
      { period: "30", group: "ws", path: [{ by: "ticket", value: "DEMO-2" }] },
    ];
    for (const item of cases) {
      const query = tokenomicsQuerySchema.parse({ page: "ledger", usage: { period: item.period, measure: "act", split: "role", by: item.group, path: item.path } });
      const view = usageViewSchema.parse(usageView(usageStagesLedgerFixture(), query, "live", undefined, NOW));
      expect(view).not.toHaveProperty("stages");
      const live = view.roleTime!;
      const reference = deriveRoleTiming(usageStagesFixture(), { path: query.usage.path, period: { from: view.period.from, to: view.period.to }, group: item.group });
      expect(live.supported).toBe(reference.supported);
      expect(live.unsupportedBy).toBe(reference.unsupportedBy);
      expect(live.rowsSupported).toBe(reference.rowsSupported);
      expect(live.hasRoleTime).toBe(reference.hasRoleTime);
      const present = new Set<string>();
      for (const breakdown of [reference.scope, ...Object.values(reference.rows)]) for (const roles of [breakdown.roleSeconds, breakdown.epicOnlyRoles, breakdown.unattributedRoles]) for (const role of Object.keys(roles)) present.add(role);
      expect(live.roleOrder).toEqual(roleTimeOrder(present));
      expect(live.scaleMaxSeconds).toBe(reference.scaleMaxSeconds);
      expect(live.scope).toEqual(reference.scope);
      const rows = Object.fromEntries(live.rows.map(({ key, ...breakdown }) => [key, breakdown]));
      expect(rows).toEqual(reference.rows);
      for (const row of view.rows) expect(rows[row.key]!.totalSeconds, `${item.period}/${item.group}/${row.key}`).toBe(Math.round(row.totals.hours * 3600));
    }
    const unsupported = usageView(usageStagesLedgerFixture(), tokenomicsQuerySchema.parse({ page: "ledger", usage: { period: "30", by: "epic", path: [{ by: "role", value: "SWE" }] } }), "live", undefined, NOW);
    expect(unsupported.roleTime).toMatchObject({ supported: false, unsupportedBy: "role", rowsSupported: false, scaleMaxSeconds: 0, scope: { totalSeconds: 0, roleSeconds: {} }, rows: [] });
  });

  it("keeps same-colour custom roles distinct while the role-split chart groups them under Other", () => {
    const data = usageLedgerFixture();
    data.sessions[0]![8] = "SA"; data.sessions[1]![8] = "ECW"; data.sessions[2]![8] = "custom"; data.sessions[3]![8] = "";
    const query = tokenomicsQuerySchema.parse({ page: "ledger", usage: { period: "30", measure: "act", split: "role", by: "ws" } });
    const view = usageViewSchema.parse(usageView(usageLedgerSchema.parse(data), query, "live", undefined, NOW));
    expect(view.roleTime!.roleOrder).toEqual(["ECW", "OTHER", "SA", "custom"]);
    expect(view.roleTime!.scope.roleSeconds).toEqual({ ECW: 3600, OTHER: 600, SA: 7200, custom: 1800 });
    expect(view.roleTime!.scope.unattributedRoles).toEqual({ OTHER: 600 });
    expect(view.roleTime!.rows.find((row) => row.key === "build")!.roleSeconds).toEqual({ ECW: 3600, SA: 7200 });
    expect(view.rows.find((row) => row.key === "build")!.parts).toEqual([["Other", 3]]);
    expect(view.series.reduce((total, point) => total + (point.parts.find(([key]) => key === "Other")?.[1] ?? 0), 0)).toBeCloseTo(13200 / 3600, 6);
    expect(roleTimeLabel("OTHER")).toBe("No role");
  });

  it("omits live timing for a ledger without active seconds and keeps empty or zero timed scopes honest", () => {
    const query = tokenomicsQuerySchema.parse({ page: "ledger", usage: { period: "30", measure: "act", split: "role", by: "ticket" } });
    const older = usageViewSchema.parse(usageView(usageLedgerSchema.parse({ ...usageLedgerFixture(), active: undefined }), query, "live", undefined, NOW));
    expect(older).toMatchObject({ timed: false });
    expect(older).not.toHaveProperty("roleTime");
    expect(older).not.toHaveProperty("timelines");
    const zero = usageViewSchema.parse(usageView(usageLedgerSchema.parse({ ...usageLedgerFixture(), active: [0, 0, 0, 0, 0] }), query, "live", undefined, NOW));
    expect(zero.roleTime).toMatchObject({ hasRoleTime: false, scope: { totalSeconds: 0, roleSeconds: {} } });
    expect(zero.roleTime!.rows).toHaveLength(3);
    expect(zero.roleTime!.rows.every((row) => row.totalSeconds === 0 && Object.keys(row.roleSeconds).length === 0)).toBe(true);
    const emptyData = usageLedgerFixture(); emptyData.facts = [emptyData.facts[0]!]; emptyData.active = [900];
    const empty = usageViewSchema.parse(usageView(usageLedgerSchema.parse(emptyData), query, "live", undefined, NOW));
    expect(empty.totals.hours).toBe(0);
    expect(empty.rows).toEqual([]);
    expect(empty.roleTime).toMatchObject({ hasRoleTime: true, scope: { totalSeconds: 0, roleSeconds: {} }, rows: [], scaleMaxSeconds: 0 });
    expect(empty).not.toHaveProperty("timelines");
  });

  it("rejects inconsistent live aggregates before they can be returned", () => {
    const valid = {
      supported: true, unsupportedBy: null, rowsSupported: true, hasRoleTime: true, roleOrder: ["SWE"], scaleMaxSeconds: 10,
      scope: { totalSeconds: 10, roleSeconds: { SWE: 10 }, epicOnlySeconds: 0, epicOnlyRoles: {}, unattributedSeconds: 0, unattributedRoles: {} },
      rows: [{ key: "build", totalSeconds: 10, roleSeconds: { SWE: 10 }, epicOnlySeconds: 0, epicOnlyRoles: {}, unattributedSeconds: 0, unattributedRoles: {} }],
    };
    expect(liveRoleTimingSchema.safeParse(valid).success).toBe(true);
    expect(liveRoleTimingSchema.safeParse({ ...valid, scope: { ...valid.scope, roleSeconds: { SWE: 9 } } }).success).toBe(false);
    expect(liveRoleTimingSchema.safeParse({ ...valid, rows: [valid.rows[0]!, valid.rows[0]!] }).success).toBe(false);
    expect(liveRoleTimingSchema.safeParse({ ...valid, rows: [{ ...valid.rows[0]!, totalSeconds: 11, roleSeconds: { SWE: 11 } }] }).success).toBe(false);
    expect(liveRoleTimingSchema.safeParse({ ...valid, scaleMaxSeconds: 9 }).success).toBe(false);
    expect(liveRoleTimingSchema.safeParse({ ...valid, roleOrder: ["SWE", "SWE"] }).success).toBe(false);
    expect(liveRoleTimingSchema.safeParse({ ...valid, roleOrder: ["QA"] }).success).toBe(false);
    expect(liveRoleTimingSchema.safeParse({ ...valid, rowsSupported: false }).success).toBe(false);
    expect(liveRoleTimingSchema.safeParse({ ...valid, supported: false }).success).toBe(false);
    expect(liveRoleTimingSchema.safeParse({ ...valid, supported: false, unsupportedBy: "role", rowsSupported: false, hasRoleTime: false, scaleMaxSeconds: 0, scope: { totalSeconds: 0, roleSeconds: {}, epicOnlySeconds: 0, epicOnlyRoles: {}, unattributedSeconds: 0, unattributedRoles: {} }, rows: [] }).success).toBe(true);
  });

  it("validates live timeline day ordering, PR merge state and truncation bounds", async () => {
    const timeline = {
      key: "DEMO-2", summary: "Task", ws: "build", wsLabel: "Build", epic: "DEMO-1", totalSeconds: 60, roleSeconds: { SWE: 60 },
      days: [{ day: "2026-11-11", totalSeconds: 60, roleSeconds: { SWE: 60 } }], daysTruncated: false,
      delivery: { status: "available" as const, asOf: "2026-11-30T15:00:00Z", incomplete: false, issueFound: true, prs: [{ ref: "repo#1", title: "Task", state: "merged", openedAt: "2026-11-11T08:00:00Z", mergedAt: "2026-11-11T09:00:00Z" }], prsTruncated: false },
    };
    expect(liveTicketTimelineSchema.safeParse(timeline).success).toBe(true);
    expect(liveTicketTimelineSchema.safeParse({ ...timeline, days: [{ day: "2026-11-11", totalSeconds: 30, roleSeconds: { SWE: 30 } }, { day: "2026-11-10", totalSeconds: 30, roleSeconds: { SWE: 30 } }] }).success).toBe(false);
    expect(liveTicketTimelineSchema.safeParse({ ...timeline, daysTruncated: true }).success).toBe(false);
    expect(liveTicketTimelineSchema.safeParse({ ...timeline, delivery: { ...timeline.delivery, status: "unavailable" } }).success).toBe(false);
    expect(liveTicketTimelineSchema.safeParse({ ...timeline, delivery: { ...timeline.delivery, prsTruncated: true } }).success).toBe(false);
    expect(liveTicketTimelineSchema.safeParse({ ...timeline, delivery: { ...timeline.delivery, prs: [{ ...timeline.delivery.prs[0]!, state: "open" }] } }).success).toBe(false);
    expect(liveTimelinesSchema.safeParse({ rows: [timeline, timeline], omitted: 0 }).success).toBe(false);
  });

  it("requires precise timezone timestamps and rejects date-only, ambiguous, impossible and out-of-order values", () => {
    const timeline = {
      key: "DEMO-2", summary: "Task", ws: "build", wsLabel: "Build", epic: "DEMO-1", totalSeconds: 60, roleSeconds: { SWE: 60 },
      days: [{ day: "2026-11-11", totalSeconds: 60, roleSeconds: { SWE: 60 } }], daysTruncated: false,
      delivery: { status: "available" as const, asOf: "2026-11-30T15:00:00Z", incomplete: false, issueFound: true, prs: [{ ref: "repo#1", title: "Task", state: "merged", openedAt: "2026-11-11T08:00:00Z", mergedAt: "2026-11-11T09:00:00Z" }], prsTruncated: false },
    };
    const pr = timeline.delivery.prs[0]!;
    expect(livePrOpenToMergeSeconds(pr)).toBe(3600);
    expect(livePrOpenToMergeSeconds({ ...pr, openedAt: "2026-11-11T09:00:00+01:00" })).toBe(3600);
    expect(parseTimestamp("2026-11-11T08:00:00Z")).toBe(Date.parse("2026-11-11T08:00:00Z"));
    expect(parseTimestamp("2026-11-11T09:00:00+01:00")).toBe(Date.parse("2026-11-11T08:00:00Z"));
    for (const bad of ["2026-11-11", "2026-11-11T08:00:00", "2026-11-11 08:00:00Z", "2026-02-30T10:00:00Z", "2026-11-11T24:00:00Z", "11/11/2026", ""]) {
      expect(parseTimestamp(bad), bad).toBeNull();
    }
    for (const bad of ["2026-11-11", "2026-11-11T08:00:00", "2026-11-11 08:00:00Z", "2026-02-30T10:00:00Z", "2026-11-11T24:00:00Z"]) {
      expect(livePrOpenToMergeSeconds({ ...pr, openedAt: bad }), bad).toBeNull();
      expect(livePrOpenToMergeSeconds({ ...pr, mergedAt: bad }), bad).toBeNull();
      expect(liveTicketTimelineSchema.safeParse({ ...timeline, delivery: { ...timeline.delivery, prs: [{ ...pr, openedAt: bad }] } }).success, bad).toBe(false);
      expect(stageTimingSchema.safeParse({ ...usageStagesFixture(), generated: bad }).success, `generated ${bad}`).toBe(false);
    }
    expect(liveTicketTimelineSchema.safeParse({ ...timeline, delivery: { ...timeline.delivery, asOf: "2026-11-30" } }).success).toBe(false);
    expect(liveTicketTimelineSchema.safeParse({ ...timeline, delivery: { ...timeline.delivery, prs: [{ ...pr, mergedAt: "2026-11-11T07:59:59Z" }] } }).success).toBe(false);
    expect(livePrOpenToMergeSeconds({ ...pr, openedAt: null })).toBeNull();
    expect(livePrOpenToMergeSeconds({ ...pr, mergedAt: null })).toBeNull();
    expect(livePrOpenToMergeSeconds({ ...pr, state: "open" })).toBeNull();
    expect(livePrOpenToMergeSeconds({ ...pr, mergedAt: "2026-11-11T07:59:59Z" })).toBeNull();
    expect(stageTimingSchema.safeParse({ ...usageStagesFixture(), generated: "2026-11-30" }).success).toBe(false);
  });

  it("formats elapsed PR durations from seconds and never rounds a positive sub-minute duration to zero", () => {
    expect(livePrOpenToMergeSeconds({ state: "merged", openedAt: "2026-11-11T08:30:00Z", mergedAt: "2026-11-11T12:00:00Z" })).toBe(12600);
    expect(formatElapsedSeconds(12600)).toBe("3 h 30 m");
    expect(formatElapsedSeconds(livePrOpenToMergeSeconds({ state: "merged", openedAt: "2026-11-11T08:30:00Z", mergedAt: "2026-11-11T08:30:30Z" }))).toBe("30 s");
    expect(formatElapsedSeconds(0.4)).toBe("1 s");
    expect(formatElapsedSeconds(0)).toBe("0 s");
    expect(formatElapsedSeconds(90)).toBe("2 m");
    expect(formatElapsedSeconds(null)).toBe("—");
    expect(formatElapsedSeconds(undefined)).toBe("—");
  });
});

import { describe, expect, it } from "vitest";
import {
  dryRunPlacementReconciliation,
  latestNativeActivity,
  planPlacementReconciliation,
  type ReconciliationSession,
} from "../shared/placement-reconciliation";

const NOW = Date.parse("2026-12-31T12:00:00.000Z");
const DAY = 24 * 60 * 60 * 1000;
const ago = (ms: number) => new Date(NOW - ms).toISOString();

const verifiedAbandoned = {
  state: "verified" as const, digest: "a".repeat(64), itemCount: 2, signal: "abandoned" as const,
  evidence: "The latest operator message explicitly states the session is no longer needed or should be abandoned.", reason: null,
};

function base(overrides: Partial<ReconciliationSession> = {}): ReconciliationSession {
  return {
    id: "agt_1", title: "SWE • ADHOC • Old work", status: "idle", archivedAt: null,
    createdAt: ago(60 * DAY), updatedAt: ago(10 * DAY),
    placement: "unresolved", placementReason: "No workspace reference",
    schedule: { status: "clear", hostId: "host-a" },
    conversationHistory: verifiedAbandoned,
    ...overrides,
  };
}

function linked(overrides: Partial<ReconciliationSession> = {}): ReconciliationSession {
  const rootKey = "ASMA-100";
  return base({
    placement: "resolved",
    link: {
      rootKey,
      workOwnerCompletion: {
        source: "work-owner", authority: "tracker-owner", declaredComplete: true, authoritative: true,
        completedAt: ago(2 * DAY), evidenceId: "decl_1",
      },
      trackerRoot: {
        source: "tracker", reader: "jira-reader", rootKey, rootKind: "epic",
        closed: true, current: true, verifiedAt: ago(1 * DAY), evidenceId: "read_1",
      },
    },
    ...overrides,
  });
}

const planOne = (session: ReconciliationSession, inventoryComplete = true) =>
  planPlacementReconciliation({ now: NOW, inventoryComplete, sessions: [session] }).candidates[0]!;

describe("read-only placement and lifecycle reconciliation", () => {
  it("uses the latest native activity including updatedAt but never makes age an eligibility timer", () => {
    expect(latestNativeActivity({
      updatedAt: "2026-12-31T11:00:00.000Z", lastUserMessageAt: "2026-12-01T00:00:00.000Z",
      activeTurnStartedAt: null, attentionTimestamp: null, createdAt: "2026-11-01T00:00:00.000Z",
    })).toEqual({ at: Date.parse("2026-12-31T11:00:00.000Z"), source: "updatedAt" });
    expect(latestNativeActivity({
      updatedAt: ago(10 * DAY), lastUserMessageAt: ago(1 * DAY),
      activeTurnStartedAt: ago(20 * DAY), attentionTimestamp: null, createdAt: ago(30 * DAY),
    })).toEqual({ at: NOW - DAY, source: "lastUserMessageAt" });
    // No 7/8/90/365-day threshold: with positive verified history evidence a truly old or recent
    // unresolved chat is eligible when no protection applies. Age itself never flags anything.
    for (const age of [1, 7, 8, 90, 365]) {
      const candidate = planOne(base({ updatedAt: ago(age * DAY), createdAt: ago((age + 1) * DAY) }));
      expect(candidate, `age ${age}d`).toMatchObject({ eligible: true, action: "review-archive-unresolved-placement", blockers: [] });
      expect(candidate.blockers.join(" ")).not.toMatch(/\b(7|8|90|365)\b|day/);
    }
    expect(planOne(base({ updatedAt: ago(60_000) })).eligible).toBe(true);
    // Age alone never flags: the same old session without verified positive history stays protected.
    const noHistory = planOne(base({ updatedAt: ago(365 * DAY), conversationHistory: undefined }));
    expect(noHistory.eligible).toBe(false);
    expect(noHistory.blockers).toContain("Conversation history unverified");
    const noEvidence = planOne(base({ updatedAt: ago(365 * DAY), conversationHistory: { ...verifiedAbandoned, signal: "no-evidence", evidence: null } }));
    expect(noEvidence.eligible).toBe(false);
    expect(noEvidence.blockers).toContain("No positive cleanup evidence");
  });

  it("requires verified positive abandonment or supersession and protects references, pauses, pending decisions and dependencies", () => {
    const eligible = (overrides: Partial<ReconciliationSession>) => planOne(base(overrides));
    expect(eligible({})).toMatchObject({ eligible: true, action: "review-archive-unresolved-placement", blockers: [] });
    expect(eligible({ conversationHistory: { ...verifiedAbandoned, signal: "superseded", digest: "b".repeat(64) } })).toMatchObject({
      eligible: true, action: "review-archive-unresolved-placement",
    });
    for (const [signal, blocker] of [
      ["reference", "Conversation indicates reference"],
      ["paused", "Conversation indicates paused work"],
      ["pending-decision", "Conversation indicates pending decision"],
      ["active-dependency", "Conversation indicates active dependency"],
      ["unanswered", "Conversation has an unanswered user message"],
      ["no-evidence", "No positive cleanup evidence"],
    ] as const) {
      const candidate = eligible({ updatedAt: ago(400 * DAY), conversationHistory: { ...verifiedAbandoned, signal, evidence: "reason", digest: "c".repeat(64) } });
      expect(candidate.eligible, signal).toBe(false);
      expect(candidate.action).toBe("none");
      expect(candidate.blockers).toContain(blocker);
    }
    expect(eligible({ conversationHistory: { ...verifiedAbandoned, state: "unverified", signal: null, digest: null, reason: "timeline unavailable" } }).blockers)
      .toContain("Conversation history unverified");
    expect(eligible({ placement: "uncertain" }).blockers).toContain("Uncertain placement");
    // Linked work additionally requires both the work-owner completion and separate tracker closure.
    expect(planOne(linked())).toMatchObject({ eligible: true, action: "review-archive-linked", blockers: [] });
    expect(planOne(linked({ link: { rootKey: "ASMA-100" }, conversationHistory: { ...verifiedAbandoned, state: "unverified", signal: null, digest: null } })).blockers)
      .toEqual(expect.arrayContaining(["Conversation history unverified", "Missing work-owner completion declaration", "Missing tracker closed-root verification"]));
  });

  it("treats unreadable, malformed optional and future activity timestamps as stale evidence", () => {
    expect(latestNativeActivity({ updatedAt: "not-a-time", createdAt: ago(90 * DAY) })).toBeNull();
    expect(latestNativeActivity({ updatedAt: "bad", createdAt: ago(90 * DAY) })).toBeNull();
    expect(planOne(base({ updatedAt: "not-a-time", createdAt: "also-bad" }))).toMatchObject({ eligible: false, latestNativeActivity: null, blockers: ["Stale evidence"] });
    expect(planOne(base({ updatedAt: ago(10 * DAY), lastUserMessageAt: "not-a-time" }))).toMatchObject({ eligible: false, latestNativeActivity: null });
    expect(planOne(base({ updatedAt: new Date(NOW + DAY).toISOString() })).blockers).toContain("Stale evidence");
    expect(planOne(base({ updatedAt: ago(10 * DAY), lastUserMessageAt: new Date(NOW + DAY).toISOString() })).blockers).toContain("Stale evidence");
  });

  it("accepts linked work only with authoritative work-owner completion and a separate currently closed tracker root", () => {
    expect(planOne(linked())).toMatchObject({ eligible: true, action: "review-archive-linked", blockers: [] });
    expect(planOne(linked({ link: { rootKey: "ASMA-100", trackerRoot: linked().link!.trackerRoot } })).blockers).toContain("Missing work-owner completion declaration");
    expect(planOne(linked({ link: { rootKey: "ASMA-100", workOwnerCompletion: linked().link!.workOwnerCompletion } })).blockers).toContain("Missing tracker closed-root verification");
    expect(planOne(linked({ link: { ...linked().link!, trackerRoot: { ...linked().link!.trackerRoot!, closed: false as unknown as true } } })).blockers).toContain("Tracker root is not currently closed");
    expect(planOne(linked({ link: { ...linked().link!, trackerRoot: { ...linked().link!.trackerRoot!, current: false as unknown as true } } })).blockers).toContain("Tracker root is not currently closed");
    expect(planOne(linked({ link: { ...linked().link!, trackerRoot: { ...linked().link!.trackerRoot!, source: "work-owner" as unknown as "tracker" } } })).blockers).toContain("Tracker root evidence is not from the tracker");
    expect(planOne(linked({ link: { ...linked().link!, workOwnerCompletion: { ...linked().link!.workOwnerCompletion!, authoritative: false as unknown as true } } })).blockers).toContain("Work-owner completion is not authoritative");
    expect(planOne(linked({ link: { ...linked().link!, trackerRoot: { ...linked().link!.trackerRoot!, reader: linked().link!.workOwnerCompletion!.authority } } })).blockers).toContain("Missing evidence");
    expect(planOne(linked({ link: { ...linked().link!, trackerRoot: { ...linked().link!.trackerRoot!, rootKey: "ASMA-101" } } })).blockers).toContain("Missing evidence");
    expect(planOne(base({ placement: "resolved", link: null })).blockers).toEqual(expect.arrayContaining(["Missing work-owner completion declaration", "Missing tracker closed-root verification"]));
    // Future completion or verification is not current evidence.
    expect(planOne(linked({ link: { ...linked().link!, trackerRoot: { ...linked().link!.trackerRoot!, verifiedAt: new Date(NOW + DAY).toISOString() } } }))).toMatchObject({ eligible: false });
    expect(planOne(linked({ link: { ...linked().link!, trackerRoot: { ...linked().link!.trackerRoot!, verifiedAt: new Date(NOW + DAY).toISOString() } } })).reasons.join(" ")).toContain("future");
    expect(planOne(linked({ link: { ...linked().link!, workOwnerCompletion: { ...linked().link!.workOwnerCompletion!, completedAt: new Date(NOW + DAY).toISOString() } } })).blockers).toContain("Work-owner completion is not authoritative");
    expect(planOne(linked({ link: { ...linked().link!, rootKey: "   " } })).blockers).toContain("Missing evidence");
  });

  it("protects initializing, attention, error, busy, waiting, scheduled, durable, parent/child and running work regardless of age", () => {
    expect(planOne(base({ status: "initializing", updatedAt: ago(400 * DAY) })).blockers).toContain("Initializing work");
    expect(planOne(base({ requiresAttention: true, updatedAt: ago(400 * DAY) })).blockers).toContain("Attention required");
    expect(planOne(base({ status: "error", attentionReason: "error", updatedAt: ago(400 * DAY) })).blockers).toContain("Attention required");
    // An error awaiting attention without the native error status stays protected too.
    expect(planOne(base({ status: "idle", attentionReason: "error", updatedAt: ago(400 * DAY) })).blockers).toContain("Attention required");
    expect(planOne(base({ attentionReason: "permission" })).blockers).toEqual(expect.arrayContaining(["Attention required", "Waiting work", "Busy work"]));
    expect(planOne(base({ attentionReason: "question" })).blockers).toEqual(expect.arrayContaining(["Attention required", "Waiting work"]));
    expect(planOne(base({ pendingPermissionCount: 1 })).blockers).toContain("Busy work");
    expect(planOne(base({ needsInput: true })).blockers).toContain("Busy work");
    expect(planOne(base({ backgroundWork: { count: 1 } })).blockers).toEqual(expect.arrayContaining(["Running work", "Busy work"]));
    expect(planOne(base({ goal: { question: true } })).blockers).toContain("Busy work");
    expect(planOne(base({ goal: { waitingFor: { id: "x" } } })).blockers).toEqual(expect.arrayContaining(["Waiting work", "Scheduled work"]));
    expect(planOne(base({ waitingFor: { id: "y" } })).blockers).toContain("Waiting work");
    expect(planOne(base({ scheduled: true })).blockers).toContain("Scheduled work");
    expect(planOne(base({ goal: { scheduled: true } })).blockers).toContain("Scheduled work");
    expect(planOne(base({ schedule: { status: "ongoing", hostId: "host-a" } })).blockers).toContain("Scheduled work");
    expect(planOne(base({ durable: true })).blockers).toContain("Durable work");
    expect(planOne(base({ labels: { desk: "adam" } })).blockers).toContain("Durable work");
    expect(planOne(base({ labels: { durable: "true" } })).blockers).toContain("Durable work");
    expect(planOne(base({ workspaceKind: "durable" })).blockers).toContain("Durable work");
    expect(planOne(base({ childSessionIds: ["agt_child"] })).blockers).toContain("Cascading descendants");
    expect(planOne(base({ parentAgentId: "agt_parent" })).blockers).toContain("Cascading descendants");
    expect(planOne(base({ labels: { "paseo.parent-agent-id": "agt_parent" } })).blockers).toContain("Cascading descendants");
    // A parent is protected by a child naming it through the Paseo parent label.
    const parent = planPlacementReconciliation({ now: NOW, inventoryComplete: true, sessions: [
      base({ id: "agt_parent" }),
      base({ id: "agt_child", labels: { "paseo.parent-agent-id": "agt_parent" } }),
    ] }).candidates.find((candidate) => candidate.sessionId === "agt_parent")!;
    expect(parent.blockers).toContain("Cascading descendants");
    // A conflicting or malformed parent binding protects the session.
    expect(planOne(base({ parentAgentId: "agt_parent", labels: { "paseo.parent-agent-id": "agt_other" } })).blockers).toContain("Cascading descendants");
    expect(planOne(base({ parentBindingConflict: true })).blockers).toContain("Cascading descendants");
    expect(planOne(base({ cascading: true })).blockers).toContain("Cascading descendants");
    expect(planOne(base({ activeTurn: true })).blockers).toContain("Running work");
    expect(planOne(base({ status: "running" })).blockers).toContain("Running work");
    expect(planOne(base({ status: "mystery" })).blockers).toContain("Unknown session state");
  });

  it("protects scheduled work on missing or unknown schedule coverage, and partial inventory protects every row", () => {
    expect(planOne(base({ schedule: { status: "unknown", gap: "connector missing" } })).blockers).toEqual(expect.arrayContaining(["Schedule inventory unavailable"]));
    expect(planOne(base({ schedule: { status: "unknown", gap: "connector missing" } })).reasons.join(" ")).toContain("connector missing");
    const withoutSchedule = { ...base(), schedule: undefined } as unknown as ReconciliationSession;
    expect(planOne(withoutSchedule).blockers).toContain("Schedule inventory unavailable");
    expect(planOne(base(), false).blockers).toContain("Partial inventory");
    expect(planOne(base({ archivedAt: ago(2 * DAY) })).blockers).toContain("Already archived");
    expect(planOne(base({ stale: true })).blockers).toContain("Stale evidence");
    expect(planOne(base({ workspaceKind: "durable" })).eligible).toBe(false);
  });

  it("treats unresolved rows that still name linked work as protected, including epic/ticket aliases and title keys", () => {
    const linkedWork: readonly Partial<ReconciliationSession>[] = [
      { labels: { task: "ASMA-101" } },
      { labels: { epic: "ASMA-100" } },
      { labels: { "jira.epic": "ASMA-100" } },
      { labels: { "origin.epic": "ASMA-100" } },
      { labels: { "jira.issue": "ASMA-100" } },
      { link: { rootKey: "ASMA-100" } },
      { link: { rootKey: "ASMA-100", workOwnerCompletion: linked().link!.workOwnerCompletion, trackerRoot: linked().link!.trackerRoot } },
      { title: "SWE • ASMA-101 • Old work" },
    ];
    for (const patch of linkedWork) {
      expect(planOne(base(patch)).blockers).toContain("Unresolved row still names linked work without completion and closure");
    }
    expect(planOne(base({ title: "SWE • ADHOC • Old work" })).eligible).toBe(true);
    expect(planOne(base({ linkConflictReason: "Conflicting epic labels." })).blockers).toContain("Missing evidence");
    expect(planOne(base({ placement: "uncertain" })).blockers).toContain("Uncertain placement");
  });

  it("proves zero writes, compares before/after identity and history, and returns zero recommendations on changed or failed second reads", async () => {
    const sessions = [base({ updatedAt: ago(10 * DAY) }), linked({ id: "agt_2" })];
    const snapshot = JSON.stringify(sessions);
    const report = await dryRunPlacementReconciliation({ now: NOW, inventoryComplete: true, sessions });
    expect(report.dryRun).toBe(true);
    expect(report.writes).toEqual([]);
    expect(report.writeCount).toBe(0);
    expect(report.comparison).toMatchObject({ unchanged: true, identityEqual: true, historyEqual: true });
    expect(JSON.stringify(sessions)).toBe(snapshot);
    expect(report.candidates.filter((candidate) => candidate.eligible).map((candidate) => candidate.sessionId)).toEqual(["agt_1", "agt_2"]);

    // An independent post-plan read that changed identity or history zeroes every recommendation.
    const changed = await dryRunPlacementReconciliation({
      now: NOW, inventoryComplete: true, sessions,
      readState: async () => [{ ...sessions[0]!, title: "Renamed during the dry run" }, sessions[1]!],
    });
    expect(changed.comparison).toMatchObject({ unchanged: false, identityEqual: false, historyEqual: true });
    expect(changed.candidates).toEqual([]);
    const historyChanged = await dryRunPlacementReconciliation({
      now: NOW, inventoryComplete: true, sessions,
      readState: async () => [sessions[0]!, { ...sessions[1]!, workspaceId: "changed-workspace" }],
    });
    expect(historyChanged.comparison).toMatchObject({ unchanged: false, identityEqual: true, historyEqual: false });
    expect(historyChanged.candidates).toEqual([]);
    const scheduleChanged = await dryRunPlacementReconciliation({
      now: NOW, inventoryComplete: true, sessions,
      readState: async () => [sessions[0]!, { ...sessions[1]!, schedule: { status: "unknown", gap: "lost" } }],
    });
    expect(scheduleChanged.comparison.unchanged).toBe(false);
    expect(scheduleChanged.candidates).toEqual([]);
    const failed = await dryRunPlacementReconciliation({
      now: NOW, inventoryComplete: true, sessions,
      readState: async () => { throw new Error("host read failed"); },
    });
    expect(failed.comparison.unchanged).toBe(false);
    expect(failed.candidates).toEqual([]);
    expect(failed.blockedByInventory).toBe(true);
    // Duplicate IDs are inconsistent identity evidence and never yield a recommendation.
    const duplicate = await dryRunPlacementReconciliation({ now: NOW, inventoryComplete: true, sessions: [base(), base()] });
    expect(duplicate.candidates).toEqual([]);
  });

  it("compares actual conversation history privately and returns compact equality flags instead of digest strings", async () => {
    const sessions = [base({ id: "agt_history", updatedAt: ago(10 * DAY) })];
    const changedMessage = await dryRunPlacementReconciliation({
      now: NOW, inventoryComplete: true, sessions,
      readState: async () => [{ ...sessions[0]!, conversationHistory: { ...verifiedAbandoned, digest: "d".repeat(64) } }],
    });
    expect(changedMessage.comparison).toMatchObject({ unchanged: false, identityEqual: true, historyEqual: false });
    expect(changedMessage.candidates).toEqual([]);
    expect(JSON.stringify(changedMessage)).not.toContain("beforeHistory");
    expect(JSON.stringify(changedMessage)).not.toContain(verifiedAbandoned.digest);
    const report = await dryRunPlacementReconciliation({ now: NOW, inventoryComplete: true, sessions });
    expect(report.comparison).toEqual({ unchanged: true, identityEqual: true, historyEqual: true, historyVerified: true });
    expect(report.summary).toMatchObject({ total: 1, eligible: 1, protected: 0, historyVerified: 1, historyUnverified: 0 });
  });

  it("returns bounded pages with summary counts at realistic scale", async () => {
    const rows: ReconciliationSession[] = [];
    for (let index = 0; index < 10535; index += 1) {
      const eligible = index < 1000;
      rows.push(base({
        id: `agt_${String(index).padStart(5, "0")}`,
        title: `SWE • A work item for the session inventory ${index}`,
        updatedAt: ago(30 * DAY),
        ...(eligible ? {} : { placement: "resolved" as const, link: { rootKey: `EX-${index}` } }),
      }));
    }
    const report = await dryRunPlacementReconciliation({ now: NOW, inventoryComplete: true, sessions: rows });
    expect(report.summary).toMatchObject({ total: 10535, eligible: 1000, protected: 9535, historyVerified: 10535, historyUnverified: 0 });
    expect(report.summary.eligibleHasMore).toBe(true);
    expect(report.summary.protectedHasMore).toBe(true);
    expect(report.candidates.filter((candidate) => candidate.eligible)).toHaveLength(25);
    expect(report.candidates.filter((candidate) => !candidate.eligible)).toHaveLength(25);
    expect(Buffer.byteLength(JSON.stringify(report))).toBeLessThan(50_000);
    const next = await dryRunPlacementReconciliation({
      now: NOW, inventoryComplete: true, sessions: rows,
      eligibleOffset: 25, eligibleLimit: 25, protectedOffset: 25, protectedLimit: 25,
    });
    expect(next.summary).toMatchObject({ eligibleOffset: 25, protectedOffset: 25 });
    expect(next.candidates[0]?.sessionId).toBe("agt_00025");
    expect(next.candidates.find((candidate) => !candidate.eligible)?.sessionId).toBe("agt_01025");
  });
});

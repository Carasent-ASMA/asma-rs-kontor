import { describe, expect, it, vi } from "vitest";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { contributePlacementReconciliation, reconciliationSessions, resolveRootLink } from "../server/placement-reconciliation";
import { readPlacementReconciliation, type ReconciliationSchedule } from "../shared/placement-reconciliation";
import { toDirectoryEntry, type AgentDirectoryPage } from "../client/session-directory";
import type { CompleteScheduleReader } from "../server/paseo-host";

const NOW = Date.parse("2026-12-31T12:00:00.000Z");
const DAY = 24 * 60 * 60 * 1000;
const ago = (ms: number) => new Date(NOW - ms).toISOString();

type AgentOverrides = {
  title?: string; status?: string; archivedAt?: string | null; updatedAt?: string;
  lastUserMessageAt?: string | null; workspaceId?: string | null; workspaceName?: string;
  projectName?: string; labels?: Record<string, string>; activeTurn?: unknown;
  backgroundWork?: { count: number; runningCount?: number };
  pendingPermissions?: unknown[]; requiresAttention?: boolean; attentionReason?: string | null;
  parentAgentId?: string | null;
};

function agentPage(id: string, overrides: AgentOverrides = {}) {
  const agent: Record<string, unknown> = {
    id, provider: "opencode/deepseek/deepseek-flash", cwd: "/tmp/work",
    model: null, createdAt: ago(60 * DAY), updatedAt: overrides.updatedAt ?? ago(10 * DAY),
    lastUserMessageAt: overrides.lastUserMessageAt ?? null,
    status: overrides.status ?? "idle",
    capabilities: { supportsStreaming: true, supportsSessionPersistence: true, supportsDynamicModes: true, supportsMcpServers: true, supportsReasoningStream: true, supportsToolInvocations: true },
    currentModeId: null, availableModes: [], pendingPermissions: overrides.pendingPermissions ?? [], persistence: null,
    title: overrides.title ?? `Session ${id}`,
    labels: overrides.labels ?? {},
    requiresAttention: overrides.requiresAttention ?? false,
    attentionReason: overrides.attentionReason ?? null,
    attentionTimestamp: null,
    archivedAt: overrides.archivedAt ?? null,
    parentAgentId: overrides.parentAgentId ?? null,
    ...(overrides.activeTurn !== undefined ? { activeTurn: overrides.activeTurn } : {}),
    ...(overrides.backgroundWork ? { backgroundWork: overrides.backgroundWork } : {}),
  };
  if (overrides.workspaceId !== null) agent.workspaceId = overrides.workspaceId ?? "wks_1";
  return {
    agent,
    project: overrides.workspaceId === null ? null : {
      projectKey: "prj_1", projectName: overrides.projectName ?? "Project", workspaceName: overrides.workspaceName ?? "Workspace",
      checkout: { kind: "not_git", projectRootPath: "/tmp/work" },
    },
  };
}

const clearSchedules = (): ReturnType<CompleteScheduleReader> => Promise.resolve({ complete: true, hostId: "host-a", schedules: [] });

const ABANDON_MESSAGE = "Please abandon this session; it is no longer needed and can be archived.";

function fixture(entries: () => unknown[], options: {
  schedules?: CompleteScheduleReader;
  history?: (id: string, pass: number) => unknown[] | Error;
} = {}) {
  let passes = 0;
  const list = vi.fn(async () => {
    passes += 1;
    return { requestId: "r", entries: entries() as never, pageInfo: { hasMore: false, nextCursor: null, prevCursor: null } };
  });
  const mutation = vi.fn();
  const timelineReads = vi.fn();
  const historyFor = options.history ?? ((_id: string) => [{ item: { type: "user_message", text: ABANDON_MESSAGE } }]);
  const timelineRef = vi.fn((id: string) => ({
    timeline: {
      refetch: async () => {
        timelineReads(id);
        const value = historyFor(id, passes);
        if (value instanceof Error) throw value;
        return { entries: value };
      },
    },
  }));
  const paseo = {
    hosts: { list: vi.fn(async () => ({ self: { serverId: "host-a" } })) },
    agents: { list, archive: mutation, updateAgent: mutation, sendMessage: mutation, ref: timelineRef, create: mutation },
  };
  const scheduleReader: CompleteScheduleReader = options.schedules ?? clearSchedules;
  const schedules = vi.fn(scheduleReader);
  const handle = vi.fn();
  const stop = contributePlacementReconciliation({ handle } as unknown as PluginServerContext, { now: () => NOW, schedules });
  const handler = handle.mock.calls.find(([rpc]) => rpc === readPlacementReconciliation)![1] as (input: unknown, ctx: { paseo: unknown }) => Promise<ReturnType<typeof readPlacementReconciliation.output.parse>>;
  const call = (input: Record<string, unknown> = {}) => handler(readPlacementReconciliation.input.parse(input), { paseo });
  return { list, mutation, timelineRef, timelineReads, paseo, call, stop, schedules };
}

describe("production placement reconciliation dry run", () => {
  it("reports eligible and protected rows with zero writes, complete schedule evidence and before/after identity/history comparison", async () => {
    const rows = [
      agentPage("agt_old_unplaced", { workspaceId: null, title: "SWE • ADHOC • Old unplaced", updatedAt: ago(400 * DAY) }),
      agentPage("agt_recent_unplaced", { workspaceId: null, title: "SWE • ADHOC • Recent unplaced", updatedAt: ago(60_000) }),
      agentPage("agt_archived", { workspaceId: null, title: "SWE • ADHOC • Old archived", archivedAt: ago(2 * DAY) }),
      agentPage("agt_running", { workspaceId: null, title: "SWE • ADHOC • Still running", status: "running" }),
      agentPage("agt_initializing", { workspaceId: null, title: "SWE • ADHOC • Starting", status: "initializing" }),
      agentPage("agt_attention", { workspaceId: null, title: "SWE • ADHOC • Finished", attentionReason: "finished", requiresAttention: true }),
      agentPage("agt_error_attention", { workspaceId: null, title: "SWE • ADHOC • Error awaiting", attentionReason: "error" }),
      agentPage("agt_busy", { workspaceId: null, title: "SWE • ADHOC • Permission", pendingPermissions: [{ id: "perm_1" }] }),
      agentPage("agt_title_key", { workspaceId: null, title: "SWE • ASMA-123 • Old key" }),
      agentPage("agt_linked", { title: "SWE • ASMA-100 • Linked work", workspaceId: "wks_adam", workspaceName: "LSA", projectName: "DESK • ADAM", labels: { role: "SWE", epic: "ASMA-100" } }),
      agentPage("agt_jira_epic", { title: "SWE • ASMA-200 • Alias epic", workspaceId: "wks_adam", workspaceName: "LSA", projectName: "DESK • ADAM", labels: { role: "SWE", "jira.epic": "ASMA-200" } }),
      agentPage("agt_conflict_aliases", { title: "SWE • Alias conflict", workspaceId: "wks_adam", workspaceName: "LSA", projectName: "DESK • ADAM", labels: { role: "SWE", epic: "ASMA-100", "jira.epic": "ASMA-101" } }),
      agentPage("agt_bad_time", { workspaceId: null, title: "SWE • ADHOC • Bad optional time", lastUserMessageAt: "not-a-time" }),
      agentPage("agt_parent", { workspaceId: null, title: "SWE • ADHOC • Parent" }),
      agentPage("agt_child", { workspaceId: null, title: "SWE • ADHOC • Child", labels: { "paseo.parent-agent-id": "agt_parent" } }),
      agentPage("agt_scheduled", { workspaceId: null, title: "SWE • ADHOC • Scheduled" }),
      agentPage("agt_unknown_schedule", { workspaceId: null, title: "SWE • ADHOC • Covered later" }),
    ];
    const schedules: CompleteScheduleReader = async () => ({
      complete: true, hostId: "host-a",
      schedules: [
        { target: { type: "agent", agentId: "agt_scheduled" }, status: "active" },
        { target: { type: "agent", agentId: "agt_scheduled" }, status: "completed" },
      ],
    });
    const f = fixture(() => rows, { schedules });
    const report = await f.call();
    expect(report).toMatchObject({ dryRun: true, writeCount: 0, writes: [], inventoryComplete: true, blockedByInventory: false });
    expect(report.comparison).toMatchObject({ unchanged: true, identityEqual: true, historyEqual: true });
    const byId = new Map(report.candidates.map((candidate) => [candidate.sessionId, candidate]));
    // No age timer: old and recently active unresolved chats with verified positive history and no
    // other protection are eligible; age itself never decides.
    expect(byId.get("agt_old_unplaced")).toMatchObject({ eligible: true, action: "review-archive-unresolved-placement", placement: "unresolved", blockers: [] });
    expect(byId.get("agt_recent_unplaced")).toMatchObject({ eligible: true, action: "review-archive-unresolved-placement", blockers: [] });
    expect(byId.get("agt_old_unplaced")?.history).toMatchObject({ state: "verified", signal: "abandoned", itemCount: 1 });
    expect(byId.get("agt_recent_unplaced")?.history.state).toBe("verified");
    expect(report.summary).toMatchObject({ eligible: 3, total: rows.length });
    expect(report.summary.historyUnverified).toBeGreaterThan(0);
    // Already-protected rows did not trigger timeline reads.
    const readIds = new Set(f.timelineReads.mock.calls.map(([id]) => id));
    expect(readIds.has("agt_old_unplaced")).toBe(true);
    expect(readIds.has("agt_archived")).toBe(false);
    expect(readIds.has("agt_linked")).toBe(false);
    expect(byId.get("agt_archived")?.blockers).toContain("Already archived");
    expect(byId.get("agt_running")?.blockers).toContain("Running work");
    expect(byId.get("agt_initializing")?.blockers).toContain("Initializing work");
    expect(byId.get("agt_attention")?.blockers).toContain("Attention required");
    expect(byId.get("agt_error_attention")?.blockers).toContain("Attention required");
    expect(byId.get("agt_busy")?.blockers).toEqual(expect.arrayContaining(["Busy work"]));
    expect(byId.get("agt_title_key")?.eligible).toBe(false);
    expect(byId.get("agt_title_key")?.blockers).toEqual(expect.arrayContaining(["Missing work-owner completion declaration", "Missing tracker closed-root verification"]));
    expect(byId.get("agt_linked")).toMatchObject({ placement: "resolved", eligible: false, action: "none" });
    expect(byId.get("agt_linked")?.blockers).toEqual(expect.arrayContaining(["Missing work-owner completion declaration", "Missing tracker closed-root verification"]));
    expect(byId.get("agt_jira_epic")?.blockers).toEqual(expect.arrayContaining(["Missing work-owner completion declaration", "Missing tracker closed-root verification"]));
    expect(byId.get("agt_conflict_aliases")?.blockers).toContain("Missing evidence");
    expect(byId.get("agt_conflict_aliases")?.reasons.join(" ")).toContain("Conflicting epic labels");
    expect(byId.get("agt_bad_time")?.blockers).toContain("Stale evidence");
    expect(byId.get("agt_parent")?.blockers).toContain("Cascading descendants");
    expect(byId.get("agt_child")?.blockers).toContain("Cascading descendants");
    expect(byId.get("agt_scheduled")?.blockers).toContain("Scheduled work");
    expect(byId.get("agt_unknown_schedule")?.blockers).not.toContain("Scheduled work");
    expect(f.list).toHaveBeenCalledTimes(2);
    expect(f.schedules).toHaveBeenCalledTimes(2);
    expect(f.mutation).not.toHaveBeenCalled();
    f.stop();
  });

  it("protects references, unanswered chats and unverified history instead of suggesting cleanup", async () => {
    const rows = [
      agentPage("agt_reference", { workspaceId: null, title: "SWE • ADHOC • Reference for next year", updatedAt: ago(365 * DAY) }),
      agentPage("agt_unanswered", { workspaceId: null, title: "SWE • ADHOC • Pending question", updatedAt: ago(60_000) }),
      agentPage("agt_unreadable", { workspaceId: null, title: "SWE • ADHOC • History unavailable", updatedAt: ago(7 * DAY) }),
    ];
    const histories: Record<string, unknown[] | Error> = {
      agt_reference: [{ item: { type: "user_message", text: "Keep this open for reference next year." } }],
      agt_unanswered: [{ item: { type: "user_message", text: "What should we do next?" } }],
      agt_unreadable: new Error("provider timeline unavailable"),
    };
    const f = fixture(() => rows, { history: (id) => histories[id] ?? new Error("unexpected id") });
    const report = await f.call();
    const byId = new Map(report.candidates.map((candidate) => [candidate.sessionId, candidate]));
    expect(byId.get("agt_reference")).toMatchObject({ eligible: false, action: "none" });
    expect(byId.get("agt_reference")?.blockers).toContain("Conversation indicates reference");
    expect(byId.get("agt_unanswered")).toMatchObject({ eligible: false, action: "none" });
    expect(byId.get("agt_unanswered")?.history).toMatchObject({ state: "verified", signal: "unanswered" });
    expect(byId.get("agt_unanswered")?.blockers).toContain("Conversation has an unanswered user message");
    expect(byId.get("agt_unreadable")).toMatchObject({ eligible: false, action: "none" });
    expect(byId.get("agt_unreadable")?.blockers).toContain("Conversation history unverified");
    expect(byId.get("agt_unreadable")?.history).toMatchObject({ state: "unverified", reason: expect.stringContaining("timeline unavailable") });
    expect(report.summary.eligible).toBe(0);
    expect(report.summary.historyUnverified).toBeGreaterThan(0);
    expect(f.mutation).not.toHaveBeenCalled();
    f.stop();
  });

  it("compares actual timeline content across the two reads: a mutated message yields zero recommendations and historyEqual false", async () => {
    const rows = [agentPage("agt_chat", { workspaceId: null, title: "SWE • ADHOC • Idle chat", updatedAt: ago(1_000) })];
    const f = fixture(() => rows, {
      history: (_id, pass) => [{ item: { type: "user_message", text: pass === 1 ? ABANDON_MESSAGE : "Changed while reading; keep this open for reference." } }],
    });
    const report = await f.call();
    expect(f.timelineReads).toHaveBeenCalled();
    expect(report.comparison).toMatchObject({ unchanged: false, identityEqual: true, historyEqual: false, historyVerified: true });
    expect(report.candidates).toEqual([]);
    expect(report.summary.eligible).toBe(0);
    expect(f.mutation).not.toHaveBeenCalled();
    f.stop();
  });

  it("protects every row when the complete schedule reader has a gap or another host identity", async () => {
    for (const schedules of [
      async () => ({ complete: false as const, gap: "schedule connector unavailable" }),
      async () => ({ complete: true as const, hostId: "other-host", schedules: [] }),
      async () => ({ complete: true as const, hostId: "host-a", schedules: [{ target: { type: "agent" }, status: "active" }] }) as never,
      async () => { throw new Error("schedule read failed"); },
    ] as CompleteScheduleReader[]) {
      const f = fixture(() => [agentPage("agt_old", { workspaceId: null, title: "SWE • ADHOC • Old", updatedAt: ago(400 * DAY) })], { schedules });
      const report = await f.call();
      expect(report.candidates).toHaveLength(1);
      expect(report.candidates[0]).toMatchObject({ eligible: false, action: "none" });
      expect(report.candidates[0]!.blockers).toContain("Schedule inventory unavailable");
      expect(f.mutation).not.toHaveBeenCalled();
      f.stop();
    }
  });

  it("zeroes recommendations when the second read changes or fails, and reports partial inventory as blocked, never clear", async () => {
    let read = 0;
    const changed = fixture(() => {
      read += 1;
      return [agentPage("agt_old", { workspaceId: null, title: read === 1 ? "SWE • ADHOC • Before" : "SWE • ADHOC • Renamed during dry run" })];
    });
    const changedReport = await changed.call();
    expect(changedReport.comparison).toMatchObject({ unchanged: false, identityEqual: false, historyEqual: true });
    expect(changedReport.candidates).toEqual([]);
    expect(changedReport.blockedByInventory).toBe(true);
    expect(changed.mutation).not.toHaveBeenCalled();

    // A schedule change between the two reads is changed state and also zeroes recommendations.
    let scheduleRead = 0;
    const scheduleChanged = fixture(
      () => [agentPage("agt_old", { workspaceId: null, title: "SWE • ADHOC • Old" })],
      { schedules: async () => {
        scheduleRead += 1;
        return { complete: true, hostId: "host-a", schedules: scheduleRead === 1 ? [] : [{ target: { type: "agent", agentId: "agt_old" }, status: "active" }] };
      } },
    );
    const scheduleReport = await scheduleChanged.call();
    expect(scheduleReport.comparison.unchanged).toBe(false);
    expect(scheduleReport.candidates).toEqual([]);
    expect(scheduleReport.blockedByInventory).toBe(true);

    let calls = 0;
    const partial = fixture(() => {
      calls += 1;
      if (calls > 1) throw new Error("page read failed");
      return [agentPage("agt_old", { workspaceId: null, title: "SWE • ADHOC • Old" })];
    });
    const report = await partial.call();
    expect(report).toMatchObject({ inventoryComplete: false, blockedByInventory: true, writeCount: 0, writes: [], candidates: [] });
    expect(report.comparison.unchanged).toBe(false);
    expect(partial.mutation).not.toHaveBeenCalled();

    // A failed first read returns a blocked empty report.
    const firstFailed = fixture(() => { throw new Error("host offline"); });
    expect(await firstFailed.call()).toMatchObject({ inventoryComplete: false, blockedByInventory: true, candidates: [], writes: [] });
  });

  it("resolves epic and ticket aliases conservatively and records conflicts instead of guessing", () => {
    expect(resolveRootLink({ labels: { epic: "ASMA-100" } })).toEqual({ rootKey: "ASMA-100", rootKind: "epic", conflictReason: null });
    expect(resolveRootLink({ labels: { "jira.epic": "ASMA-200" } })).toEqual({ rootKey: "ASMA-200", rootKind: "epic", conflictReason: null });
    expect(resolveRootLink({ labels: { "origin.epic": "asma-300" } })).toEqual({ rootKey: "ASMA-300", rootKind: "epic", conflictReason: null });
    expect(resolveRootLink({ labels: { epic: "ASMA-100", "jira.epic": "ASMA-100" } })).toEqual({ rootKey: "ASMA-100", rootKind: "epic", conflictReason: null });
    expect(resolveRootLink({ labels: { epic: "ASMA-100", "jira.epic": "ASMA-101" } }).conflictReason).toContain("Conflicting epic labels");
    expect(resolveRootLink({ labels: { "jira.issue": "ASMA-101" } })).toEqual({ rootKey: "ASMA-101", rootKind: "issue", conflictReason: null });
    expect(resolveRootLink({ labels: { task: "ASMA-101", "jira.issue": "ASMA-102" } }).conflictReason).toContain("Conflicting ticket labels");
    expect(resolveRootLink({ labels: { epic: "ASMA-100", "jira.issue": "ASMA-101" } }).conflictReason).toContain("both epic ASMA-100 and ticket ASMA-101");
    expect(resolveRootLink({ labels: { epic: "not a key" } }).conflictReason).toContain("Malformed epic label");
    expect(resolveRootLink({ labels: {} })).toEqual({ rootKey: null, rootKind: null, conflictReason: null });
  });

  it("maps the shared projection verdict conservatively and defaults schedule evidence to unknown when absent", () => {
    const schedule: ReconciliationSchedule = { status: "clear" };
    const missingWorkspacePage = agentPage("agt_uncertain", { title: "SWE • ADHOC • Missing workspace", workspaceId: "wks_missing" });
    const entries = [
      toDirectoryEntry({ agent: missingWorkspacePage.agent as unknown as AgentDirectoryPage["agent"], project: null }),
      toDirectoryEntry(agentPage("agt_linked", { title: "SWE • ASMA-200 • Alias", workspaceId: "wks_adam", workspaceName: "LSA", projectName: "DESK • ADAM", labels: { role: "SWE", "origin.epic": "ASMA-200" } }) as unknown as AgentDirectoryPage),
      toDirectoryEntry(agentPage("agt_conflict", { title: "SWE • Conflict", workspaceId: "wks_adam", workspaceName: "LSA", projectName: "DESK • ADAM", labels: { role: "SWE", epic: "ASMA-100", "jira.epic": "ASMA-101" } }) as unknown as AgentDirectoryPage),
      toDirectoryEntry(agentPage("agt_child", { title: "SWE • ADHOC • Child", workspaceId: null, parentAgentId: "agt_parent", labels: { "paseo.parent-agent-id": "agt_parent" } }) as unknown as AgentDirectoryPage),
    ];
    const [uncertain, linked, conflict, child] = reconciliationSessions(entries, () => schedule);
    expect(uncertain).toMatchObject({ placement: "uncertain" });
    expect(uncertain?.link).toBeNull();
    expect(uncertain?.schedule).toEqual(schedule);
    expect(linked?.link).toEqual({ rootKey: "ASMA-200", workOwnerCompletion: null, trackerRoot: null });
    expect(linked?.durable).toBe(true);
    expect(uncertain?.durable).toBeUndefined();
    expect(conflict?.link).toBeNull();
    expect(conflict?.linkConflictReason).toContain("Conflicting epic labels");
    expect(child?.parentBindingConflict).toBeUndefined();
    const [defaultSchedule] = reconciliationSessions([entries[0]!]);
    expect(defaultSchedule?.schedule).toMatchObject({ status: "unknown", gap: expect.stringContaining("No complete schedule inventory") });
    const [conflictBinding] = reconciliationSessions([toDirectoryEntry(agentPage("agt_binding", {
      title: "SWE • ADHOC • Conflict", workspaceId: null, parentAgentId: "agt_parent", labels: { "paseo.parent-agent-id": "agt_other" },
    }) as unknown as AgentDirectoryPage)], () => schedule);
    expect(conflictBinding?.parentBindingConflict).toBe(true);
  });
});

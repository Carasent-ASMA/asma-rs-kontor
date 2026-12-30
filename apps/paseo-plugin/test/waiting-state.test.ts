import { describe, expect, it } from "vitest";

import { isSessionRunning, isSessionWaiting, sortDirectoryEntries, toDirectoryEntry, waitingOnCount, type AgentDirectoryPage, type DirectoryEntry, type DirectoryState } from "../client/session-directory";
import { aggregateState, buildOrganizationTree, sessionState, STATE_LABELS, STATE_PRIORITY } from "../client/session-organization";
import { CHAIN_STATE_LABELS, chainState } from "../client/session-results";
import { sessionStateCounts, waitingUnavailable } from "../client/session-state-counts";
import { backgroundWorkLabel, matchesStatus } from "../client/session-view";
import { sessionEntry } from "./session-fixtures";

/** A wire record with nothing but what a row needs, plus the field under test. */
const row = (waitingOn: unknown, extra: Record<string, unknown> = {}) => toDirectoryEntry({
  agent: { id: "s-1", title: "Fixture", status: "idle", provider: "p", cwd: "/fixture", createdAt: "2026-10-18T10:00:00Z", updatedAt: "2026-10-18T10:00:00Z", ...extra, ...(waitingOn === undefined ? {} : { waitingOn }) },
  project: null,
} as unknown as AgentDirectoryPage);

const oneTask = { backgroundWork: { count: 1 } };

describe("Paseo's waiting count", () => {
  it("reads only a whole, non-negative waitingOn from the host", () => {
    expect(row(2).waitingOn).toBe(2);
    expect(row(0).waitingOn).toBe(0);
    for (const malformed of ["2", 0.5, -1, Number.NaN, null, true, [], {}]) {
      expect("waitingOn" in row(malformed), String(malformed)).toBe(false);
      // A number Kontor cannot trust is not reported: the running background tasks stand in.
      expect(waitingOnCount(row(malformed, oneTask))).toBe(1);
      expect(sessionState(row(malformed))).toBe("idle");
    }
    expect("waitingOn" in row(undefined)).toBe(false);
  });

  it("takes the host's number first, and the running background tasks only where none is sent", () => {
    expect(waitingOnCount(sessionEntry("more", { waitingOn: 3, ...oneTask }))).toBe(3);
    // A reported zero is the host's answer, even while it lists a running task.
    expect(waitingOnCount(sessionEntry("zero", { waitingOn: 0, ...oneTask }))).toBe(0);
    expect(waitingOnCount(sessionEntry("split", { backgroundWork: { count: 2, runningCount: 1 } }))).toBe(1);
    expect(waitingOnCount(sessionEntry("older", { backgroundWork: { count: 2 } }))).toBe(2);
    expect(waitingOnCount(sessionEntry("heartbeat", { backgroundWork: { count: 1, runningCount: 0 } }))).toBe(0);
    expect(waitingOnCount(sessionEntry("unreported"))).toBe(0);
  });
});

describe("the Waiting state", () => {
  const running = sessionEntry("running", { status: "running", waitingOn: 2, backgroundWork: { count: 2 } });
  const waiting = sessionEntry("waiting", { waitingOn: 2 });
  const finished = sessionEntry("finished", { waitingOn: 1, ...oneTask, requiresAttention: true, attentionReason: "finished" });
  const older = sessionEntry("older", oneTask);
  const unread = sessionEntry("unread", { requiresAttention: true, attentionReason: "finished" });
  const heartbeat = sessionEntry("heartbeat", { backgroundWork: { count: 1, runningCount: 0 } });

  it("is neither Running nor Idle: no turn runs and something is still unfinished", () => {
    for (const entry of [waiting, finished, older]) {
      expect(sessionState(entry), entry.id).toBe("waiting");
      expect(chainState(entry)).toBe("waiting");
      expect([isSessionRunning(entry), isSessionWaiting(entry)]).toEqual([false, true]);
      expect(["running", "waiting", "idle"].map((status) => matchesStatus(entry, status as "idle"))).toEqual([false, true, false]);
    }
    expect([sessionState(running), matchesStatus(running, "running"), matchesStatus(running, "waiting")]).toEqual(["running", true, false]);
    expect([sessionState(heartbeat), matchesStatus(heartbeat, "idle"), matchesStatus(heartbeat, "waiting")]).toEqual(["idle", true, false]);
    expect(STATE_LABELS.waiting).toBe("Waiting");
    expect(CHAIN_STATE_LABELS.waiting).toBe("Waiting");
  });

  it("keeps Paseo's order: a question and an error above it, a finished notice below it", () => {
    expect(sessionState(sessionEntry("asking", { waitingOn: 1, needsInput: true }))).toBe("needs_input");
    expect(sessionState(sessionEntry("failed", { waitingOn: 1, status: "error" }))).toBe("failed");
    expect(STATE_PRIORITY).toEqual(["needs_input", "failed", "running", "waiting", "attention", "initializing", "idle", "closed"]);
    expect(sortDirectoryEntries([unread, waiting, sessionEntry("busy", { status: "running" })]).map((entry) => entry.id)).toEqual(["busy", "waiting", "unread"]);
    const lead = (...entries: DirectoryEntry[]) => aggregateState(buildOrganizationTree({ entries })[0]!.aggregate);
    expect(lead(waiting, running)).toBe("running");
    expect(lead(waiting, unread)).toBe("waiting");
    expect(buildOrganizationTree({ entries: [waiting, older, unread] })[0]!.aggregate).toMatchObject({ waiting: 2, running: 0, attention: 1 });
  });

  it("leaves a finished chat that still waits in the Attention filter", () => {
    expect(matchesStatus(finished, "attention")).toBe(true);
  });

  it("names what a row waits for, without a count below zero", () => {
    const note = (patch: Parameters<typeof sessionEntry>[1]) => backgroundWorkLabel(sessionEntry("note", patch));
    expect(note({ waitingOn: 1, ...oneTask })).toBe("Waiting for 1 background task");
    expect(note({ waitingOn: 2 })).toBe("Waiting for 2 other chats");
    expect(note({ waitingOn: 1 })).toBe("Waiting for 1 other chat");
    expect(note({ waitingOn: 3, ...oneTask })).toBe("Waiting for 1 background task and 2 other chats");
    expect(note({ backgroundWork: { count: 2 } })).toBe("Waiting for 2 background tasks");
    // Fewer counted than running: the host's number bounds the tasks, and no negative chat count appears.
    expect(note({ waitingOn: 1, backgroundWork: { count: 2 } })).toBe("Waiting for 1 background task");
    // A running turn keeps the task total; a heartbeat between runs never says waiting.
    expect(note({ status: "running", waitingOn: 2, backgroundWork: { count: 2 } })).toBe("2 background tasks");
    expect(note({ backgroundWork: { count: 1, runningCount: 0 } })).toBe("1 background task · none running");
    expect(note({ waitingOn: 0 })).toBeNull();
  });
});

describe("the Waiting counter", () => {
  const state = (source: "direct" | "catalog" | "catalog-snapshot", ...entries: DirectoryEntry[]): DirectoryState =>
    ({ source, entries, status: "ready", live: true, inventoryComplete: true, pages: 1, lastUpdatedAt: 0, includeArchived: false, error: null, staleReason: null });
  const count = (read: DirectoryState) => sessionStateCounts({ state: read, universe: read.entries, candidates: read.entries, favorites: [], refined: false,
    includeArchived: false, freshness: "Live", blocked: null, providerBlocked: { text: "—", label: "" } }).waiting;

  it("never says zero on a read that cannot know the number", () => {
    for (const source of ["catalog", "catalog-snapshot"] as const) {
      expect(count(state(source, sessionEntry("a", { waitingOn: 1 })))).toMatchObject({ text: "—", label: expect.stringContaining("shared catalog") });
    }
    expect(count(state("direct", sessionEntry("silent")))).toMatchObject({ text: "—", label: expect.stringContaining("may not report it") });
  });

  it("says reading before the first read, and zero for a complete read without sessions from any source", () => {
    expect(count({ ...state("direct"), lastUpdatedAt: null }).text).toBe("…");
    for (const source of ["direct", "catalog", "catalog-snapshot"] as const) expect(count(state(source)).text, source).toBe("0");
  });

  it("never says zero for an incomplete or unavailable source", () => {
    expect(count({ ...state("catalog"), inventoryComplete: false }).text).toBe("—");
    expect(count({ ...state("direct"), inventoryComplete: false }).text).toBe("…");
    expect(waitingUnavailable({ ...state("direct"), source: "unavailable" })).not.toBeNull();
  });

  it("calls a host silent only after a complete read", () => {
    const silent = state("direct", sessionEntry("silent"));
    // The first page of a walk has rows and no read time; a partial inventory has a read time and more to come.
    for (const read of [{ ...silent, status: "loading" as const, lastUpdatedAt: null }, { ...silent, inventoryComplete: false }]) {
      expect(count(read).text).toBe("…");
      expect(waitingUnavailable(read)).toBeNull();
    }
    expect(count(silent).text).toBe("—");
  });

  it("holds only the rows that read Waiting, and lets no chat with unfinished work fall into Idle", () => {
    const asking = sessionEntry("asking", { waitingOn: 1, needsInput: true, ...oneTask });
    const failed = sessionEntry("failed", { waitingOn: 1, status: "error", ...oneTask });
    for (const entry of [asking, failed]) expect([matchesStatus(entry, "waiting"), matchesStatus(entry, "idle")], entry.id).toEqual([false, false]);
    expect([matchesStatus(asking, "needs_input"), matchesStatus(failed, "error")]).toEqual([true, true]);
    expect(count(state("direct", sessionEntry("a", { waitingOn: 2 }), asking, failed)).text).toBe("1");
  });

  it("counts once the host reports either number on any row", () => {
    expect(count(state("direct", sessionEntry("a", { waitingOn: 0 }))).text).toBe("0");
    expect(count(state("direct", sessionEntry("a", { backgroundWork: { count: 0 } }))).text).toBe("0");
    expect(count(state("direct", sessionEntry("a", { waitingOn: 2 }), sessionEntry("b", oneTask), sessionEntry("c"))).text).toBe("2");
  });
});

import { goalRows } from "../client/goal-status";
import type { Goal } from "../shared/goal";
import { afterEach, describe, expect, it, vi } from "vitest";
import { providerBlockedView, type ProviderRefusalReads } from "../client/provider-blocked-filter";
import type { DirectoryEntry, DirectoryState } from "../client/session-directory";
import { startSwitchCounts, switchViewPatch } from "../client/session-state-shortcuts";
import { DEFAULT_SESSION_FILTERS, filterDirectoryEntries, QUICK_STATUS_FILTERS, type StatusFilter } from "../client/session-view";
import type { SessionViewState } from "../client/session-view-store";
import { sessionEntry } from "./session-fixtures";

const VIEW: SessionViewState = { ...DEFAULT_SESSION_FILTERS, scrollOffset: 0 };
const entries = [
  sessionEntry("running", { status: "running", projectKey: "project-a" }),
  sessionEntry("question", { status: "running", needsInput: true, attentionReason: "permission", projectKey: "project-b" }),
  sessionEntry("finished", { requiresAttention: true, attentionReason: "finished" }),
  sessionEntry("blocked", { status: "error", needsInput: true }),
  sessionEntry("error", { status: "error" }),
  sessionEntry("archived", { status: "running", needsInput: true, archivedAt: "2026-10-18T10:00:00Z" }),
];
const state: DirectoryState = { entries, status: "ready", live: true, inventoryComplete: true, pages: 1, lastUpdatedAt: 0, includeArchived: true, error: null, staleReason: null };
const read = (entry: DirectoryEntry, blocked: boolean) => ({ availability: { agentId: entry.id, checkedAt: "2026-10-18T10:00:10.000Z", revision: entry.updatedAt,
  state: "readable" as const, reason: "Exact read" }, refusal: blocked ? { state: "current" as const, read: "fresh" as const } : null });
const reads: ProviderRefusalReads = new Map([["blocked", read(entries[3]!, true)], ["error", read(entries[4]!, false)]]);
afterEach(() => vi.restoreAllMocks());

describe("Start/switch status counts and destination identity", () => {
  it("uses the same ordinary all-project set and canonical predicate as each destination, with overlapping categories", () => {
    vi.spyOn(Date, "now").mockReturnValue(Date.parse("2026-10-18T10:00:30Z"));
    const counts = startSwitchCounts(state, "Live", { reads });
    const expected: Partial<Record<StatusFilter, string[]>> = { running: ["running", "question"], needs_input: ["question", "blocked"], provider_blocked: ["blocked"], error: ["blocked", "error"] };
    for (const status of Object.keys(expected) as StatusFilter[]) {
      const destination = { ...VIEW, ...switchViewPatch(VIEW, { status, query: "" }) };
      const rows = status === "provider_blocked" ? providerBlockedView({ state, includeArchived: false, candidates: entries, reads, freshness: "Live", blocked: null }).sessions
        : filterDirectoryEntries(entries, destination);
      expect(rows.map(entry => entry.id)).toEqual(expected[status]);
      expect(counts[status].text).toBe(String(new Set(rows.map(entry => entry.id)).size));
    }
    expect(counts.needs_input.text).toBe("2"); // finished-only Attention is not a question.
    expect(counts.provider_blocked.text).toBe("1"); // An unblocked native error remains only Error.
  });

  it("does not infer provider blocks from error/attention or claim zero for unchecked errors", () => {
    const counts = startSwitchCounts(state, "Live");
    expect(counts.error.text).toBe("2");
    expect(counts.provider_blocked.text).toBe("…");
    expect(counts.provider_blocked.label).toContain("2 not checked");
  });

  it("counts every ID once, across projects, regardless of the Recent eight-row cap", () => {
    const many = Array.from({ length: 19 }, (_, index) => sessionEntry(`run-${index}`, { status: "running", projectKey: index % 2 ? "a" : "b" }));
    expect(startSwitchCounts({ ...state, entries: [...many, many[0]!] }, "Live").running.text).toBe("19");
  });

  it.each([
    { name: "unread", patch: { lastUpdatedAt: null }, freshness: "Reading" },
    { name: "partial", patch: { inventoryComplete: false }, freshness: "Live" },
    { name: "unknown completeness", patch: { inventoryComplete: undefined }, freshness: "Live" },
    { name: "offline", patch: { live: false }, freshness: "Host offline" },
    { name: "stale", patch: { status: "stale" as const, live: false }, freshness: "Stale" },
    { name: "reconnecting", patch: { live: false }, freshness: "Reconnecting" },
  ])("does not present verified zero or Live for $name", ({ patch, freshness }) => {
    const counts = startSwitchCounts({ ...state, entries: [], ...patch }, freshness);
    for (const status of [...QUICK_STATUS_FILTERS, "provider_blocked"] as const) expect(counts[status].text).toBe("…");
  });

  it("moves from unknown through retained counts to verified zero only after a complete live read", () => {
    expect(startSwitchCounts({ ...state, entries: [], lastUpdatedAt: null, status: "error" }, "Unavailable").running.text).toBe("—");
    expect(startSwitchCounts(state, "Host offline").running.text).toBe("…");
    expect(startSwitchCounts({ ...state, entries: [] }, "Live").running.text).toBe("0");
    expect(startSwitchCounts({ ...state, entries: [] }, "Live").provider_blocked.text).toBe("0");
  });

  it("refines every count by the search and counts Last visited and Favorites from the given IDs", () => {
    const counts = startSwitchCounts(state, "Live", { query: "question", recent: ["running", "question", "archived"], favorites: ["error"] });
    expect(counts.running).toMatchObject({ text: "1/2" });
    expect(counts.recent).toMatchObject({ text: "1/2" });
    expect(counts.favorites).toMatchObject({ text: "0/1" });
  });

  it("counts Archived only over a read that covers it, and never adds archived sessions to another state", () => {
    const ordinary = { ...state, entries: entries.filter((entry) => entry.archivedAt === null), includeArchived: false };
    const narrow = startSwitchCounts(ordinary, "Live", { reads }), wide = startSwitchCounts(state, "Live", { reads });
    expect(narrow.archived).toMatchObject({ text: "—", label: "Count unavailable: this read does not cover archived sessions" });
    expect(wide.archived.text).toBe("1");
    expect({ ...wide, archived: null }).toEqual({ ...narrow, archived: null });
    expect(startSwitchCounts(state, "Live", { query: "question" }).archived.text).toBe("0/1");
    expect(startSwitchCounts({ ...state, status: "loading", inventoryComplete: false }, "Reading").archived.text).toBe("…");
  });

  it("hands over exactly the switcher's state and search, clearing other refinements and keeping presentation", () => {
    const view: SessionViewState = { ...VIEW, status: "recent", query: "old search",
      task: { jira: "ASMA-1", kontorId: null, label: "Task" }, epic: { kind: "known", key: "ASMA-2" }, streams: ["other"], shortcut: "other",
      assignment: "me", layout: "grouped", grouping: "role", sort: "title", sortDirection: "asc", peek: { sessionId: "old", resultsOffset: 8 } };
    const patch = switchViewPatch(view, { status: "needs_input", query: "fix" });
    expect({ ...view, ...patch }).toMatchObject({ status: "needs_input", query: "fix", work: "mine",
      task: null, epic: null, streams: null, shortcut: null, assignment: "any", peek: null, layout: "grouped", grouping: "role", sort: "title", sortDirection: "asc" });
    for (const key of ["layout", "grouping", "sort"]) expect(patch).not.toHaveProperty(key);
    expect(view.query).toBe("old search");
    expect(switchViewPatch(VIEW, { status: "archived", query: "x" })).toMatchObject({ status: "archived", query: "x" });
  });
});

describe("Goals in Questions", () => {
  const lead = sessionEntry("lead", { workspaceId: "work", labels: { role: "LSA" }, status: "running" });
  const current: Goal = { owner: lead.id, id: "g", version: 1, status: "working", name: "A goal", result: "A result", merge: false, release: false,
    limit: null, now: "", epic: null, runs: 0, started: null, suggested: null, button: null, history: [] };
  const rows = (patch: Partial<Goal>, source = [lead], local = true) => goalRows(source, new Map([[lead.id, { ...current, ...patch }]]), local);
  it("counts the same lead once in both views, without creating or losing a native permission", () => {
    for (const patch of [{ status: "start" }, { status: "needs" }, { suggested: { draft: current, why: "Extend" } }] as Partial<Goal>[]) {
      const visible = rows(patch);
      expect(visible[0]).toMatchObject({ status: "running", needsInput: false, pendingPermissionCount: 0, goal: { question: true } });
      expect(startSwitchCounts({ ...state, entries: visible }, "Live").needs_input.text).toBe("1");
      expect(filterDirectoryEntries(visible, { ...VIEW, status: "needs_input" })).toEqual(visible);
      const native = { ...lead, needsInput: true, pendingPermissionCount: 1 };
      for (const change of [patch, {}]) expect(startSwitchCounts({ ...state, entries: rows(change, [native]) }, "Live").needs_input.text).toBe("1");
    }
    const report = { now: "Waiting for goal TEST-12 to finish." };
    const both = [...rows(report), { ...lead, id: "other", goal: { question: true, label: "Goal · Needs you", proposal: true } }];
    expect(both[0]?.goal?.label).toBe("Goal · Waiting on TEST-12");
    expect(startSwitchCounts({ ...state, entries: both }, "Live").needs_input.text).toBe("1");
    expect(filterDirectoryEntries(both, { ...VIEW, status: "needs_input" }).map(entry => entry.id)).toEqual(["other"]);
    expect(rows({})[0]?.goal?.label).toBe("Goal · Working");
    expect(rows({ status: "needs", button: "resume" })[0]?.goal).toEqual({ label: "Goal · Reminders idle", question: false, proposal: false });
    for (const status of ["working", "checking", "paused", "done", "stopped"] as const)
      expect(filterDirectoryEntries(rows({ status }), { ...VIEW, status: "needs_input" })).toHaveLength(0);
  });
  it("leaves the directory, other hosts, workers, archives and catalog copies alone", () => {
    expect(rows({ status: "needs" }, [lead], false)[0]).toBe(lead);
    for (const patch of [{ labels: { role: "QA" } }, { parentAgentId: "parent" }, { archivedAt: "then" }, { catalogCopyAt: "then" }, { id: "other" }]) {
      const other = { ...lead, ...patch };
      expect(rows({ status: "needs" }, [other])[0]).toBe(other);
    }
    expect(lead.goal).toBeUndefined();
  });
});

import { describe, expect, it } from "vitest";
import { goalSchema, type Goal } from "../shared/goal";
import { goalActionLabel, goalLinks, goalRows } from "../client/goal-status";
import { nativeSummary, inboxEntries } from "../client/page-data";
import { matchesStatus } from "../client/session-view";
import { sessionEntry } from "./session-fixtures";

const entry = (id: string, ticket: string) => sessionEntry(id, { workspaceId: "work", labels: { role: "LSA", ticket } });
const source = entry("source", "TEST-12"), first = entry("first", "TEST-20"), second = entry("second", "TEST-21");
const directory = [source, first, second];
const current: Goal = { owner: source.id, id: "g", version: 2, status: "working", name: "Tools", result: "Install the tools.", merge: false,
  release: false, limit: null, now: "Testing", epic: null, runs: 0, started: null, suggested: null, button: null, history: [] };
const a: Goal = { ...current, id: "a", owner: first.id, name: "Reports", now: "Waiting for the TEST-12 lead’s repairs TEST-15 and TEST-16." };
const b: Goal = { ...current, id: "b", owner: second.id, name: "Settings", now: "Waiting for goal TEST-12 to install the repair." };
const feed = (...items: Goal[]) => new Map(items.map(g => [g.owner, g]));
const project = (patch: Partial<Goal> = {}) => goalRows(directory, feed({ ...current, ...patch }, a, b), true);
const questions = (rows: typeof directory | ReturnType<typeof goalRows>) => rows.filter(row => matchesStatus(row, "needs_input")).map(row => row.id);

describe("Visible dependencies and independent decisions", () => {
  it("keeps the linked Goal's own decision separate from the source's wait", () => {
    const other: Goal = { ...current, status: "needs", now: "Which target?" };
    const waiting = goalSchema.parse({ ...a, status: "checking", now: "Waiting on the other lead.",
      waiting: { role: "lead", owner: other.owner, source: other.id, key: "TEST-12", text: "Waiting on TEST-12." } });
    const rows = goalRows(directory, feed(other, waiting), true);
    expect(questions(rows)).toEqual(["source"]);
    expect(rows[1]?.goal?.waitingFor).toMatchObject({ owner: source.id, key: "TEST-12" });
    expect(goalActionLabel(waiting)).toBe("Waiting on TEST-12");
    expect(goalLinks(directory, feed({ ...other, id: "replacement" }, waiting)).size).toBe(0);
    expect(goalActionLabel({ ...a, now: "Resume this worker?", button: "worker", status: "needs" })).toBe("Review worker hold");
    expect(goalActionLabel({ ...a, now: "No activity", button: "resume", status: "checking" })).toBe("Reminders idle");
  });
  it("shows each direction of two waits without inventing a decision", () => {
    const rows = project();
    expect(rows[0]?.goal).toMatchObject({ neededBy: "TEST-20, TEST-21", label: "Goal · Working · Needed by TEST-20, TEST-21" });
    expect(rows[1]?.goal?.waitingFor).toEqual({ key: "TEST-12", owner: source.id, name: "Tools", from: "TEST-20 · Reports" });
    expect(rows[2]?.goal?.label).toBe("Goal · Waiting on TEST-12");
    expect(questions(rows)).toEqual([]);
    expect(nativeSummary(rows).needsInput).toBe(0);
    expect(inboxEntries(rows)).toHaveLength(0);
  });
  it("sends a single decision to the owner and clears it on the next snapshot", () => {
    for (const patch of [{ suggested: { why: "Extend", draft: current } }, { status: "needs", button: "limit" },
      { status: "needs", button: "done" }, { status: "needs", now: "Which environment?" }, { status: "start" }] as Partial<Goal>[]) {
      const rows = project(patch);
      expect(questions(rows)).toEqual(["source"]);
      expect(inboxEntries(rows).map(entry => entry.id)).toEqual(["source"]);
      expect(nativeSummary(rows).needsInput).toBe(1);
      expect(rows[0]!.pendingPermissionCount).toBe(0);
    }
    expect(questions(project())).toEqual([]);
  });
  it("preserves a waiting chat's own permission request", () => {
    const rows = goalRows([source, { ...first, needsInput: true, pendingPermissionCount: 1 }], feed(current, a), true);
    expect(questions(rows)).toEqual(["first"]);
    expect(rows[1]?.goal?.question).toBe(false);
  });
  it("keeps an explicit check bound to its owner, even with another lead for the epic", () => {
    const check: Goal = { ...a, now: "Waiting for QA", status: "checking", waiting: { epic: "TEST-12", task: "TEST-18", role: "QA", owner: source.id, source: current.id } };
    const all = [...directory, entry("ambiguous", "TEST-12")];
    const links = goalLinks(all, feed(current, check, b));
    expect(links.get(source.id)?.waiting.map(row => row.id)).toEqual(["first"]);
    expect(links.get(second.id)).toBeUndefined();
    expect(questions(goalRows(all, feed(current, check, b), true))).toEqual([]);
  });
  it("checks the source goal ID across the public feed and never routes to a replacement", () => {
    const check = goalSchema.parse({ ...a, status: "checking", waiting: { epic: "TEST-12", task: "TEST-18", role: "AUD", owner: source.id, source: current.id } });
    expect(check.waiting?.source).toBe(current.id);
    for (const changed of [{ ...current, id: "replacement", suggested: { why: "New", draft: current } }, { ...current, status: "done" as const }]) {
      const goals = feed(changed, check);
      expect(goalLinks(directory, goals).size).toBe(0);
      expect(goalRows(directory, goals, true)[1]?.goal?.waitingFor).toBeUndefined();
    }
    if (check.waiting?.role !== "AUD") throw new Error("Missing audit wait");
    expect(goalLinks(directory, feed(current, { ...check, waiting: { ...check.waiting, source: undefined } })).size).toBe(0);
  });
  it("keeps the check visible while the waiting goal has a local decision", () => {
    const waiting = { epic: "TEST-12", task: "TEST-18", role: "QA" as const, owner: source.id, source: current.id };
    for (const check of [{ ...a, waiting, status: "checking" as const, suggested: { why: "Edit", draft: current } },
      { ...a, waiting, status: "needs" as const, button: "limit" as const }]) {
      const rows = goalRows(directory, feed(current, check), true);
      expect(questions(rows)).toEqual([first.id]);
      expect(rows[0]?.goal?.neededBy).toBe("TEST-20");
      expect(rows[1]?.goal?.waitingFor?.owner).toBe(source.id);
    }
  });
  it("keeps the question local through an audit wait, reply and verified wake", () => {
    const waiting = { epic: "TEST-12", task: "TEST-18", role: "AUD" as const, owner: source.id, source: current.id, text: "Waiting for AUD on TEST-18." };
    const asked: Goal = { ...a, waiting, status: "needs", now: "Which version?" };
    const rows = (goal: Goal) => goalRows(directory, feed(current, goal), true);
    expect(questions(rows(asked))).toEqual([first.id]);
    expect(rows(asked)[0]?.goal?.neededBy).toBe("TEST-20");
    expect(rows(asked)[1]?.goal?.waitingFor?.owner).toBe(source.id);
    const local = rows({ ...asked, waiting: { ...waiting, owner: first.id, source: a.id } });
    expect(local[1]?.goal?.label).toContain("View question · Waiting for AUD · TEST-18");
    expect(local[1]?.goal?.waitingFor).toBeUndefined();
    const replied = rows({ ...asked, status: "checking", now: waiting.text });
    expect(questions(replied)).toEqual([]);
    expect(replied[1]?.goal?.waitingFor?.owner).toBe(source.id);
    const woke = rows({ ...asked, waiting: undefined });
    expect(questions(woke)).toEqual([first.id]);
    expect(woke[1]?.goal?.waitingFor).toBeUndefined();
  });
  it("drops old and unverified relationships while preserving human decisions", () => {
    for (const status of ["paused", "done", "stopped", "needs"] as const)
      expect(goalLinks(directory, feed(current, { ...a, status })).size).toBe(0);
    expect(goalActionLabel({ ...current, status: "paused" })).toBe("Paused by you");
    expect(goalRows(directory, feed(current, a), true, false)[0]?.goal?.neededBy).toBeUndefined();
    expect(goalRows(directory, feed(current, a), false)).toBe(directory);
    expect(goalLinks([source, { ...first, archivedAt: "yesterday" }], feed(current, a)).size).toBe(0);
    expect(goalLinks(directory, feed(current, { ...a, now: "Work resumed" })).size).toBe(0);
  });
});

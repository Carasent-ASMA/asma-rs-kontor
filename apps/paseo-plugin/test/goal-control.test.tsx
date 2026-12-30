import { beforeEach, describe, expect, it, vi } from "vitest";
import type { PluginClientContext } from "@getpaseo/plugin/client";
import { goalSchema, placesFit, type Goal } from "../shared/goal";
import type { DirectoryEntry, DirectoryState } from "../client/session-directory";

const directory = vi.hoisted(() => ({ listener: null as null | ((state: unknown) => void) }));
vi.mock("@getpaseo/plugin/client", () => ({ useRpc: vi.fn() }));
vi.mock("react-native", () => ({ Text: "Text", TextInput: "TextInput", View: "View" }));
vi.mock("@getpaseo/plugin/client/react-native", () => ({ Icon: "Icon" }));
vi.mock("../client/page-controls", () => ({ CONTROL_HEIGHT: 32, Action: "Action", Copy: "Copy", Disclosure: "Disclosure", IconButton: "IconButton" }));
vi.mock("../client/use-session-directory", () => ({ bindHostDirectory: (listener: (state: unknown) => void) => { directory.listener = listener; return () => { directory.listener = null; }; } }));

import { contributeGoalControl, goalChip, hasGoal, pendingGoal } from "../client/goal-control";
import { changes, utcOf, when } from "../client/goal-view";

const GOAL: Goal = { owner: "lead", id: "goal-1", version: 1, status: "working", name: "Dashboard", result: "The dashboard runs.", merge: false, release: false,
  limit: null, now: "", epic: null, runs: 0, started: null, suggested: null, button: null, history: [] };
const entry = (id: string, patch: Partial<DirectoryEntry> = {}) => ({ id, labels: { role: "LSA" }, parentAgentId: null, archivedAt: null, workspaceId: "wks", ...patch }) as DirectoryEntry;
const state = (entries: DirectoryEntry[], complete = true) => ({ entries, status: "ready", inventoryComplete: complete }) as unknown as DirectoryState;

function setup(removeFooter?: () => void) {
  const chips = new Map<string, { button: { label: string; title: string }; removed: boolean }>();
  let feed!: (event: { goals: Goal[] }) => void;
  const closed: { onClosed?: () => void } = {};
  const client = {
    addComposerPill: vi.fn(({ agentId, button }: { agentId: string; button: { label: string; title: string } }) => {
      const chip = { button: { ...button }, removed: false };
      chips.set(agentId, chip);
      return { update: (patch: object) => Object.assign(chip.button, patch), remove: () => { chip.removed = true; chips.delete(agentId); } };
    }),
    addChatFooterItem: removeFooter ? vi.fn(() => removeFooter) : undefined,
    addTimelineRenderer: vi.fn(() => () => {}),
    subscribe: vi.fn((_contract: unknown, _input: unknown, onEvent: typeof feed, options: typeof closed) => { feed = onEvent; Object.assign(closed, options); return { ready: Promise.resolve(), release: async () => {} }; }),
  };
  const stop = contributeGoalControl(client as unknown as PluginClientContext);
  return { chips, client, closed, stop, feed: (goals: Goal[]) => feed({ goals }), list: (entries: DirectoryEntry[], complete?: boolean) => directory.listener!(state(entries, complete)) };
}

describe("goal chip", () => {
  beforeEach(() => { vi.useRealTimers(); });

  it("registers a live review only for open proposals and releases the footer on teardown", () => {
    const remove = vi.fn(), f = setup(remove);
    expect(f.client.addChatFooterItem).toHaveBeenCalledWith({ id: "goal-review", Component: expect.any(Function) });
    expect(pendingGoal(null)).toBe(false);
    expect(pendingGoal(GOAL)).toBe(false);
    expect(pendingGoal({ ...GOAL, status: "start" })).toBe(true);
    expect(pendingGoal({ ...GOAL, suggested: { why: "Extend", draft: GOAL } })).toBe(true);
    f.stop();
    expect(remove).toHaveBeenCalledOnce();
  });

  it("puts the status first, and an open suggestion needs the person", () => {
    expect(goalChip(null).label).toBe("Goal");
    expect(goalChip(GOAL).label).toBe("Working · Dashboard");
    const { name, result, merge, release, limit } = GOAL;
    expect(goalChip({ ...GOAL, status: "done", proven: false }).label).toBe("Closed by you · Dashboard");
    expect(goalChip({ ...GOAL, status: "done", proven: true }).label).toBe("Done · Dashboard");
    expect(goalChip({ ...GOAL, status: "checking", button: "resume" }).label).toBe("Waiting · Dashboard");
    expect(goalChip({ ...GOAL, suggested: { why: "", draft: { name, result, merge, release, limit } } }).label).toBe("Needs you · Dashboard");
    expect(goalChip(GOAL).icon).toBe(goalChip({ ...GOAL, name: "Other" }).icon);
  });

  it("belongs to a person's open lead chat only", () => {
    expect(hasGoal(entry("a"))).toBe(true);
    for (const patch of [{ labels: { role: "SWE" } }, { labels: {} }, { parentAgentId: "lead" }, { archivedAt: "2026-12-30T10:00:00Z" }, { workspaceId: null }] as Partial<DirectoryEntry>[])
      expect(hasGoal(entry("a", patch))).toBe(false);
  });

  it("follows the goal of its own chat and leaves other chats alone", () => {
    const f = setup();
    f.list([entry("lead"), entry("other"), entry("worker", { labels: { role: "SWE" }, parentAgentId: "lead" })]);
    expect([...f.chips.keys()]).toEqual(["lead", "other"]);
    f.feed([GOAL]);
    expect(f.chips.get("lead")!.button).toMatchObject({ label: "Working · Dashboard", title: "Goal: Working · Dashboard" });
    expect(f.chips.get("other")!.button.label).toBe("Goal");
    f.feed([{ ...GOAL, status: "done" }]);
    expect(f.chips.get("lead")!.button.label).toBe("Closed · Dashboard");
    expect(f.client.addComposerPill).toHaveBeenCalledTimes(2);
    // A partial list never takes a chip away. A complete list and an archived chat do.
    f.list([entry("lead")], false);
    expect(f.chips.size).toBe(2);
    f.list([entry("lead", { archivedAt: "2026-12-30T10:00:00Z" })], false);
    expect([...f.chips.keys()]).toEqual(["other"]);
    f.list([entry("lead")]);
    expect([...f.chips.keys()]).toEqual(["lead"]);
    f.stop();
    expect(f.chips.size).toBe(0);
  });

  it("opens the feed again when the host closed it", () => {
    vi.useFakeTimers();
    const f = setup();
    f.closed.onClosed!();
    vi.advanceTimersByTime(5_000);
    expect(f.client.subscribe).toHaveBeenCalledTimes(2);
    f.stop();
    f.closed.onClosed!();
    vi.advanceTimersByTime(5_000);
    expect(f.client.subscribe).toHaveBeenCalledTimes(2);
  });

  it("shows each change of a suggestion, also one of a few seconds or a year", () => {
    const { name, result, merge, release } = GOAL, from = { name, result, merge, release, limit: { until: "2027-01-31T17:00:00Z" } };
    expect(changes(from, from)).toEqual([]);
    for (const until of ["2028-01-31T17:00:00Z", "2027-01-31T17:00:30Z"])
      expect(changes(from, { ...from, limit: { until } }).map((row) => row.label)).toEqual(["Limit"]);
    expect(changes(from, { ...from, release: "dev, stage", limit: { runs: 1 } })).toMatchObject([
      { label: "Team may", before: "Build, test and fix", after: "Build, test and fix, release to dev, stage" }, { label: "Limit", after: "At most 1 Fleet run" }]);
  });

  it("keeps the place of a release, and an older goal means this Mac", () => {
    for (const [saved, shown] of [[true, "this Mac"], [false, false], ["stage", "stage"]]) expect(goalSchema.parse({ ...GOAL, release: saved }).release).toBe(shown);
    expect(goalSchema.safeParse({ ...GOAL, release: "" }).success).toBe(false);
    for (const places of [[], ["dev", "this Mac"], ["app.example.no", "miljø 2"]]) expect(placesFit(places)).toBe(true);
    for (const places of [["dev · No limit"], ["dev. No limit"], ["dev\u200b"], ["one two three four"], Array(40).fill("ab")]) expect(placesFit(places)).toBe(false);
  });

  it("reads an end date in this device's time and refuses past or impossible ones", () => {
    const now = new Date(2026, 11, 30, 12).getTime();
    const utc = utcOf("2026-12-31 18:00", now)!;
    expect(new Date(utc).getTime()).toBe(new Date(2026, 11, 31, 18).getTime());
    expect(utc).toMatch(/^2026-12-31T\d\d:00:00Z$/);
    expect(when(utc)).toMatch(/^31 Dec( 2026)? 18:00$/);
    expect(when("2031-12-31T12:00:00Z")).toMatch(/^\d+ \w{3} 203[12] /); // Another year is never left out.
    for (const text of ["2026-12-29 18:00", "2026-13-01 10:00", "2027-02-30 10:00", "Friday 18:00", ""]) expect(utcOf(text, now)).toBeNull();
  });
});

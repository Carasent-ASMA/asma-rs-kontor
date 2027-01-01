import { beforeEach, describe, expect, it, vi } from "vitest";
import type { PluginClientContext } from "@getpaseo/plugin/client";
import { goalSchema, placesFit, placesOf, type Goal } from "../shared/goal";
import type { DirectoryEntry, DirectoryState } from "../client/session-directory";

const directory = vi.hoisted(() => ({ listener: null as null | ((state: unknown) => void) }));
const ui = await vi.hoisted(async () => {
  const { deferredReact } = await import("./hermes-scoping");
  return { fresh: deferredReact, hooks: deferredReact(), state: {} as object };
});
vi.mock("react", async original => ({ ...await original<typeof import("react")>(),
  useEffect: (run: () => void, deps: unknown[]) => ui.hooks.react.useEffect(run, deps) }));
vi.mock("@getpaseo/plugin/client", () => ({ useRpc: vi.fn(), useSettings: (definition: unknown) => {
  expect(definition).toBe(goalDisplay);
  return ui.state;
} }));
vi.mock("react-native", () => ({ Text: "Text", View: "View" }));
vi.mock("@getpaseo/plugin/client/react-native", () => ({ Icon: "Icon", TextInput: "TextInput" }));
vi.mock("../client/page-controls", () => ({ CONTROL_HEIGHT: 32, Action: "Action", Copy: "Copy", Disclosure: "Disclosure", IconButton: "IconButton" }));
vi.mock("../client/use-session-directory", () => ({ bindHostDirectory: (listener: (state: unknown) => void) => { directory.listener = listener; return () => { directory.listener = null; }; } }));

import { contributeGoalControl, goalChip, hasGoal, pendingGoal } from "../client/goal-control";
import { goalDisplay } from "../client/goal-chip";
import { goalOf } from "../client/goal-store";
import { relatedLead } from "../client/goal-status";
import { changes, reviewPrompt, utcOf, when } from "../client/goal-view";

const GOAL: Goal = { owner: "lead", id: "goal-1", version: 1, status: "working", name: "Dashboard", result: "The dashboard runs.", merge: false, release: false,
  limit: null, now: "", epic: null, runs: 0, started: null, suggested: null, button: null, history: [] };
const entry = (id: string, patch: Partial<DirectoryEntry> = {}) => ({ id, labels: { role: "LSA" }, parentAgentId: null, archivedAt: null, workspaceId: "wks", ...patch }) as DirectoryEntry;
const state = (entries: DirectoryEntry[], complete = true) => ({ entries, status: "ready", inventoryComplete: complete }) as unknown as DirectoryState;

function setup(removeFooter?: () => void, supported = true) {
  let display!: () => null;
  const removeItem = vi.fn(), removeCard = vi.fn();
  const pane = () => {
    const hooks = ui.fresh();
    return {
      draw(show: boolean, status = "ready") {
        ui.hooks = hooks;
        ui.state = { status, values: { show } };
        return hooks.render(display);
      },
      unmount: hooks.unmount,
    };
  };
  const chips = new Map<string, { button: { label: string; title: string }; removed: boolean }>();
  let feed!: (event: { goals: Goal[] }) => void;
  const closed: { onClosed?: () => void } = {};
  const client = {
    addComposerPillItem: supported ? vi.fn(({ Component }: { Component: () => null }) => { display = Component; return removeItem; }) : undefined,
    addComposerPill: vi.fn(({ agentId, button }: { agentId: string; button: { label: string; title: string } }) => {
      const chip = { button: { ...button }, removed: false };
      chips.set(agentId, chip);
      return { update: (patch: object) => Object.assign(chip.button, patch), remove: () => { chip.removed = true; chips.delete(agentId); } };
    }),
    addChatFooterItem: removeFooter ? vi.fn(() => removeFooter) : undefined,
    addTimelineRenderer: vi.fn(() => removeCard),
    subscribe: vi.fn((_contract: unknown, _input: unknown, onEvent: typeof feed, options: typeof closed) => { feed = onEvent; Object.assign(closed, options); return { ready: Promise.resolve(), release: async () => {} }; }),
  };
  const stop = contributeGoalControl(client as unknown as PluginClientContext);
  return { pane, removeItem, removeCard, chips, client, closed, stop, feed: (goals: Goal[]) => feed({ goals }), list: (entries: DirectoryEntry[], complete?: boolean) => directory.listener!(state(entries, complete)) };
}

it("reads long saved goals and proposals independently of the current word setting", () => {
  const result = "one two\n\n".repeat(6000);
  const { name, merge, release, limit } = GOAL;
  const goal = { ...GOAL, result, suggested: { why: "Review", draft: { name, merge, release, limit, result } } };
  expect(goalSchema.parse(goal)).toEqual(goal);
  expect(goalSchema.safeParse({ ...goal, result: "🚀".repeat(131073) }).success).toBe(false);
});

describe("goal chip", () => {
  beforeEach(() => { vi.useRealTimers(); });

  it("links only an unambiguous, open local lead and prefers a recorded wait owner", () => {
    const report = { ...GOAL, now: "Waiting for the TEST-12 lead’s repairs TEST-21 and TEST-22." };
    const a = entry("a", { title: "LSA • TEST-12 • Release" });
    const b = entry("b", { labels: { role: "LSA", ticket: "TEST-12" } });
    expect(relatedLead(report, [a])).toBe(a);
    expect(relatedLead(report, [b])).toBe(b);
    expect(relatedLead(report, [a, b])).toBeNull();
    expect(relatedLead({ ...report, waiting: { owner: "b", epic: "TEST-12", task: "TEST-21", role: "QA" } }, [a, b])).toBe(b);
    expect(relatedLead({ ...report, now: "In the TEST-12 chat, open the proposal." }, [a])).toBe(a);
    for (const patch of [{ id: "lead" }, { parentAgentId: "parent" }, { archivedAt: "then" }, { catalogCopyAt: "then" }, { title: "LSA • TEST-123 • Release" }])
      expect(relatedLead(report, [{ ...a, ...patch }])).toBeNull();
    expect(relatedLead({ ...GOAL, now: "Try TEST-12 or a link in a message." }, [a])).toBeNull();
  });

  it("labels a reported dependency without losing an actual decision", () => {
    const dependency = { ...GOAL, now: "Waiting for goal TEST-12 to finish." };
    expect(goalChip(dependency).label).toBe("Waiting on TEST-12 · Dashboard");
    expect(goalChip({ ...dependency, status: "needs" }).label).toBe("View question · Dashboard");
    expect(goalChip({ ...dependency, status: "needs", button: "limit" }).label).toBe("Review limit · Dashboard");
    expect(goalChip({ ...dependency, suggested: { why: "Check", draft: GOAL } }).label).toBe("Review goal change · Dashboard");
  });

  it("distinguishes a message about another proposal from a real decision", () => {
    const question = { ...GOAL, status: "needs" as const, now: "Tap Use new goal in the other chat." };
    expect(pendingGoal(question)).toBe(false);
    expect(goalChip(question).label).toBe("View question · Dashboard");
    expect(goalChip({ ...GOAL, status: "start" }).label).toBe("Review goal · Dashboard");
    expect(reviewPrompt(question).title).toBe("View question");
    expect(reviewPrompt({ ...question, button: "limit" }).title).toBe("Review limit");
    expect(reviewPrompt({ ...question, button: "done" }).title).toBe("Review completion");
    expect(reviewPrompt({ ...question, suggested: { why: "Add a check", draft: GOAL } }).title).toBe("Review goal change");
    expect(reviewPrompt({ ...GOAL, status: "start" }).title).toBe("Review goal");
  });

  it("registers a live review and releases the footer on teardown", () => {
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
    expect(goalChip({ ...GOAL, status: "checking", button: "resume" }).label).toBe("Reminders idle · Dashboard");
    expect(goalChip({ ...GOAL, suggested: { why: "", draft: { name, result, merge, release, limit } } }).label).toBe("Review goal change · Dashboard");
    expect(goalChip(GOAL).icon).toBe(goalChip({ ...GOAL, name: "Other" }).icon);
  });

  it("belongs to a person's open lead chat only", () => {
    expect(hasGoal(entry("a"))).toBe(true);
    for (const patch of [{ labels: { role: "SWE" } }, { labels: {} }, { parentAgentId: "lead" }, { archivedAt: "2026-12-30T10:00:00Z" }, { workspaceId: null }] as Partial<DirectoryEntry>[])
      expect(hasGoal(entry("a", patch))).toBe(false);
  });

  it("keeps lead chats free of Goal pills by default while reviews and questions stay live", () => {
    const footer = vi.fn(), f = setup(footer);
    expect(f.client.addComposerPillItem).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ id: "goal-display" }));
    expect(goalDisplay).toMatchObject({ id: "show-goal-chip", scope: "device", version: 1 });
    const a = f.pane(), b = f.pane();
    a.draw(goalDisplay.schema.parse({}).show);
    f.feed([GOAL]);
    expect(goalOf("lead")).toEqual(GOAL);
    for (const status of ["loading", "invalid", "error"]) {
      a.draw(true, status);
      expect(directory.listener).toBeNull();
    }
    expect(f.client.addComposerPill).not.toHaveBeenCalled();
    a.draw(true);
    b.draw(true);
    f.list([entry("lead")]);
    expect(f.chips.get("lead")?.button.label).toBe("Working · Dashboard");
    a.unmount();
    expect(f.chips.size).toBe(1);
    const stale = directory.listener!;
    b.draw(false);
    f.feed([{ ...GOAL, status: "needs" }]);
    stale(state([entry("lead")]));
    expect(f.chips.size).toBe(0);
    expect(goalOf("lead")?.status).toBe("needs");
    expect(footer).not.toHaveBeenCalled();
    expect(f.removeCard).not.toHaveBeenCalled();
    b.draw(true);
    f.list([entry("lead")]);
    expect(f.chips.get("lead")?.button.label).toBe("View question · Dashboard");
    expect(f.client.subscribe).toHaveBeenCalledOnce();
    b.draw(true, "error");
    expect(f.chips.size).toBe(0);
    b.draw(true);
    f.list([entry("lead")]);
    f.stop();
    b.unmount();
    expect(f.chips.size).toBe(0);
    expect(f.removeItem).toHaveBeenCalledOnce();
    expect(f.removeCard).toHaveBeenCalledOnce();
    expect(footer).toHaveBeenCalledOnce();
    expect(goalOf("lead")).toBeNull();
  });

  it("removes the remaining chips if one host registration throws", () => {
    const log = vi.spyOn(console, "error").mockImplementation(() => {});
    const f = setup(), pane = f.pane();
    try {
      pane.draw(true);
      f.list([entry("one"), entry("two")]);
      const failure = Error("already disposed");
      f.client.addComposerPill.mock.results[0]!.value.remove = () => { throw failure; };
      pane.draw(false);
      expect(log).toHaveBeenCalledWith("Kontor could not remove a goal chip", failure);
      expect(f.chips.has("two")).toBe(false);
    } finally { pane.unmount(); f.stop(); log.mockRestore(); }
  });

  it("keeps reviews available without declarative composer support", () => {
    const f = setup(vi.fn(), false);
    f.feed([{ ...GOAL, status: "start" }]);
    expect(pendingGoal(goalOf("lead"))).toBe(true);
    expect(f.client.addChatFooterItem).toHaveBeenCalledOnce();
    expect(f.client.addTimelineRenderer).toHaveBeenCalledOnce();
    expect(directory.listener).toBeNull();
    f.stop();
  });

  it("follows the goal of its own chat and leaves other chats alone", () => {
    const f = setup();
    f.pane().draw(true);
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
    for (const places of [["dev · No limit"], ["dev. No limit"], ["dev\u200b"], ["one two three four"], Array(40).fill("ab"), ["none"], ["False"], ["-"]]) expect(placesFit(places)).toBe(false);
    expect(placesOf(" Igor\u2019s  Mac., dev\u200b,,A\u030alesund ")).toEqual(["Igor\u2019s Mac", "dev", "\u00c5lesund"]);
    expect(placesFit(placesOf("Igor's\u00a0Mac, dev."))).toBe(true);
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

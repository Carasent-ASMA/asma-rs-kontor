import type { ReactNode } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { Goal } from "../shared/goal";

/** The goal card drawn by the real renderer: text that the person typed is never lost and never saved over an unseen change. */
const runtime = await vi.hoisted(async () => {
  const { createRequire } = await import("node:module"), { resolve } = await import("node:path");
  const renderer = createRequire(resolve(process.env.RENDERER_PACKAGE_JSON ?? "../kontor-prototype/package.json"));
  const tools = createRequire(resolve(process.env.JSDOM_PACKAGE_JSON ?? "../console/package.json"));
  const JSDOM = tools("jsdom").JSDOM;
  // The renderer decides once, while it loads, whether text fields can report typing: it needs a page then.
  const page = new JSDOM("").window;
  vi.stubGlobal("window", page); vi.stubGlobal("document", page.document);
  const createRoot = renderer("react-dom/client").createRoot;
  vi.unstubAllGlobals();
  return { React: renderer("react"), createRoot, JSDOM,
    answer: async (_input: unknown): Promise<{sent: boolean; message: string | null}> => ({sent: true, message: null}),
    maxWords: 10_000 as number | null, goal: null as Goal | null, listeners: new Set<() => void>(), tap: async (_input: { version?: number; action?: string }): Promise<{ goal?: Goal | null; saved: boolean; message: string | null }> => ({ saved: true, message: null }) };
});
vi.mock("react", () => ({ ...runtime.React, default: runtime.React }));
vi.mock("react/jsx-runtime", () => {
  const jsx = (type: never, { key, ...props }: Record<string, unknown>, id?: string) => runtime.React.createElement(type, { ...props, key: id ?? key });
  return { jsx, jsxs: (type: never, { children, ...props }: { children: ReactNode[] }, id?: string) => runtime.React.createElement(type, { ...props, key: id }, ...children), Fragment: runtime.React.Fragment };
});
vi.mock("@getpaseo/plugin/client", () => ({ useRpc: ({ name }: { name: string }) => name === "goals.limits" ? async () => ({ resultMaxWords: runtime.maxWords }) : (input: { version?: number; text?: string }) => input.text === undefined ? runtime.tap(input) : runtime.answer(input) }));
vi.mock("@getpaseo/plugin/client/react-native", () => {
  const Plain = ({ children }: { children?: ReactNode }) => runtime.React.createElement("div", null, children);
  const TextInput = ({ accessibilityLabel, value, onChangeText }: { accessibilityLabel: string; value: string; onChangeText(text: string): void }) =>
    runtime.React.createElement("input", { "aria-label": accessibilityLabel, "data-sheet-input": true, value, onChange: (event: { target: { value: string } }) => onChangeText(event.target.value) });
  return { Icon: () => null, ScrollView: Plain, TextInput, Modal: Object.assign(({ children, onOpenChange }: { children?: ReactNode; onOpenChange(open: boolean): void }) =>
    runtime.React.createElement("section", null, runtime.React.createElement("button", { "aria-label": "Close sheet", onClick: () => onOpenChange(false) }), children), { Content: Plain }) };
});
vi.mock("react-native", () => {
  const Plain = ({ children, testID }: { children?: ReactNode; testID?: string }) => runtime.React.createElement("div", { id: testID }, children);
  return { View: Plain, Text: Plain, useWindowDimensions: () => ({ width: 390, height: 800 }),
    Pressable: ({ accessibilityLabel, children, onPress }: { accessibilityLabel: string; children?: ReactNode; onPress(): void }) =>
      runtime.React.createElement("button", { "aria-label": accessibilityLabel, onClick: onPress }, children) };
});
vi.mock("../client/page-controls", () => {
  const Button = ({ label, disabled, onPress }: { label: string; disabled?: boolean; onPress(): void }) => runtime.React.createElement("button", { "aria-label": label, disabled, onClick: onPress }, label);
  const Plain = ({ children }: { children?: ReactNode }) => runtime.React.createElement("div", null, children);
  return { CONTROL_HEIGHT: 32, Action: Button, IconButton: Button, Copy: Plain, Disclosure: Plain };
});
vi.mock("../client/use-session-directory", () => ({ bindHostDirectory: () => () => {} }));
vi.mock("../client/goal-store", () => ({ followGoals: () => () => {}, goalOf: () => null, subscribeGoals: () => () => {}, useGoalMap: () => new Map(),
  useGoal: () => runtime.React.useSyncExternalStore((listen: () => void) => { runtime.listeners.add(listen); return () => runtime.listeners.delete(listen); }, () => runtime.goal) }));

import { contributeGoalControl, GoalPanel, GoalQuestion } from "../client/goal-control";

const GOAL: Goal = { owner: "lead", id: "goal-1", version: 3, status: "working", name: "Dashboard", result: "The dashboard runs.", merge: false, release: false,
  limit: null, now: "The lead continues.", epic: null, runs: 0, started: null, suggested: null, button: null, history: [] };
const CHANGED: Goal = { ...GOAL, version: 4, suggested: { why: "Say it more clearly.", draft: { name: GOAL.name, result: "Another result of the lead.", merge: false, release: false, limit: null } } };
const TEXT = "The dashboard also runs on the phone.";
let dom: InstanceType<typeof runtime.JSDOM>, root: { render(node: ReactNode): void; unmount(): void };
const act = (run: () => unknown) => runtime.React.act(async () => { await run(); });
const find = (label: string) => dom.window.document.querySelector(`[aria-label="${label}"]`);
const press = (label: string) => act(() => find(label).click());
const type = (label: string, text: string) => act(() => {
  Object.getOwnPropertyDescriptor(dom.window.HTMLInputElement.prototype, "value")!.set!.call(find(label), text);
  find(label).dispatchEvent(new dom.window.Event("input", { bubbles: true }));
});
const show = (goal: Goal) => act(() => { runtime.goal = goal; for (const listen of [...runtime.listeners]) listen(); });
const moved = () => dom.window.document.getElementById("kontor-goal-moved");

beforeEach(async () => {
  dom = new runtime.JSDOM("<div id=root></div>");
  vi.stubGlobal("window", dom.window); vi.stubGlobal("document", dom.window.document); vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  runtime.maxWords = 10_000; runtime.goal = GOAL;
  root = runtime.createRoot(dom.window.document.getElementById("root"));
  await act(() => root.render(runtime.React.createElement(GoalPanel, { agentId: "lead", colors: {} as never })));
  await press("Edit goal"); await type("Result", TEXT);
});
afterEach(async () => { await act(() => root.unmount()); vi.unstubAllGlobals(); });

it("counts words, keeps an oversized paste intact and allows correction", async () => {
  const full = "🚀 ".repeat(9999) + "done";
  await type("Result", full + " extra");
  expect(find("Result").value).toBe(full + " extra");
  expect(dom.window.document.body.textContent).toContain("10,001 / 10,000 words");
  expect(find("Save").disabled).toBe(true);
  await type("Result", full);
  expect(find("Save").disabled).toBe(false);
});

it("reads a custom word limit on reopening the form", async () => {
  await press("Cancel");
  runtime.maxWords = 2;
  await press("Edit goal");
  expect(find("Save").disabled).toBe(true);
  await type("Result", "x" + "\u200b".repeat(12) + " y");
  expect(find("Save").disabled).toBe(true);
  await type("Result", "Publish \u200b dashboard");
  expect(dom.window.document.body.textContent).toContain("2 / 2 words");
  expect(find("Save").disabled).toBe(false);
});

it("uses Paseo inputs so the iOS sheet tracks focus on every Goal field", async () => {
  await press("Cancel");
  await mount(runtime.React.createElement(GoalPanel, { key: "sheet", agentId: "lead", colors: {} as never, sheet: true }));
  await press("Edit goal");
  const check = (label: string) => expect(find(label)?.hasAttribute("data-sheet-input"), label).toBe(true);
  check("Short name");
  check("Result");
  const result = "Long goal. ".repeat(50);
  await type("Result", result);
  check("Release to");
  await press("Fleet runs");
  check("Most Fleet runs");
  await press("Date");
  check("End date");
  expect(find("Result").value).toBe(result);
});

it("keeps the text when the lead suggests a change, and says that Save replaces it", async () => {
  expect(moved()).toBeNull();
  await show(CHANGED);
  expect(find("Result").value).toBe(TEXT);
  expect(moved()!.textContent).toContain("The goal changed while you were writing");
  await press("Cancel");
  expect(dom.window.document.body.textContent).toContain("Another result of the lead.");
});

it("keeps the text when the goal ended and a new one follows", async () => {
  await show({ ...GOAL, version: 4, status: "done" });
  await show({ ...GOAL, id: "goal-2", version: 3, status: "start", result: "A new result of the lead." });
  expect(find("Result").value).toBe(TEXT);
  expect(moved()).not.toBeNull();
});

it("keeps the text when Save is refused or not answered, and closes only after it was saved", async () => {
  const versions: unknown[] = [];
  runtime.tap = async ({ version }) => { versions.push(version); await show(CHANGED); return { saved: false, message: "The goal changed meanwhile. Look at it again." }; };
  await press("Save");
  expect(find("Result").value).toBe(TEXT);
  expect(moved()).not.toBeNull();
  runtime.tap = async () => { throw new Error("no answer"); };
  await press("Save");
  expect(find("Result").value).toBe(TEXT);
  runtime.tap = async ({ version }) => { versions.push(version); await show({ ...GOAL, version: 5, result: TEXT }); return { saved: true, message: "Saved. The lead could not be told; it sees the goal with its next step." }; };
  await press("Save");
  expect(find("Result")).toBeNull();
  expect(dom.window.document.body.textContent).toContain(TEXT);
  expect(versions).toEqual([3, 4]);
});

const review = "Review goal change · Dashboard";
const mount = (node: ReactNode) => act(() => root.render(node));
const page = () => dom.window.document.body.textContent;

it("keeps the review sheet open while the person writes in it, and lets it follow the goal afterwards", async () => {
  await show(CHANGED);
  await mount(runtime.React.createElement(GoalQuestion, { agentId: "lead", colors: {} as never }));
  await press(review);
  await show({ ...CHANGED, version: 5 }); // Without typed text a new version closes the review.
  expect(find("Close sheet")).toBeNull();
  await press(review); await press("Edit goal"); await type("Result", TEXT);
  await show({ ...GOAL, version: 6 });
  expect(find("Result").value).toBe(TEXT);
  expect(moved()).not.toBeNull();
  await press("Cancel"); // As the warning says, the change is shown first.
  expect(find("Close sheet")).not.toBeNull();
  expect(page()).toContain(GOAL.result);
  await press("Close sheet");
  expect(page()).toBe("");
});

it("shows in the review sheet why a tap was refused or whether the lead was told", async () => {
  await show(CHANGED);
  await mount(runtime.React.createElement(GoalQuestion, { agentId: "lead", colors: {} as never }));
  await press(review);
  runtime.tap = async () => { await show({ ...CHANGED, version: 5 }); return { goal: runtime.goal, saved: false, message: "The goal changed meanwhile. Look at it again." }; };
  await press("Keep current");
  expect(page()).toContain("The goal changed meanwhile");
  runtime.tap = async () => { await show({ ...GOAL, version: 6 }); return { saved: true, message: null }; };
  await press("Keep current");
  expect(page()).toBe("");
});

it("opens a pending review from the chat footer without enabling the chip", async () => {
  let Footer: unknown;
  const stop = contributeGoalControl({ addChatFooterItem: ({ Component }: { Component: unknown }) => { Footer = Component; return () => {}; } } as never);
  try {
    await show(CHANGED);
    await mount(runtime.React.createElement(Footer, { agentId: "lead", theme: { colors: {} } }));
    await press(review);
    expect(find("Use new goal")).not.toBeNull();
    expect(find("Keep current")).not.toBeNull();
  } finally { stop(); }
});

it.each([
  { goalId: "another-goal", version: CHANGED.version },
  { goalId: CHANGED.id, version: CHANGED.version - 1 },
])("keeps a stale proposal read-only for $goalId at version $version with the chip off", async ({ goalId, version }) => {
  let Card: unknown;
  const stop = contributeGoalControl({ addTimelineRenderer: ({ Component }: { Component: unknown }) => { Card = Component; return () => {}; } } as never);
  try {
    await show(CHANGED);
    await mount(runtime.React.createElement(Card, { agentId: "lead", item: { data: { goalId, version, name: "Old proposal" } }, theme: { colors: {} } }));
    expect(page()).toBe("Goal suggested: Old proposal.");
    expect(find("Edit goal")).toBeNull();
    expect(find("Use new goal")).toBeNull();
  } finally { stop(); }
});

it("keeps typed text in the goal card of the chat until it is saved", async () => {
  let Card: unknown;
  contributeGoalControl({ addComposerPill: () => ({}), addTimelineRenderer: ({ Component }: { Component: unknown }) => { Card = Component; return () => {}; } } as never);
  await show(CHANGED);
  await mount(runtime.React.createElement(Card, { agentId: "lead", item: { data: { goalId: GOAL.id, version: 4, name: GOAL.name } }, theme: { colors: {} } }));
  await press("Edit goal"); await type("Result", TEXT);
  await show({ ...CHANGED, version: 5 });
  expect(find("Result").value).toBe(TEXT);
  runtime.tap = async () => { await show({ ...GOAL, version: 6, result: TEXT }); return { saved: true, message: null }; };
  await press("Save");
  expect(page()).toContain("Goal suggested: Dashboard.");
  expect(page()).not.toContain("chip below");
});

it("never carries the question whether to stop over to the next goal", async () => {
  await press("Cancel"); await press("Stop");
  expect(find("Stop goal")).not.toBeNull();
  await show({ ...GOAL, id: "goal-2" });
  expect(find("Stop goal")).toBeNull();
});

it("sends no approval for a goal that changed after the person read it", async () => {
  const sent: unknown[] = [];
  await press("Cancel"); await show(CHANGED);
  await mount(runtime.React.createElement(GoalQuestion, { agentId: "lead", colors: {} as never }));
  await press(review); await press("Edit goal"); await press("Cancel");
  await press("Edit goal"); await show({ ...CHANGED, version: 5 }); await press("Cancel"); // The review stays open here.
  runtime.tap = async (input) => { sent.push([input.action, input.version]); return { goal: runtime.goal, saved: true, message: null }; };
  await press("Use new goal");
  expect(sent).toEqual([]);
  expect(page()).toContain("Read it again before you tap");
  await press("Use new goal"); // A double tap is no second look.
  expect(sent).toEqual([]);
  await act(() => new Promise((done) => setTimeout(done, 1050)));
  await press("Use new goal");
  expect(sent).toEqual([["accept", 5]]);
  await mount(runtime.React.createElement(GoalPanel, { agentId: "lead", colors: {} as never }));
  await show({ ...CHANGED, version: 6 });
  await press("Stop"); await press("Stop goal"); // Stopping never waits for a second look.
  expect(sent.at(-1)).toEqual(["stop", 6]);
  await show({ ...CHANGED, version: 7 });
  await press("Pause");
  expect(sent.at(-1)).toEqual(["pause", 7]);
  await show({ ...CHANGED, version: 8 });
  await press("Keep current"); // Every other tap waits, not only the approval.
  expect(sent).toHaveLength(3);
  await press("Pause"); // Not even the second after a held tap delays this.
  expect(sent.at(-1)).toEqual(["pause", 8]);
  const clock = vi.spyOn(Date, "now").mockReturnValue(1); // A clock that was set back blocks no tap.
  await press("Keep current");
  clock.mockRestore();
  expect(sent.at(-1)).toEqual(["keep", 8]);
});

it("holds the next tap when an answer did not say that the goal changed", async () => {
  const sent: unknown[] = [];
  await press("Cancel"); await show(CHANGED);
  await mount(runtime.React.createElement(GoalPanel, { key: "failed", agentId: "lead", colors: {} as never }));
  runtime.tap = async (input) => {
    sent.push([input.action, input.version]);
    await show({ ...CHANGED, version: 5 });
    return { goal: runtime.goal, saved: false, message: "Kontor could not save this." };
  };
  await press("Use new goal"); await press("Use new goal");
  expect(sent).toEqual([["accept", 4]]);
  expect(page()).toContain("Read it again before you tap");
});

it("holds the first tap on a goal that appears where the person saw none", async () => {
  const sent: unknown[] = [];
  runtime.goal = null;
  await mount(runtime.React.createElement(GoalPanel, { key: "empty", agentId: "lead", colors: {} as never }));
  expect(page()).toContain("This chat has no goal yet");
  runtime.tap = async (input) => { sent.push([input.action, input.version]); return { goal: runtime.goal, saved: true, message: null }; };
  await show({ ...GOAL, version: 1, status: "start" });
  await press("Start");
  expect(sent).toEqual([]);
  expect(page()).toContain("Read it again before you tap");
});

const QUESTION: Goal = { ...GOAL, status: "needs", now: "Which option did you mean?" };
const questionLabel = "View question · Dashboard";

it("focuses the exact lead composer from Questions and leaves the draft and the decision alone", async () => {
  const focus = vi.fn(async () => {}), setPrompt = vi.fn(), navigate = vi.fn(() => null);
  const composers = vi.fn(() => [{ context: "agent", focus, setPrompt }]);
  const stop = contributeGoalControl({ composers } as never, navigate);
  const tap = vi.fn(async () => ({ saved: false, message: null }));
  runtime.tap = tap;
  try {
    await show(QUESTION);
    await mount(runtime.React.createElement(GoalQuestion, { agentId: "lead", chat: "Lead chat", colors: {} as never }));
    await press(questionLabel);
    await press("Open chat");
    expect(composers).toHaveBeenCalledExactlyOnceWith({ agentId: "lead" });
    expect(focus).toHaveBeenCalledOnce();
    expect(setPrompt).not.toHaveBeenCalled();
    expect(navigate).not.toHaveBeenCalled();
    expect(tap).not.toHaveBeenCalled();
    expect(find("Close sheet")).toBeNull();
    expect(find(questionLabel)).not.toBeNull();
  } finally { stop(); }
});

const watch = { owner: "lead", source: GOAL.id, epic: "TEST-1", task: "TEST-2", role: "AUD" as const, text: "Waiting for AUD on TEST-2." };

it.each(["lead", "other"])("keeps the question in its own chat alongside a check owned by %s", async (owner) => {
  const waiting = { ...watch, owner };
  const composers = vi.fn(() => [{ context: "agent", focus: vi.fn(async () => {}) }]);
  const stop = contributeGoalControl({ composers } as never, vi.fn(() => null));
  const tap = vi.fn(async () => ({ saved: true, message: null }));
  runtime.tap = tap;
  try {
    await show({ ...QUESTION, waiting });
    await mount(runtime.React.createElement(GoalQuestion, { agentId: "lead", chat: "Lead chat", colors: {} as never }));
    await press(questionLabel);
    expect(page()).toContain(QUESTION.now);
    expect(page()).toContain(watch.text);
    expect(find("Open TEST-1")).toBeNull();
    if (owner === "lead") expect(page()).not.toContain("Check owner");
    await press("Open chat");
    expect(composers).toHaveBeenCalledExactlyOnceWith({ agentId: "lead" });
    expect(tap).not.toHaveBeenCalled();
    await press(questionLabel);
    await press("Already replied");
    expect(tap).toHaveBeenCalledExactlyOnceWith({ agentId: "lead", action: "answered", version: 3 });
    await show({ ...GOAL, status: "checking", version: 4, waiting, now: waiting.text });
    expect(find(questionLabel)).toBeNull();
  } finally { stop(); }
});

it("returns to the current chat or opens only the owning chat when focus is unavailable", async () => {
  const navigate = vi.fn(() => "The chat is unavailable.");
  const stop = contributeGoalControl({} as never, navigate);
  try {
    await show(QUESTION);
    await mount(runtime.React.createElement(GoalQuestion, { agentId: "lead", colors: {} as never }));
    await press(questionLabel);
    await press("Open chat");
    expect(find("Close sheet")).toBeNull();
    expect(navigate).not.toHaveBeenCalled();
    await mount(runtime.React.createElement(GoalQuestion, { agentId: "lead", chat: "Lead chat", colors: {} as never }));
    await press(questionLabel);
    await press("Open chat");
    expect(navigate).toHaveBeenCalledExactlyOnceWith("lead");
    expect(page()).toContain("The chat is unavailable.");
    expect(find("Close sheet")).not.toBeNull();
  } finally { stop(); }
});

it("acknowledges only the versioned question, never a decision, limit, completion or dependency", async () => {
  const tap = vi.fn(async () => ({ saved: true, message: null }));
  runtime.tap = tap;
  await show(QUESTION);
  await mount(runtime.React.createElement(GoalPanel, { key: "answer", agentId: "lead", colors: {} as never }));
  expect(page()).toContain("It grants no permissions.");
  await press("Already replied");
  expect(tap).toHaveBeenCalledExactlyOnceWith({ agentId: "lead", action: "answered", version: 3 });
  await show({ ...QUESTION, version: 4, now: "A different question" });
  await press("Already replied");
  expect(tap).toHaveBeenCalledOnce();
  expect(page()).toContain("Read it again before you tap");
  for (const change of [
    { suggested: CHANGED.suggested }, { button: "limit" }, { button: "done" }, { button: "resume" },
    { waiting: { owner: "other", epic: "KEY-1", task: "KEY-2", role: "QA" } },
    { waiting: watch, now: watch.text }, { waiting: watch, now: "In the KEY-1 chat, check status." },
    { waiting: watch, button: "limit" }, { waiting: watch, suggested: CHANGED.suggested }, { waiting: watch, status: "checking" },
    { now: "Waiting for goal KEY-1 to finish" }, { now: "Waiting for KEY-1 to finish" }, { status: "paused" }, { owner: "other" },
  ] as const) {
    await show({ ...QUESTION, ...change });
    expect(find("Already replied")).toBeNull();
    expect(find("Open chat")).toBeNull();
    expect(find("Send reply")).toBeNull();
  }
});

it("requires a specific versioned worker decision", async () => {
  const focus = vi.fn(async () => {}), tap = vi.fn(async () => ({ saved: true, message: null }));
  const stop = contributeGoalControl({ composers: () => [{ context: "agent", focus }] } as never);
  runtime.tap = tap;
  try {
    await show({ ...QUESTION, button: "worker", now: "Resume this worker?" });
    await mount(runtime.React.createElement(GoalQuestion, { agentId: "lead", chat: "Lead", colors: {} as never }));
    const open = () => press("Review worker hold · Dashboard");
    await open();
    expect(find("Already replied")).toBeNull();
    expect(find("Edit goal")).toBeNull();
    expect(find("Keep on hold").closest("#goal-actions")).not.toBeNull();
    await press("Resume worker");
    expect(tap).toHaveBeenCalledExactlyOnceWith({ agentId: "lead", action: "resume-worker", version: 3 });
  } finally { stop(); }
});

it("keeps completion beside the explanation and separates messaging from closure", async () => {
  const focus = vi.fn(async () => {}), tap = vi.fn(async () => ({ saved: true, message: null }));
  const stop = contributeGoalControl({ composers: () => [{ context: "agent", focus }] } as never);
  runtime.tap = tap;
  try {
    await show({ ...QUESTION, button: "done", now: "All five teams are ready." });
    await mount(runtime.React.createElement(GoalQuestion, { agentId: "lead", chat: "Lead", colors: {} as never }));
    const open = () => press("Review completion · Dashboard");
    await open();
    expect(page()).toContain("Closed by you");
    expect(page()).toContain("A message leaves this decision open.");
    expect(find("Close goal").closest("#goal-actions")).not.toBeNull();
    expect(find("Already replied")).toBeNull();
    await press("Message lead");
    expect(focus).toHaveBeenCalledOnce();
    expect(tap).not.toHaveBeenCalled();
    await open();
    await press("Stop");
    expect(find("Close goal")).toBeNull();
    await press("Keep going");
    await press("Close goal");
    expect(tap).toHaveBeenCalledExactlyOnceWith({ agentId: "lead", action: "done", version: 3 });
  } finally { stop(); }
});

it("never offers closure alongside a change proposal", async () => {
  await press("Cancel");
  await show({ ...QUESTION, button: "done", suggested: CHANGED.suggested });
  await mount(runtime.React.createElement(GoalPanel, { agentId: "lead", colors: {} as never, sheet: true }));
  expect(find("Use new goal")).not.toBeNull();
  expect(find("Close goal")).toBeNull();
});

async function replySheet() {
  await show(QUESTION);
  await mount(runtime.React.createElement(GoalQuestion, { agentId: "lead", chat: "Original lead", colors: {} as never }));
  await press(questionLabel);
}

it("sends once from Questions to the owner without changing chat, composer or authority", async () => {
  const navigate = vi.fn(() => null), composers = vi.fn(() => []);
  const stop = contributeGoalControl({ composers } as never, navigate);
  const answer = vi.fn(async () => ({ sent: true, message: null }));
  const tap = vi.fn(async () => ({ saved: true, message: null }));
  runtime.answer = answer;
  runtime.tap = tap;
  try {
    await replySheet();
    expect(find("Reply to lead").closest("#goal-actions")).not.toBeNull();
    await type("Reply to lead", "   ");
    await press("Send reply");
    expect(answer).not.toHaveBeenCalled();
    await type("Reply to lead", "  Use option B. ");
    expect(find("Already replied")).toBeNull();
    await act(() => { find("Send reply").click(); find("Send reply").click(); });
    expect(answer).toHaveBeenCalledExactlyOnceWith({ agentId: "lead", goalId: QUESTION.id, version: 3, question: QUESTION.now, text: "Use option B." });
    expect(tap).not.toHaveBeenCalled();
    expect(composers).not.toHaveBeenCalled();
    expect(navigate).not.toHaveBeenCalled();
    expect(find("Close sheet")).toBeNull();
  } finally { stop(); }
});

it("protects a draft on delivery failure and on a different question", async () => {
  const answer = vi.fn(async () => ({ sent: false, message: "Try again later." }));
  runtime.answer = answer;
  await replySheet();
  await type("Reply to lead", "Choose the second option.");
  await press("Send reply");
  expect(page()).toContain("Try again later.");
  expect(find("Reply to lead").value).toBe("Choose the second option.");
  await show({ ...QUESTION, now: "Replace the current file?", version: 4 });
  expect(find("Send reply")).toBeNull();
  expect(find("Reply to lead").value).toBe("Choose the second option.");
  expect(page()).toContain("question changed");
  await press("Discard draft");
  expect(answer).toHaveBeenCalledOnce();
});

it("keeps an uncertain delivery visible and never sends an oversized message", async () => {
  const answer = vi.fn(async () => { throw new Error("Lost connection"); });
  runtime.answer = answer;
  await replySheet();
  await type("Reply to lead", "a".repeat(4001));
  await press("Send reply");
  expect(answer).not.toHaveBeenCalled();
  await type("Reply to lead", "A short reply");
  await press("Send reply");
  expect(page()).toContain("Delivery unconfirmed");
  expect(find("Open chat")).not.toBeNull();
  expect(find("Reply to lead").value).toBe("A short reply");
  expect(answer).toHaveBeenCalledOnce();
});

it("offers the recommendation only as an editable draft and never overwrites a reply", async () => {
  const answer = vi.fn(async () => ({ sent: true, message: null }));
  runtime.answer = answer;
  await show({ ...QUESTION, recommendation: "Test the phone first." });
  await mount(runtime.React.createElement(GoalQuestion, { agentId: "lead", colors: {} as never }));
  await press(questionLabel);
  await press("Use suggestion");
  expect(find("Reply to lead").value).toBe("Test the phone first.");
  expect(answer).not.toHaveBeenCalled();
  await type("Reply to lead", "Test on both.");
  expect(find("Use suggestion")).toBeNull();
  await press("Send reply");
  expect(answer).toHaveBeenCalledExactlyOnceWith({ agentId: "lead", goalId: QUESTION.id, version: 3, question: QUESTION.now, text: "Test on both." });
});

it("shows a single warning and the original chat when sending succeeded but acknowledgement did not", async () => {
  runtime.answer = vi.fn(async () => ({ sent: true, message: "Reply sent. Check the chat." }));
  await replySheet();
  await type("Reply to lead", "Check both.");
  await press("Send reply");
  expect(page().split("Reply sent.")).toHaveLength(2);
  expect(find("Open chat")).not.toBeNull();
  expect(find("Send reply")).toBeNull();
});

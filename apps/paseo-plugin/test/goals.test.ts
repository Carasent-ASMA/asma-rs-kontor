import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { contributeGoals } from "../server/goals";
import { runEditCommand, type EditOutcome } from "../server/fleet";
import { goalReply, type Goal } from "../shared/goal";

const LEAD = "538b2b51-e681-4f12-a1ae-1ed3644518ca", WORKER = "638b2b51-e681-4f12-a1ae-1ed3644518cb";
const GOAL: Goal = { owner: LEAD, id: "goal-1", version: 1, status: "start", name: "Dashboard", result: "The dashboard runs.", merge: false, release: false,
  limit: null, now: "Start?", epic: null, runs: 0, started: null, suggested: null, button: null, history: [] };
const roots: string[] = [], stops: (() => void)[] = [];
afterEach(() => { for (const stop of stops.splice(0)) stop(); for (const root of roots.splice(0)) rmSync(root, { recursive: true }); });

function setup(existing?: string) {
  const root = existing ?? mkdtempSync(join(tmpdir(), "goals-"));
  if (!existing) roots.push(root);
  let clock = 1_000_000;
  const lead = { id: LEAD, status: "idle", labels: { role: "LSA" } as Record<string, string>, archivedAt: null as string | null, activeTurn: null as object | null,
    pendingPermissions: [] as object[], backgroundWork: undefined as { runningCount: number } | undefined };
  const agents: Record<string, object> = { [LEAD]: lead, [WORKER]: { id: WORKER, status: "running", labels: { role: "SWE", "paseo.parent-agent-id": LEAD }, archivedAt: null } };
  const workers: { status: string }[] = [], sent: { id: string; text: string; options: object }[] = [], cards: object[] = [];
  const timeline = vi.fn(async () => ({ agentId: LEAD, entries: [] as unknown[] }));
  const send = vi.fn(async (id: string, text: string, options: object) => { sent.push({ id, text, options }); });
  const queue = vi.fn(async () => ({ items: [] as unknown[] }));
  const paseo = { agents: { ref: (id: string) => ({ refresh: async () => agents[id] ? { agent: { ...agents[id] } } : null,
    send: (text: string, options: object) => send(id, text, options), queue: { list: queue }, timeline: { refetch: timeline, append: async (item: object) => { cards.push(item); } } }),
    list: vi.fn(async () => ({ entries: workers.map((agent) => ({ agent })) })) } };
  const write = (goal: Partial<Goal>) => writeFileSync(join(root, `${LEAD}.json`), JSON.stringify({ ...GOAL, ...goal, extra: "kept private" }));
  const order = (owner = LEAD) => writeFileSync(join(root, "order-1-aa.json"), JSON.stringify({ owner, step: "propose", body: {} }));
  let reply: object | (() => object) = { status: "saved" };
  const runEdit = vi.fn(async (_command: string, _args: string[], _stdin: string): Promise<EditOutcome> =>
    ({ stdout: JSON.stringify(typeof reply === "function" ? reply() : reply), stderr: "", code: 0, failure: null }));
  const handlers = new Map<string, (input: unknown, context: unknown) => Promise<unknown>>();
  const hooks: Record<string, (event: object, context: object) => Promise<void>> = {};
  const server = { handle: (contract: { name: string }, handler: never) => { handlers.set(contract.name, handler); },
    addHook: (name: string, handler: (typeof hooks)[string]) => { hooks[name] = handler; return () => {}; } } as unknown as PluginServerContext;
  const goals = contributeGoals(server, { root, creationRoot: root, runEdit, now: () => clock, timers: false });
  stops.push(goals.stop);
  const events: Goal[][] = [];
  const follow = () => handlers.get("goals.feed")!({}, { paseo, signal: new AbortController().signal, push: async (event: { goals: Goal[] }) => { events.push(event.goals); } });
  const replyToLead = (input: object, extra: object = {}) => handlers.get(goalReply.name)!(input, {
    paseo, account: { service: false }, origin: { sessionId: "owner", transport: "local_ipc" }, ...extra,
  }) as Promise<{ sent: boolean; message: string | null }>;
  return { limits: () => handlers.get("goals.limits")!({}, {}), root, agents, lead, workers, sent, cards, paseo, write, order, runEdit, goals, events, follow, replyToLead, send, queue, pass: (ms: number) => { clock += ms; },
    answer: (next: typeof reply) => { reply = next; }, tap: (input: object) => handlers.get("goals.tap")!({ agentId: LEAD, ...input }, { paseo }) as Promise<{ goal: Goal | null; saved: boolean; message: string | null }>,
    timeline, turn: (part: "before" | "after", turnId?: string) => hooks[`agent.turn.${part}`]!({ agent: { id: LEAD }, turnId }, { paseo }), args: () => runEdit.mock.calls.map((call) => call[1]) };
}

it("reads the configured goal word limit without changing a goal", async () => {
  const f = setup();
  f.answer({ status: "ready", resultMaxWords: 12000 });
  expect(await f.limits()).toEqual({ resultMaxWords: 12000 });
  expect(f.args()).toEqual([["goal", "limits"]]);
  f.answer({ status: "held", reason: "goal_invalid" });
  expect(await f.limits()).toEqual({ resultMaxWords: null });
});

it("carries long goal responses without widening other Fleet commands", async () => {
  const body = "result ".repeat(50000);
  expect((await runEditCommand("cat", [], body)).failure).toBe("size");
  const f = setup();
  const script = join(f.root, "echo-draft");
  writeFileSync(script, "#!/bin/sh\ncat\n", { mode: 0o700 });
  expect((await runEditCommand(script, ["goal", "act"], body)).stdout).toBe(body);
});

describe("inline goal replies", () => {
  const question = { status: "needs" as const, now: "Which roles?", version: 17 };
  const input = { agentId: LEAD, goalId: GOAL.id, version: 17, question: question.now, text: "QA and audit." };
  const act = ["goal", "act", "--lead", LEAD, "--action", "answered", "--version", "17"];

  it.each(["local_ipc", "relay", "direct", "hub"])("queues in the owner chat via %s before answering only this question", async transport => {
    const f = setup();
    f.lead.status = "running";
    f.write({ ...question, waiting: { owner: LEAD, epic: "T-1", task: "T-2", role: "QA", text: "QA pending." } });
    f.answer(() => {
      expect(f.sent).toEqual([{ id: LEAD, text: input.text, options: { activeTurnBehavior: "queue", messageId: expect.stringMatching(/^kontor-reply-/) } }]);
      f.write({ version: 18, status: "checking" });
      return { status: "saved" };
    });
    const answer = await f.replyToLead(input, { origin: { transport, sessionId: "owner" } });
    expect(answer).toEqual({ sent: true, message: null });
    expect(f.args()).toEqual([act]);
    expect(f.runEdit.mock.calls[0]?.[2]).toBe("");
    const dir = join(f.root, "replies");
    expect(readFileSync(join(dir, readdirSync(dir)[0]!), "utf8")).not.toContain(input.text);
  });

  it("refuses stale scope, wrong lead, decisions, stops, empty text and non-person calls", async () => {
    const f = setup();
    f.write(question);
    expect(goalReply.input.safeParse({ ...input, text: "a".repeat(4000) }).success).toBe(true);
    for (const patch of [{ version: 16 }, { question: "Old?" }, { goalId: "old" }, { agentId: WORKER }, { text: " " },
      { text: "a".repeat(4001) }, { action: "start" }, { agentId: "../other" }])
      expect((await f.replyToLead({ ...input, ...patch })).sent).toBe(false);
    for (const context of [{ account: { service: true } }, { account: undefined }, { origin: undefined },
      ...[{ sessionId: "" }, { agentId: WORKER }, { scheduleId: "job" }, { transport: "plugin" }].map(overrides => ({
        origin: { sessionId: "owner", transport: "direct", ...overrides } }))])
      expect((await f.replyToLead(input, context)).sent).toBe(false);
    for (const patch of [{ owner: WORKER }, { status: "paused" }, { status: "stopped" }, { handoffKey: "T-1" },
      { button: "worker" }, { button: "resume" }, { button: "limit" }, { button: "done" }, { suggested: { draft: GOAL, why: "why" } },
      { waiting: { owner: LEAD, task: "T-1", epic: "T-2", role: "QA", text: input.question } }]) {
      f.write({ ...question, ...patch } as Partial<Goal>);
      expect((await f.replyToLead(input)).sent).toBe(false);
    }
    f.write(question);
    for (const patch of [{ id: WORKER }, { archivedAt: "today" }, { background: true }, { parentAgentId: WORKER },
      { labels: { role: "LSA", "paseo.parent-agent-id": WORKER } }, { labels: { role: "QA" } }]) {
      f.agents[LEAD] = { ...f.lead, ...patch };
      expect((await f.replyToLead(input)).sent).toBe(false);
    }
    expect(f.args()).toEqual([]);
    expect(f.send).not.toHaveBeenCalled();
  });

  it("serializes duplicate submissions and never clears a newer question in flight", async () => {
    const f = setup();
    f.write(question);
    f.send.mockImplementationOnce(async () => f.write({ ...question, now: "Next?" }));
    const [sent, again] = await Promise.all([f.replyToLead(input), f.replyToLead(input)]);
    expect(sent).toEqual({ sent: true, message: expect.stringMatching(/sent/i) });
    expect(again.sent).toBe(false);
    expect(f.send).toHaveBeenCalledOnce();
    expect(f.args()).toEqual([]);
  });

  it.each(["queue", "timeline"])("checks uncertain delivery in the %s across reloads without resending", async source => {
    const f = setup();
    f.write(question);
    f.send.mockRejectedValue(new Error("timeout"));
    expect(await f.replyToLead(input)).toMatchObject({ sent: false, message: expect.stringMatching(/unconfirmed/i) });
    const { messageId } = f.send.mock.calls[0]![2] as { messageId: string };
    expect(f.args()).toEqual([]);
    f.goals.stop();
    const retry = setup(f.root);
    const item = { type: "user_message", clientMessageId: messageId, text: input.text };
    retry.timeline.mockResolvedValue({ agentId: WORKER, entries: [{ item }] });
    expect((await retry.replyToLead(input)).sent).toBe(false);
    expect((await retry.replyToLead({ ...input, text: "Something else" })).sent).toBe(false);
    expect(retry.args()).toEqual([]);
    if (source === "queue") retry.queue.mockResolvedValue({ items: [{ id: messageId, sender: { kind: "user" }, text: input.text }] });
    else {
      // Paseo retains rejected inputs without a turn. They cannot retire a question.
      for (const entry of [{ item }, { item, rejected: true, turnId: "turn" }]) {
        retry.timeline.mockResolvedValue({ agentId: LEAD, entries: [entry] });
        expect((await retry.replyToLead(input)).sent).toBe(false);
        expect(retry.args()).toEqual([]);
      }
      retry.timeline.mockResolvedValue({ agentId: LEAD, entries: [{ item, turnId: "turn" }] });
    }
    expect((await retry.replyToLead(input)).sent).toBe(true);
    expect(retry.send).not.toHaveBeenCalled();
    expect(retry.args()).toEqual([act]);
  });

  it("retries the versioned acknowledgment alone when Fleet was unavailable", async () => {
    const f = setup();
    f.write(question);
    f.answer({ status: "held" });
    expect(await f.replyToLead(input)).toMatchObject({ sent: true, message: expect.stringMatching(/sent/i) });
    f.answer({ status: "saved" });
    expect(await f.replyToLead(input)).toEqual({ sent: true, message: null });
    expect(f.args()).toEqual([act, act]);
    expect(f.send).toHaveBeenCalledOnce();
  });
});

describe("contributeGoals", () => {
  const asked = { status: "needs" as const, now: "Which roles?", history: [{ at: "2026-12-31T00:00:00Z", text: "The lead: Which roles?" }] };
  const reply = { turnId: "answer", timestamp: "2026-12-31T00:00:01Z", item: { type: "user_message", text: "Standard", clientMessageId: "msg_123_ab" } };

  it("requires a verified launch, current lead labels and a newer started Goal before pinning a handoff", async () => {
    const f = setup(), key = "TEST-12", workspaceId = "work", id = "2da269a8-f31f-41cb-a6eb-5e921ba6df82";
    const requestId = "0bcde362-adf5-4026-86d0-a418097437c2";
    const parent = { ...asked, now: "In the TEST-12 chat, please send “Propose a Goal to test TEST-12.” Can you send that there?",
      started: "2026-12-30T00:00:00Z", askedAt: "2026-12-31T00:00:00Z" };
    const child = { ...GOAL, owner: WORKER, id: "child", status: "needs", now: "Which target?", started: "2026-12-31T01:00:00Z" };
    const labels = { role: "LSA", "create.request": requestId, "jira.issue": key };
    const put = (name: string, data: object) => writeFileSync(join(f.root, name), JSON.stringify(data));
    const outcome = { state: "verified", requestId, agentId: WORKER };
    const saved = { id, kind: "opened", agentId: WORKER, at: "2026-12-30T18:00:00Z", outcome };
    mkdirSync(join(f.root, "topics"));
    put("topics/" + id, { id, key, agentId: LEAD, createId: requestId, createdAt: "2026-12-30T17:00:00Z" });
    put(requestId + ".json", { request: { requestId, workspaceId }, outcome });
    f.write(parent);
    put(WORKER + ".json", child);
    f.follow();
    const handoff = async () => {
      f.runEdit.mockClear();
      await f.goals.look();
      await f.goals.remind();
      return f.runEdit.mock.calls.find(([, args]) => args.includes("--handoff"));
    };
    put("topics/" + id + ".result", saved);
    for (const change of [{ "jira.issue": "TEST-13" }, { "create.request": "other" }, { "paseo.parent-agent-id": LEAD }]) {
      f.agents[WORKER] = { ...f.lead, id: WORKER, workspaceId, labels: { ...labels, ...change } };
      expect(await handoff()).toBeUndefined();
    }
    f.agents[WORKER] = { ...f.lead, id: WORKER, workspaceId, labels };
    for (const change of [{ kind: "sent" }, { keyFailed: true }, { outcome: { ...outcome, requestId: id } }]) {
      put("topics/" + id + ".result", { ...saved, ...change });
      expect(await handoff()).toBeUndefined();
    }
    put("topics/" + id + ".result", saved);
    put(WORKER + ".json", { ...child, started: null, status: "start" });
    expect(await handoff()).toBeUndefined();
    put(WORKER + ".json", child);
    const call = await handoff();
    expect(call?.[1]).toEqual(["goal", "remind", "--lead", LEAD, "--handoff", "-"]);
    expect(JSON.parse(call![2])).toEqual({ id: GOAL.id, version: GOAL.version, owner: WORKER, source: "child", key });
    f.write({ ...parent, handoffKey: key, now: "Please start the other Goal." });
    expect(await handoff()).toBeDefined();
    f.write({ ...parent, button: "limit" });
    expect(await handoff()).toBeUndefined();
    expect(f.sent).toHaveLength(0);
  });

  it("keeps the question open for a UUID chat message, then accepts a phone composer reply", async () => {
    const f = setup();
    f.write(asked);
    await f.goals.look();
    const message = (id: string) => ({ ...reply, item: { ...reply.item, messageId: id, clientMessageId: id } });
    f.timeline.mockResolvedValue({ agentId: LEAD, entries: [message("43f84546-682b-4850-909e-94032ca772a6")] });
    await f.turn("before", "answer");
    await f.turn("after", "answer");
    expect(f.args()).toEqual([]);
    f.timeline.mockResolvedValue({ agentId: LEAD, entries: [message("msg_1700000000000_vpwm6fxud")] });
    await f.turn("after", "answer");
    expect(f.args()).toEqual([["goal", "act", "--lead", LEAD, "--action", "answered", "--version", "1"]]);
    expect(f.sent).toHaveLength(0);
  });

  it("retires only a plain question on the same lead's newer chat reply, without sending a notice", async () => {
    const f = setup();
    f.write(asked);
    await f.goals.look();
    f.timeline.mockResolvedValue({ agentId: LEAD, entries: [reply] });
    f.answer(() => { f.write({ version: 2, status: "checking" }); return { status: "saved" }; });
    await f.turn("after", "answer");
    expect(f.args()).toEqual([["goal", "act", "--lead", LEAD, "--action", "answered", "--version", "1"]]);
    expect(f.sent).toHaveLength(0);
    await f.turn("after", "answer");
    expect(f.args()).toHaveLength(1);
  });

  const waiting = { owner: LEAD, source: GOAL.id, epic: "TEST-1", task: "TEST-2", role: "AUD" as const, text: "Waiting for AUD on TEST-2." };
  it("acknowledges the question while retaining a pending audit in the feed", async () => {
    const f = setup();
    const stored = { ...waiting, delivery: "private" };
    f.write({ ...asked, waiting: stored, askedAt: asked.history[0]!.at,
      history: [{ at: "2026-12-31T00:00:05Z", text: waiting.text }, ...asked.history] });
    await f.goals.look();
    f.follow();
    expect(f.events.at(-1)?.[0]?.waiting).toEqual(waiting);
    f.timeline.mockResolvedValue({ agentId: LEAD, entries: [reply] });
    f.answer(() => {
      f.write({ version: 2, status: "checking", now: waiting.text, waiting });
      return { status: "saved" };
    });
    await f.turn("after", "answer");
    expect(f.args()).toEqual([["goal", "act", "--lead", LEAD, "--action", "answered", "--version", "1"]]);
    expect(f.events.at(-1)?.[0]).toMatchObject({ status: "checking", waiting, now: waiting.text });
    expect(f.sent).toHaveLength(0);
  });

  it("does not clear a newer question, a wait alone or a pending decision when chat replies arrive", async () => {
    const f = setup();
    f.timeline.mockResolvedValue({ agentId: LEAD, entries: [reply] });
    f.write({ ...asked, waiting });
    await f.goals.look();
    f.write({ ...asked, waiting, version: 2, now: "Which time zone?" });
    await f.turn("after", "answer");
    for (const change of [
      { now: waiting.text }, { status: "checking" }, { status: "paused" }, { button: "limit" }, { button: "done" },
      { suggested: { draft: GOAL, why: "Proposal" } }, { now: "Waiting for goal TEST-1 to finish." },
      { waiting: undefined, now: "In the TEST-1 chat, review the proposal." },
    ] as const) {
      f.write({ ...asked, waiting, ...change });
      await f.goals.look();
      await f.turn("after", "answer");
    }
    expect(f.args()).toHaveLength(0);
  });

  it("ignores unrelated, stale and automatic input, approvals, holds and replaced questions", async () => {
    const f = setup();
    f.write(asked);
    await f.goals.look();
    for (const entry of [{ ...reply, turnId: "other" }, { ...reply, timestamp: "2026-12-31T00:00:00.150Z" }, { ...reply, timestamp: "2026-12-30T00:00:00Z" },
      ...["Automatic Kontor notice, not from a person. Continue.", "<paseo-message>answer"].map(text => ({ ...reply, item: { ...reply.item, text } }))]) {
      f.timeline.mockResolvedValue({ agentId: LEAD, entries: [entry] });
      await f.turn("after", "answer");
    }
    f.timeline.mockResolvedValue({ agentId: WORKER, entries: [reply] });
    await f.turn("after", "answer");
    f.timeline.mockResolvedValue({ agentId: LEAD, entries: [reply] });
    f.write({ ...asked, version: 2, now: "Another question?" });
    await f.turn("after", "answer");
    for (const button of ["done", "limit", "resume"] as const) {
      f.write({ ...asked, button });
      await f.goals.look();
      await f.turn("after", "answer");
    }
    expect(f.args()).toHaveLength(0);
  });

  it("sends every open app the current goals, and again only after a change", async () => {
    const f = setup();
    f.write({});
    await f.goals.look();
    f.follow();
    expect(f.events).toEqual([[GOAL]]);
    await f.goals.look();
    expect(f.events).toHaveLength(1);
    f.write({ version: 2, status: "working" });
    await f.goals.look();
    expect(f.events[1]![0]).toMatchObject({ version: 2, status: "working" });
    writeFileSync(join(f.root, `${LEAD}.json`), "{");
    await f.goals.look();
    expect(f.events[2]).toEqual([]);
  });

  it("passes on a tap with the version the person saw, and tells the lead once in its queue", async () => {
    const f = setup();
    f.answer(() => { f.write({ version: 2, status: "working" }); return { status: "saved", notice: "Started.", notice_id: "kontor-goal-1" }; });
    expect(await f.tap({ action: "start", version: 1 })).toMatchObject({ goal: { status: "working" }, saved: true, message: null });
    expect(f.args()).toEqual([["goal", "act", "--lead", LEAD, "--action", "start", "--version", "1"]]);
    expect(f.sent).toEqual([{ id: LEAD, text: "Started.", options: { activeTurnBehavior: "queue", messageId: "kontor-goal-1" } }]);
    const draft = { name: "New", result: "Something else.", merge: true, release: false, limit: { runs: 3 } };
    await f.tap({ action: "save", version: 2, draft });
    expect(f.runEdit.mock.lastCall![1].slice(-2)).toEqual(["--draft", "-"]);
    expect(JSON.parse(f.runEdit.mock.lastCall![2])).toEqual(draft);
  });

  it("shows the program's refusal and sends nothing", async () => {
    const f = setup();
    f.write({ version: 3 });
    f.answer({ status: "held", reason: "goal_moved", action: "The goal changed meanwhile. Look at it again." });
    expect(await f.tap({ action: "start", version: 1 })).toMatchObject({ goal: { version: 3 }, message: "The goal changed meanwhile. Look at it again." });
    f.runEdit.mockResolvedValueOnce({ stdout: "", stderr: "usage: x", code: 2, failure: null });
    expect((await f.tap({ action: "start", version: 3 })).message).toContain("could not save");
    expect(f.sent).toEqual([]);
  });

  it("gives a worker, an archived chat and an unknown chat no goal", async () => {
    const f = setup();
    for (const change of [() => { f.lead.labels = { role: "SWE" }; }, () => { f.lead.labels = { role: "LSA", "paseo.parent-agent-id": WORKER }; },
      () => { f.lead.labels = { role: "LSA" }; f.lead.archivedAt = "2026-12-30T10:00:00Z"; }]) {
      change();
      expect((await f.tap({ action: "start", version: 1 })).message).toContain("Only an open lead chat");
    }
    expect((await f.tap({ agentId: "738b2b51-e681-4f12-a1ae-1ed3644518cc", action: "save" })).message).toContain("Only an open lead chat");
    f.follow();
    f.order(WORKER);
    await f.goals.look();
    expect(f.runEdit).not.toHaveBeenCalled();
    expect(JSON.parse(readFileSync(join(f.root, "order-1-aa.result.json"), "utf8"))).toMatchObject({ status: "held", reason: "not_a_lead" });
    expect(readdirSync(f.root)).not.toContain("order-1-aa.json");
  });

  it("refuses an order of an archived chat and of a chat whose parent is unclear", async () => {
    const f = setup();
    f.follow();
    for (const change of [() => { f.lead.archivedAt = "2026-12-30T10:00:00Z"; }, () => { f.lead.archivedAt = null; f.lead.labels = { role: "LSA", "paseo.parent-agent-id": "not an id" }; }]) {
      change();
      f.order();
      await f.goals.look();
      expect(JSON.parse(readFileSync(join(f.root, "order-1-aa.result.json"), "utf8"))).toMatchObject({ reason: "not_a_lead" });
    }
    expect(f.runEdit).not.toHaveBeenCalled();
  });

  it("does nothing more after the plugin stopped", async () => {
    const f = setup();
    f.write({ status: "working" });
    f.follow();
    await f.goals.look();
    f.goals.stop();
    f.order();
    f.pass(600_000);
    await f.goals.look();
    await f.goals.remind();
    expect(f.runEdit).not.toHaveBeenCalled();
  });

  it("carries out a lead's order and shows one card for a new suggestion", async () => {
    const f = setup();
    f.order();
    await f.goals.look();
    expect(f.runEdit).not.toHaveBeenCalled(); // Without Paseo nobody can prove who asks,
    expect(readdirSync(f.root)).not.toContain("alive"); // and the lead learns at once that nobody answers.
    await f.turn("before"); // Its own turn is enough. No app has to be open.
    f.answer(() => { f.write({}); rmSync(join(f.root, "order-1-aa.json")); return { status: "ready", results: [{ step: "propose", card: true }] }; });
    await f.goals.look();
    expect(f.args()).toEqual([["goal", "run", "--lead", LEAD]]);
    expect(f.cards).toEqual([{ type: "plugin", id: "goal-goal-1-1", kind: "kontor-goal", version: 1, data: { goalId: "goal-1", version: 1, name: "Dashboard" } }]);
    f.order();
    f.answer({ status: "ready", results: [{ step: "say" }] });
    await f.goals.look();
    expect(f.cards).toHaveLength(1);
    expect(readdirSync(f.root)).toContain("alive");
  });

  it("rechecks a limit hold without answering a question or resuming a pause", async () => {
    const f = setup();
    await f.follow();
    f.write({ status: "needs", button: "limit", limit: { runs: 1 }, runs: 1 });
    await f.goals.look();
    await f.goals.remind();
    expect(f.args()).toEqual([["goal", "remind", "--lead", LEAD]]);
    expect(f.sent).toHaveLength(0);
  });

  it("reminds only a quiet lead, never while the team works or a question waits", async () => {
    const f = setup();
    f.write({ status: "working" });
    f.follow();
    await f.goals.look();
    const quiet = async () => { await f.goals.remind(); return Number(f.args().at(-1)!.at(-1)); };
    expect(await quiet()).toBe(0);
    f.pass(120_000);
    expect(await quiet()).toBe(120);
    for (const busy of [() => { f.workers.push({ status: "running" }); }, () => { f.workers.length = 0; f.lead.activeTurn = {}; },
      () => { f.lead.activeTurn = null; f.lead.pendingPermissions = [{}]; }, () => { f.lead.pendingPermissions = []; f.lead.backgroundWork = { runningCount: 1 }; }]) {
      busy();
      f.pass(600_000);
      expect(await quiet()).toBe(0);
    }
    f.lead.backgroundWork = undefined;
    f.pass(130_000);
    f.answer({ status: "saved", notice: "Continue.", notice_id: "kontor-goal-2" });
    expect(await quiet()).toBe(130);
    expect(f.sent).toEqual([{ id: LEAD, text: "Continue.", options: { activeTurnBehavior: "queue", messageId: "kontor-goal-2" } }]);
    f.answer({ status: "quiet", notice: null });
    f.pass(50_000);
    await f.turn("after");
    expect(await quiet()).toBe(0);
  });

  it("acknowledges a dependency notice only after Paseo accepts its stable ID", async () => {
    const f = setup();
    f.write({ status: "checking" });
    f.follow();
    await f.goals.look();
    f.answer({ notice: "Inspect the reply.", notice_id: "same-id", acknowledge: true });
    const ref = f.paseo.agents.ref;
    vi.spyOn(f.paseo.agents, "ref").mockImplementation((id) => ({
      ...ref(id), send: async () => { throw new Error("temporarily offline"); },
    }));
    await f.goals.remind();
    expect(f.args()).toHaveLength(1);
    vi.restoreAllMocks();
    await f.goals.remind();
    expect(f.sent).toHaveLength(1);
    expect(f.args().at(-1)).toEqual(["goal", "remind", "--lead", LEAD, "--received", "same-id"]);
  });

  it("refreshes a question without a reminder, and stops one whose chat is archived", async () => {
    const f = setup();
    f.follow();
    for (const status of ["start", "needs", "paused", "done", "stopped"] as const) {
      f.write({ status });
      await f.goals.look();
      await f.goals.remind();
    }
    expect(f.args()).toEqual([["goal", "remind", "--lead", LEAD]]);
    expect(f.sent).toEqual([]);
    f.lead.archivedAt = "2026-12-30T10:00:00Z";
    for (const status of ["needs", "paused"] as const) {
      f.write({ status });
      await f.goals.look();
      await f.goals.remind();
      expect(f.args().splice(-1)).toEqual([["goal", "remind", "--lead", LEAD, "--archived"]]);
    }
    expect(f.runEdit).toHaveBeenCalledTimes(3);
  });
});

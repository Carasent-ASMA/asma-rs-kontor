import { chmod, mkdtemp, readdir, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import type { AgentTimelineItem } from "@getpaseo/protocol/agent-types";
import { afterEach, describe, expect, it, vi } from "vitest";
import { confirmedTitleRequest, cleanTopic, contributeChatTitles, reconciledTitleRequest, runSetChatKey, type SessionKeyCommand, type SessionKeyExecute } from "../server/chat-title";
import { withAgentTitleLock } from "../server/title-locks";
import { createPaseoPublicCli } from "../server/paseo-cli";
import { leadTitle, openingTopic, topicChoice, topicKind } from "../shared/session-create";

const requestId = "a01234bf-720b-49b0-a278-8afc74148824";
const placeholder = leadTitle("LSA", null, openingTopic(requestId));
const id = "538b2b51-e681-4f12-a1ae-1ed3644518ca";
const topic = "test one-click chat";
const next = "LSA • ADHOC • TEST ONE-CLICK CHAT";
const handoff = "Keep existing permissions. Decide how to report stale PRs.";
const selection = { projectId: "adam", provider: "codex", model: "test", effort: null, modeId: null };
type EntrySeed = { timestamp: string; turnId?: string; item: AgentTimelineItem; provider?: string };
const message = (text: string, age = 1000, turnId = "turn"): EntrySeed => ({
  timestamp: new Date(Date.now() - age).toISOString(), turnId, item: { type: "user_message", text } as AgentTimelineItem,
});
const switchRow = (fromProvider: string, toProvider = fromProvider, age = 3000): EntrySeed => ({
  timestamp: new Date(Date.now() - age).toISOString(), provider: toProvider,
  item: { type: "provider_switch", fromProvider, toProvider,
    context: { includedItems: 1, truncated: false, charCount: 10, budgetChars: 100 } } as AgentTimelineItem,
});
const tool = (seq: number, name = "read"): AgentTimelineItem => ({
  type: "tool_call", callId: String(seq), name, detail: { type: "plain_text" }, status: "completed", error: null,
});
const dirs: string[] = [];
afterEach(async () => {
  vi.useRealTimers();
  for (const dir of dirs.splice(0)) await rm(dir, { recursive: true, force: true });
});

async function setup(title = placeholder, provider = "codex", sessionKey: { execute?: SessionKeyExecute; command?: SessionKeyCommand } = {}) {
  const root = await mkdtemp(join(tmpdir(), "kontor-topic-"));
  dirs.push(root);
  const labels: Record<string, string> = { role: "LSA", "title.auto": title, "create.request": requestId };
  const agent = { id, title, workspaceId: "desk", cwd: "/fixture", provider, model: "test", currentModeId: null, effectiveThinkingOptionId: null, runtimeInfo: {}, background: false, archivedAt: null, labels };
  const record = { request: { requestId, title, labels: { ...agent.labels }, provider, cwd: "/fixture", workspaceId: "desk",
    at: new Date(Date.now() - 600000).toISOString(), openingChat: true, autoTopic: title === placeholder, bootstrapPrompt: "Bootstrap" },
    outcome: { requestId, agentId: id, state: "verified" } };
  const read = vi.fn().mockImplementation(async key => key === requestId ? record : null);
  const create = vi.fn().mockResolvedValue({ state: "verified", agentId: "created", title: "LSA • ADHOC • REVIEW STALE PRS", requestId: "a01234bf-720b-49b0-a278-8afc74148824", workspaceId: "w1", message: "Created and verified.", differences: [], persona: "supported", checkedAt: new Date().toISOString() }), check = vi.fn();
  const options = vi.fn().mockResolvedValue({ enabled: true, disabledReason: null, desks: [{ projectId: "adam", kind: "adam", lead: { ADHOC: "w1", LSA: null, TPM: null } }], providers: [] });
  const native = { persistence: { provider, sessionId: "native" },
    activeTurn: { turnId: "turn", startedAt: new Date(Date.now() - 1000).toISOString() } as { turnId: string; startedAt: string } | null };
  const snapshot = () => structuredClone({ ...agent, ...native });
  const refresh = vi.fn(async () => ({ agent: snapshot() }));
  const entries: EntrySeed[] = [message("Bootstrap", 4000, "boot"), message("hi Adam", 3000, "hello"),
    message("Lest check if one click LSA", 2000, "clarify"), message("Does New chat open with my defaults?")];
  function page(limit = 200) {
    const rows = entries.map((entry, i) => ({ ...entry, provider: entry.provider ?? provider, seqStart: i + 1, seqEnd: i + 1,
      sourceSeqRanges: [{ startSeq: i + 1, endSeq: i + 1 }], collapsed: [] }));
    const activeSegmentStartSeq = rows.findLast(row => row.item.type === "provider_switch")?.seqStart ?? 0;
    return { agentId: id, agent: snapshot(), projection: "projected", epoch: "epoch", direction: "tail",
      startCursor: rows.length ? { epoch: "epoch", seq: Math.max(1, rows.length - limit + 1) } : null,
      endCursor: { epoch: "epoch", seq: rows.length }, activeSegmentStartSeq, retirements: [],
      window: { minSeq: 1, maxSeq: rows.length, nextSeq: rows.length + 1 }, entries: rows.slice(-limit),
      hasOlder: rows.length > limit, hasNewer: false, gap: false, reset: false, staleCursor: false, error: null };
  }
  const refetch = vi.fn().mockImplementation(async ({ limit }) => page(limit)), append = vi.fn();
  const ctx = { paseo: { agents: { ref: () => ({ refresh, timeline: { refetch, append } }) } }, signal: new AbortController().signal };
  const update = vi.fn(async (_command: string, args: string[]) => {
    const nameAt = args.indexOf("--name"), labelAt = args.indexOf("--label");
    if (nameAt >= 0) agent.title = args[nameAt + 1]!;
    const label = labelAt >= 0 ? args[labelAt + 1]! : "";
    if (label.startsWith("title.auto=")) agent.labels["title.auto"] = label.slice("title.auto=".length);
    return "{}";
  });
  const cleanup = vi.fn(), addHook = vi.fn((_name: string, _fn: Function) => cleanup), handle = vi.fn();
  function install() {
    addHook.mockClear();
    handle.mockClear();
    return contributeChatTitles({ addHook, handle } as unknown as PluginServerContext, root, () => ({ record: read, create, check, options }),
      createPaseoPublicCli({ paseoCommand: "paseo", paseoHome: "/fixture", paseoHost: null }, update), sessionKey);
  }
  const dispose = install();
  const hook = (name: string) => addHook.mock.calls.find(([key]) => key === name)![1];
  const open = (changes = {}) => hook("agent.open.before")({ request: { ...agent, agentId: id, purpose: "interactive", tools: [], appendSystemPrompt: ["Earlier"], ...changes } }, ctx);
  // Neither native hook agents nor the tool input carry the current turn or the creation labels.
  const hookAgent = () => ({ id, provider, title: agent.title, background: false, cwd: "/fixture", workspaceId: "desk", parentAgentId: null, metadata: {} });
  const propose = async (input = { topic } as { topic: string; handoff?: string }, changes = {}) => {
    const result = await open();
    const name = input.handoff ? "offer_new_lsa" : "propose_chat_topic";
    const tool = result.tools.find((candidate: { name: string }) => candidate.name === name);
    expect(tool?.name).toBe(name);
    return tool.execute(tool.input.parse(input), { agent: hookAgent(), ...ctx, ...changes });
  };
  const setKey = async (input: Record<string, unknown>, changes = {}) => {
    const result = await open();
    const tool = result.tools.find((candidate: { name: string }) => candidate.name === "set_chat_key");
    expect(tool?.name).toBe("set_chat_key");
    return tool.execute(tool.input.parse({ key: input.key, ...(input.correct === undefined ? {} : { correct: input.correct }) }), { agent: hookAgent(), ...ctx, ...changes });
  };
  const executeTool = async (input: Record<string, unknown>, changes = {}) => {
    const result = await open();
    const tool = result.tools.find((candidate: { name: string }) => candidate.name === "set_chat_key");
    expect(tool?.name).toBe("set_chat_key");
    return tool.execute(input, { agent: hookAgent(), ...ctx, ...changes });
  };
  const terminalHook = () => hook("agent.turn.after");
  const fire = (kind = "completed", turnId: string | null = "turn", changes = {}, after = terminalHook()) => {
    if (native.activeTurn?.turnId === turnId) native.activeTurn = null;
    return after({ agent: hookAgent(), turnId, outcome: { kind } }, { ...ctx, ...changes });
  };
  const choose = (action: string, changes = {}) => handle.mock.calls[0]![1](topicChoice.input.parse({
    agentId: id, offer: append.mock.calls[0]![0].data, action, ...changes,
  }), ctx);
  return { root, agent, native, page, open, propose, setKey, executeTool, fire, terminalHook, choose, record, read, refresh, refetch, entries, append, update, create, check, dispose, install, cleanup, ctx, hookAgent };
}

describe("chat topic naming", () => {
  it.each(["codex", "claude", "opencode-zai", "another-provider"])("renames through the tool on any provider and allows later renames on %s", async provider => {
    const s = await setup(placeholder, provider);
    const open = await s.open();
    expect(open.appendSystemPrompt[0]).toBe("Earlier");
    expect(open.appendSystemPrompt[1]).toContain("propose_chat_topic");
    expect(open.appendSystemPrompt[1]).toContain("3–6 specific words and at most 48 characters");
    const description = (name: string) => open.tools.find((candidate: { name: string }) => candidate.name === name)?.description;
    expect(description("propose_chat_topic")).toContain("Use 3–6 words and at most 48 characters including spaces.");
    expect(description("offer_new_lsa")).toContain("Use 3–6 words and at most 48 characters including spaces for the topic.");
    expect(open.appendSystemPrompt.join("\n")).toContain("set_chat_key");
    expect(open.appendSystemPrompt.join("\n")).not.toContain("kontor session key");
    expect(open.appendSystemPrompt.join("\n")).toContain("Pass correct only when the person says the existing key is wrong and should be replaced.");
    expect(open.appendSystemPrompt.join("\n")).toContain("A ticket that is only mentioned, related, or for side work does not set this chat's key.");
    expect(open.appendSystemPrompt.join("\n")).toContain("the key that is set can be the ticket's epic");
    expect(open.appendSystemPrompt.join("\n")).toContain("If set_chat_key refuses, tell the person the refusal and do not repeat the attempt.");
    expect(open.appendSystemPrompt.join("\n")).toContain("When the tool says that Paseo or Jira did not answer in time or that the command timed out, continue the work and call it once more after the next step.");
    expect(open.appendSystemPrompt.join("\n")).not.toContain("first three meaningful exchanges");
    expect(open.appendSystemPrompt.join("\n")).not.toContain("Later rename requires");
    await s.propose();
    expect(s.update).toHaveBeenCalledExactlyOnceWith("paseo", ["agent", "update", id, "--name", next, "--label", "title.auto=" + next, "--json", "--home", "/fixture"]);
    expect(s.agent.title).toBe(next);
    expect(s.agent.labels["title.auto"]).toBe(next);
    await s.propose({ topic: "second proposed topic" });
    expect(s.update).toHaveBeenCalledTimes(2);
    expect(s.update).toHaveBeenLastCalledWith("paseo", ["agent", "update", id, "--name", "LSA • ADHOC • SECOND PROPOSED TOPIC", "--label", "title.auto=LSA • ADHOC • SECOND PROPOSED TOPIC", "--json", "--home", "/fixture"]);
    expect(await confirmedTitleRequest(s.root, s.record as never, s.agent as never)).toMatchObject({ title: "LSA • ADHOC • SECOND PROPOSED TOPIC", labels: { "title.auto": "LSA • ADHOC • SECOND PROPOSED TOPIC" } });
    expect(await reconciledTitleRequest(s.root, s.record as never, s.agent as never)).toMatchObject({ title: "LSA • ADHOC • SECOND PROPOSED TOPIC", labels: { "title.auto": "LSA • ADHOC • SECOND PROPOSED TOPIC" } });
    expect((await readdir(join(s.root, "topics"))).sort()).toEqual([requestId + ".confirmed"]);
    s.dispose();
    expect(s.cleanup).toHaveBeenCalledTimes(2);
    s.install();
    await s.propose({ topic: "after reload topic" });
    expect(s.update).toHaveBeenCalledTimes(3);
    expect(s.agent.title).toBe("LSA • ADHOC • AFTER RELOAD TOPIC");
  });

  it("renames after many exchanges without an active turn or opening evidence", async () => {
    const s = await setup(leadTitle("LSA", null, "MANUAL TITLE ONE TWO THREE"));
    s.entries.splice(0, s.entries.length, ...Array.from({ length: 8 }, (_, i) => message(`message ${i}`, 1000 + i, `turn-${i}`)));
    s.native.activeTurn = null;
    const reply = await s.propose();
    expect(reply.text).toContain("Title confirmed");
    expect(s.update).toHaveBeenCalledOnce();
    expect(s.agent.title).toBe(next);
  });

  it("keeps a key carried by the visible title on topic changes and ignores the label", async () => {
    const s = await setup();
    await s.propose();
    const key = "ASMA-123", keyed = "LSA • ASMA-123 • TEST ONE-CLICK CHAT";
    s.agent.title = keyed;
    expect(await confirmedTitleRequest(s.root, s.record as never, s.agent as never))
      .toMatchObject({ title: keyed, labels: { "title.auto": next, "jira.issue": key } });
    expect(await reconciledTitleRequest(s.root, s.record as never, s.agent as never))
      .toMatchObject({ title: keyed, labels: { "title.auto": next, "jira.issue": key } });
    s.agent.labels["jira.issue"] = "ASMA-999";
    expect(await confirmedTitleRequest(s.root, s.record as never, s.agent as never))
      .toMatchObject({ title: keyed, labels: { "title.auto": next, "jira.issue": key } });
    expect(await reconciledTitleRequest(s.root, s.record as never, s.agent as never))
      .toMatchObject({ title: keyed, labels: { "title.auto": next, "jira.issue": key } });
    await s.propose({ topic: "second proposed topic" });
    const auto = "LSA • ADHOC • SECOND PROPOSED TOPIC", visible = "LSA • ASMA-123 • SECOND PROPOSED TOPIC";
    expect(s.update).toHaveBeenLastCalledWith("paseo", ["agent", "update", id, "--name", visible, "--label", "title.auto=" + auto, "--json", "--home", "/fixture"]);
    expect(s.agent.title).toBe(visible);
    expect(s.agent.labels["title.auto"]).toBe(auto);
    expect(await confirmedTitleRequest(s.root, s.record as never, s.agent as never))
      .toMatchObject({ title: visible, labels: { "title.auto": auto, "jira.issue": key } });
    expect(await reconciledTitleRequest(s.root, s.record as never, s.agent as never))
      .toMatchObject({ title: visible, labels: { "title.auto": auto, "jira.issue": key } });
    delete s.agent.labels["jira.issue"];
    await s.propose({ topic: "third proposed topic" });
    expect(s.update).toHaveBeenLastCalledWith("paseo", ["agent", "update", id, "--name", "LSA • ASMA-123 • THIRD PROPOSED TOPIC",
      "--label", "title.auto=LSA • ADHOC • THIRD PROPOSED TOPIC", "--json", "--home", "/fixture"]);
    const third = "LSA • ADHOC • THIRD PROPOSED TOPIC";
    s.agent.title = third;
    s.agent.labels["jira.issue"] = key;
    const plain = await confirmedTitleRequest(s.root, s.record as never, s.agent as never);
    expect(plain).toMatchObject({ title: third, labels: { "title.auto": third } });
    expect(plain?.labels).not.toHaveProperty("jira.issue");
  });

  it("keeps a key a person wrote into the visible title on a later topic change", async () => {
    const s = await setup();
    await s.propose();
    s.agent.title = "LSA • ASMA-777 • MANUAL KEYED NAME";
    delete s.agent.labels["jira.issue"];
    await s.propose({ topic: "operator chosen topic" });
    const auto = "LSA • ADHOC • OPERATOR CHOSEN TOPIC", visible = "LSA • ASMA-777 • OPERATOR CHOSEN TOPIC";
    expect(s.update).toHaveBeenLastCalledWith("paseo", ["agent", "update", id, "--name", visible, "--label", "title.auto=" + auto, "--json", "--home", "/fixture"]);
    expect(s.agent.title).toBe(visible);
    expect(s.agent.labels["title.auto"]).toBe(auto);
  });

  it("renames over a later manual title and over an earlier rename", async () => {
    const s = await setup();
    s.agent.title = "Manual title";
    await s.propose();
    expect(s.agent.title).toBe(next);
    s.agent.title = "Another manual title";
    await s.propose({ topic: "operator chosen topic" });
    expect(s.agent.title).toBe("LSA • ADHOC • OPERATOR CHOSEN TOPIC");
    expect(s.update).toHaveBeenCalledTimes(2);
  });

  it("attaches and renames without a verified opening record or a create record", async () => {
    const s = await setup();
    s.record.request.openingChat = false;
    s.record.request.autoTopic = false;
    expect((await s.open()).tools.map((t: { name: string }) => t.name)).toEqual(["propose_chat_topic", "set_chat_key", "offer_new_lsa", "archive_finished_roles", "team_placement"]);
    s.record.outcome.state = "unknown";
    await s.propose();
    expect(s.update).toHaveBeenCalledOnce();
    expect(await readdir(join(s.root, "topics")).catch(() => [])).toEqual([]);
    const noRecord = await setup();
    noRecord.read.mockResolvedValue(null);
    const open = await noRecord.open();
    expect(open.tools.map((t: { name: string }) => t.name)).toEqual(["propose_chat_topic", "set_chat_key", "offer_new_lsa", "archive_finished_roles", "team_placement"]);
    await noRecord.propose();
    expect(noRecord.update).toHaveBeenCalledOnce();
    expect(noRecord.agent.title).toBe(next);
    expect(await readdir(join(noRecord.root, "topics")).catch(() => [])).toEqual([]);
  });

  it("refuses non-interactive, background, non-LSA sessions and mismatched records, and offers in keyed lead chats", async () => {
    const s = await setup();
    for (const changes of [{ background: true }, { purpose: "history" }, { labels: {} }, { agentId: "other" }, { workspaceId: "elsewhere" }])
      expect(await s.open(changes)).toBeUndefined();
    for (const label of ["epic", "ticket", "task"]) {
      const keyed = await s.open({ labels: { ...s.agent.labels, [label]: "ASMA-100" } });
      expect(keyed.tools.map((t: { name: string }) => t.name)).toEqual(["offer_new_lsa", "archive_finished_roles", "team_placement"]);
      expect(keyed.appendSystemPrompt.join("\n")).toContain("offer_new_lsa");
      expect(keyed.appendSystemPrompt.join("\n")).toContain("--side-work");
    }
  });

  it("defaults new and reopened lead chats to free-form work while protecting existing Goals", async () => {
    const freeForm = "A lead chat is free-form by default. No Goal or Jira key is required.";
    const cases: Array<[string, Record<string, string> | null]> = [
      ["plain", null],
      ["epic", { epic: "ASMA-100" }],
      ["ticket", { ticket: "ASMA-100" }],
      ["task", { task: "ASMA-100" }],
    ];
    for (const [name, label] of cases) {
      const s = await setup();
      const open = await s.open(label ? { labels: { ...s.agent.labels, ...label } } : {});
      const prompt = open.appendSystemPrompt.join("\n");
      expect(prompt, name).toContain("goal status --epic EPIC --task TASK");
      expect(prompt, name).toContain("goal say --waiting");
      expect(prompt, name).toContain("Use only a real, confirmed dependency.");
      expect(prompt, name).toContain("After --waiting, use --needs for a separate question without cancelling the watch.");
      expect(prompt, name).toContain("Both --now and --checking clear the watch");
      expect(prompt, name).toContain("If a reply is unrelated or unclear, ask the unanswered question again with --needs.");
      expect(prompt, name).toContain("A reply or cleared question never approves a Goal or grants authority.");
      expect(prompt, name).toContain("another lead owns the proposal, never repeat it with --needs");
      expect(prompt, name).toContain('goal say --now "Waiting for goal KEY-123');
      expect(prompt, name).toContain("A decision on another goal grants this chat no rights.");
      expect(prompt.split(freeForm), name).toHaveLength(2);
      expect(prompt, name).toContain("do explicitly requested lead work, small or large, within existing authority");
      expect(prompt, name).toContain("Never require a Goal or ask someone to enable the Goal chip for free-form work.");
      expect(prompt, name).toContain("A Goal can be added later");
      expect(prompt, name).toContain("The operator starts the Goal on the card.");
      expect(prompt, name).toContain("before proposing a Goal or starting anyone");
      expect(prompt, name).toContain("Count teams by distinct team runs with their full configured rosters and confirmed placement.");
      expect(prompt, name).toContain("Do not substitute individual chats, assume one reply per specialist, invent live tickets or turn a simulation into Jira work.");
      expect(prompt, name).toContain("Never recast pending, paused, stopped or restricted work as free-form work.");
      expect(prompt, name).toContain("A chat message alone never authorizes delegated intake.");
      expect(prompt, name).toContain("Keep all scope, ownership, team, independent QA, audit, security and release requirements.");
      expect(prompt, name).toContain("kontor-fleet goal propose --why");
      expect(prompt, name).toContain("Wait for the tap before using new rights");
      expect(prompt, name).toContain("Preserve independent checks, stops and original order limits.");
      expect(prompt, name).toContain("A long discussion, a plan or a large request alone is no reason to split a chat.");
      expect(prompt, name).toContain("For distinct unowned work that needs another lead, use offer_new_lsa once");
      expect(prompt, name).toContain("separately authorized small side ticket");
      expect(prompt, name).toContain("Do not use an existing Goal to authorize unrelated work.");
      expect(prompt, name).not.toMatch(/always has one goal|first exchange|Search Jira as soon|build nothing outside|goes deeper or turns into a plan/i);
      const reopened = await s.open({ reason: "resume", labels: { ...s.agent.labels, ...label } });
      expect(reopened.appendSystemPrompt.join("\n"), name).toContain(freeForm);
      const names = open.tools.map((t: { name: string }) => t.name);
      const descriptions = open.tools.map((t: { description?: string }) => t.description ?? "").join("\n");
      expect(descriptions, name).not.toContain("at any time");
      if (name === "plain") {
        expect(names).toEqual(["propose_chat_topic", "set_chat_key", "offer_new_lsa", "archive_finished_roles", "team_placement"]);
        expect(prompt).toContain("The title describes the conversation. Once a useful topic emerges naturally, use propose_chat_topic where naming is permitted.");
        expect(prompt).toContain("Do not search Jira just to name a chat.");
        expect(prompt).toContain("only for a confirmed ticket this chat owns or one the person explicitly asks to attach.");
        expect(prompt).toContain("Never rename for a new task, step, check or blocker.");
        expect(prompt).toContain("A title that differs from title.auto only in the Jira key was not renamed by the operator.");
        expect(descriptions).toContain("Name this chat after its topic through Kontor.");
        expect(descriptions).toContain("Call it again only when the person changes the main topic.");
      } else {
        expect(names, name).toEqual(["offer_new_lsa", "archive_finished_roles", "team_placement"]);
        expect(prompt, name).not.toContain("The title describes the conversation.");
        expect(prompt, name).not.toContain("A title that differs from title.auto only in the Jira key was not renamed by the operator.");
        expect(prompt, name).not.toContain("propose_chat_topic");
        expect(descriptions, name).toContain("Offer a separate chat for distinct unowned work that needs another lead");
      }
    }
  });

  it("keeps the key on a goal rename", async () => {
    const s = await setup();
    await s.propose();
    s.agent.title = "LSA • ASMA-321 • TEST ONE-CLICK CHAT";
    await s.propose({ topic: "new goal name" });
    expect(s.update).toHaveBeenLastCalledWith("paseo", ["agent", "update", id, "--name", "LSA • ASMA-321 • NEW GOAL NAME",
      "--label", "title.auto=LSA • ADHOC • NEW GOAL NAME", "--json", "--home", "/fixture"]);
    expect(s.agent.title).toBe("LSA • ASMA-321 • NEW GOAL NAME");
    expect(await confirmedTitleRequest(s.root, s.record as never, s.agent as never))
      .toMatchObject({ title: "LSA • ASMA-321 • NEW GOAL NAME", labels: { "title.auto": "LSA • ADHOC • NEW GOAL NAME", "jira.issue": "ASMA-321" } });
  });

  it("does not rename a promoted, archived, foreign or backgrounded chat or a failed write", async () => {
    const s = await setup();
    const open = await s.open();
    const run = (changes = {}) => open.tools[0].execute({ topic }, { agent: s.hookAgent(), ...s.ctx, ...changes });
    for (const change of [
      { archivedAt: "today" }, { background: true }, { workspaceId: "elsewhere" }, { cwd: "/other" },
      { labels: { ...s.agent.labels, epic: "ASMA-555" } }, { labels: { ...s.agent.labels, ticket: "ASMA-555" } },
      { labels: { ...s.agent.labels, task: "ASMA-555" } }, { labels: { ...s.agent.labels, role: "TPM" } },
    ] as Partial<typeof s.agent>[]) {
      const original = structuredClone(s.agent);
      Object.assign(s.agent, structuredClone(change));
      const reply = await run();
      expect(reply.text, JSON.stringify(change)).not.toContain("Title confirmed");
      expect(s.update, JSON.stringify(change)).not.toHaveBeenCalled();
      Object.assign(s.agent, original);
    }
    const aborted = new AbortController(); aborted.abort();
    expect((await run({ signal: aborted.signal })).text).toContain("No new proposal recorded");
    expect(s.update).not.toHaveBeenCalled();
    expect((await open.tools[0].execute({ topic: "hi Adam" }, { agent: s.hookAgent(), ...s.ctx })).isError).toBe(true);
    expect(s.update).not.toHaveBeenCalled();
    s.update.mockRejectedValueOnce(new Error("lost"));
    const failed = await run();
    expect(failed.text).toContain("not confirmed");
    expect(await readdir(join(s.root, "topics")).catch(() => [])).toEqual([]);
    await s.propose();
    expect(s.update).toHaveBeenCalledTimes(2);
    expect(s.agent.title).toBe(next);
  });

  it("serializes overlapping proposals and allows a later rename", async () => {
    const s = await setup();
    let release: () => void = () => {};
    const gate = new Promise<void>(resolve => { release = resolve; });
    const original = s.update.getMockImplementation()!;
    s.update.mockImplementationOnce(async (command: string, args: string[]) => {
      await gate;
      return original(command, args);
    });
    const first = s.propose();
    await vi.waitFor(() => expect(s.update).toHaveBeenCalledTimes(1));
    const second = await s.propose({ topic: "second proposed topic" });
    expect(second.text).toContain("No new proposal recorded");
    release();
    expect((await first).text).toContain("Title confirmed");
    expect(s.update).toHaveBeenCalledOnce();
    await s.propose({ topic: "third proposed topic" });
    expect(s.agent.title).toBe("LSA • ADHOC • THIRD PROPOSED TOPIC");
  });

  it("rejects forged segments, sensitive values and overlong proposals", () => {
    for (const raw of ["two words", "one two three four five six seven", "foo = bar", "one • two", "API KEY HERE", "use code 1234567", "x".repeat(44) + " a b c"])
      expect(cleanTopic(raw)).toBeNull();
    expect(cleanTopic(" blå  Québec  språk ")).toBe("BLÅ QUÉBEC SPRÅK");
    expect(cleanTopic("Restore supervised corrections on clean branches")).toHaveLength(48);
    expect(cleanTopic("Restore supervised corrections in clean checkouts")).toBeNull();
  });

  it("reports the topic word and character limits when a proposal is refused", async () => {
    const s = await setup();
    const message = "Use a safe topic of 3–6 words and at most 48 characters including spaces. Keep secrets out of the handoff.";
    for (const topic of ["two words", "one two three four five six seven", "Restore supervised corrections in clean checkouts"]) {
      expect(await s.propose({ topic })).toEqual({ isError: true, text: message });
      expect(await s.propose({ topic, handoff })).toEqual({ isError: true, text: message });
    }
    expect(s.update).not.toHaveBeenCalled();
    expect(s.append).not.toHaveBeenCalled();
  });
});

describe("separate objective", () => {
  it.each(["first", "concurrent"])("keeps a %s offer independent of the opening title", async order => {
    const s = await setup();
    const offer = s.propose({ topic: "Review stale PRs", handoff });
    if (order === "first") await offer;
    const [, result] = await Promise.all([offer, s.propose()]);
    expect(result.text).toContain("Title confirmed");
    expect(s.agent.title).toBe(next);
    expect(s.append).not.toHaveBeenCalled();
    await s.fire();
    expect(s.append).toHaveBeenCalledOnce();
    expect(s.update).toHaveBeenCalledOnce();
  });

  it("withholds an offer on a failed turn even after naming the chat", async () => {
    const s = await setup();
    await s.propose();
    expect(s.update).toHaveBeenCalledOnce();
    const reply = await s.propose({ topic: "Review stale PRs", handoff });
    expect(reply.text).toContain("Proposal received");
    expect(s.append).not.toHaveBeenCalled();
    await s.fire("failed");
    expect(s.append).not.toHaveBeenCalled();
    expect(s.update).toHaveBeenCalledOnce();
  });

  it("offers a separate topic even with a truncated opening", async () => {
    const s = await setup();
    s.entries.splice(0, s.entries.length, message("previous", 360000, "prior"), message("different objective"));
    s.entries.push(...Array.from({ length: 220 }, (_, index) => ({ ...message(""), item: tool(index) })));
    s.entries.push(message("another objective"));
    await s.propose({ topic: "Review stale PRs", handoff });
    expect(s.append).not.toHaveBeenCalled();
    await s.fire();
    expect(s.append).toHaveBeenCalledOnce();
    expect(s.update).not.toHaveBeenCalled();
  });

  async function switchedOffer() {
    const s = await setup(placeholder, "opencode");
    s.record.request.provider = "codex";
    s.entries.splice(0, s.entries.length, switchRow("codex", "opencode", 3000), message("Plan a garden", 2000, "turn"));
    return s;
  }

  it("offers a separate topic after a provider switch before the first user row", async () => {
    const s = await switchedOffer();
    const reply = await s.propose({ topic: "Review stale PRs", handoff });
    expect(reply.text).toContain("Proposal received");
    await s.fire();
    expect(s.append).toHaveBeenCalledOnce();
    expect(s.append).toHaveBeenCalledWith(expect.objectContaining({ kind: topicKind, data: expect.objectContaining({ topic: "REVIEW STALE PRS", handoff }) }));
    expect(s.update).not.toHaveBeenCalled();
  });

  async function longSwitched() {
    const s = await switchedOffer();
    s.entries.push(...Array.from({ length: 432 }, (_, i) => ({ ...message(""), item: tool(i + 3) })));
    const before = vi.fn((seq: number) => {
      const all = s.page(s.entries.length), start = Math.max(1, seq - 200);
      return { ...all, direction: "before", hasOlder: start > 1, hasNewer: true,
        startCursor: { epoch: all.epoch, seq: start }, endCursor: { epoch: all.epoch, seq: seq - 1 },
        entries: all.entries.slice(start - 1, seq - 1) };
    });
    s.refetch.mockImplementation(async ({ limit, direction, cursor }) => direction === "before" ? before(cursor.seq) : s.page(limit));
    return { s, before };
  }

  it("proves the switched opening over three pages and checks only new rows at completion", async () => {
    const { s, before } = await longSwitched();
    expect((await s.propose({ topic: "Review stale PRs", handoff })).text).toContain("Proposal received");
    expect(before.mock.calls).toEqual([[235], [35]]);
    s.entries.push(...Array.from({ length: 230 }, (_, i) => ({ ...message(""), item: tool(i + 435) })));
    await s.fire();
    expect(before.mock.calls).toEqual([[235], [35], [465]]);
    expect(s.append).toHaveBeenCalledOnce();
  });

  it.each(["other user", "old provider", "projection", "epoch", "session", "new marker", "cursor gap", "repeat", "gap", "reset", "retirement", "short history"])(
    "holds a long switched proposal on %s", async fault => {
      const { s, before } = await longSwitched();
      const valid = before.getMockImplementation()!;
      before.mockImplementation(seq => {
        const page = valid(seq);
        if (seq > 35) return page;
        switch (fault) {
          case "other user": page.entries[0]!.item = message("Earlier").item; break;
          case "old provider": page.entries[1]!.provider = "codex"; break;
          case "projection": page.projection = "canonical"; break;
          case "epoch": page.epoch = "other"; break;
          case "session": page.agent.persistence.sessionId = "other"; break;
          case "new marker": page.activeSegmentStartSeq = 3; break;
          case "cursor gap": page.endCursor.seq--; break;
          case "repeat": page.startCursor.seq = seq; break;
          case "gap": page.gap = true; break;
          case "reset": page.reset = true; break;
          case "retirement": Object.assign(page, { retirements: [{ retireFromSeq: 1, seq: 2 }] }); break;
          case "short history": page.startCursor.seq = 4; break;
        }
        return page;
      });
      expect((await s.propose({ topic: "Review stale PRs", handoff })).text).not.toContain("Proposal received");
      await s.fire();
      expect(s.append).not.toHaveBeenCalled();
    });

  it("rejects a new provider's user row hidden beyond the completed turn tail", async () => {
    const { s } = await longSwitched();
    expect((await s.propose({ topic: "Review stale PRs", handoff })).text).toContain("Proposal received");
    s.entries.push({ ...message("Changed"), provider: "codex" },
      ...Array.from({ length: 201 }, (_, i) => ({ ...message(""), item: tool(i + 436) })));
    await s.fire();
    expect(s.append).not.toHaveBeenCalled();
  });

  it("offers without segment metadata when there was no switch", async () => {
    const s = await setup();
    s.refetch.mockImplementation(async ({ limit }) => {
      const page = s.page(limit);
      delete (page as { activeSegmentStartSeq?: number }).activeSegmentStartSeq;
      return page;
    });
    await s.propose({ topic: "Review stale PRs", handoff });
    await s.fire();
    expect(s.append).toHaveBeenCalledOnce();
  });

  it.each([0, 1])("withholds an offer when a switch intervenes before completion (%i)", async starting => {
    const s = starting ? await switchedOffer() : await setup();
    if (!starting) s.entries.splice(0, s.entries.length, message("Plan a garden", 2000, "turn"));
    const reply = await s.propose({ topic: "Review stale PRs", handoff });
    expect(reply.text).toContain("Proposal received");
    s.refetch.mockImplementationOnce(async ({ limit }) => {
      const before = s.entries.length, provider = starting ? "opencode" : "codex";
      s.entries.push(switchRow(provider, provider, 1000), { ...message("", 0), item: tool(before + 2) });
      return s.page(limit);
    });
    await s.fire();
    expect(s.append).not.toHaveBeenCalled();
  });

  it.each([
    ["a late switch after an earlier user", (s: Awaited<ReturnType<typeof setup>>) => {
      s.entries.splice(0, s.entries.length,
        message("hello", 4000, "hello"), switchRow("opencode", "opencode", 3000), message("Plan a garden", 2000, "turn"));
    }],
    ["a user row from another provider", (s: Awaited<ReturnType<typeof setup>>) => {
      s.entries.splice(0, s.entries.length,
        switchRow("codex", "opencode", 3000),
        { ...message("Old provider question", 2500, "prior"), provider: "codex" },
        message("Plan a garden", 2000, "turn"));
    }],
    ["a switched history whose host ignores before cursors", (s: Awaited<ReturnType<typeof setup>>) => {
      s.entries.splice(0, s.entries.length,
        switchRow("codex", "opencode", 3000),
        message("Plan a garden", 2000, "turn"),
        ...Array.from({ length: 220 }, (_, index) => ({ ...message("", 1000), item: tool(index + 3) })));
    }],
  ])("withholds an offer on %s", async (_, prepare) => {
    const s = await setup(placeholder, "opencode");
    s.record.request.provider = "codex";
    prepare(s);
    const reply = await s.propose({ topic: "Review stale PRs", handoff });
    expect(reply.text).not.toContain("Proposal received");
    await s.fire();
    expect(s.append).not.toHaveBeenCalled();
  });

  async function offered() {
    const s = await setup();
    s.entries.push(...Array(5).fill(message("next discussion")));
    await s.propose({ topic: "Review stale PRs", handoff });
    await s.fire();
    expect(s.append).toHaveBeenCalledWith(expect.objectContaining({ kind: topicKind, data: expect.objectContaining({ topic: "REVIEW STALE PRS", handoff }) }));
    expect(s.update).not.toHaveBeenCalled();
    expect(await s.choose("read")).toMatchObject({ state: "offered", dueAt: expect.any(String) });
    expect(s.create).not.toHaveBeenCalled();
    return s;
  }

  it("keeps Continue here final across conflicting clicks and reload", async () => {
    const s = await offered();
    expect(await s.choose("stay")).toEqual({ state: "stayed" });
    s.install();
    expect(await s.choose("start")).toEqual({ state: "stayed" });
    expect(s.create).not.toHaveBeenCalled();
  });

  it("requires the exact reviewed offer and uses one creation key with readback", async () => {
    const s = await offered();
    const offer = s.append.mock.calls[0]![0].data;
    await expect(s.choose("start", { offer: { ...offer, handoff: "Modified text" } })).rejects.toThrow("does not match");
    await expect(s.choose("start", { agentId: "other" })).rejects.toThrow("does not match");
    s.create.mockResolvedValueOnce({ state: "unknown", agentId: null, title: offer.topic, message: "Outcome unknown.", requestId: offer.id, workspaceId: "w1", differences: [], persona: "supported", checkedAt: new Date().toISOString() });
    s.check.mockResolvedValueOnce({ state: "verified", agentId: "created", title: "LSA • ADHOC • REVIEW STALE PRS", requestId: offer.id, workspaceId: "w1", message: "Verified.", differences: [], persona: "supported", checkedAt: new Date().toISOString() });
    const first = await s.choose("start");
    expect(first.state).toBe("started");
    expect(first.outcome?.state).toBe("unknown");
    const [input, prompt] = s.create.mock.calls[0]!;
    expect(input).toMatchObject({ projectId: "adam", provider: "codex", model: "test", effort: null, modeId: null, topic: "REVIEW STALE PRS", role: "LSA", start: "ad-hoc" });
    expect(prompt).toContain(handoff);
    await s.choose("check");
    expect(s.check).toHaveBeenCalledWith(input.requestId);
    expect(s.create).toHaveBeenCalledOnce();
  });

  it("accepts a ticket key in the handoff and refuses secrets", async () => {
    const s = await setup();
    expect((await s.propose({ topic, handoff: "Carry ASMA-123 to another lead" })).text).toContain("Proposal received");
    await s.fire();
    expect(s.append).toHaveBeenCalledOnce();
    const other = await offered();
    Object.assign(other.agent.labels, { epic: "ASMA-123" });
    expect((await other.choose("start")).state).toBe("started");
    expect(other.create).toHaveBeenCalledOnce();
    const secret = await setup();
    expect((await secret.propose({ topic, handoff: "password = hunter2" })).isError).toBe(true);
  });
});

it("appends exact native identity at creation and accepts only a confirmed rename for this verified creation", async () => {
  const s = await setup();
  expect((await s.open({ reason: "create", cwd: "/fixture" })).appendSystemPrompt.at(-1)).toContain(id);
  await s.propose();
  await s.fire();
  const read = () => confirmedTitleRequest(s.root, s.record as never, s.agent as never);
  expect(await read()).toMatchObject({ title: next, labels: { "title.auto": next } });
  s.agent.title = "manual";
  expect(await read()).toBeNull();
  s.agent.labels["title.auto"] = "manual";
  expect(await read()).toBeNull();
  s.agent.title = s.agent.labels["title.auto"] = next;
  s.record.request.provider = "changed";
  expect(await read()).toBeNull();
});

it("a failed rename leaves no receipt and a later rename confirms", async () => {
  const s = await setup();
  s.update.mockRejectedValueOnce(new Error("lost"));
  const result = await s.propose();
  expect(result.text).toContain("not confirmed");
  expect(await readdir(join(s.root, "topics")).catch(() => [])).toEqual([]);
  await s.propose();
  expect(s.update).toHaveBeenCalledTimes(2);
  expect(s.agent.title).toBe(next);
  s.agent.title = s.agent.labels["title.auto"] = next;
  expect(await confirmedTitleRequest(s.root, s.record as never, s.agent as never)).toMatchObject({ title: next, labels: { "title.auto": next } });
});

it("refuses auto-topic title confirmation for unrecorded scope, a non-LSA role or backgrounding", async () => {
  const s = await setup();
  await s.propose();
  await s.fire();
  const original = structuredClone(s.agent), record = structuredClone(s.record);
  const read = () => confirmedTitleRequest(s.root, s.record as never, s.agent as never);
  expect(await read()).toMatchObject({ title: next, labels: { "title.auto": next } });
  for (const change of [
    { background: true },
    { archivedAt: "today" },
    { workspaceId: "elsewhere" },
    { cwd: "/other" },
    { labels: { ...original.labels, role: "TPM" } },
    { labels: { ...original.labels, epic: "ASMA-999" } },
    { labels: { ...original.labels, ticket: "ASMA-77" } },
    { labels: { ...original.labels, task: "ASMA-55" } },
    { labels: { ...original.labels, "create.request": "other" } },
  ] as Partial<typeof s.agent>[]) {
    Object.assign(s.agent, structuredClone(original), structuredClone(change));
    expect(await read(), JSON.stringify(change)).toBeNull();
  }
  // No-receipt branch keeps the same eligibility boundary.
  const pending = await setup();
  expect(await confirmedTitleRequest(pending.root, pending.record as never, pending.agent as never)).toEqual(pending.record.request);
  const pendingOriginal = structuredClone(pending.agent);
  for (const change of [
    { background: true },
    { labels: { ...pendingOriginal.labels, role: "TPM" } },
    { labels: { ...pendingOriginal.labels, epic: "ASMA-999" } },
    { labels: { ...pendingOriginal.labels, ticket: "ASMA-77" } },
    { labels: { ...pendingOriginal.labels, task: "ASMA-55" } },
  ] as Partial<typeof pending.agent>[]) {
    Object.assign(pending.agent, structuredClone(pendingOriginal), structuredClone(change));
    expect(await confirmedTitleRequest(pending.root, pending.record as never, pending.agent as never), JSON.stringify(change)).toBeNull();
  }
  expect("background" in record.request).toBe(false);
});

it("reconciles a confirmed chat title after a provider switch while refusing new scope", async () => {
  const s = await setup();
  await s.propose();
  await s.fire();
  const changed = { ...s.agent, provider: "claude", labels: { ...s.agent.labels } };
  expect(await reconciledTitleRequest(s.root, s.record as never, changed as never)).toMatchObject({ title: next, labels: { "title.auto": next } });
  for (const extra of [{ epic: "ASMA-999" }, { ticket: "ASMA-77" }, { task: "ASMA-55" }]) {
    expect(await reconciledTitleRequest(s.root, s.record as never, { ...changed, labels: { ...changed.labels, ...extra } } as never)).toBeNull();
  }
  const keyed = "LSA • ASMA-123 • TEST ONE-CLICK CHAT";
  const switched = { ...changed, title: keyed, labels: { ...changed.labels, "jira.issue": "ASMA-123" } };
  expect(await reconciledTitleRequest(s.root, s.record as never, switched as never))
    .toMatchObject({ title: keyed, labels: { "title.auto": next, "jira.issue": "ASMA-123" } });
  expect(await confirmedTitleRequest(s.root, s.record as never, switched as never))
    .toMatchObject({ title: keyed, labels: { "title.auto": next, "jira.issue": "ASMA-123" } });
  expect("background" in s.record.request).toBe(false);
});

describe("set_chat_key tool", () => {
  it("runs session key through the resolved executable with context agent and time limit", async () => {
    const execute = vi.fn(async (_file: string, _args: readonly string[], _options: { timeout: number; maxBuffer: number; encoding: "utf8"; env: NodeJS.ProcessEnv }) => ({ stdout: "Chat key set to EXM-12.\n" }));
    const s = await setup(undefined, "codex", { execute, command: async () => "/opt/asma" });
    const result = await s.setKey({ key: "EXM-12" });
    expect(result).toEqual({ text: "Chat key set to EXM-12." });
    expect(execute).toHaveBeenCalledTimes(1);
    expect(execute.mock.calls[0]?.[0]).toBe("/opt/asma");
    expect(execute.mock.calls[0]?.[1]).toEqual(["session", "key", "--", "EXM-12"]);
    expect(execute.mock.calls[0]?.[2]).toMatchObject({ timeout: 180_000, maxBuffer: 64 * 1024, encoding: "utf8" });
    expect(execute.mock.calls[0]?.[2]?.env.PASEO_AGENT_ID).toBe(id);
  });

  it("passes --correct only when requested", async () => {
    const execute = vi.fn(async (_file: string, _args: readonly string[], _options: { timeout: number; maxBuffer: number; encoding: "utf8"; env: NodeJS.ProcessEnv }) => ({ stdout: "Chat key set to EXM-12.\n" }));
    const s = await setup(undefined, "codex", { execute, command: async () => "/opt/asma" });
    await s.setKey({ key: "EXM-12" });
    await s.setKey({ key: "EXM-12", correct: true });
    expect(execute.mock.calls[0]?.[1]).toEqual(["session", "key", "--", "EXM-12"]);
    expect(execute.mock.calls[1]?.[1]).toEqual(["session", "key", "--correct", "--", "EXM-12"]);
  });

  it("returns the last stdout line after a notice in front", async () => {
    const execute = vi.fn(async () => ({
      stdout: "asma: using selected config\n\nChat key set to EXM-12.\n",
      stderr: "",
    }));
    const s = await setup(undefined, "codex", { execute, command: async () => "/opt/asma" });
    const result = await s.setKey({ key: "EXM-12" });
    expect(result).toEqual({ text: "Chat key set to EXM-12." });
  });

  it("returns the command's own last stderr line as an error even when stdout has a line", async () => {
    const line = "kontor: Jira issue EXM-12 is closed; the chat key was not changed.";
    const execute = vi.fn(async () => {
      throw Object.assign(new Error("Command failed"), {
        code: 1, killed: false, stdout: "asma: stdout notice\n", stderr: "asma: notice\n" + line + "\n",
      });
    });
    const s = await setup(undefined, "codex", { execute, command: async () => "/opt/asma" });
    const result = await s.setKey({ key: "EXM-12" });
    expect(result).toEqual({ text: line, isError: true });
  });

  it("returns the last stdout line as an error when a failed command has no stderr", async () => {
    const execute = vi.fn(async () => {
      throw Object.assign(new Error("Command failed"), {
        code: 1, killed: false, stdout: "asma: notice\nChat key not changed.\n", stderr: "",
      });
    });
    const s = await setup(undefined, "codex", { execute, command: async () => "/opt/asma" });
    const result = await s.setKey({ key: "EXM-12" });
    expect(result).toEqual({ text: "Chat key not changed.", isError: true });
  });

  it("reports a missing asma executable without spawning", async () => {
    const execute = vi.fn(async () => ({ stdout: "" }));
    const s = await setup(undefined, "codex", {
      execute, command: async () => { throw new Error("The ASMA CLI could not be found at a trusted absolute path."); },
    });
    const result = await s.setKey({ key: "EXM-12" });
    expect(result.isError).toBe(true);
    expect(result.text).toContain("trusted absolute path");
    expect(execute).not.toHaveBeenCalled();
  });

  it("reports when the command runs out of time", async () => {
    const execute = vi.fn(async () => {
      throw Object.assign(new Error("Command failed"), { code: null, killed: true, signal: "SIGTERM", stdout: "", stderr: "" });
    });
    const s = await setup(undefined, "codex", { execute, command: async () => "/opt/asma" });
    const result = await s.setKey({ key: "EXM-12" });
    expect(result.isError).toBe(true);
    expect(result.text).toContain("timed out");
  });

  it("takes the agent id from the tool context instead of its input", async () => {
    const execute = vi.fn(async (_file: string, _args: readonly string[], _options: { timeout: number; maxBuffer: number; encoding: "utf8"; env: NodeJS.ProcessEnv }) => ({ stdout: "Chat key set to EXM-12.\n" }));
    const s = await setup(undefined, "codex", { execute, command: async () => "/opt/asma" });
    const previous = process.env.PASEO_AGENT_ID;
    process.env.PASEO_AGENT_ID = "process-agent";
    try {
      await s.executeTool({ key: "EXM-12", agentId: "forged-agent" }, { agent: { ...s.hookAgent(), id: "context-agent" } });
    } finally {
      if (previous === undefined) delete process.env.PASEO_AGENT_ID; else process.env.PASEO_AGENT_ID = previous;
    }
    expect(execute.mock.calls[0]?.[2]?.env.PASEO_AGENT_ID).toBe("context-agent");
  });

  it("reports a stop before changing the key as an error", async () => {
    const execute = vi.fn(async () => ({ stdout: "Chat key set to EXM-12.\n" }));
    const controller = new AbortController();
    controller.abort();
    const result = await runSetChatKey({ key: "EXM-12" }, id, controller.signal, execute, async () => "/opt/asma");
    expect(result).toEqual({ text: "The chat key was not set because Kontor stopped.", isError: true });
    expect(execute).not.toHaveBeenCalled();
  });

  it("starts a real child with the executable folder first even on a minimal server PATH", async () => {
    const root = await mkdtemp(join(tmpdir(), "kontor-chat-key-"));
    dirs.push(root);
    const script = join(root, "asma");
    await writeFile(script, '#!/bin/sh\nprintf "%s\\n" "$PATH"\n');
    await chmod(script, 0o755);
    const previous = process.env.PATH;
    process.env.PATH = "/usr/bin:/bin";
    try {
      const result = await runSetChatKey({ key: "EXM-12" }, id, new AbortController().signal, undefined, async () => script);
      expect(result).toEqual({ text: `${dirname(script)}:/usr/bin:/bin` });
    } finally {
      if (previous === undefined) delete process.env.PATH; else process.env.PATH = previous;
    }
  });
});

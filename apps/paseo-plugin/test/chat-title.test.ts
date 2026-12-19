import { mkdtemp, readdir, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import type { AgentTimelineItem } from "@getpaseo/protocol/agent-types";
import { afterEach, describe, expect, it, vi } from "vitest";
import { confirmedTitleRequest, cleanTopic, contributeChatTitles, reconciledTitleRequest } from "../server/chat-title";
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

async function setup(title = placeholder, provider = "codex") {
  const root = await mkdtemp(join(tmpdir(), "kontor-topic-"));
  dirs.push(root);
  const agent = { id, title, workspaceId: "desk", cwd: "/fixture", provider, background: false, archivedAt: null,
    labels: { role: "LSA", "title.auto": title, "create.request": requestId } };
  const record = { request: { requestId, title, labels: { ...agent.labels }, provider, cwd: "/fixture", workspaceId: "desk",
    at: new Date(Date.now() - 600000).toISOString(), openingChat: true, autoTopic: title === placeholder, bootstrapPrompt: "Bootstrap" },
    outcome: { requestId, agentId: id, state: "verified" } };
  const read = vi.fn().mockImplementation(async key => key === requestId ? record : null);
  const create = vi.fn().mockResolvedValue({ state: "verified", agentId: "created" }), check = vi.fn();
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
      endCursor: { epoch: "epoch", seq: rows.length }, activeSegmentStartSeq, retirements: [],
      window: { minSeq: 1, maxSeq: rows.length, nextSeq: rows.length + 1 }, entries: rows.slice(-limit),
      hasOlder: rows.length > limit, hasNewer: false, gap: false, reset: false, staleCursor: false, error: null };
  }
  const refetch = vi.fn().mockImplementation(async ({ limit }) => page(limit)), append = vi.fn();
  const ctx = { paseo: { agents: { ref: () => ({ refresh, timeline: { refetch, append } }) } }, signal: new AbortController().signal };
  const update = vi.fn(async (_command: string, args: string[]) => { agent.title = args[4]!; agent.labels["title.auto"] = agent.title; return "{}"; });
  const cleanup = vi.fn(), addHook = vi.fn((_name: string, _fn: Function) => cleanup), handle = vi.fn();
  function install() {
    addHook.mockClear();
    handle.mockClear();
    return contributeChatTitles({ addHook, handle } as unknown as PluginServerContext, root, () => ({ record: read, create, check }),
      createPaseoPublicCli({ paseoCommand: "paseo", paseoHome: "/fixture", paseoHost: null }, update));
  }
  const dispose = install();
  const hook = (name: string) => addHook.mock.calls.find(([key]) => key === name)![1];
  const open = (changes = {}) => hook("agent.open.before")({ request: { ...agent, agentId: id, purpose: "interactive", tools: [], appendSystemPrompt: ["Earlier"], ...changes } }, ctx);
  // Neither native hook agents nor the tool input carry the current turn or the creation labels.
  const hookAgent = () => ({ id, provider, title: agent.title, background: false, cwd: "/fixture", workspaceId: "desk", parentAgentId: null, metadata: {} });
  const propose = async (input = { topic } as { topic: string; handoff?: string }, changes = {}) => {
    const result = await open();
    const tool = result.tools[input.handoff ? 1 : 0];
    expect(tool.name).toBe(input.handoff ? "offer_new_lsa" : "propose_chat_topic");
    return tool.execute(tool.input.parse(input), { agent: hookAgent(), ...ctx, ...changes });
  };
  const terminalHook = () => hook("agent.turn.after");
  const fire = (kind = "completed", turnId: string | null = "turn", changes = {}, after = terminalHook()) => {
    if (native.activeTurn?.turnId === turnId) native.activeTurn = null;
    return after({ agent: hookAgent(), turnId, outcome: { kind } }, { ...ctx, ...changes });
  };
  const choose = (action: string, changes = {}) => handle.mock.calls[0]![1](topicChoice.input.parse({
    agentId: id, offer: append.mock.calls[0]![0].data, action, ...(action === "start" ? { selection } : {}), ...changes,
  }), ctx);
  return { root, agent, native, page, open, propose, fire, terminalHook, choose, record, read, refresh, refetch, entries, append, update, create, check, dispose, install, cleanup };
}

describe("opening topics", () => {
  it.each(["codex", "claude", "opencode-zai", "another-provider"])("uses the model proposal once across turns and reload on %s", async provider => {
    const s = await setup(placeholder, provider);
    const open = await s.open();
    expect(open.appendSystemPrompt[0]).toBe("Earlier");
    expect(open.appendSystemPrompt[1]).toContain("same conversation for refinements");
    await s.fire("completed", "earlier");
    expect(s.update).not.toHaveBeenCalled();
    await s.propose();
    await Promise.all([s.fire(), s.fire()]);
    expect(s.update).toHaveBeenCalledExactlyOnceWith("paseo", ["agent", "update", id, "--name", next, "--label", "title.auto=" + next, "--json", "--home", "/fixture"]);
    s.dispose();
    expect(s.cleanup).toHaveBeenCalledTimes(2);
    s.install();
    s.native.activeTurn = { turnId: "turn", startedAt: s.entries.at(-1)!.timestamp };
    s.agent.title = s.agent.labels["title.auto"] = placeholder;
    await s.propose();
    await s.fire();
    expect(s.update).toHaveBeenCalledOnce();
  });

  it("names an opening chat after its provider changes in place", async () => {
    const s = await setup(placeholder, "opencode");
    s.record.request.provider = "codex";
    s.entries.splice(0, s.entries.length,
      switchRow("codex", "opencode", 3000),
      message("Plan a garden", 2000, "turn"),
      { ...message("", 0), item: tool(3) });
    const result = await s.propose();
    expect(result.text).toContain("Title confirmed");
    expect(s.agent.title).toBe(next);
    expect(s.agent.labels["title.auto"]).toBe(next);
    expect(s.update).toHaveBeenCalledOnce();
    await s.fire();
    expect(s.update).toHaveBeenCalledOnce();
    expect((await readdir(join(s.root, "topics"))).sort()).toEqual([requestId + ".confirmed", requestId + ".named"]);
    expect(await confirmedTitleRequest(s.root, s.record as never, s.agent as never)).toMatchObject({ title: next });
  });

  it("can shorten the initial typed name, never lengthen it or override a later edit", async () => {
    for (const [name, change, expected] of [["I WANT TO TEST THE NEW ONE CLICK LSA", false, 1], ["CHAT TEST", false, 0], [placeholder, true, 0]] as const) {
      const s = await setup(leadTitle("LSA", null, name === placeholder ? openingTopic(requestId) : name));
      if (change) s.agent.title = "Manual";
      await s.propose();
      await s.fire();
      expect(s.update).toHaveBeenCalledTimes(expected);
    }
  });

  it("never attaches to unrelated sessions or renames an unverified or promoted lead", async () => {
    const s = await setup();
    for (const changes of [{ background: true }, { purpose: "history" }, { labels: {} }, { agentId: "other" }, { workspaceId: "elsewhere" }])
      expect(await s.open(changes)).toBeUndefined();
    s.record.request.openingChat = false;
    expect((await s.open()).tools.map((t: { name: string }) => t.name)).toEqual(["propose_chat_topic"]);
    s.record.request.autoTopic = false;
    expect(await s.open()).toBeUndefined();
    s.record.request.openingChat = true;
    s.record.outcome.state = "unknown";
    await s.propose();
    await s.fire();
    s.record.outcome.state = "verified";
    s.native.activeTurn = { turnId: "turn", startedAt: s.entries.at(-1)!.timestamp };
    Object.assign(s.agent.labels, { epic: "ASMA-100" });
    expect(await s.open()).toBeUndefined();
    await s.fire();
    expect(s.update).not.toHaveBeenCalled();
  });

  it("rejects forged segments, sensitive values and overlong proposals", () => {
    for (const raw of ["two words", "one two three four five six seven", "foo = bar", "one • two", "API KEY HERE", "use code 1234567", "x".repeat(44) + " a b c"])
      expect(cleanTopic(raw)).toBeNull();
    expect(cleanTopic(" blå  Québec  språk ")).toBe("BLÅ QUÉBEC SPRÅK");
  });
});

describe("opening evidence at tool invocation", () => {
  const relay = 'forwarded <paseo-message kind="agent-message" />';
  const now = Date.parse("2026-01-01T12:00:00.000Z");
  async function opening(age = 18000) {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(now);
    const s = await setup();
    s.entries.splice(0, s.entries.length, message("Plan a garden", age));
    s.native.activeTurn!.startedAt = s.entries[0]!.timestamp;
    return s;
  }

  it.each(["long", "busy", "relay", "same-turn steering", "all"])("retains the initiating message across %s", async scenario => {
    const s = await opening();
    await s.propose();
    expect(s.update).toHaveBeenCalledOnce();
    expect(s.agent.title).toBe(next);
    expect(s.agent.labels["title.auto"]).toBe(next);
    expect(s.native.activeTurn?.turnId).toBe("turn");
    if (scenario === "long" || scenario === "all") vi.setSystemTime(now + 850000);
    if (scenario === "busy" || scenario === "all") {
      for (let i = 0; i < 220; i++) s.entries.push({ ...message(""), item: tool(i) });
    }
    if (scenario === "same-turn steering" || scenario === "all") s.entries.push(message("Include the terrace"));
    if (scenario === "relay" || scenario === "all") s.entries.push(message(relay));
    await s.fire();
    expect(s.update).toHaveBeenCalledOnce();
    expect(await confirmedTitleRequest(s.root, s.record as never, s.agent as never)).toMatchObject({ title: next });
  });

  it("confirms while active and leaves a later manual title alone at completion", async () => {
    const s = await opening();
    const result = await s.propose();
    expect(result.text).toContain("Title confirmed");
    expect(await confirmedTitleRequest(s.root, s.record as never, s.agent as never)).toMatchObject({ title: next });
    vi.setSystemTime(now + 3600000);
    s.entries.push(message("Add a separate terraced area"));
    s.agent.title = "Kept by operator";
    await s.fire();
    expect(s.agent.title).toBe("Kept by operator");
    expect(s.update).toHaveBeenCalledOnce();
  });

  it("keeps the original human initiator when a relay arrives before the proposal", async () => {
    const s = await opening();
    s.entries.push(message(relay));
    await s.propose();
    expect(s.update).toHaveBeenCalledOnce();
  });

  it("names a steered opening before its turn ends, even if the user subsequently cancels", async () => {
    const s = await opening();
    s.entries.push(message("Include the terrace"));
    const result = await s.propose();
    expect(result.text).toContain("Title confirmed");
    expect(s.agent.title).toBe(next);
    await s.fire("canceled");
    expect(s.agent.title).toBe(next);
    expect(s.update).toHaveBeenCalledOnce();
  });

  it("rechecks the active turn after waiting to dispatch", async () => {
    const s = await opening();
    s.refresh.mockResolvedValueOnce({ agent: s.page().agent }).mockImplementationOnce(async () => {
      s.native.activeTurn = null;
      return { agent: s.page().agent };
    });
    const reply = await s.propose();
    expect(reply.text).not.toContain("Title confirmed");
    expect(s.update).not.toHaveBeenCalled();
  });

  it("keeps a projected opening with a hidden prefix, overlapping spans and an invisible raw suffix", async () => {
    const s = await opening(17944);
    const first = s.page();
    const row = (seqStart: number, seqEnd: number, age: number, item: AgentTimelineItem) => ({
      ...message("", age), item, provider: "codex", seqStart, seqEnd, sourceSeqRanges: [{ startSeq: seqStart, endSeq: seqEnd }],
      collapsed: seqStart === seqEnd ? [] : [item.type === "tool_call" ? "tool_lifecycle" : "assistant_merge"],
    });
    const reply = { type: "assistant_message", text: "Checking" } as const;
    const rows = [row(14, 14, 17944, { type: "user_message", text: "Plan a garden" }), row(15, 17, 12000, reply),
      row(18, 18, 9000, tool(18)), row(19, 22, 7000, reply), row(23, 24, 0, tool(23, "propose_chat_topic"))];
    const projected = (maxSeq: number) => ({ ...first, entries: rows.slice(), window: { minSeq: 1, maxSeq, nextSeq: maxSeq + 1 },
      startCursor: { epoch: "epoch", seq: 14 }, endCursor: { epoch: "epoch", seq: maxSeq } });
    s.refetch.mockResolvedValueOnce(projected(26));
    for (let i = 0; i < 177; i++) rows.push(row(27 + 2 * i, 30 + 2 * i, -i * 1000, tool(27 + i)));
    const elapsed = 1203234 - 17944;
    rows.push(row(504, 565, -elapsed, reply));
    expect(rows).toHaveLength(183);
    vi.setSystemTime(now + elapsed);
    s.refetch.mockImplementationOnce(async ({ limit }) => ({ ...projected(571), entries: rows.slice(-limit), hasOlder: limit < rows.length,
      agent: s.page().agent, startCursor: { epoch: "epoch", seq: rows.at(-limit)!.seqStart } }));
    await s.propose();
    expect(s.update).toHaveBeenCalledOnce();
    await s.fire();
    expect(s.update).toHaveBeenCalledOnce();
  });

  it("uses the third meaningful exchange when the opening spans far more than five minutes", async () => {
    const s = await opening();
    s.entries.unshift(message("hello", 350000, "hello"), message("One", 300000, "one"), message("Two", 220000, "two"));
    s.refetch.mockImplementationOnce(async () => { vi.setSystemTime(now + 20000); return s.page(); });
    await s.propose();
    await s.fire();
    expect(s.update).toHaveBeenCalledOnce();
  });

  it("names a late opening: the first meaningful exchange may be older than five minutes", async () => {
    const s = await opening();
    s.entries.splice(0, s.entries.length, message("ask", 300001));
    await s.propose();
    await s.fire();
    expect(s.update).toHaveBeenCalledOnce();
    expect(await confirmedTitleRequest(s.root, s.record as never, s.agent as never)).toMatchObject({ title: next });
  });

  it.each([
    ["greeting", () => [message("hello")]], ["bootstrap", () => [message("Bootstrap")]],
    ["relay", () => [message(relay)]], ["relay initiating steering", () => [message(relay), message("steer")]],
    ["earlier human then relay", () => [message("ask", 5000, "other"), message(relay)]],
    ["unrelated turn", () => [message("ask", 1000, "prior")]], ["missing native turn", () => [message("ask", 1000, "")]],
    ["four exchanges", () => ["one", "two", "three", "turn"].map(turn => message("ask", 1000, turn))],
    ["future", () => [message("ask", -1)]], ["older than creation", () => [message("ask", 700000)]],
  ] as const)("rejects %s before completion", async (_, history) => {
    const s = await opening();
    s.entries.splice(0, s.entries.length, ...history());
    await s.propose();
    await s.fire();
    expect(s.update).not.toHaveBeenCalled();
  });

  it.each(["error", "gap", "reset", "staleCursor", "hasOlder", "hasNewer", "agent", "active", "provider", "timestamp",
    "projection", "turn", "sequence", "omission", "epoch", "agentId", "missing flags", "read failure", "retired", "segment", "truncated",
    "cursor", "merged user", "unattributed user"])("requires trustworthy %s evidence", async problem => {
    const s = await opening();
    const page = s.page(), row = page.entries[0]!;
    if (problem === "agent") page.agent.id = "another";
    else if (problem === "active") page.agent.activeTurn = null;
    else if (problem === "provider") row.provider = "other";
    else if (problem === "timestamp") row.timestamp = "unreadable";
    else if (problem === "projection") page.projection = "unknown";
    else if (problem === "turn") page.agent.activeTurn!.turnId = "different";
    else if (problem === "sequence") row.seqStart = 0;
    else if (problem === "omission") page.window.maxSeq++;
    else if (problem === "retired") Object.assign(page, { retirements: [{ seq: 3, retireFromSeq: 1 }] });
    else if (problem === "segment") page.activeSegmentStartSeq = 2;
    else if (problem === "truncated") page.window.minSeq = 2;
    else if (problem === "cursor") page.endCursor.seq--;
    else if (problem === "merged user") Object.assign(row, { collapsed: ["identity"] });
    else if (problem === "unattributed user") row.sourceSeqRanges = [];
    else if (problem === "epoch") page.epoch = "";
    else if (problem === "agentId") page.agentId = "other";
    else if (problem === "missing flags") Object.assign(page, { gap: undefined });
    else Object.assign(page, { [problem]: true });
    if (problem === "read failure") s.refetch.mockRejectedValueOnce(new Error("offline"));
    else s.refetch.mockResolvedValueOnce(page);
    await s.propose();
    await s.fire();
    expect(s.update).not.toHaveBeenCalled();
  });

  it("rejects model-supplied timing and turn identity", async () => {
    const s = await opening();
    const tool = (await s.open()).tools[0];
    expect(tool.input.safeParse({ topic, turnId: "turn", timestamp: now }).success).toBe(false);
  });

  it.each(["greeting", "bootstrap", "meaningful"])("refuses a switch after an earlier %s user even with the same provider", async kind => {
    const s = await opening();
    const earlier = kind === "greeting" ? message("hi Adam", 4000, "hello")
      : kind === "bootstrap" ? message("Bootstrap", 4000, "boot") : message("Earlier ask", 4000, "prior");
    s.entries.splice(0, s.entries.length, earlier, switchRow("codex", "codex", 3000), message("Plan a garden", 1000, "turn"));
    s.native.activeTurn!.startedAt = s.entries.at(-1)!.timestamp;
    await s.propose();
    await s.fire();
    expect(s.update).not.toHaveBeenCalled();
  });

  it("accepts missing no-switch segment metadata", async () => {
    const s = await opening();
    s.refetch.mockImplementation(async ({ limit }) => {
      const page = s.page(limit);
      delete (page as { activeSegmentStartSeq?: number }).activeSegmentStartSeq;
      return page;
    });
    const result = await s.propose();
    expect(result.text).toContain("Title confirmed");
    expect(s.update).toHaveBeenCalledOnce();
    await s.fire();
  });

  it("accepts a hidden pre-message switch marker before the first user", async () => {
    const s = await opening();
    s.refetch.mockImplementation(async () => {
      const page = s.page();
      const user = page.entries[0]!;
      user.seqStart = user.seqEnd = 2;
      user.sourceSeqRanges = [{ startSeq: 2, endSeq: 2 }];
      page.activeSegmentStartSeq = 1;
      page.window = { minSeq: 1, maxSeq: 2, nextSeq: 3 };
      page.endCursor = { epoch: "epoch", seq: 2 };
      return page;
    });
    const result = await s.propose();
    expect(result.text).toContain("Title confirmed");
    expect(s.update).toHaveBeenCalledOnce();
    await s.fire();
  });

  it("refuses a rename when a switch intervenes before apply on a one-row tail", async () => {
    for (const starting of [0, 1]) {
      const s = await opening();
      const current = message("Plan a garden", 2000, "turn");
      if (starting) s.entries.splice(0, s.entries.length, switchRow("codex", "codex", 3000), current, { ...message("", 0), item: tool(3) });
      else s.entries.splice(0, s.entries.length, current, { ...message("", 0), item: tool(2) });
      s.native.activeTurn!.startedAt = current.timestamp;
      s.refetch.mockImplementationOnce(async () => s.page()).mockImplementationOnce(async ({ limit }) => {
        const before = s.entries.length;
        s.entries.push(switchRow("codex", "codex", 1000), { ...message("", 0), item: tool(before + 2) });
        return s.page(limit);
      });
      const result = await s.propose();
      expect(result.text).not.toContain("Title confirmed");
      await s.fire();
      expect(s.update).not.toHaveBeenCalled();
    }
  });

  it.each(["failed", "canceled", "null turn", "wrong turn", "new turn", "newer completed", "gap", "rewound", "abort", "tool abort", "ended", "dispose",
    "creation", "workspace", "session", "changed message", "cwd", "provider", "request label", "title label", "manual", "archived", "promotion"])("does not spend a rename on %s", async problem => {
    const s = await opening();
    const controller = new AbortController();
    // Change state between binding the proposal and checking it for dispatch.
    s.refetch.mockImplementationOnce(async () => {
      const initial = s.page();
      if (problem === "new turn") s.native.activeTurn!.turnId = "new";
      if (problem === "newer completed") s.entries.push(message("unrelated", 0, "new"));
      if (problem === "gap") s.refetch.mockResolvedValueOnce({ ...s.page(), gap: true });
      if (problem === "rewound") {
        // A replacement timeline can be internally consistent at the same sequence number.
        const tail = s.page(1);
        s.refetch.mockResolvedValueOnce({ ...tail, epoch: "new", endCursor: { ...tail.endCursor, epoch: "new" } });
      }
      if (problem === "tool abort") controller.abort();
      if (problem === "creation") s.record.request.at = new Date(now - 400000).toISOString();
      if (problem === "workspace") s.agent.workspaceId = "other";
      if (problem === "session") s.native.persistence.sessionId = "replaced";
      if (problem === "changed message") s.entries[0]!.item = { type: "user_message", text: "Different message" };
      if (problem === "cwd") s.agent.cwd = "/other";
      if (problem === "provider") s.agent.provider = "other";
      if (problem === "request label") s.agent.labels["create.request"] = "other";
      if (problem === "title label") s.agent.labels["title.auto"] = "changed";
      if (problem === "manual") s.agent.title = "manual";
      if (problem === "archived") Object.assign(s.agent, { archivedAt: "today" });
      if (problem === "promotion") Object.assign(s.agent.labels, { epic: "ASMA-100" });
      if (problem === "ended") s.native.activeTurn = null;
      if (problem === "dispose") s.dispose();
      if (["failed", "canceled", "null turn", "wrong turn", "abort"].includes(problem)) {
        const terminal = new AbortController();
        if (problem === "abort") terminal.abort();
        await s.fire(["failed", "canceled"].includes(problem) ? problem : "completed",
          problem === "null turn" ? null : problem === "wrong turn" ? "wrong" : "turn",
          { signal: terminal.signal });
      }
      return initial;
    });
    await s.propose({ topic }, { signal: controller.signal });
    await s.fire();
    expect(s.update).not.toHaveBeenCalled();
  });

  it("does not resurrect a canceled turn when a slow proposal finishes", async () => {
    const s = await opening();
    const page = s.page();
    s.refetch.mockImplementationOnce(async () => { await s.fire("canceled"); return page; });
    await s.propose();
    await s.fire();
    expect(s.update).not.toHaveBeenCalled();
  });

  it("invalidates a bound proposal when cancellation arrives during its final history read", async () => {
    const s = await opening();
    s.refetch.mockResolvedValueOnce(s.page()).mockImplementationOnce(async () => {
      const current = s.page();
      await s.fire("canceled");
      return current;
    });
    await s.propose();
    await s.fire();
    expect(s.update).not.toHaveBeenCalled();
  });

  it("cannot capture a replacement creation or use unverified evidence after it settles", async () => {
    for (const change of ["replacement", "unknown", "manual"]) {
      const s = await opening();
      const { tools } = await s.open();
      const hookAgent = { id, provider: "codex", title: placeholder, cwd: "/fixture", workspaceId: "desk", background: false };
      if (change === "replacement") s.record.request.at = new Date(now - 20000).toISOString();
      if (change === "unknown") s.record.outcome.state = "unknown";
      if (change === "manual") s.agent.title = "manual";
      await tools[0].execute({ topic }, { agent: hookAgent, signal: new AbortController().signal,
        paseo: { agents: { ref: () => ({ timeline: { refetch: s.refetch } }) } } });
      s.record.outcome.state = "verified";
      s.agent.title = placeholder;
      await s.fire();
      expect(s.update).not.toHaveBeenCalled();
    }
  });

  it("rechecks title and creation just before dispatch and before confirming", async () => {
    for (const race of ["manual", "creation", "after", "label"]) {
      const s = await opening();
      let reads = 0;
      s.refresh.mockImplementation(async () => {
        reads++;
        if (race === "manual" && reads === 2) s.agent.title = "manual";
        if (race === "creation" && reads === 1) s.record.request.at = new Date(now).toISOString();
        if (race === "after" && s.update.mock.calls.length) s.record.request.at = new Date(now).toISOString();
        if (race === "label" && s.update.mock.calls.length) s.agent.labels["title.auto"] = "other";
        return { agent: s.page().agent };
      });
      const result = await s.propose();
      expect(result.text).not.toContain("Title confirmed");
      await s.fire();
      expect(s.update).toHaveBeenCalledTimes(["after", "label"].includes(race) ? 1 : 0);
      expect(await readdir(join(s.root, "topics")).catch(() => [])).not.toContain(requestId + ".confirmed");
    }
  });

  it("stands down inside the title queue when a manual rename lands while the automatic write waits", async () => {
    const s = await opening();
    let release: () => void = () => {};
    const manual = withAgentTitleLock(id, async () => {
      await new Promise<void>((resolve) => { release = resolve; });
      s.agent.title = "Manual title";
    });
    const proposed = s.propose();
    await vi.waitFor(() => expect(s.refetch).toHaveBeenCalledTimes(2));
    expect(s.update).not.toHaveBeenCalled();
    release();
    await manual;
    await proposed;
    await s.fire();
    expect(s.update).not.toHaveBeenCalled();
    expect(s.agent.title).toBe("Manual title");
  });

  it("claims only one attempt across competing tool calls and completion deliveries", async () => {
    const s = await opening();
    await Promise.all([s.propose(), s.propose({ topic: "second proposed topic" })]);
    const original = s.terminalHook();
    s.install();
    await s.propose();
    await Promise.all([s.fire("completed", "turn", {}, original), s.fire(), s.fire()]);
    expect(s.update).toHaveBeenCalledOnce();
    expect((await readdir(join(s.root, "topics"))).sort()).toEqual([requestId + ".confirmed", requestId + ".named"]);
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
    ["a switched truncated history", (s: Awaited<ReturnType<typeof setup>>) => {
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
    expect(await s.choose("read")).toEqual({ state: "offered" });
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
    await s.choose("start");
    const [input, prompt] = s.create.mock.calls[0]!;
    expect(input).toMatchObject({ ...selection, topic: "REVIEW STALE PRS", role: "LSA", start: "ad-hoc" });
    expect(prompt).toContain(handoff);
    s.read.mockResolvedValue({ outcome: { state: "unknown" } });
    await s.choose("start");
    await s.choose("check");
    expect(s.check).toHaveBeenCalledWith(input.requestId);
    expect(s.create).toHaveBeenCalledOnce();
  });

  it("declines keyed work and refuses a split after promotion", async () => {
    const s = await setup();
    expect((await s.propose({ topic, handoff: "Carry ASMA-123 to another lead" })).isError).toBe(true);
    await s.fire();
    expect(s.append).not.toHaveBeenCalled();
    const other = await offered();
    Object.assign(other.agent.labels, { epic: "ASMA-123" });
    await expect(other.choose("start")).rejects.toThrow("no longer");
    expect(other.create).not.toHaveBeenCalled();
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

it("a dispatched but unconfirmed rename leaves no title exception", async () => {
  const s = await setup();
  s.update.mockRejectedValueOnce(new Error("lost"));
  const result = await s.propose();
  expect(result.text).toContain("not confirmed");
  await s.propose();
  expect(s.update).toHaveBeenCalledOnce();
  await s.fire();
  s.agent.title = s.agent.labels["title.auto"] = next;
  expect(await confirmedTitleRequest(s.root, s.record as never, s.agent as never)).toEqual(s.record.request);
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
  expect("background" in s.record.request).toBe(false);
});

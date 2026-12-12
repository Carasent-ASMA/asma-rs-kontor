import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { afterEach, describe, expect, it, vi } from "vitest";
import { confirmedTitleRequest, cleanTopic, contributeChatTitles } from "../server/chat-title";
import { createPaseoPublicCli } from "../server/paseo-cli";
import { leadTitle, openingTopic, topicChoice, topicKind } from "../shared/session-create";

const requestId = "a01234bf-720b-49b0-a278-8afc74148824";
const placeholder = leadTitle("LSA", null, openingTopic(requestId));
const id = "538b2b51-e681-4f12-a1ae-1ed3644518ca";
const topic = "test one-click chat";
const next = "LSA • ADHOC • TEST ONE-CLICK CHAT";
const handoff = "Keep existing permissions. Decide how to report stale PRs.";
const selection = { projectId: "adam", provider: "codex", model: "test", effort: null, modeId: null };
const message = (text: string, age = 1000) => ({
  timestamp: new Date(Date.now() - age).toISOString(), turnId: "turn", item: { type: "user_message", text },
});
const dirs: string[] = [];
afterEach(async () => { for (const dir of dirs.splice(0)) await rm(dir, { recursive: true, force: true }); });

async function setup(title = placeholder, provider = "codex") {
  const root = await mkdtemp(join(tmpdir(), "kontor-topic-"));
  dirs.push(root);
  const agent = { id, title, workspaceId: "desk", provider, labels: { role: "LSA", "title.auto": title, "create.request": requestId } };
  const record = { request: { requestId, title, labels: { ...agent.labels }, provider, cwd: "/fixture", workspaceId: "desk", openingChat: true, autoTopic: title === placeholder, bootstrapPrompt: "Bootstrap" },
    outcome: { requestId, agentId: id, state: "verified" } };
  const read = vi.fn().mockImplementation(async key => key === requestId ? record : null);
  const create = vi.fn().mockResolvedValue({ state: "verified", agentId: "created" }), check = vi.fn();
  const refresh = vi.fn(async () => ({ agent: structuredClone(agent) }));
  const entries = [message("Bootstrap"), message("hi Adam"), message("Lest check if one click LSA"), message("Does New chat open with my defaults?")];
  const refetch = vi.fn().mockResolvedValue({ entries }), append = vi.fn();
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
  const propose = async (input = { topic } as { topic: string; handoff?: string }) => {
    const result = await open();
    const tool = result.tools[input.handoff ? 1 : 0];
    expect(tool.name).toBe(input.handoff ? "offer_new_lsa" : "propose_chat_topic");
    return tool.execute(tool.input.parse(input), { agent, ...ctx });
  };
  const fire = (kind = "completed") => hook("agent.turn.after")({ agent, turnId: "turn", outcome: { kind } }, ctx);
  const choose = (action: string, changes = {}) => handle.mock.calls[0]![1](topicChoice.input.parse({
    agentId: id, offer: append.mock.calls[0]![0].data, action, ...(action === "start" ? { selection } : {}), ...changes,
  }), ctx);
  return { root, agent, open, propose, fire, choose, record, read, refresh, refetch, entries, append, update, create, check, dispose, install, cleanup };
}

describe("opening topics", () => {
  it.each(["codex", "claude", "opencode-zai", "another-provider"])("uses the model proposal once across turns and reload on %s", async provider => {
    const s = await setup(placeholder, provider);
    const open = await s.open();
    expect(open.appendSystemPrompt[0]).toBe("Earlier");
    expect(open.appendSystemPrompt[1]).toContain("same conversation for refinements");
    await s.fire();
    expect(s.update).not.toHaveBeenCalled();
    await s.propose();
    await Promise.all([s.fire(), s.fire()]);
    expect(s.update).toHaveBeenCalledExactlyOnceWith("paseo", ["agent", "update", id, "--name", next, "--label", "title.auto=" + next, "--json", "--home", "/fixture"]);
    s.dispose();
    expect(s.cleanup).toHaveBeenCalledTimes(2);
    s.install();
    s.agent.title = s.agent.labels["title.auto"] = placeholder;
    await s.propose();
    await s.fire();
    expect(s.update).toHaveBeenCalledOnce();
  });

  it("can shorten the initial typed name, never lengthen it or override a later edit", async () => {
    for (const [name, change, expected] of [["I WANT TO TEST THE NEW ONE CLICK LSA", false, 1], ["CHAT TEST", false, 0], [placeholder, true, 0]] as const) {
      const s = await setup(leadTitle("LSA", null, name === placeholder ? openingTopic(requestId) : name));
      await s.propose();
      if (change) s.refetch.mockImplementationOnce(async () => { s.agent.title = "Manual"; return { entries: s.entries }; });
      await s.fire();
      expect(s.update).toHaveBeenCalledTimes(expected);
    }
  });

  it("skips expired, incomplete, unrelated or late history, greetings, relays and failed turns", async () => {
    const s = await setup();
    for (const history of [{ entries: [message("something", 300001)] }, { entries: [message("hello")] },
      { entries: [message("Bootstrap")] }, { entries: [message("hi there <paseo-message>")] },
      { entries: [{ ...message("task"), turnId: "stale" }] }, { entries: Array(4).fill(message("task")) },
      ...["error", "gap", "hasOlder", "hasNewer"].map(key => ({ entries: s.entries, [key]: true }))]) {
      s.refetch.mockResolvedValueOnce(history);
      await s.propose();
      await s.fire();
    }
    await s.propose();
    await s.fire("failed");
    await s.fire();
    expect(s.update).not.toHaveBeenCalled();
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
    await s.propose();
    s.record.outcome.state = "unknown";
    await s.fire();
    s.record.outcome.state = "verified";
    await s.propose();
    Object.assign(s.agent.labels, { epic: "ASMA-100" });
    await s.fire();
    expect(s.update).not.toHaveBeenCalled();
  });

  it("rejects forged segments, sensitive values and overlong proposals", () => {
    for (const raw of ["two words", "one two three four five six seven", "foo = bar", "one • two", "API KEY HERE", "use code 1234567", "x".repeat(44) + " a b c"])
      expect(cleanTopic(raw)).toBeNull();
    expect(cleanTopic(" blå  Québec  språk ")).toBe("BLÅ QUÉBEC SPRÅK");
  });
});

describe("separate objective", () => {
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
  await s.propose();
  s.update.mockRejectedValueOnce(new Error("lost"));
  await s.fire();
  s.agent.title = s.agent.labels["title.auto"] = next;
  expect(await confirmedTitleRequest(s.root, s.record as never, s.agent as never)).toEqual(s.record.request);
});

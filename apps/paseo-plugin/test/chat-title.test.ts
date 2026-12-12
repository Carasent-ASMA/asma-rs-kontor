import type { PluginServerContext } from "@getpaseo/plugin/server";
import { describe, expect, it, vi } from "vitest";
import { conversationTopic, contributeChatTitles } from "../server/chat-title";
import { createPaseoPublicCli } from "../server/paseo-cli";
import { leadTitle, openingTopic, topicProblem } from "../shared/session-create";

const requestId = "a01234bf-720b-49b0-a278-8afc74148824";
const title = leadTitle("LSA", null, openingTopic(requestId));
const id = "538b2b51-e681-4f12-a1ae-1ed3644518ca";
const text = "Hi Adam! Can we brainstorm how to improve PR supervision?";
const next = "LSA • ADHOC • IMPROVE PR SUPERVISION";

function setup(provider = "codex") {
  const agent = { id, title, workspaceId: "desk", provider, labels: { role: "LSA", "title.auto": title, "create.request": requestId } };
  const read = vi.fn().mockResolvedValue({ request: { requestId, title, workspaceId: "desk", autoTopic: true, bootstrapPrompt: "Fixture bootstrap" },
    outcome: { agentId: id, state: "verified" } });
  const refresh = vi.fn(async () => ({ agent: structuredClone(agent) }));
  const refetch = vi.fn(async () => ({ entries: [{ turnId: "turn", item: { type: "user_message", text } }] }));
  const ref = vi.fn(() => ({ refresh, timeline: { refetch } }));
  const cleanup = vi.fn(), addHook = vi.fn(() => cleanup);
  const update = vi.fn(async (_command: string, _args: string[]) => { agent.title = next; agent.labels["title.auto"] = next; return "{}"; });
  const dispose = contributeChatTitles({ addHook } as unknown as PluginServerContext, read,
    createPaseoPublicCli({ paseoCommand: "paseo", paseoHome: "/fixture", paseoHost: null }, update));
  const fire = async (kind = "completed") => {
    const [name, hook] = addHook.mock.calls[0] as unknown as [string, (event: object, context: object) => Promise<void>];
    expect(name).toBe("agent.turn.after");
    await hook({ agent: { id, title, provider }, turnId: "turn", outcome: { kind } }, { paseo: { agents: { ref } }, signal: new AbortController().signal });
  };
  return { fire, update, read, refresh, refetch, agent, cleanup, dispose };
}

describe("opening topics", () => {
  it.each(["codex", "claude", "opencode-zai", "another-provider"])("sets name and marker together, once on %s", async provider => {
    const s = setup(provider);
    await Promise.all([s.fire(), s.fire()]);
    await s.fire();
    expect(s.update).toHaveBeenCalledExactlyOnceWith("paseo", ["agent", "update", id, "--name", next, "--label", "title.auto=" + next, "--json", "--home", "/fixture"]);
    s.dispose();
    expect(s.cleanup).toHaveBeenCalledOnce();
  });

  it.each(["Hello Adam!", "I want to brainstorm", "Can we talk about something?", "https://example.test/x", "my password is 123", "You are Adam, playing LSA", "<paseo-message>hi"])("ignores %s", message => {
    expect(conversationTopic(message)).toBeNull();
  });

  it("normalizes Unicode and limits the final topic after uppercase expansion", () => {
    const topic = conversationTopic("Let's discuss straße and nordic übersicht design with changes to all pages")!;
    expect(topic).toBe("STRASSE AND NORDIC ÜBERSICHT DESIGN");
    expect(topicProblem(topic)).toBeNull();
    expect(topicProblem(conversationTopic("investigate internationalization reconciliation synchronization")!)).toBeNull();
  });

  it("waits for a human topic and ignores bootstrap, tools and other turns", async () => {
    const s = setup("opencode");
    s.refetch.mockResolvedValueOnce({ entries: [
      { turnId: "turn", item: { type: "user_message", text: "Fixture bootstrap" } },
      { turnId: "other", item: { type: "user_message", text: "older task" } },
      { turnId: "turn", item: { type: "assistant_message", text: "internal message" } },
    ] });
    await s.fire();
    expect(s.update).not.toHaveBeenCalled();
    await s.fire();
    expect(s.update).toHaveBeenCalledOnce();
  });

  it("leaves an operator rename intact even when it happens during topic selection", async () => {
    const s = setup();
    s.refetch.mockImplementationOnce(async () => {
      s.agent.title = "My title";
      return { entries: [{ turnId: "turn", item: { type: "user_message", text } }] };
    });
    await s.fire();
    expect(s.update).not.toHaveBeenCalled();
    expect(s.agent.title).toBe("My title");
  });

  it("ignores unverified or unrelated records, non-opted titles and bound sessions", async () => {
    const s = setup();
    const request = { requestId, title, workspaceId: "desk", autoTopic: true };
    s.read.mockResolvedValueOnce(null)
      .mockResolvedValueOnce({ request, outcome: { agentId: id, state: "unknown" } })
      .mockResolvedValueOnce({ request, outcome: { agentId: "different", state: "verified" } })
      .mockResolvedValueOnce({ request: { ...request, autoTopic: undefined }, outcome: { agentId: id, state: "verified" } });
    for (let i = 0; i < 4; ++i) await s.fire();
    Object.assign(s.agent.labels, { epic: "ASMA-100" });
    await s.fire();
    await s.fire("failed");
    expect(s.refetch).not.toHaveBeenCalled();
    expect(s.update).not.toHaveBeenCalled();
  });
});

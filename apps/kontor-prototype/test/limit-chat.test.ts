import { afterEach, describe, expect, it, vi } from "vitest";
import { LIMIT_CHAT_AGENT_ID, LIMIT_CHAT_ASK_ID, LIMIT_CHAT_BACK_ID, LIMIT_CHAT_RESUME_MESSAGE, limitChatItems, limitChatSession } from "../src/fixtures/limit-chat";
import { limitAsk, limitAskKind, limitBack, limitBackKind, limitWait, limitWaitKind } from "../../paseo-plugin/shared/limit-switch";

afterEach(() => { vi.unstubAllGlobals(); vi.resetModules(); });

async function loadRuntime(search: string) {
  vi.resetModules();
  vi.stubGlobal("window", { location: { search } });
  vi.stubGlobal("location", { search });
  return import("../src/host/runtime");
}

describe("limit chat fixture", () => {
  it("publishes schema-valid wait, resume, ask and back timeline items with made-up data", () => {
    const item = (state: "wait" | "ask" | "back", kind: string) => {
      const found = limitChatItems(state).find((entry) => entry.type === "plugin" && entry.kind === kind);
      if (!found || found.type !== "plugin") throw new Error(`missing ${kind}`);
      return found;
    };
    expect(limitWait.parse(item("wait", limitWaitKind).data)).toMatchObject({ provider: "claude",
      message: "Every Claude account is used up. At 15:46 this chat goes on with Claude if it has room again, otherwise with ChatGPT." });
    expect(limitAsk.parse(item("ask", limitAskKind).data)).toMatchObject({ id: LIMIT_CHAT_ASK_ID, alias: "sol", fromLabel: "Claude", toProvider: "codex",
      message: "Every Claude account is used up. Continue this chat on sol?" });
    expect(limitBack.parse(item("back", limitBackKind).data)).toEqual({ id: LIMIT_CHAT_BACK_ID, provider: "claude", label: "Claude", message: "Claude has room again" });
    expect(limitChatItems("back").some((entry) => entry.type === "provider_switch" && entry.fromProvider === "claude" && entry.toProvider === "codex")).toBe(true);
    const limitMessage = limitChatItems("wait").find((entry) => entry.type === "assistant_message");
    expect(limitMessage && "text" in limitMessage ? limitMessage.text : "").toContain("resets 15:30");
    expect(limitChatItems("resume").some((entry) => entry.type === "user_message" && entry.text === LIMIT_CHAT_RESUME_MESSAGE)).toBe(true);
    expect(limitChatSession("resume").agent).toMatchObject({ provider: "claude", model: "claude-opus-5-6", status: "idle" });
  });

  it("shows one fictional chat and answers the ask offer with its messages after a press once in fixture memory", async () => {
    const runtime = await loadRuntime("?scenario=limit-chat-ask");
    const agent = () => runtime.fixtureSessions().find((row) => row.agent.id === LIMIT_CHAT_AGENT_ID)!.agent;
    expect(agent()).toMatchObject({ provider: "claude", model: "claude-opus-5-6", status: "idle" });
    expect(runtime.fixtureTimeline(LIMIT_CHAT_AGENT_ID).some((entry) => entry.type === "plugin" && entry.kind === limitAskKind)).toBe(true);
    expect(await runtime.invokeRpc("limit-switch.ask", { agentId: LIMIT_CHAT_AGENT_ID, id: LIMIT_CHAT_ASK_ID, action: "read" })).toEqual({ state: "open", message: null });
    expect(await runtime.invokeRpc("limit-switch.ask", { agentId: LIMIT_CHAT_AGENT_ID, id: LIMIT_CHAT_ASK_ID, action: "continue" })).toEqual({ state: "moved", message: "Continued on sol." });
    expect(agent()).toMatchObject({ provider: "codex", model: "gpt-6.2-sol" });
    expect(await runtime.invokeRpc("limit-switch.ask", { agentId: LIMIT_CHAT_AGENT_ID, id: LIMIT_CHAT_ASK_ID, action: "continue" })).toEqual({ state: "moved", message: "Continued on sol." });
    expect(await runtime.invokeRpc("limit-switch.ask", { agentId: LIMIT_CHAT_AGENT_ID, id: LIMIT_CHAT_ASK_ID, action: "read" })).toEqual({ state: "moved", message: "Continued on sol." });
  });

  it("keeps Stay closed and returns the back offer and its messages after a press once in fixture memory", async () => {
    const ask = await loadRuntime("?scenario=limit-chat-ask");
    expect(await ask.invokeRpc("limit-switch.ask", { agentId: LIMIT_CHAT_AGENT_ID, id: LIMIT_CHAT_ASK_ID, action: "stay" })).toEqual({ state: "stayed", message: "Stayed on Claude." });
    expect(await ask.invokeRpc("limit-switch.ask", { agentId: LIMIT_CHAT_AGENT_ID, id: LIMIT_CHAT_ASK_ID, action: "read" })).toEqual({ state: "stayed", message: "Stayed on Claude." });
    const back = await loadRuntime("?scenario=limit-chat-back");
    const agent = () => back.fixtureSessions().find((row) => row.agent.id === LIMIT_CHAT_AGENT_ID)!.agent;
    expect(agent()).toMatchObject({ provider: "codex", model: "gpt-6.2-sol" });
    expect(await back.invokeRpc("limit-switch.back", { agentId: LIMIT_CHAT_AGENT_ID, id: LIMIT_CHAT_BACK_ID, action: "read" })).toEqual({ state: "open", message: null });
    expect(await back.invokeRpc("limit-switch.back", { agentId: LIMIT_CHAT_AGENT_ID, id: LIMIT_CHAT_BACK_ID, action: "back" })).toEqual({ state: "moved", message: "Moved back to Claude." });
    expect(agent()).toMatchObject({ provider: "claude", model: "claude-opus-5-6" });
    expect(await back.invokeRpc("limit-switch.back", { agentId: LIMIT_CHAT_AGENT_ID, id: LIMIT_CHAT_BACK_ID, action: "read" })).toEqual({ state: "moved", message: "Moved back to Claude." });
    const stayed = await loadRuntime("?scenario=limit-chat-back");
    expect(await stayed.invokeRpc("limit-switch.back", { agentId: LIMIT_CHAT_AGENT_ID, id: LIMIT_CHAT_BACK_ID, action: "stay" })).toEqual({ state: "stayed", message: "Stayed here." });
    expect(await stayed.invokeRpc("limit-switch.back", { agentId: LIMIT_CHAT_AGENT_ID, id: LIMIT_CHAT_BACK_ID, action: "read" })).toEqual({ state: "stayed", message: "Stayed here." });
  });

  it("opens the resume state from its scenario", async () => {
    const runtime = await loadRuntime("?scenario=limit-chat-resume");
    expect(runtime.fixtureTimeline(LIMIT_CHAT_AGENT_ID).some((entry) => entry.type === "user_message" && entry.text === LIMIT_CHAT_RESUME_MESSAGE)).toBe(true);
  });

  it("seeds the Fleet card choices and saved permission modes from the address", async () => {
    expect((await loadRuntime("?scenario=fleet&limit=wait")).limitSwitchSnapshot().values).toEqual({ atLimit: "wait", modes: {} });
    expect((await loadRuntime("?scenario=fleet&limit=move")).limitSwitchSnapshot().values).toEqual({ atLimit: "move", modes: {} });
    expect((await loadRuntime("?scenario=fleet&limit=ask")).limitSwitchSnapshot().values).toEqual({ atLimit: "ask", modes: {} });
    expect((await loadRuntime("?scenario=fleet&limit=move&modes=saved")).limitSwitchSnapshot().values).toEqual({ atLimit: "move", modes: { claude: "auto", codex: "auto-review" } });
  });
});

import type { FixtureSession } from "./sessions";

/** Fictional chats and timeline items for the limit-switch states the owner reviews. */
export type LimitChatState = "wait" | "ask" | "back";
export const LIMIT_CHAT_AGENT_ID = "agt_limit_chat";
export const LIMIT_CHAT_ASK_ID = "ask-limit-1";
export const LIMIT_CHAT_BACK_ID = "back-limit-1";
export const isLimitChatState = (value: unknown): value is LimitChatState =>
  value === "wait" || value === "ask" || value === "back";

export type FixtureTimelineItem =
  | { id: string; type: "user_message" | "assistant_message"; text: string; timestamp: string }
  | { id: string; type: "provider_switch"; fromProvider: string; toProvider: string; fromModel: string | null; toModel: string | null; timestamp: string }
  | { id: string; type: "plugin"; kind: string; version: number; data: Record<string, unknown>; timestamp: string };

const START = "2026-10-20T08:40:00.000Z", LIMIT = "2026-10-20T08:45:00.000Z";

export function limitChatSession(state: LimitChatState): FixtureSession {
  const onClaude = state !== "back";
  return {
    agent: {
      id: LIMIT_CHAT_AGENT_ID, title: "LSA • ASMA-99120 retry check", status: "idle",
      requiresAttention: false, attentionReason: null, attentionTimestamp: null, pendingPermissions: [],
      archivedAt: null, createdAt: "2026-10-20T08:00:00.000Z", updatedAt: "2026-10-20T09:00:00.000Z",
      cwd: "/work/kontor-demo/wks_esw_99101", workspaceId: "wks_esw_99101",
      provider: onClaude ? "claude" : "codex", model: onClaude ? "claude-opus-5-6" : "gpt-6.2-sol",
      currentModeId: onClaude ? "default" : "fixture-mode", parentAgentId: null,
      labels: { workstream: "Kontor", epic: "ASMA-99120", role: "lsa" },
    },
    project: { projectKey: "proj_kontor_demo", projectName: "kontor-demo", workspaceName: "ESW • ASMA-99101 Sessions organisation" },
  };
}

export function limitChatItems(state: LimitChatState): readonly FixtureTimelineItem[] {
  const opening: FixtureTimelineItem[] = [
    { id: "msg-user-1", type: "user_message", text: "The export test fails on the retry case. Please make it pass.", timestamp: START },
    { id: "msg-limit-1", type: "assistant_message", text: "You've hit your limit · resets 15:30", timestamp: LIMIT },
  ];
  if (state === "wait") return [...opening, {
    id: "limit-wait-1", type: "plugin", kind: "kontor-limit-wait", version: 1, timestamp: "2026-10-20T08:46:00.000Z",
    data: { rowId: "row-limit-1", provider: "claude", until: "2026-10-20T09:16:00.000Z",
      message: "Every Claude account is used up. Kontor waits until 09:16, then moves this chat to ChatGPT." },
  }];
  if (state === "ask") return [...opening, {
    id: "limit-ask-1", type: "plugin", kind: "kontor-limit-ask", version: 1, timestamp: "2026-10-20T08:46:00.000Z",
    data: { id: LIMIT_CHAT_ASK_ID, rowId: "row-limit-1", fromProvider: "claude", fromLabel: "Claude",
      toProvider: "codex", alias: "sol", model: "gpt-6.2-sol", effort: "xhigh",
      message: "Every Claude account is used up. Continue this chat on sol?" },
  }];
  return [...opening, {
    id: "switch-1", type: "provider_switch", fromProvider: "claude", toProvider: "codex",
    fromModel: "claude-opus-5-6", toModel: "gpt-6.2-sol", timestamp: "2026-10-20T08:46:00.000Z",
  }, {
    id: "msg-user-2", type: "user_message",
    text: "Kontor moved this chat from Claude to ChatGPT, because every Claude account has reached its usage limit.",
    timestamp: "2026-10-20T08:46:00.000Z",
  }, {
    id: "msg-assistant-2", type: "assistant_message", text: "The export test passes now.", timestamp: "2026-10-20T08:55:00.000Z",
  }, {
    id: "limit-back-1", type: "plugin", kind: "kontor-limit-back", version: 1, timestamp: "2026-10-20T09:00:00.000Z",
    data: { id: LIMIT_CHAT_BACK_ID, provider: "claude", label: "Claude", message: "Claude has room again" },
  }];
}

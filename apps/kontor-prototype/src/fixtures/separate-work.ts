import type { FixtureSession } from "./sessions";

/** Synthetic lead chat and card states for the separate-work prototype; nothing here is read from a host. */
export const SEPARATE_WORK_AGENT_ID = "agt_lsa_separate_work";
export const SEPARATE_WORK_OFFER_ID = "22222222-2222-4222-8222-222222222222";
export const SEPARATE_WORK_CREATE_ID = "33333333-3333-4333-8333-333333333333";
export const SEPARATE_WORK_KEY = "ASMA-99124";
export const SEPARATE_WORK_TOPIC = "REVIEW STALE PRS";
export const SEPARATE_WORK_HANDOFF = "Decide how to report stale PRs. Open questions: owners. Next step: draft a plan.";

export type SeparateWorkState =
  | "offer-time"
  | "offer-no-time"
  | "opening"
  | "could-not-open-yet"
  | "opened-click"
  | "opened-auto"
  | "kept"
  | "sent"
  | "several"
  | "key-failed"
  | "bringback-working"
  | "brought-back";

export const SEPARATE_WORK_STATES: readonly { readonly id: Exclude<SeparateWorkState, "brought-back">; readonly label: string }[] = [
  { id: "offer-time", label: "Offer with a time" },
  { id: "offer-no-time", label: "Offer without a time (0 minutes)" },
  { id: "opening", label: "Opening" },
  { id: "could-not-open-yet", label: "Could not open yet" },
  { id: "opened-click", label: "Opened by click" },
  { id: "opened-auto", label: "Opened by itself" },
  { id: "kept", label: "Kept here" },
  { id: "sent", label: "Sent to an existing lead" },
  { id: "several", label: "Several leads found" },
  { id: "key-failed", label: "Key failed, stays ADHOC" },
  { id: "bringback-working", label: "Bring back refused while working" },
];
export const SEPARATE_WORK_STATE_IDS = SEPARATE_WORK_STATES.map(item => item.id);

export function separateWorkSessions(): FixtureSession[] {
  return [{
    agent: {
      id: SEPARATE_WORK_AGENT_ID, title: "LSA • ADHOC • KEEP THE WORKING PLAN", status: "idle",
      requiresAttention: false, attentionReason: null, pendingPermissions: [], archivedAt: null,
      createdAt: "2026-10-20T08:00:00.000Z", updatedAt: "2026-10-20T08:50:00.000Z",
      cwd: "/work/kontor-demo/wks_esw_99101", workspaceId: "wks_esw_99101", provider: "claude",
      model: "claude-opus-5-5", currentModeId: "default", parentAgentId: null,
      labels: { role: "LSA", workstream: "Kontor", epic: "ASMA-99101" },
    },
    project: { projectKey: "proj_kontor_demo", projectName: "kontor-demo", workspaceName: "ESW • ASMA-99101 Sessions organisation" },
  }];
}

const CHECKED_AT = "2026-10-20T08:51:00.000Z";
const title = (key: string | null) => `LSA • ${key ?? "ADHOC"} • ${SEPARATE_WORK_TOPIC}`;

export const separateWorkOutcome = (key: string | null = SEPARATE_WORK_KEY) => ({
  requestId: SEPARATE_WORK_CREATE_ID,
  state: "verified" as const,
  title: title(key),
  agentId: "agt_separate_new_lead",
  workspaceId: "wks_esw_99101",
  message: "Created and verified.",
  differences: [] as string[],
  persona: "supported" as const,
  checkedAt: CHECKED_AT,
});

const opened = (trigger: "click" | "auto", key: string | null = SEPARATE_WORK_KEY) => ({
  state: "started" as const, trigger, title: title(key), outcome: separateWorkOutcome(key),
});

export function separateWorkReply(state: SeparateWorkState, action: "read" | "stay" | "start" | "check" | "bringback", dueAt: string) {
  if (action === "stay") return { state: "kept" as const, reply: { state: "stayed" as const } };
  if (action === "start") return { state: "opened-click" as const, reply: opened("click") };
  if (action === "check") return { state: "opened-click" as const, reply: opened("click") };
  if (action === "bringback") {
    if (state === "bringback-working") {
      return { state, reply: { ...opened("click"),
        message: "It is still working. Bring it back here when it has finished; nothing was archived." } };
    }
    return { state: "brought-back" as const, reply: { ...opened("click"), broughtBack: true, message: "Brought back here." } };
  }
  switch (state) {
    case "offer-time": return { state, reply: { state: "offered" as const, dueAt } };
    case "offer-no-time": return { state, reply: { state: "offered" as const, dueAt: null } };
    case "opening": return { state, reply: { state: "started" as const, trigger: "click" as const,
      outcome: { ...separateWorkOutcome(null), state: "unknown" as const, agentId: null, workspaceId: null,
        message: "The creation outcome is unknown." } } };
    case "could-not-open-yet": return { state, reply: { state: "refused" as const, trigger: "auto" as const,
      message: "OpenCode: Provider loading. Nothing was created.",
      retryAt: new Date(Date.parse(dueAt) + 60_000).toISOString() } };
    case "opened-click": return { state, reply: opened("click") };
    case "opened-auto": return { state, reply: opened("auto") };
    case "kept": return { state, reply: { state: "stayed" as const } };
    case "sent": return { state, reply: { state: "sent" as const, trigger: "click" as const,
      title: "LSA • ASMA-99123 • Existing work",
      message: "Sent to LSA • ASMA-99123 • Existing work, which already works on this." } };
    case "several": return { state, reply: { state: "ambiguous" as const, trigger: "click" as const,
      names: ["LSA • ASMA-99124 • First", "LSA • ASMA-99124 • Second"],
      message: "Several chats already work on ASMA-99124: LSA • ASMA-99124 • First, LSA • ASMA-99124 • Second. Nothing was opened. Open the right chat and give it this summary." } };
    case "key-failed": return { state, reply: { ...opened("click", null), keyFailed: true,
      keyMessage: "Jira issue ASMA-99124 is closed; the chat key was not changed." } };
    case "bringback-working": return { state, reply: { ...opened("click"),
      message: "It is still working. Bring it back here when it has finished; nothing was archived." } };
    case "brought-back": return { state, reply: { ...opened("click"), broughtBack: true, message: "Brought back here." } };
  }
}

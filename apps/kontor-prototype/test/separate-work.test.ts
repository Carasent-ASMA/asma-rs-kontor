import { describe, expect, it } from "vitest";
import { topicChoice, topicOffer } from "../../paseo-plugin/shared/session-create";
import { SCENARIOS } from "../src/scenarios";
import { SEPARATE_WORK_AGENT_ID, SEPARATE_WORK_STATES, SEPARATE_WORK_STATE_IDS, separateWorkReply } from "../src/fixtures/separate-work";

const DUE = "2026-10-20T09:32:00.000Z";
const reply = (state: Parameters<typeof separateWorkReply>[0], action: Parameters<typeof separateWorkReply>[1] = "read") =>
  topicChoice.output.parse(separateWorkReply(state, action, DUE).reply);

describe("separate-work prototype scenario", () => {
  it("is listed with a synthetic lead chat as its starting conversation", () => {
    const scenario = SCENARIOS.find(value => value.id === "separate-work");
    expect(scenario).toMatchObject({ inventory: "separate-work", sources: false, start: { agentId: SEPARATE_WORK_AGENT_ID } });
    expect(scenario?.summary).toContain("synthetic");
  });

  it("offers every required state a visible card reply", () => {
    expect(SEPARATE_WORK_STATE_IDS).toEqual([
      "offer-time", "offer-no-time", "opening", "could-not-open-yet", "opened-click", "opened-auto", "kept",
      "sent", "several", "key-failed", "bringback-working",
    ]);
    expect(SEPARATE_WORK_STATES.find(state => state.id === "could-not-open-yet")?.label).toBe("Could not open yet");
    expect(reply("offer-time")).toMatchObject({ state: "offered", dueAt: DUE });
    expect(reply("offer-no-time")).toMatchObject({ state: "offered", dueAt: null });
    expect(reply("opening")).toMatchObject({ state: "started", outcome: { state: "unknown", agentId: null } });
    expect(reply("could-not-open-yet")).toMatchObject({ state: "refused", trigger: "auto",
      message: "OpenCode: Provider loading. Nothing was created.", retryAt: "2026-10-20T09:33:00.000Z" });
    expect(reply("opened-click")).toMatchObject({ state: "started", trigger: "click", title: "LSA • ASMA-99124 • REVIEW STALE PRS" });
    expect(reply("opened-auto")).toMatchObject({ state: "started", trigger: "auto", title: "LSA • ASMA-99124 • REVIEW STALE PRS" });
    expect(reply("kept")).toEqual({ state: "stayed" });
    expect(reply("sent")).toMatchObject({ state: "sent", message: "Sent to LSA • ASMA-99123 • Existing work, which already works on this." });
    expect(reply("several")).toMatchObject({ state: "ambiguous", names: ["LSA • ASMA-99124 • First", "LSA • ASMA-99124 • Second"],
      message: "Several chats already work on ASMA-99124: LSA • ASMA-99124 • First, LSA • ASMA-99124 • Second. Nothing was opened. Open the right chat and give it this summary." });
    expect(reply("key-failed")).toMatchObject({ state: "started", keyFailed: true, title: "LSA • ADHOC • REVIEW STALE PRS",
      keyMessage: "Jira issue ASMA-99124 is closed; the chat key was not changed." });
    expect(reply("bringback-working")).toMatchObject({ state: "started",
      message: "It is still working. Bring it back here when it has finished; nothing was archived." });
  });

  it("changes only page state when the card buttons are pressed", () => {
    expect(separateWorkReply("offer-time", "start", DUE)).toMatchObject({ state: "opened-click" });
    expect(separateWorkReply("offer-no-time", "stay", DUE)).toMatchObject({ state: "kept" });
    expect(separateWorkReply("opening", "check", DUE)).toMatchObject({ state: "opened-click", reply: { state: "started" } });
    expect(separateWorkReply("could-not-open-yet", "start", DUE)).toMatchObject({ state: "opened-click", reply: { state: "started" } });
    expect(separateWorkReply("opened-auto", "bringback", DUE)).toMatchObject({ state: "brought-back",
      reply: { state: "started", broughtBack: true, message: "Brought back here." } });
    expect(separateWorkReply("bringback-working", "bringback", DUE)).toMatchObject({ state: "bringback-working",
      reply: { state: "started", message: expect.stringContaining("still working") } });
    expect(reply("brought-back")).toMatchObject({ state: "started", broughtBack: true });
  });

  it("keeps the synthetic offer valid for the real card schema in every state", () => {
    const states = [...SEPARATE_WORK_STATE_IDS, "brought-back"] as const;
    for (const state of states) {
      const offer = topicOffer.parse({ id: "22222222-2222-4222-8222-222222222222", topic: "REVIEW STALE PRS",
        handoff: "Decide how to report stale PRs. Open questions: owners. Next step: draft a plan.",
        key: "ASMA-99124", dueAt: state === "offer-time" ? DUE : null });
      expect(topicOffer.parse(offer)).toEqual(offer);
    }
  });
});

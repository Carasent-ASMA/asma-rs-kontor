import type { Goal, GoalDraft } from "../../../paseo-plugin/shared/goal";

/** Fictional goal states for the goal prototype. Nothing here is read from a host. */
export type GoalState = "none" | "start" | "working" | "needs" | "completion" | "change" | "long" | "waiting" | "handoff" | "idle" | "question-wait" | "closed" | "checking" | "paused" | "done" | "stopped";
export const GOAL_STATES: readonly { id: GoalState; label: string }[] = [
  { id: "none", label: "No goal" }, { id: "start", label: "Start?" }, { id: "working", label: "Working" }, { id: "needs", label: "Needs you" }, { id: "completion", label: "Review completion" }, { id: "change", label: "Change" }, { id: "long", label: "Long change" },
  { id: "waiting", label: "Waiting" }, { id: "handoff", label: "Lead handoff" }, { id: "idle", label: "Reminders idle" }, { id: "question-wait", label: "Question during check" }, { id: "closed", label: "Closed" }, { id: "checking", label: "Checking" }, { id: "paused", label: "Paused" }, { id: "done", label: "Done" }, { id: "stopped", label: "Stopped" },
];
const draft: GoalDraft = {
  name: "Dashboard release", merge: true, release: "this Mac", limit: null,
  result: "The progress dashboard runs on my Mac and shows the real status of every Kontor team.",
};
const day = (date: number, hour: number, minute: number) => new Date(2026, 11, date, hour, minute).toISOString();
const started = [{ at: day(28, 10, 12), text: "You started the goal." }];
const changed = [{ at: day(29, 15, 40), text: "You changed the goal." }, ...started];
const base: Goal = { ...draft, owner: "agt_lead", id: "goal-demo", version: 3, status: "working", now: "The builder fixes the last test finding.", runs: 5, started: day(28, 10, 12), epic: "ASMA-99130",
  suggested: null, button: null, history: changed };
export function goalIn(state: GoalState): Goal | null {
  if (state === "none") return null;
  if (state === "start") return { ...base, status: "start", now: "The lead suggests this goal. Your tap on Start approves all of its work.", runs: 0, started: null, epic: null, history: [] };
  if (state === "needs") return { ...base, status: "needs", now: "Which preview should we test first?", recommendation: "Test the phone first because the issue was reported on iOS.", button: null };
  if (state === "completion") return { ...base, name: "Test five teams", status: "needs", button: "done", runs: 0, merge: false, release: false,
    now: "The lead reports completion. All 19 specialists replied ready and are idle. Close without independent proof?",
    result: "Set up five teams for a readiness test. Each specialist replies once. No delivery assignments or code changes." };
  if (state === "long") {
    const result = "The dashboard opens on my Mac and shows each project, its latest result and the next action. I can inspect all the evidence, including the original build and the full tester report. The tester checks both portrait and landscape, long names and messages that wrap across many lines. The lead corrects each issue, asks for another check and installs the reviewed version on this Mac.";
    return { ...base, result, suggested: {
      why: "I suggest adding a phone check to the release. On a small screen the long description can push the actions out of sight. A tester should be able to read the full change and compare the earlier result before deciding.",
      draft: { ...draft, result: result + " The phone view also keeps the decision visible while I read. A new message never hides an unanswered proposal. When I answer, the open card disappears and the status changes in the list." },
    } };
  }
  if (state === "change") return { ...base, suggested: { why: "The same work also fixes the phone view.",
    draft: { ...draft, name: "Dashboard on Mac and phone", result: "The progress dashboard runs on my Mac and phone and shows the real status of every Kontor team." } } };
  if (state === "question-wait") {
    const check = goalIn("waiting")!;
    return { ...check, status: "needs", now: "Which languages should the preview include?", waiting: { ...check.waiting!, text: check.now } };
  }
  if (state === "handoff") {
    const text = "Waiting on the goal in KEY-10. Its lead handles the next step.";
    return { ...base, status: "checking", waiting: { role: "lead", owner: "lead", key: "KEY-10", source: "related", text }, now: text };
  }
  if (state === "idle") return { ...base, status: "checking", button: "resume",
    now: "Reminders are idle. A new run, result or reassessment restarts them automatically." };
  if (state === "waiting") return { ...base, status: "checking", verified: 18, waiting: { epic: "KEY-10", task: "KEY-11", role: "AUD", owner: "lead" },
    now: "Waiting for AUD on KEY-11 in KEY-10 from Shared tools. Check the installed revision." };
  if (state === "closed") return { ...base, status: "done", proven: false, now: "You closed this goal without independent proof. Outstanding orders were stopped." };
  if (state === "checking") return { ...base, status: "checking", now: "An independent tester checks the result.", runs: 8 };
  if (state === "paused") return { ...base, status: "paused", now: "Nothing new starts until you resume.", history: [{ at: day(30, 9, 5), text: "You paused the goal." }, ...changed] };
  if (state === "done") return { ...base, status: "done", proven: true, now: "The independent tester confirmed the result.", runs: 9, history: [{ at: day(30, 13, 20), text: "Confirmed and done." }, ...changed] };
  if (state === "stopped") return { ...base, status: "stopped", now: "You stopped this goal. Nothing new starts.", history: [{ at: day(30, 9, 5), text: "You stopped the goal." }, ...changed] };
  return base;
}

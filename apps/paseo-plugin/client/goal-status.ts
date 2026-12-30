import type { Goal } from "../shared/goal";
import type { DirectoryEntry } from "./session-directory";

export type Display = Goal["status"] | "closed" | "waiting";
const WORD: Record<Display, string> = {
  start: "Start?", working: "Working", needs: "Needs you", checking: "Checking", paused: "Paused", waiting: "Waiting", closed: "Closed", done: "Done", stopped: "Stopped"
};
/** An open suggestion waits for the person, although the work goes on. */
export function shownStatus(goal: Goal): Display {
  if (goal.suggested) return "needs";
  if (goal.status === "done" && !goal.proven) return "closed";
  if (goal.button === "resume" || (goal.status === "checking" && goal.waiting)) return "waiting";
  return goal.status;
}
export function goalWord(goal: Goal) {
  const status = shownStatus(goal);
  return status === "closed" && goal.proven === false ? "Closed by you" : WORD[status];
}

/** A person's own lead chat. A worker reports to its lead and has no goal of its own. */
export const hasGoal = (entry: Pick<DirectoryEntry, "labels" | "parentAgentId" | "archivedAt" | "workspaceId">) =>
  entry.labels.role === "LSA" && !entry.parentAgentId && entry.archivedAt === null && !!entry.workspaceId?.trim();

/** Add display information only. A goal never creates a native permission or changes the session lifecycle. */
export function goalRows(entries: readonly DirectoryEntry[], goals: ReadonlyMap<string, Goal>, local: boolean) {
  if (!local || !goals.size) return entries;
  return entries.map(entry => {
    const goal = goals.get(entry.id);
    if (!goal || entry.catalogCopyAt || !hasGoal(entry)) return entry;
    const status = shownStatus(goal);
    const question = status === "start" || status === "needs";
    return { ...entry, goal: { label: `Goal · ${goalWord(goal)}`, question } };
  });
}

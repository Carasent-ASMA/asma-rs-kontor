import type { Goal } from "../shared/goal";
import type { DirectoryEntry } from "./session-directory";

export type Display = Goal["status"] | "closed" | "waiting";
const WORD: Record<Display, string> = {
  start: "Start?", working: "Working", needs: "Needs you", checking: "Checking", paused: "Paused", waiting: "Waiting", closed: "Closed", done: "Done", stopped: "Stopped"
};
/** A key in a lead's progress report is only a navigation hint. It never changes authority. */
export function relatedChat(goal: Goal) {
  if (goal.suggested || (goal.status !== "checking" && goal.status !== "working" && goal.status !== "needs")) return null;
  if (goal.waiting && goal.waiting.owner !== goal.owner)
    return { owner: goal.waiting.owner, key: goal.waiting.epic };
  const key = goal.now.match(/^Waiting for (?:goal |the )([A-Z][A-Z0-9_]*-[1-9][0-9]*)\b/)?.[1]
    ?? goal.now.match(/\b[Ii]n the ([A-Z][A-Z0-9_]*-[1-9][0-9]*) chat\b/)?.[1];
  return key ? { owner: null, key } : null;
}

/** Resolve only one open lead on this host. Never infer a destination from free-form links. */
export function relatedLead(goal: Goal, entries: readonly DirectoryEntry[]) {
  const ref = relatedChat(goal);
  if (!ref) return null;
  const matches = entries.filter(entry => {
    if (entry.id === goal.owner || entry.catalogCopyAt || !hasGoal(entry)) return false;
    if (ref.owner) return entry.id === ref.owner;
    const titleKey = entry.title?.match(/^LSA\s*•\s*([A-Z][A-Z0-9_]*-[0-9]+)\s*•/)?.[1];
    return [entry.labels.ticket, entry.labels.task, entry.labels.epic, titleKey].includes(ref.key);
  });
  return matches.length === 1 ? matches[0]! : null;
}

/** An open suggestion waits for the person, although the work goes on. */
export function shownStatus(goal: Goal): Display {
  if (goal.suggested) return "needs";
  if (goal.status === "done" && !goal.proven) return "closed";
  // A progress report may label a dependency. It cannot suppress a question, limit or proposal.
  if (goal.status === "working" && !goal.button && goal.now.startsWith("Waiting for ") && relatedChat(goal)) return "waiting";
  if (goal.button === "resume" || (goal.status === "checking" && goal.waiting)) return "waiting";
  return goal.status;
}
export function goalWord(goal: Goal) {
  const status = shownStatus(goal);
  return status === "closed" && goal.proven === false ? "Closed by you" : WORD[status];
}

/** Name the action before the host truncates the goal name. */
export function goalActionLabel(goal: Goal) {
  if (goal.suggested) return "Review goal change";
  if (goal.status === "start") return "Review goal";
  if (shownStatus(goal) === "needs" && !goal.button) return "View question";
  const ref = shownStatus(goal) === "waiting" ? relatedChat(goal) : null;
  return ref ? `Waiting on ${ref.key}` : goalWord(goal);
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
    return { ...entry, goal: { label: `Goal · ${goalWord(goal)}`, question, proposal: !!goal.suggested || status === "start" } };
  });
}

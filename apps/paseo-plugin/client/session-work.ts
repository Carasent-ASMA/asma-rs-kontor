import { hasRunningBackgroundWork, isSessionRunning, type DirectoryEntry } from "./session-directory";
import { backgroundWorkLabel } from "./session-view";

/** Working subagents by session. A session that is absent was not reported, which is not the same as none. */
export type SubagentCounts = ReadonlyMap<string, number>;
export const NO_COUNTS: SubagentCounts = new Map();

/**
 * The sessions worth asking Paseo about. A subagent can outlive its parent's turn, so an idle session counts too. A
 * closed one never does: Paseo would first load its whole history.
 */
export function subagentCandidates(entries: readonly DirectoryEntry[]): string[] {
  return entries.filter(({ archivedAt, status }) => archivedAt === null && (status === "running" || status === "idle")).map(({ id }) => id);
}

/**
 * Paseo's own subagent track: the subagents the provider runs, and the child sessions started from this one. Paseo
 * reports only the first; the children are ordinary sessions of the directory. An archived session shows none.
 */
export function workingSubagents(entries: readonly DirectoryEntry[], provider: SubagentCounts): SubagentCounts {
  const working = new Map(provider);
  for (const child of entries) {
    if (child.parentAgentId && child.archivedAt === null && isSessionRunning(child)) working.set(child.parentAgentId, (working.get(child.parentAgentId) ?? 0) + 1);
  }
  for (const { id, archivedAt } of entries) if (archivedAt !== null) working.delete(id);
  return working;
}

export function sameCounts(left: SubagentCounts, right: SubagentCounts): boolean {
  return left === right || left.size === right.size && [...left].every(([id, count]) => right.get(id) === count);
}

/** Working subagents in words, short enough for a sidebar row, or null when there is none to show. Finished ones are not mentioned. */
export function subagentsLabel(working: number | undefined): string | null {
  return working ? `${working} subagent${working === 1 ? "" : "s"}` : null;
}

/** Details says "Not reported" for a missing count, never a fabricated zero. */
export function subagentsDetail(working: number | undefined): string {
  return working === undefined ? "Not reported" : working === 0 ? "None working" : `${working} working`;
}

/** What a session still does beside its own turn: the row's words, how they are read aloud, and whether any of it runs now. */
export function rowWork(entry: DirectoryEntry, working: number | undefined): { readonly label: string | null; readonly spoken: string | null; readonly running: boolean } {
  const subagents = subagentsLabel(working);
  // The subagents come first: a narrow row cuts the end of its line.
  const line = (words: string | null) => [words, backgroundWorkLabel(entry)].filter(Boolean).join(" · ") || null;
  return {
    label: line(subagents),
    spoken: line(subagents && `${subagents} working`),
    running: !!working || hasRunningBackgroundWork(entry),
  };
}

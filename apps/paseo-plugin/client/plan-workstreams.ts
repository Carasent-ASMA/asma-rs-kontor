import type { DirectoryEntry } from "./session-directory";
import { nativeDesk, organizationScope, OTHER_WORKSTREAM, type OrganizationInput, type OrganizationWorkspace } from "./session-organization";

/*
 * The shared association chooser is local navigation only: a choice exists because a session or workspace here carries
 * it, through its own label, this person's display mapping or its native desk project. Registered, plan-declared and
 * captured Jira workstreams are not offered, named or counted here: a key a viewer's own Jira may refuse never reaches
 * this list. The viewer's own verified Jira workstreams are offered separately, by My work's private Jira panel.
 */

export type WorkstreamOption = {
  key: string; label: string; sessions: number; workspaces: number; desk: boolean;
  /** False when the shared catalog supplied rows without labels: session counts are unknown, never zero. */
  countsUnknown?: boolean;
  /** Counted sessions the tree shows under a native desk project of another key, by project name. */
  shownUnder: Record<string, number>;
  /** Sessions in this key's own native desk projects that are counted under other keys. */
  othersInDesk: number;
  /** Native workspaces of this key's desk projects with no session, which the tree lists and counts. */
  emptyInDesk: number;
};
/** The associations this context's sessions and workspaces carry, with their native counts; nothing else. */
export function localWorkstreamOptions(entries: readonly DirectoryEntry[], mappings: OrganizationInput["displayMappings"], nativeWorkspaces: readonly OrganizationWorkspace[] = [], labelsComplete = true): WorkstreamOption[] {
  const options = new Map<string, WorkstreamOption>();
  const ensure = (key: string) => {
    const normalized = key.trim().toLowerCase();
    let value = options.get(normalized);
    if (!value) { value = { key: normalized, label: key, sessions: 0, workspaces: 0, desk: false, countsUnknown: !labelsComplete, shownUnder: {}, othersInDesk: 0, emptyInDesk: 0 }; options.set(normalized, value); }
    return value;
  };
  const workspaces = new Map<string, Set<string>>();
  const hosted = new Map<string, number>();
  for (const entry of entries) {
    const key = organizationScope(entry, mappings).workstream;
    const value = ensure(key); value.sessions++;
    value.desk ||= !!entry.labels.desk || nativeDesk(entry.projectName)?.toLowerCase() === value.key;
    // The tree keeps every session of a native desk project under that desk, whatever it is filed under.
    const host = entry.projectKey ? nativeDesk(entry.projectName) : null;
    if (host !== null && host !== value.key.replace(/[\s_]+/g, "-")) {
      value.shownUnder[entry.projectName!] = (value.shownUnder[entry.projectName!] ?? 0) + 1;
      hosted.set(host, (hosted.get(host) ?? 0) + 1);
    }
    const ids = workspaces.get(value.key) ?? new Set<string>();
    if (entry.workspaceId) ids.add(entry.workspaceId);
    workspaces.set(value.key, ids); value.workspaces = ids.size;
  }
  const occupied = new Set(entries.map((entry) => entry.workspaceId));
  const empty = new Map<string, number>();
  for (const workspace of nativeWorkspaces) {
    const key = mappings?.[`workspace:${workspace.id}`]?.workstream;
    const desk = workspace.projectKey ? nativeDesk(workspace.projectName) : null;
    if (!key && desk !== null && !occupied.has(workspace.id)) empty.set(desk, (empty.get(desk) ?? 0) + 1);
    if (!key) continue;
    const value = ensure(key), ids = workspaces.get(value.key) ?? new Set<string>();
    ids.add(workspace.id); workspaces.set(value.key, ids); value.workspaces = ids.size;
  }
  for (const [key, count] of hosted) { const value = options.get(key); if (value) value.othersInDesk = count; }
  for (const [key, count] of empty) { const value = options.get(key); if (value) value.emptyInDesk = count; }
  return [...options.values()].sort((a, b) => a.label.localeCompare(b.label));
}

const counted = (value: number, noun: string) => `${value} ${noun}${value === 1 ? "" : "s"}`;
/**
 * A choice's facts, kind first; the same text is its screen-reader name. Counts follow the association
 * the choice filters by, so where the tree shows a counted session under a native desk, the choice says so.
 */
export function workstreamOptionLabel(option: WorkstreamOption): string {
  const unlinked = option.key === OTHER_WORKSTREAM.toLowerCase();
  const kind = option.countsUnknown ? null : unlinked ? "no workstream link" : option.desk ? "desk category" : null;
  const shown = option.countsUnknown ? "" : Object.entries(option.shownUnder).map(([desk, sessions]) => `${sessions} shown under ${desk}`).join(", ");
  const sessions = option.countsUnknown ? "session count unavailable" : `${counted(option.sessions, "session")}${shown ? ` (${shown})` : ""}`;
  return [option.label, kind, sessions, `${counted(option.workspaces, "workspace")}${option.emptyInDesk ? `, ${option.emptyInDesk} more empty in the desk` : ""}`,
    !option.countsUnknown && option.othersInDesk ? `desk shows ${counted(option.othersInDesk, "more session")} filed under other workstreams` : null].filter((part): part is string => !!part).join(" · ");
}

import { hasSessionAttention, isArchivedSession, isSessionRunning, type DirectoryEntry, type DirectoryState } from "./session-directory";

export const bands = ["Needs you", "Errors", "Running", "Review", "Quiet"] as const;
export type Band = (typeof bands)[number];
export type Signal = { at: number; label: string; entry: DirectoryEntry };
export type Thread = { root: DirectoryEntry; next: DirectoryEntry; members: DirectoryEntry[]; band: Band };
type EvidenceDirectory = Pick<DirectoryState, "lastUpdatedAt"> & Partial<Pick<DirectoryState, "sourceAsOf" | "directKnownThrough">>;

export function band(entry: DirectoryEntry): Band {
  if (entry.goal?.question || entry.needsInput || entry.pendingPermissionCount > 0) return "Needs you";
  if (entry.status === "error" || entry.providerBlocked) return "Errors";
  if (isSessionRunning(entry) || entry.status === "initializing" || entry.activeTurn) return "Running";
  if (hasSessionAttention(entry)) return "Review";
  return "Quiet";
}

/** The row's visible signal: a failed session is "At risk"; a finished turn is never called a risk. */
export function bandLabel(entry: DirectoryEntry): string {
  const value = band(entry);
  if (value === "Errors") return "At risk";
  if (value === "Review") return entry.attentionReason === "finished" ? "Turn finished" : "Attention";
  return value;
}

export function eventTime(stamp: string | null | undefined) {
  if (!stamp || !/T.*(?:Z|[+-]\d\d:\d\d)$/.test(stamp)) return null;
  const at = Date.parse(stamp);
  return Number.isFinite(at) ? at : null;
}

function recency(entry: DirectoryEntry) {
  return Math.max(
    eventTime(entry.updatedAt) ?? 0,
    eventTime(entry.attentionTimestamp) ?? 0,
    eventTime(entry.lastUserMessageAt) ?? 0,
    eventTime(entry.activeTurnStartedAt) ?? 0,
    eventTime(entry.createdAt) ?? 0,
  );
}

function rank(a: DirectoryEntry, b: DirectoryEntry) {
  return bands.indexOf(band(a)) - bands.indexOf(band(b))
    || Number(b.pendingPermissionCount > 0) - Number(a.pendingPermissionCount > 0)
    || recency(b) - recency(a)
    || (eventTime(b.attentionTimestamp) ?? 0) - (eventTime(a.attentionTimestamp) ?? 0)
    || a.id.localeCompare(b.id);
}

/** The 24h window ends at the newest time evidence, including live updates after the last full directory walk. */
export function evidenceTime(entries: readonly DirectoryEntry[], directory: EvidenceDirectory): number | null {
  let end: number | null = null;
  const take = (value: number | null | undefined) => {
    if (value !== null && value !== undefined && Number.isFinite(value) && (end === null || value > end)) end = value;
  };
  take(directory.lastUpdatedAt);
  take(directory.directKnownThrough);
  take(eventTime(directory.sourceAsOf));
  for (const entry of entries) {
    take(eventTime(entry.updatedAt));
    take(eventTime(entry.lastUserMessageAt));
    take(eventTime(entry.activeTurnStartedAt));
    take(eventTime(entry.attentionTimestamp));
    take(eventTime(entry.createdAt));
  }
  return end;
}

/** Only link through native parents visible in this scope. A missing parent never assigns an owner. */
export function threads(entries: readonly DirectoryEntry[]): Thread[] {
  const visible = new Map(entries.filter(e => !isArchivedSession(e)).map(e => [e.id, e]));
  const roots = new Map<string, DirectoryEntry>();
  const groups = new Map<string, Thread>();
  for (const entry of visible.values()) {
    const path = new Set<string>();
    let root = entry;
    while (root.parentAgentId && visible.has(root.parentAgentId) && !roots.has(root.id)) {
      if (path.has(root.id)) {
        // Invalid cycles have no accountable parent. Keep each session separate.
        for (const id of path) roots.set(id, visible.get(id)!);
        root = entry;
        break;
      }
      path.add(root.id);
      root = visible.get(root.parentAgentId)!;
    }
    root = roots.get(root.id) ?? root;
    for (const id of path) if (!roots.has(id)) roots.set(id, root);
    const group = groups.get(root.id);
    if (!group) groups.set(root.id, { root, next: entry, members: [entry], band: band(entry) });
    else {
      group.members.push(entry);
      if (rank(entry, group.next) < 0) {
        group.next = entry;
        group.band = band(entry);
      }
    }
  }
  return [...groups.values()].sort((a, b) => rank(a.next, b.next));
}

/** These are point observations retained by the session directory, never work spans. */
export function timeline(entries: readonly DirectoryEntry[], end: number, start = end - 86400000): Signal[] {
  const signals: Signal[] = [];
  for (const entry of new Map(entries.map(e => [e.id, e])).values()) {
    if (isArchivedSession(entry)) continue;
    const add = (stamp: string | null | undefined, label: string) => {
      const at = eventTime(stamp);
      if (at !== null && at > start && at <= end) signals.push({ at, label, entry });
    };
    add(entry.createdAt, "Chat opened");
    add(entry.lastUserMessageAt, "Latest prompt");
    add(entry.activeTurnStartedAt, "Turn started");
    add(entry.attentionTimestamp, entry.attentionReason === "permission" ? "Permission requested"
      : entry.attentionReason === "error" ? "Error recorded" : entry.attentionReason === "finished" ? "Turn finished" : "Attention");
  }
  return signals.sort((a, b) => b.at - a.at || a.entry.id.localeCompare(b.entry.id));
}

export function hourly(signals: readonly Signal[], end: number) {
  const bins = Array<number>(24).fill(0);
  for (const { at } of signals) {
    const i = 23 - Math.floor((end - at) / 3600000);
    if (i >= 0 && i < 24) bins[i]!++;
  }
  return bins;
}

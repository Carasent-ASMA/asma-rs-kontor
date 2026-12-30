import { createContext, useContext, useEffect, useMemo, useRef, useSyncExternalStore, type ReactNode } from "react";
import { AppState } from "react-native";
import { SUBAGENT_SESSIONS_MAX } from "../shared/session-subagents";
import { installationOf, useInstallations, type Installation } from "./installations";
import type { DirectoryEntry } from "./session-directory";
import { NO_COUNTS, sameCounts, subagentCandidates, workingSubagents, type SubagentCounts } from "./session-work";

type ReadSubagents = NonNullable<Installation["readSubagents"]>;
/** The pause between two reads. */
export const SUBAGENT_POLL_MS = 5_000;
/** One mounted surface: the sessions it shows that may have subagents, and whether its list is live. */
type Watch = { readonly ids: readonly string[]; readonly live: boolean };

/**
 * One server's subagent counts for every surface that draws its sessions. It reads only while a live surface is
 * mounted and the app is in the foreground, and asks only that server's own Kontor: at once for a changed set of sessions, otherwise every few seconds.
 */
export class SubagentReader {
  private readonly watches = new Map<object, Watch>();
  private readonly listeners = new Set<() => void>();
  private counts: SubagentCounts = NO_COUNTS;
  /** The set last read; empty after a pause, so that the next read does not wait. */
  private asked = "";
  private reading = false;
  private timer: ReturnType<typeof setTimeout> | undefined;
  private foreground = false;
  private leaveApp: (() => void) | undefined;

  constructor(private readonly hostId: string) {}

  readonly get = (): SubagentCounts => this.counts;
  readonly subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };

  /** Adds or changes what `surface` shows; null when it is gone. */
  watch(surface: object, watch: Watch | null): void {
    if (watch) this.watches.set(surface, watch); else this.watches.delete(surface);
    if (this.watches.size && !this.leaveApp) {
      this.foreground = AppState.currentState === "active";
      const subscription = AppState.addEventListener("change", (state) => { this.foreground = state === "active"; this.check(); });
      this.leaveApp = () => subscription.remove();
    } else if (!this.watches.size) { this.leaveApp?.(); this.leaveApp = undefined; }
    this.publish(this.counts);
    this.check();
  }

  private check(due = false): void {
    const ids = [...new Set([...this.watches.values()].flatMap((watch) => watch.live ? watch.ids : []))].sort();
    const read = this.foreground && ids.length ? installationOf(this.hostId)?.readSubagents : undefined;
    if (!read) { clearTimeout(this.timer); this.asked = ""; return; }
    const set = ids.join("\n");
    // A read under way checks again when it ends.
    if (this.reading || (!due && set === this.asked)) return;
    clearTimeout(this.timer);
    this.asked = set;
    this.reading = true;
    void this.read(read, ids).then((counts) => {
      this.reading = false;
      this.publish(counts);
      this.timer = setTimeout(() => this.check(true), SUBAGENT_POLL_MS);
      this.check();
    });
  }

  private async read(read: ReadSubagents, ids: readonly string[]): Promise<SubagentCounts> {
    const counts = new Map<string, number>();
    try {
      for (let start = 0; start < ids.length; start += SUBAGENT_SESSIONS_MAX) {
        const answer = await read({ hostId: this.hostId, sessionIds: ids.slice(start, start + SUBAGENT_SESSIONS_MAX) });
        if (!answer) break;
        for (const { id, working } of answer.sessions) counts.set(id, working);
      }
    } catch { /* The sessions not read are unknown; a missing count is no error to show. */ }
    return counts;
  }

  /** Keeps the counts of the sessions still shown, and tells the surfaces only when one changed. */
  private publish(counts: SubagentCounts): void {
    const shown = new Set([...this.watches.values()].flatMap((watch) => watch.ids));
    const next = new Map([...counts].filter(([id]) => shown.has(id)));
    if (sameCounts(this.counts, next)) return;
    this.counts = next;
    for (const listener of [...this.listeners]) listener();
  }
}

/** Kept for the life of this bundle: a surface that comes back must not start a second read beside one under way. */
const readers = new Map<string, SubagentReader>();
export function subagentReader(hostId: string): SubagentReader {
  const reader = readers.get(hostId) ?? new SubagentReader(hostId);
  readers.set(hostId, reader);
  return reader;
}

const WorkingSubagents = createContext<SubagentCounts>(NO_COUNTS);

/** Counts the working subagents of a surface's sessions, for the rows and Details inside it. */
export function SubagentScope({ hostId, entries, live, enabled = true, children }: {
  hostId: string; entries: readonly DirectoryEntry[];
  /** The directory is live; a stale list keeps its last counts and reads nothing. */
  live: boolean;
  /** A closed surface that stays mounted reads nothing. */
  enabled?: boolean; children?: ReactNode;
}) {
  const reader = subagentReader(hostId), surface = useRef({}).current;
  // Joining makes that server's own reader available, so it must start a check.
  const read = useInstallations().get(hostId)?.readSubagents;
  const ids = useMemo(() => subagentCandidates(entries), [entries]);
  useEffect(() => { reader.watch(surface, enabled ? { ids, live } : null); }, [reader, surface, ids, live, enabled, read]);
  useEffect(() => () => reader.watch(surface, null), [reader, surface]);
  const provider = useSyncExternalStore(reader.subscribe, reader.get, reader.get);
  // Rows redraw when a count changes, not with every change of the directory.
  const last = useRef(NO_COUNTS);
  const working = useMemo(() => {
    const next = workingSubagents(entries, provider);
    return last.current = sameCounts(last.current, next) ? last.current : next;
  }, [entries, provider]);
  return <WorkingSubagents.Provider value={working}>{children}</WorkingSubagents.Provider>;
}

/** A session's working subagents, its child sessions included; undefined when they are not reported. */
export function useWorkingSubagents(id: string): number | undefined {
  return useContext(WorkingSubagents)?.get(id);
}

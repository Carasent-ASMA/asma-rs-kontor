import { useMemo, useSyncExternalStore } from "react";
import type { PluginClientContext } from "@getpaseo/plugin/client";
import type { DirectoryEntry } from "./session-directory";
import { goalRows } from "./goal-status";
import { goalsFeed, type Goal } from "../shared/goal";

/** The goals of this host's lead chats, as Kontor last sent them. */
let goals: ReadonlyMap<string, Goal> = new Map();
const listeners = new Set<() => void>();
const RETRY_MS = 5_000;

export function setGoals(next: readonly Goal[]) {
  goals = new Map(next.map((goal) => [goal.owner, goal]));
  for (const listener of [...listeners]) listener();
}
export const goalOf = (agentId: string): Goal | null => goals.get(agentId) ?? null;
export function subscribeGoals(listener: () => void): () => void {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}
export const useGoal = (agentId: string): Goal | null => useSyncExternalStore(subscribeGoals, () => goalOf(agentId), () => goalOf(agentId));

const snapshot = () => goals;
export const useGoalMap = () => useSyncExternalStore(subscribeGoals, snapshot, snapshot);
export function useGoalRows(entries: readonly DirectoryEntry[], local: boolean, confirmed: boolean) {
  const current = useGoalMap();
  return useMemo(() => goalRows(entries, current, local, confirmed), [entries, current, local, confirmed]);
}

/** Follows the host's goals. Paseo reconnects by itself; only a feed the host closed is opened again here. */
export function followGoals(client: PluginClientContext): () => void {
  if (typeof client.subscribe !== "function") return () => {};
  let stopped = false, feed: { release(): Promise<void> } | null = null, retry: ReturnType<typeof setTimeout> | undefined;
  const open = () => {
    if (stopped) return;
    const again = () => { if (!stopped) { clearTimeout(retry); retry = setTimeout(open, RETRY_MS); } };
    const handle = client.subscribe(goalsFeed, {}, ({ goals: next }) => setGoals(next), { onClosed: again });
    handle.ready.catch(again);
    feed = handle;
  };
  open();
  return () => { stopped = true; clearTimeout(retry); void feed?.release().catch(() => {}); setGoals([]); };
}

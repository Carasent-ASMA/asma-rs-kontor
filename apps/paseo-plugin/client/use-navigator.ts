import { useEffect, useRef, useState } from "react";
import { useRpc } from "@getpaseo/plugin/client";
import { readNavigatorCapabilities, readUsageTotals, UNSUPPORTED, type NavigatorCapabilities } from "../shared/session-navigator";
import type { DirectoryEntry } from "./session-directory";
import type { SessionTotals } from "./session-row-format";

const failure = (error: unknown) => error instanceof Error ? error.message : String(error);
const NONE: ReadonlyMap<string, SessionTotals> = new Map();
/** The most IDs one totals read may name. */
const TOTALS_BATCH = 200;

/**
 * What this host's server says the navigator can do; null while reading. A failed read leaves every capability
 * unsupported with that failure as the reason, so no control offers what nobody confirmed.
 */
export function useNavigatorCapabilities(hostId: string): NavigatorCapabilities | null {
  const read = useRpc(readNavigatorCapabilities);
  const [state, setState] = useState<{ hostId: string; value: NavigatorCapabilities } | null>(null);
  useEffect(() => {
    let live = true;
    read({}).then((value) => { if (live) setState({ hostId, value }); }, (error: unknown) => {
      if (!live) return;
      const off = { supported: false as const, reason: `Kontor could not read what this host supports (${failure(error)}).` };
      setState({ hostId, value: Object.fromEntries(Object.keys(UNSUPPORTED).map((key) => [key, off])) as NavigatorCapabilities });
    });
    return () => { live = false; };
  }, [hostId]);
  return state?.hostId === hostId ? state.value : null;
}

/** Refresh on usage/turn/provider identity changes, rather than every streaming metadata update. */
export function usageTotalsRevision(hostId: string, entries: readonly DirectoryEntry[]): string {
  return JSON.stringify([hostId, entries.map((entry) => [entry.id, entry.provider, entry.model, entry.status, entry.activeTurn,
    entry.telemetry?.runtimeInfo?.sessionId, entry.telemetry?.lastUsage?.inputTokens, entry.telemetry?.lastUsage?.outputTokens, entry.telemetry?.lastUsage?.cachedInputTokens])]);
}

export type UsageTotalsOptions = {
  /** New lead hides row totals reads until creation settles. */
  readonly paused?: boolean;
  /** Merges overlapping revision changes into one read. */
  readonly coalesceMs?: number;
};

type TotalsRunway = {
  inFlight: boolean;
  /** Newest effect generation; only its `begin` closure may run when the active read releases the slot. */
  queued: (() => void) | null;
  ticket: number;
  debounce: ReturnType<typeof setTimeout> | undefined;
  continue: ReturnType<typeof setTimeout> | undefined;
};

/**
 * Qualified totals/cumulative reports for `ids` where the host reports them. A session without a report, a host without the
 * capability and a failed read all leave the row's totals unknown; a latest-usage report never stands in.
 */
export function useUsageTotals(supported: boolean, ids: readonly string[], revision = "", options?: UsageTotalsOptions): ReadonlyMap<string, SessionTotals> {
  const read = useRpc(readUsageTotals);
  const paused = options?.paused === true;
  const coalesceMs = options?.coalesceMs ?? 0;
  const activeKey = supported && !paused ? JSON.stringify([[...new Set(ids)].sort(), revision]) : "";
  const [state, setState] = useState<{ key: string; totals: ReadonlyMap<string, SessionTotals> } | null>(null);
  const runway = useRef<TotalsRunway>({ inFlight: false, queued: null, ticket: 0, debounce: undefined, continue: undefined });

  useEffect(() => {
    const r = runway.current;
    const clearTimers = () => {
      clearTimeout(r.debounce);
      clearTimeout(r.continue);
      r.debounce = r.continue = undefined;
    };
    const invalidate = () => { r.ticket++; };
    const release = () => {
      r.inFlight = false;
      const next = r.queued;
      r.queued = null;
      next?.();
    };

    const begin = (key: string) => {
      if (r.inFlight) {
        r.queued = () => begin(key);
        return;
      }
      r.inFlight = true;
      const ticket = ++r.ticket;
      const all = (JSON.parse(key) as [string[], string])[0];
      const batches = Array.from({ length: Math.ceil(all.length / TOTALS_BATCH) }, (_, index) => all.slice(index * TOTALS_BATCH, (index + 1) * TOTALS_BATCH));
      const loadKey = key;
      const apply = (totals: ReadonlyMap<string, SessionTotals>) => {
        if (ticket !== r.ticket) return;
        setState({ key: loadKey, totals });
      };
      const load = (): Promise<void> => Promise.allSettled(batches.map((agentIds) => read({ agentIds }))).then((answers) => {
        if (ticket !== r.ticket) return;
        if (answers.some((answer) => answer.status === "rejected")) {
          apply(NONE);
          return;
        }
        const values = answers.map((answer) => (answer as PromiseFulfilledResult<Awaited<ReturnType<typeof read>>>).value);
        apply(new Map(values.flatMap((answer) => Object.entries(answer).flatMap(([id, value]) => value ? [[id, value] as const] : []))));
        if (values.some((answer) => Object.values(answer).some((value) => value?.source?.includes("incomplete bounded source read")))) {
          clearTimeout(r.continue);
          r.continue = setTimeout(() => { if (ticket === r.ticket) begin(key); }, 1000);
        }
      }).finally(release);
      void load();
    };

    const kick = () => begin(activeKey);

    if (!activeKey) {
      setState(null);
      clearTimers();
      r.queued = null;
      if (!r.inFlight) invalidate();
      return () => { clearTimers(); r.queued = null; if (!r.inFlight) invalidate(); };
    }

    const schedule = () => {
      clearTimeout(r.debounce);
      if (coalesceMs > 0) r.debounce = setTimeout(kick, coalesceMs);
      else kick();
    };

    if (r.inFlight) {
      invalidate();
      r.queued = kick;
    } else schedule();

    return () => {
      invalidate();
      clearTimers();
      r.queued = null;
    };
  }, [activeKey, coalesceMs, read]);

  if (!activeKey) return NONE;
  return state?.key === activeKey ? state.totals : NONE;
}
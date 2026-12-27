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

/** Turn changes trigger a fresh read. Only changes to the source invalidate a row during that read. */
export function usageTotalsRequest(hostId: string, entries: readonly DirectoryEntry[]) {
  const rows = new Map(entries.map(entry => [entry.id, entry]));
  const sources = new Map<string, string>();
  const revision = [...rows.keys()].sort().map(id => {
    const row = rows.get(id)!;
    const runtime = row.telemetry?.runtimeInfo, usage = row.telemetry?.lastUsage;
    const source = JSON.stringify([hostId, row.workspaceId, row.createdAt, row.provider, row.model, runtime?.provider, runtime?.sessionId]);
    sources.set(id, source);
    return [id, source, row.status, row.activeTurn, usage?.inputTokens, usage?.outputTokens, usage?.cachedInputTokens];
  });
  return { key: JSON.stringify(revision), sources };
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

type TotalsSnapshot = {
  sources: ReadonlyMap<string, string>;
  totals: ReadonlyMap<string, SessionTotals>;
};

function matchingTotals(state: TotalsSnapshot | null, sources: ReadonlyMap<string, string>) {
  if (!state) return NONE;
  let filtered: Map<string, SessionTotals> | undefined;
  for (const id of state.totals.keys()) {
    if (sources.get(id) !== state.sources.get(id)) {
      filtered ??= new Map(state.totals);
      filtered.delete(id);
    }
  }
  return filtered ?? state.totals;
}

/**
 * Qualified totals/cumulative reports for visible sessions. A session without a report, a host without the
 * capability and a failed read all leave the row's totals unknown; a latest-usage report never stands in.
 */
export function useUsageTotals(supported: boolean, hostId: string, entries: readonly DirectoryEntry[], options?: UsageTotalsOptions): ReadonlyMap<string, SessionTotals> {
  const read = useRpc(readUsageTotals);
  const paused = options?.paused === true;
  const coalesceMs = options?.coalesceMs ?? 0;
  const request = supported && !paused && entries.length ? usageTotalsRequest(hostId, entries) : null;
  const [state, setState] = useState<TotalsSnapshot | null>(null);
  const visible = request ? matchingTotals(state, request.sources) : NONE;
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

    if (!request) {
      setState(null);
      return;
    }
    const { sources } = request;
    // Drop departed rows even if we switch back before this request finishes.
    if (state && visible !== state.totals) setState({ sources, totals: visible });
    const all = [...sources.keys()];
    const batches = Array.from({ length: Math.ceil(all.length / TOTALS_BATCH) }, (_, index) => all.slice(index * TOTALS_BATCH, (index + 1) * TOTALS_BATCH));
    const begin = () => {
      if (r.inFlight) {
        r.queued = begin;
        return;
      }
      r.inFlight = true;
      const ticket = ++r.ticket;
      void Promise.allSettled(batches.map((agentIds) => read({ agentIds }))).then((answers) => {
        if (ticket !== r.ticket) return;
        const reports = new Map<string, SessionTotals>();
        const scanning: string[] = [];
        answers.forEach((answer, index) => {
          if (answer.status === "rejected") return;
          for (const id of batches[index]!) {
            if (!Object.prototype.hasOwnProperty.call(answer.value, id)) continue;
            const report = answer.value[id];
            if (!report) continue;
            reports.set(id, report);
            if (report.source?.includes("incomplete bounded source read")) scanning.push(id);
          }
        });
        setState(previous => {
          const totals = new Map(reports);
          for (const id of scanning) {
            const last = previous?.totals.get(id);
            if (last && previous?.sources.get(id) === sources.get(id) &&
                (last.input !== null || last.output !== null || last.recordedChildUsage)) totals.set(id, last);
          }
          return { sources, totals };
        });
        if (scanning.length) {
          clearTimeout(r.continue);
          r.continue = setTimeout(() => { if (ticket === r.ticket) begin(); }, 1000);
        }
      }).finally(release);
    };

    if (r.inFlight) {
      invalidate();
      r.queued = begin;
    } else if (coalesceMs > 0) r.debounce = setTimeout(begin, coalesceMs);
    else begin();

    return () => {
      invalidate();
      clearTimers();
      r.queued = null;
    };
  }, [request?.key, coalesceMs, read]);

  return visible;
}

import { useEffect, useMemo, useRef, useState } from "react";
import { useRpc } from "@getpaseo/plugin/client";
import {
  LIVE_DASHBOARD_SCHEMA,
  liveDashboardReadSchema,
  readLiveDashboard,
  type LiveDashboardQuery,
  type LiveDashboardRead,
} from "../shared/live-dashboard";
import {
  localTimeZone,
  resolvePortfolioPeriod,
  type PortfolioPeriodSelection,
  type ResolvedPortfolioPeriod,
} from "../shared/portfolio-period";
import type { PortfolioDeliveryEvidence } from "./portfolio-delivery-model";
import type { EffortEvidence } from "./effort-model";

const READ_DEADLINE_MS = 16_000;

export type LiveDashboardEvidence = {
  /** Resolved selected period, shared by Delivery, Capacity and Effort. */
  period: ResolvedPortfolioPeriod;
  now: number;
  timeZone: string;
  /** Undefined until the first read completes; null when the read failed/unavailable. */
  current: LiveDashboardRead | null | undefined;
  previous: LiveDashboardRead | null | undefined;
  loading: boolean;
  error: string | null;
  offline: boolean;
  /** True when the host is online and the RPC was requested for this period. */
  requested: boolean;
};

function iso(ms: number): string {
  return new Date(ms).toISOString();
}

function matchesWindow(read: LiveDashboardRead, from: number, to: number): boolean {
  const readFrom = Date.parse(read.window.from);
  const readTo = Date.parse(read.window.to);
  return Number.isFinite(readFrom) && Number.isFinite(readTo) && readFrom === from && readTo === to;
}

function parseRead(value: unknown, from: number, to: number, hostId: string): LiveDashboardRead | null {
  try {
    if (!value || typeof value !== "object") return null;
    const parsed = liveDashboardReadSchema.safeParse(value);
    if (!parsed.success) return null;
    const read = parsed.data;
    if (read.schema !== LIVE_DASHBOARD_SCHEMA || read.hostId !== hostId) return null;
    if (!matchesWindow(read, from, to)) return null;
    return read;
  } catch {
    return null;
  }
}

/**
 * Fetches the bounded live dashboard reader for the selected period and its
 * adjacent previous period. Responses that arrive for an old scope, host or
 * period are discarded; offline or failed reads stay explicit and never become
 * zero values.
 */
export function useLiveDashboardEvidence(input: {
  hostId: string;
  online: boolean;
  selection: PortfolioPeriodSelection;
  timeZone?: string;
  now?: number;
  enabled?: boolean;
  /** Skip the adjacent previous-period read when only the current evidence is shown. */
  includePrevious?: boolean;
}): LiveDashboardEvidence {
  const timeZone = input.timeZone ?? localTimeZone();
  const [anchorNow] = useState<number>(input.now ?? Date.now());
  const period = useMemo(() => {
    try {
      return resolvePortfolioPeriod(input.selection, anchorNow, { timeZone });
    } catch {
      return resolvePortfolioPeriod({ kind: "preset", preset: "30d" }, anchorNow, { timeZone });
    }
  }, [input.selection, anchorNow, timeZone]);
  const enabled = input.enabled !== false;
  const includePrevious = input.includePrevious !== false;
  const requested = enabled && input.online;
  const read = useRpc(readLiveDashboard);
  const readRef = useRef(read);
  readRef.current = read;
  const [state, setState] = useState<{
    current: LiveDashboardRead | null | undefined;
    previous: LiveDashboardRead | null | undefined;
    loading: boolean;
    error: string | null;
  }>({ current: undefined, previous: undefined, loading: requested, error: null });

  const currentFrom = period.from, currentTo = period.to;
  const previousFrom = period.previous.from, previousTo = period.previous.to;

  useEffect(() => {
    if (!requested) {
      setState((previous) => previous.current === undefined && previous.previous === undefined && !previous.loading && previous.error === null
        ? previous
        : { current: undefined, previous: undefined, loading: false, error: null });
      return;
    }
    let active = true;
    let settled = false;
    const timer = setTimeout(() => {
      if (!active || settled) return;
      settled = true;
      active = false;
      setState({ current: null, previous: null, loading: false, error: "Live dashboard read timed out." });
    }, READ_DEADLINE_MS);
    setState((previous) => ({ ...previous, loading: true, error: null }));
    // The reader rejects an end more than five minutes ahead. Calendar-day periods end at
    // local midnight, so an in-progress period reads through the anchor instant; the model
    // still knows the selected period's true end and reports it as in progress.
    const requestCurrentTo = Math.min(currentTo, anchorNow);
    const requestPreviousTo = Math.min(previousTo, anchorNow);
    if (requestCurrentTo <= currentFrom) {
      setState({ current: null, previous: null, loading: false, error: "The selected period has no elapsed time to read yet." });
      return;
    }
    const query = (from: number, to: number): LiveDashboardQuery => ({
      hostId: input.hostId,
      hours: Math.max(1, Math.ceil((to - from) / 3_600_000)),
      from: iso(from),
      to: iso(to),
    });
    const fail = (message: string) => {
      if (!active || settled) return;
      settled = true; clearTimeout(timer);
      setState({ current: null, previous: null, loading: false, error: message });
    };
    void Promise.resolve()
      .then(() => readRef.current(query(currentFrom, requestCurrentTo)))
      .catch(() => null)
      .then(async (rawCurrent) => {
        if (!active || settled) return;
        const current = parseRead(rawCurrent, currentFrom, requestCurrentTo, input.hostId);
        if (!current) return fail("Live dashboard evidence is unavailable or did not match this period.");
        let previous: LiveDashboardRead | null = null;
        if (includePrevious) {
          try {
            const rawPrevious = await readRef.current(query(previousFrom, requestPreviousTo));
            if (!active || settled) return;
            previous = parseRead(rawPrevious, previousFrom, requestPreviousTo, input.hostId);
          } catch {
            previous = null;
          }
        }
        if (!active || settled) return;
        settled = true; clearTimeout(timer);
        setState({ current, previous, loading: false, error: null });
      });
    return () => { active = false; clearTimeout(timer); };
  }, [requested, includePrevious, input.hostId, currentFrom, currentTo, previousFrom, previousTo, anchorNow]);

  return {
    period,
    now: anchorNow,
    timeZone,
    current: state.current,
    previous: state.previous,
    loading: state.loading,
    error: state.error,
    offline: !input.online,
    requested,
  };
}

/** Structurally maps the live reader read into the Portfolio Delivery evidence contract. */
export function toPortfolioEvidence(read: LiveDashboardRead | null | undefined): PortfolioDeliveryEvidence | undefined {
  if (!read) return undefined;
  return {
    schema: read.schema,
    hostId: read.hostId,
    readAt: read.readAt,
    window: { from: read.window.from, to: read.window.to, hours: read.window.hours },
    sources: read.sources.map((source) => ({
      id: source.id, status: source.status, confidence: source.confidence, stale: source.stale, partial: source.partial,
      asOf: source.asOf, checkedAt: source.checkedAt,
      coverage: {
        basis: source.coverage.basis, from: source.coverage.from, to: source.coverage.to,
        complete: source.coverage.complete, truncated: source.coverage.truncated,
        gaps: source.coverage.gaps.map((gap) => ({ from: gap.from, to: gap.to, reason: gap.reason })),
      },
      detail: source.detail,
    })),
    goals: read.goals,
    decisions: read.decisions,
    delivery: read.delivery,
    effort: read.effort,
  };
}

/** The reader read already matches the Effort evidence shape; keep a named mapper for explicit wire boundaries. */
export function toEffortEvidence(read: LiveDashboardRead | null | undefined): EffortEvidence | undefined {
  if (!read) return undefined;
  return {
    readAt: read.readAt,
    window: read.window,
    sources: read.sources,
    goals: read.goals,
    decisions: read.decisions,
    delivery: read.delivery,
    review: read.review,
    desk: read.desk,
    keeper: read.keeper,
    events: read.events,
    effort: read.effort,
  };
}

/**
 * Builds the delivery evidence consumed by PortfolioDelivery: delivery trend needs
 * both the selected and previous period within one observed window, while the
 * investment stays scoped to the selected period's exact effort window.
 */
export function toPortfolioDeliveryEvidence(
  current: LiveDashboardRead | null | undefined,
  previous: LiveDashboardRead | null | undefined,
): PortfolioDeliveryEvidence | undefined {
  const base = toPortfolioEvidence(current);
  if (!base) return undefined;
  const prior = toPortfolioEvidence(previous);
  if (!prior) return base;
  const currentItems = base.delivery?.items ?? [];
  const mergedItems = [...currentItems];
  const index = new Map(mergedItems.map((item, position) => [item.id || item.ref || "", position]));
  const preferProven = <T extends { state?: string }>(left: T | null | undefined, right: T | null | undefined) =>
    left?.state === "proven" ? left : right?.state === "proven" ? right : left ?? right ?? null;
  for (const item of prior.delivery?.items ?? []) {
    const id = item.id || item.ref || "";
    const at = index.get(id);
    if (at === undefined) {
      index.set(id, mergedItems.length);
      mergedItems.push(item);
      continue;
    }
    const existing = mergedItems[at]!;
    const merged = existing.merged?.state === "merged" && existing.merged.at
      ? existing.merged
      : item.merged?.state === "merged" && item.merged.at ? item.merged : existing.merged ?? item.merged ?? null;
    mergedItems[at] = {
      ...existing,
      openedAt: existing.openedAt ?? item.openedAt ?? null,
      merged,
      qualified: preferProven(existing.qualified, item.qualified) as typeof existing.qualified,
      released: preferProven(existing.released, item.released) as typeof existing.released,
      deployed: preferProven(existing.deployed, item.deployed) as typeof existing.deployed,
      issueKeys: existing.issueKeys?.length ? existing.issueKeys : item.issueKeys,
      goalId: existing.goalId ?? item.goalId ?? null,
      goalIds: [...new Set([...(existing.goalIds ?? []), ...(item.goalIds ?? [])])],
    };
  }
  const from = prior.window!.from;
  const to = base.window!.to;
  const hours = Math.max(1, Math.ceil((Date.parse(to) - Date.parse(from)) / 3_600_000));
  return {
    ...base,
    window: { from, to, hours },
    delivery: {
      items: mergedItems,
      truncated: base.delivery?.truncated === true || prior.delivery?.truncated === true,
      records: [...(base.delivery?.records ?? []), ...(prior.delivery?.records ?? [])],
    },
    effortWindow: base.window ? { from: base.window.from, to: base.window.to } : null,
  };
}

import { useCallback, useEffect, useRef, useState } from "react";
import { Text, View } from "react-native";
import { useRpc } from "@getpaseo/plugin/client";
import {
  readPlacementReconciliation,
  type PlacementReconciliationReport,
} from "../shared/placement-reconciliation";

type ReportCandidate = PlacementReconciliationReport["candidates"][number];
import { SheetFooter, OperationSheet } from "./operation-sheet";
import { Action, type Colors } from "./page-controls";

export const SESSION_CLEANUP_SHEET_TEST_ID = "session-cleanup-sheet";
export const SESSION_CLEANUP_OPEN_TEST_ID = "sessions-cleanup-open";
export const SESSION_CLEANUP_PAGE_SIZE = 25;

export const CLEANUP_ACTION_LABELS: Readonly<Record<ReportCandidate["action"], string>> = {
  "review-archive-unresolved-placement": "Review for manual archive — unresolved placement",
  "review-archive-linked": "Review for manual archive — linked work completed and closed",
  none: "No action",
};

export type CleanupReviewState =
  | { readonly status: "loading" }
  | { readonly status: "ready"; readonly report: PlacementReconciliationReport }
  | { readonly status: "error"; readonly error: string };

export type CleanupReview = {
  readonly state: CleanupReviewState;
  readonly check: () => void;
  /** Request another bounded page of ready or protected rows. */
  readonly page?: (kind: "eligible" | "protected", delta: number) => void;
};

/**
 * Read-only cleanup investigation. It calls one dry-run RPC that never archives, edits or
 * relabels a session and returns bounded pages with private comparison evidence reduced to
 * equality booleans/counts. Nothing on this sheet is an archive action: eligible rows are
 * recommendations for manual review with their reasons, evidence and uncertainty; protected
 * rows list why they stay protected.
 */
export function useCleanupReview(): CleanupReview {
  const rpc = useRpc(readPlacementReconciliation);
  const rpcRef = useRef(rpc);
  rpcRef.current = rpc;
  const sequence = useRef(0);
  const offsets = useRef({ eligible: 0, protected: 0 });
  const [state, setState] = useState<CleanupReviewState>({ status: "loading" });
  const load = useCallback((next: { eligible: number; protected: number }) => {
    const requested = ++sequence.current;
    setState({ status: "loading" });
    Promise.resolve()
      .then(() => rpcRef.current({
        eligibleOffset: next.eligible, eligibleLimit: SESSION_CLEANUP_PAGE_SIZE,
        protectedOffset: next.protected, protectedLimit: SESSION_CLEANUP_PAGE_SIZE,
      }))
      .then(
        (report) => { if (sequence.current === requested) setState({ status: "ready", report }); },
        (error: unknown) => {
          if (sequence.current === requested) {
            setState({ status: "error", error: error instanceof Error ? error.message : String(error) });
          }
        },
      );
  }, []);
  const check = useCallback(() => {
    offsets.current = { eligible: 0, protected: 0 };
    load(offsets.current);
  }, [load]);
  const page = useCallback((kind: "eligible" | "protected", delta: number) => {
    const next = { ...offsets.current, [kind]: Math.max(0, offsets.current[kind] + delta) };
    offsets.current = next;
    load(next);
  }, [load]);
  useEffect(() => {
    load(offsets.current);
    return () => { sequence.current += 1; };
    // The check reads the latest RPC through its ref and runs once when the sheet opens.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  return { state, check, page };
}

function evidenceLine(candidate: ReportCandidate): string {
  const latest = candidate.latestNativeActivity;
  return latest
    ? `Latest native activity evidence: ${latest.source} at ${new Date(latest.at).toISOString()}`
    : "Latest native activity evidence: unreadable or stale";
}

function historyLine(candidate: ReportCandidate): string {
  const history = candidate.history;
  if (!history || history.state !== "verified") return `Conversation history: unverified${history?.reason ? ` — ${history.reason}` : ""}`;
  const summary = history.evidence ?? history.reason;
  return `Conversation history: verified · ${history.signal ?? "unclear"} · ${history.itemCount} message${history.itemCount === 1 ? "" : "s"}${summary ? ` — ${summary}` : ""}`;
}

function CandidateRow({ candidate, colors, kind }: { candidate: ReportCandidate; colors: Colors; kind: "eligible" | "protected" }) {
  const muted = { color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 };
  return <View role="listitem" testID={`session-cleanup-${kind}-${candidate.sessionId}`}
    style={{ paddingVertical: 8, paddingHorizontal: 10, gap: 3, borderRadius: 7, borderWidth: 1, borderColor: colors.border, backgroundColor: colors.surface1 }}>
    <Text numberOfLines={2} style={{ color: colors.foreground, fontSize: 13, lineHeight: 18, fontWeight: "600" }}>{candidate.title}</Text>
    <Text style={muted}>{`Placement: ${candidate.placement}`}</Text>
    {kind === "eligible"
      ? <Text style={{ color: colors.foreground, fontSize: 12, lineHeight: 16, fontWeight: "600" }}>{CLEANUP_ACTION_LABELS[candidate.action]}</Text>
      : <Text style={{ color: colors.statusWarning, fontSize: 12, lineHeight: 16, fontWeight: "600" }}>{`Protected: ${candidate.blockers.join(" · ")}`}</Text>}
    <Text style={muted}>{evidenceLine(candidate)}</Text>
    <Text style={muted}>{historyLine(candidate)}</Text>
    {candidate.reasons.map((reason) => <Text key={reason} style={muted}>{reason}</Text>)}
    {kind === "eligible" ? <Text style={muted}>Manual review only. Nothing is archived, edited or relabelled here.</Text> : null}
    <Text selectable style={muted}>{`Session ID ${candidate.sessionId}`}</Text>
  </View>;
}

export function SessionCleanupSheet({ colors, onClose }: { colors: Colors; onClose: () => void }) {
  const review = useCleanupReview();
  return <CleanupSheetView colors={colors} onClose={onClose} review={review} />;
}

/** Pure view, separated so focused tests can render one report state without a live RPC hook. */
export function CleanupSheetView({ colors, onClose, review }: {
  colors: Colors;
  onClose: () => void;
  review: CleanupReview;
}) {
  const { state, check } = review;
  const loading = state.status === "loading";
  const ready = state.status === "ready" ? state.report : null;
  const eligible = ready?.candidates.filter((candidate) => candidate.eligible) ?? [];
  const protectedRows = ready?.candidates.filter((candidate) => !candidate.eligible) ?? [];
  // The server returns bounded pages; the view also caps a directly supplied report so a large
  // payload can never eagerly expand every card.
  const visibleEligible = eligible.slice(0, SESSION_CLEANUP_PAGE_SIZE);
  const visibleProtected = protectedRows.slice(0, SESSION_CLEANUP_PAGE_SIZE);
  const summary = ready?.summary;
  const eligibleTotal = summary?.eligible ?? eligible.length;
  const protectedTotal = summary?.protected ?? protectedRows.length;
  const eligibleOffset = summary?.eligibleOffset ?? 0;
  const protectedOffset = summary?.protectedOffset ?? 0;
  const incomplete = !!ready && (ready.blockedByInventory || !ready.inventoryComplete || !ready.comparison.unchanged);
  const footer = <SheetFooter colors={colors}
    secondary={{ label: "Close", onPress: onClose }}
    primary={{ testID: "session-cleanup-refresh", label: loading ? "Checking…" : "Check again", disabled: loading, onPress: check }}
    note={ready ? `Read-only dry run · ${ready.writeCount} changes · no archive action is offered here.` : "Read-only investigation · no archive action is offered here."} />;
  return <OperationSheet testID={SESSION_CLEANUP_SHEET_TEST_ID} title="Cleanup review"
    subtitle="Read-only investigation of unresolved and linked sessions. Nothing is archived, edited, relabelled or delegated."
    colors={colors} onClose={onClose} footer={footer}>
    {loading ? <Text testID="session-cleanup-loading" style={{ color: colors.foregroundMuted, fontSize: 13, lineHeight: 19 }}>Reading session inventory, schedule coverage and native state…</Text> : null}
    {state.status === "error" ? <View role="alert" style={{ gap: 4 }}>
      <Text testID="session-cleanup-error" style={{ color: colors.statusWarning, fontSize: 13, lineHeight: 19, fontWeight: "600" }}>Couldn’t read cleanup evidence. Nothing was changed.</Text>
      <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>Try again when the host is available.</Text>
      <Text selectable style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{state.error}</Text>
    </View> : null}
    {ready ? <>
      {incomplete ? <Text testID="session-cleanup-incomplete" accessibilityRole="alert" style={{ color: colors.statusWarning, fontSize: 12, lineHeight: 16 }}>
        Recommendations are withheld because the inventory, schedule coverage or state was incomplete or changed between the two reads. Nothing was changed; check again when the host is steady.
      </Text> : null}
      <Text testID="session-cleanup-summary" role="status" accessibilityLiveRegion="polite" style={{ color: colors.foreground, fontSize: 12, lineHeight: 16 }}>
        {`${eligibleTotal} ready for manual review · ${protectedTotal} protected · two independent reads ${ready.comparison.unchanged ? "matched" : "did not match"}`}
      </Text>
      {summary && summary.historyUnverified > 0 ? <Text testID="session-cleanup-history-unverified" style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>
        {`Conversation history is unverified for ${summary.historyUnverified} session${summary.historyUnverified === 1 ? "" : "s"}; unverified sessions stay protected from cleanup recommendations.`}
      </Text> : null}
      <View style={{ gap: 6 }}>
        <Text accessibilityRole="header" style={{ color: colors.foreground, fontSize: 14, lineHeight: 19, fontWeight: "600" }}>{`Ready for manual review (${eligibleTotal})`}</Text>
        {eligibleTotal === 0 ? <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>
          {ready.comparison.unchanged && ready.inventoryComplete && !ready.blockedByInventory
            ? "No session currently qualifies for manual archive review."
            : "No recommendations are shown while the evidence is incomplete or was changing."}
        </Text> : visibleEligible.length === 0 ? <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>No ready rows on this page.</Text> : <View role="list" style={{ gap: 6 }}>
          {visibleEligible.map((candidate) => <CandidateRow key={candidate.sessionId} candidate={candidate} colors={colors} kind="eligible" />)}
        </View>}
        {summary && eligibleTotal > SESSION_CLEANUP_PAGE_SIZE ? <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 4 }}>
          <Action colors={colors} small label="Previous ready page" disabled={loading || eligibleOffset === 0} onPress={() => review.page?.("eligible", -SESSION_CLEANUP_PAGE_SIZE)} />
          <Action colors={colors} small label="Next ready page" disabled={loading || !summary.eligibleHasMore} onPress={() => review.page?.("eligible", SESSION_CLEANUP_PAGE_SIZE)} />
          <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{`Showing ${eligibleOffset + 1}–${Math.min(eligibleOffset + SESSION_CLEANUP_PAGE_SIZE, eligibleTotal)} of ${eligibleTotal}`}</Text>
        </View> : null}
      </View>
      <View style={{ gap: 6 }}>
        <Text accessibilityRole="header" style={{ color: colors.foreground, fontSize: 14, lineHeight: 19, fontWeight: "600" }}>{`Protected (${protectedTotal})`}</Text>
        {protectedTotal === 0 ? <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>No protected sessions are listed.</Text> : visibleProtected.length === 0 ? <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>No protected rows on this page.</Text> : <View role="list" style={{ gap: 6 }}>
          {visibleProtected.map((candidate) => <CandidateRow key={candidate.sessionId} candidate={candidate} colors={colors} kind="protected" />)}
        </View>}
        {summary && protectedTotal > SESSION_CLEANUP_PAGE_SIZE ? <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 4 }}>
          <Action colors={colors} small label="Previous protected page" disabled={loading || protectedOffset === 0} onPress={() => review.page?.("protected", -SESSION_CLEANUP_PAGE_SIZE)} />
          <Action colors={colors} small label="Next protected page" disabled={loading || !summary.protectedHasMore} onPress={() => review.page?.("protected", SESSION_CLEANUP_PAGE_SIZE)} />
          <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{`Showing ${protectedOffset + 1}–${Math.min(protectedOffset + SESSION_CLEANUP_PAGE_SIZE, protectedTotal)} of ${protectedTotal}`}</Text>
        </View> : null}
      </View>
    </> : null}
  </OperationSheet>;
}

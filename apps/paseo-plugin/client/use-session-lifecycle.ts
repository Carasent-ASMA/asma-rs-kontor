import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useRpc } from "@getpaseo/plugin/client";
import { ARCHIVE_BATCH_LIMIT, archiveSummary, DEFAULT_RECOVERY_TARGET, RESUME_REMOVED, deriveSessionProjection, executeLifecycleItem, freshAvailability, nativeArchiveMembership, reconcileLifecycleItem, previewLifecycle, readLifecycleReview, unresolvedArchive, type ArchiveIntentObservation, type LifecycleReview, type LifecycleRow, type ProjectionConflict, type ProjectionSource, type ScopeClaim, type SessionProjection, type UnresolvedRef } from "../shared/session-lifecycle";
import type { DirectoryEntry, DirectoryState } from "./session-directory";
import type { ReadSourceSummary, SourceRead } from "../shared/read-sources";
import { readPromotionList, type PromotionListEntry } from "../shared/session-promotion";

/** One user-reviewed batch, one request at a time. Closing/cancel stops before the next row. */
export function useSessionLifecycle(hostId: string, onChanged: (rows: LifecycleReview["rows"]) => void) {
  const preview = useRpc(previewLifecycle), execute = useRpc(executeLifecycleItem), read = useRpc(readLifecycleReview);
  const check = useRpc(reconcileLifecycleItem);
  const [review, setReview] = useState<LifecycleReview | null>(null);
  const [action, setAction] = useState<LifecycleReview["action"]>("archive");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [running, setRunning] = useState(false);
  const [selected, setSelected] = useState<readonly string[]>([]);
  const [batch, setBatch] = useState<{ currentId: string | null; completed: number; total: number; announcement: string; summary: string | null } | null>(null);
  // Each host view of a mount is one generation with its own one-action lock, as in useArchiveRecovery: the cleanup
  // ends it on a host switch (even A→B→A) and on unmount, the next view starts idle, and nothing an earlier generation
  // started (result, failure or completion) sets state, reports, calls onChanged or frees the current view's lock.
  const active = useRef(false), cancel = useRef(false), generation = useRef(0);
  useEffect(() => {
    active.current = false; setBusy(false); setRunning(false); setReview(null); setSelected([]); setError(null); setBatch(null);
    return () => { cancel.current = true; generation.current++; };
  }, [hostId]);
  const done = (view: number) => { if (generation.current !== view) return; active.current = false; setBusy(false); setRunning(false); };
  const text = (failure: unknown) => failure instanceof Error ? failure.message : String(failure);
  const fail = (failure: unknown) => setError(text(failure));
  /** An RPC that outlived its answer may still have saved a review; read it back only when it is this request's own. */
  const recover = async (failure: unknown, ids: readonly string[], requestedAt: string, view: number): Promise<string | null> => {
    const message = text(failure);
    // A validation or handler failure stays an error; only a transport-shaped failure can leave a review behind.
    if (!/timed out|timeout|transport|connection|socket|RPC|network/i.test(message)) { fail(failure); return message; }
    try {
      const saved = await read({});
      if (generation.current !== view) return null;
      const requested = [...new Set(ids)].sort(), savedIds = saved ? [...new Set(saved.rows.map((row) => row.id))].sort() : [];
      const own = !!saved && saved.action === "archive" && Date.parse(saved.createdAt) >= Date.parse(requestedAt) - 5_000;
      if (own && savedIds.length === requested.length && savedIds.every((id, index) => id === requested[index])) {
        // Show this request's own review, but never preselect a recovered row: the operator chooses what to retry.
        setReview(saved); setSelected([]); setAction(saved.action);
        const notice = `${message} The request did not return, so the latest saved review was read back. Select the rows to retry; nothing was archived.`;
        setError(notice); return notice;
      }
    } catch { /* The original failure is still the answer when the saved review cannot be read. */ }
    if (generation.current !== view) return null;
    fail(failure); return message;
  };
  // Hermes evaluates plugin bundles with function-scoped let/const, so an updater made in the execute loop would
  // write a later row's ID with an earlier result. Rows reach the updater only as this call's arguments.
  const putRow = (reviewId: string, id: string, result: LifecycleRow) => setReview((current) => current?.id === reviewId ? { ...current, rows: current.rows.map((entry) => entry.id === id ? result : entry) } : current);
  const progress = (id: string, completed: number) => setBatch((current) => current && { ...current, currentId: id, completed });
  /** Resolves to the X's final row or failure text for one status line; null when ignored or for a review. */
  const prepare = async (action: "archive", scope: LifecycleReview["scope"], ids: string[], confirmArchive = false): Promise<LifecycleRow | string | null> => {
    if (active.current) return null;
    active.current = true; cancel.current = false; setBusy(true); setError(null); setAction(action); setBatch(null);
    const view = generation.current, requestedAt = new Date().toISOString();
    try {
      // Archive takes no route; the review schema still carries one for receipts written before Resume was removed.
      const result = await preview({ action, scope, agentIds: ids, target: DEFAULT_RECOVERY_TARGET });
      if (generation.current !== view) return null;
      // X is the operator's explicit, single-target Archive action. Child/identity/availability checks remain server-side.
      // The X's preview rows never reach the directory: it changes once, with the final row.
      const single = result.rows.length === 1 && !confirmArchive, only = result.rows[0];
      if (!single) onChanged(result.rows);
      setReview(result); setSelected(result.rows.map((row) => row.id));
      if (!single || !only) return null;
      if (!only.eligible || cancel.current) { onChanged(result.rows); return only; }
      setRunning(true);
      const row = await execute({ reviewId: result.id, agentId: only.id });
      if (generation.current !== view) return null;
      setReview({ ...result, rows: [row] }); onChanged([row]);
      return row;
    } catch (failure) { if (generation.current !== view) return null; return recover(failure, ids, requestedAt, view); }
    finally { done(view); }
  };
  /** One host review of `id` and its active descendants, child-first; it becomes the review `run` archives. Resolves to
   *  that review, failure text, or null when ignored. Nothing is archived here. */
  const branch = async (id: string): Promise<LifecycleReview | string | null> => {
    if (active.current) return null;
    active.current = true; cancel.current = false; setBusy(true); setError(null); setAction("archive"); setBatch(null);
    const view = generation.current;
    try {
      const result = await preview({ action: "archive", scope: "filtered", agentIds: [id], target: DEFAULT_RECOVERY_TARGET, descendants: true });
      if (generation.current !== view) return null;
      setReview(result); setSelected(result.rows.map((row) => row.id));
      return result;
    } catch (failure) { if (generation.current !== view) return null; fail(failure); return text(failure); }
    finally { done(view); }
  };
  /**
   * Reads one archive's own review (its exact owner ref), or the latest without a ref. Resolves to the review read,
   * failure text, or null when ignored, from an earlier generation, or none is recorded. An owner read that fails or
   * returns anything but that review with that session keeps no earlier, unrelated review.
   */
  const restore = async (ref?: UnresolvedRef): Promise<LifecycleReview | string | null> => {
    if (active.current) return null;
    active.current = true; setError(null); setBusy(true); const view = generation.current;
    try {
      const result = await read(ref ? { reviewId: ref.reviewId } : {});
      if (generation.current !== view) return null;
      if (ref && !(result?.id === ref.reviewId && result.rows.some((row) => row.id === ref.agentId))) throw new Error("The host did not return this archive's own review.");
      if (result) onChanged(result.rows); setReview(result); setSelected([]); setAction(result?.action ?? "archive");
      return result;
    } catch (failure) {
      if (generation.current !== view) return null;
      if (ref) { setReview(null); setSelected([]); }
      fail(failure); return text(failure);
    } finally { done(view); }
  };
  const run = async () => {
    if (!review || active.current) return null;
    // A Resume review read back from an earlier receipt is history only; nothing here sends to a session.
    if (review.action !== "archive") { fail(RESUME_REMOVED); return null; }
    if (review.scope !== "filtered" || review.rows.length > ARCHIVE_BATCH_LIMIT) { fail("Archive batch exceeds its explicit filtered scope or 50-session cap."); return null; }
    active.current = true; cancel.current = false; setRunning(true); setError(null);
    const batch = review, view = generation.current;
    const rows = batch.rows.map((row) => ({ ...row })), ids = batch.rows.filter((row) => selected.includes(row.id)).map((row) => row.id);
    let completed = 0, inFlight: string | null = null;
    setBatch({ currentId: null, completed, total: ids.length, announcement: `Archiving ${ids.length} selected sessions.`, summary: null });
    try {
      for (const id of ids) {
        if (cancel.current) break;
        const row = batch.rows.find((entry) => entry.id === id);
        if (!row || row.outcome !== "pending") continue;
        inFlight = id;
        progress(id, completed);
        // A transport failure has an unknown outcome: stop, then read the durable receipt.
        const result = await execute({ reviewId: batch.id, agentId: id });
        if (generation.current !== view) break;
        putRow(batch.id, id, result);
        rows[rows.findIndex((entry) => entry.id === id)] = result; completed++; inFlight = null;
        onChanged([result]);
      }
    } catch (failure) {
      if (generation.current === view) {
        fail(failure);
        if (inFlight) {
          const row = rows.find((entry) => entry.id === inFlight)!;
          const uncertain: LifecycleRow = { ...row, outcome: "uncertain", message: "The request did not report a result. Read its durable receipt and check the native outcome; do not resend." };
          putRow(batch.id, row.id, uncertain); rows[rows.indexOf(row)] = uncertain; onChanged([uncertain]);
        }
      }
    } finally { done(view); }
    if (generation.current !== view) return null;
    const summary = `${cancel.current ? "Stopped before the next session. " : ""}${archiveSummary(rows.filter((row) => ids.includes(row.id)))}`;
    setBatch({ currentId: null, completed, total: ids.length, announcement: summary, summary });
    return summary;
  };
  const stop = useCallback(() => {
    cancel.current = true;
    if (active.current) setBatch((current) => current && !current.summary ? { ...current, announcement: "Stopping after the current session. No next session will be started." } : current);
  }, []);
  const reconcile = async (id: string) => {
    if (!review || active.current) return;
    const row = review.rows.find((entry) => entry.id === id); if (!row) return;
    active.current = true; setBusy(true); setError(null); const view = generation.current, batch = review;
    try {
      const result = await check({ reviewId: row.reconcileReviewId ?? batch.id, agentId: id });
      if (generation.current !== view) return;
      putRow(batch.id, id, result);
      onChanged([result]);
      if (batch.action === "archive") {
        const summary = archiveSummary(batch.rows.map((row) => row.id === id ? result : row));
        setBatch((current) => current && { ...current, summary, announcement: summary });
      }
    } catch (failure) { if (generation.current === view) fail(failure); }
    finally { done(view); }
  };
  return { review, action, error, busy, running, batch, selected, setSelected, prepare, branch, restore, run, stop, reconcile,
    clear: () => { if (active.current) return; cancel.current = true; setReview(null); setSelected([]); setBatch(null); setAction("archive"); } };
}

type ProjectionReceipts = {
  readonly hostId: string;
  readonly state: "idle" | "reading" | "ready" | "partial" | "unknown";
  readonly reviews: Readonly<Record<string, LifecycleReview>>;
  readonly unknownIntent: ReadonlySet<string>;
  readonly error: string | null;
  readonly readAt: string | null;
};

const emptyReceipts = (hostId: string): ProjectionReceipts => ({ hostId, state: "idle", reviews: {}, unknownIntent: new Set(), error: null, readAt: null });
const failureText = (failure: unknown) => failure instanceof Error ? failure.message : String(failure);

export type SessionRetirementRead = ReturnType<typeof useSessionRetirementProjection>;

function emptyPromotions(hostId: string): { readonly hostId: string; readonly rows: Readonly<Record<string, PromotionListEntry>>; readonly state: "idle" | "reading" | "ready" | "unknown"; readonly error: string | null } {
  return { hostId, rows: {}, state: "idle", error: null };
}

export type SessionProjectionHookInput = {
  readonly entries: readonly DirectoryEntry[];
  readonly directory: Pick<DirectoryState, "status" | "live" | "lastUpdatedAt" | "inventoryComplete" | "includeArchived">;
  readonly sources?: readonly ReadSourceSummary[];
  readonly reads?: Readonly<Record<string, SourceRead>>;
  /** Exact plan associations by native session ID; an association is a claim, never a scope grant. */
  readonly associations?: Readonly<Record<string, readonly string[]>>;
  readonly enabled?: boolean;
};

function workstreamDetail(workstream: PromotionListEntry["workstream"]): string {
  if (!workstream) return "";
  const mapped = workstream.workstream ? `: ${workstream.workstream}${workstream.name ? ` (${workstream.name})` : ""}` : workstream.message ? `: ${workstream.message}` : "";
  return ` · Workstream ${workstream.status}${mapped}`;
}

/**
 * Read-only retention projection over the existing native directory, configured source reads and the existing
 * archive receipt read. It never mounts the action hook and never calls preview, execute, reconcile, resume,
 * archive, send, create or a provider timeline read. Receipt reads are deduplicated by exact review ID; one
 * failed read keeps every successful receipt and marks only its affected sessions' coverage unknown.
 */
export function useSessionRetirementProjection(hostId: string, input: SessionProjectionHookInput): {
  readonly projections: ReadonlyMap<string, SessionProjection>;
  readonly receipts: { readonly state: ProjectionReceipts["state"]; readonly complete: boolean; readonly error: string | null; readonly readAt: string | null };
  readonly promotionRead: { readonly state: "idle" | "reading" | "ready" | "unknown"; readonly error: string | null };
  readonly reload: () => void;
} {
  const read = useRpc(readLifecycleReview), readPromotions = useRpc(readPromotionList);
  const [promotions, setPromotions] = useState(() => emptyPromotions(hostId));
  const [receipts, setReceipts] = useState<ProjectionReceipts>(() => emptyReceipts(hostId));
  const receiptsRef = useRef(receipts);
  receiptsRef.current = receipts;
  const live = useRef(false), owner = useRef(hostId), token = useRef(0);
  owner.current = hostId;
  const load = useCallback(async () => {
    const host = hostId, current = ++token.current;
    const stale = () => !live.current || owner.current !== host || token.current !== current;
    if (stale()) return;
    setReceipts((value) => value.hostId === host ? { ...value, state: "reading", error: null } : value);
    setPromotions((value) => value.hostId === host ? { ...value, state: "reading", error: null } : value);
    let promotionRows: PromotionListEntry[] | null = null, promotionError: string | null = null;
    try { promotionRows = await readPromotions({}); } catch (failure) { promotionError = failureText(failure); }
    if (!stale()) {
      const rows: Record<string, PromotionListEntry> = {};
      const rank = (state: PromotionListEntry["record"]["state"]) => state === "promoted" ? 3 : state === "promoting" || state === "unknown" ? 2 : 1;
      const put = (id: string, entry: PromotionListEntry) => {
        const current = rows[id];
        if (!current || rank(entry.record.state) > rank(current.record.state)) rows[id] = entry;
      };
      for (const entry of promotionRows ?? []) {
        const record = entry.record;
        if (record.state === "handoff" && record.canonicalAgentId) put(record.canonicalAgentId, entry);
        else if (record.state === "promoted" || record.state === "promoting" || record.state === "unknown") put(record.agentId, entry);
      }
      setPromotions((value) => promotionRows === null && value.hostId === host
        ? { ...value, state: "unknown", error: promotionError }
        : { hostId: host, rows: rows, state: promotionRows ? "ready" : "unknown", error: promotionError });
    }
    try {
      const latest = await read({});
      if (stale()) return;
      if (latest && !Array.isArray(latest.unresolved)) {
        setReceipts((value) => value.hostId === host ? { ...value, state: "unknown", error: "The host did not report its current archive fences.", readAt: new Date().toISOString() } : value);
        return;
      }
      const refs = latest?.unresolved ?? [];
      const prior = receiptsRef.current.hostId === host ? receiptsRef.current : emptyReceipts(host);
      const reviews: Record<string, LifecycleReview> = { ...prior.reviews };
      const unknown = new Set<string>();
      const pending = new Map<string, Promise<LifecycleReview | null>>();
      let partial = false;
      for (const ref of refs) {
        if (stale()) return;
        let promise = pending.get(ref.reviewId);
        if (!promise) {
          promise = read({ reviewId: ref.reviewId });
          pending.set(ref.reviewId, promise);
        }
        try {
          const review = await promise;
          if (stale()) return;
          if (review?.id === ref.reviewId && review.action === "archive") {
            reviews[review.id] = review;
            const row = review.rows.find((entry) => entry.id === ref.agentId);
            if (!row || !unresolvedArchive(row)) {
              partial = true;
              unknown.add(ref.agentId);
            }
          } else {
            partial = true;
            unknown.add(ref.agentId);
          }
        } catch {
          if (stale()) return;
          partial = true;
          unknown.add(ref.agentId);
        }
      }
      const listed = new Set(refs.map((ref) => ref.reviewId));
      for (const reviewId of Object.keys(reviews)) if (!listed.has(reviewId)) delete reviews[reviewId];
      setReceipts((value) => value.hostId === host ? { hostId: host, state: partial ? "partial" : "ready", reviews, unknownIntent: unknown, error: null, readAt: new Date().toISOString() } : value);
    } catch (failure) {
      if (!stale()) setReceipts((value) => value.hostId === host ? { ...value, state: "unknown", error: failureText(failure) } : value);
    }
  }, [hostId, read, readPromotions]);
  useEffect(() => {
    live.current = true;
    owner.current = hostId;
    token.current += 1;
    setReceipts((value) => value.hostId === hostId ? value : emptyReceipts(hostId));
    setPromotions((value) => value.hostId === hostId ? value : emptyPromotions(hostId));
    if (input.enabled === false) return;
    void load();
    return () => { live.current = false; token.current += 1; };
  }, [hostId, input.enabled]);
  const projections = useMemo(() => {
    const hosted = receipts.hostId === hostId;
    const unknownAll = !hosted || receipts.state === "idle" || receipts.state === "reading" || receipts.state === "unknown";
    const inventoryObservedAt = input.directory.lastUpdatedAt === null ? null : new Date(input.directory.lastUpdatedAt).toISOString();
    const inventory: "complete" | "partial" | "unknown" = !input.directory.includeArchived ? "unknown" : input.directory.status === "ready" && input.directory.inventoryComplete === true ? "complete" : "partial";
    const coverage = { archiveInventory: inventory, observedAt: inventoryObservedAt,
      detail: `${input.directory.status}${input.directory.live ? ", live" : ", no live updates"}${input.directory.includeArchived ? ", archive scope requested" : ", archive scope not requested"}` };
    const summaryOf = (sourceId: string): ReadSourceSummary | null => input.sources?.find((source) => source.id === sourceId) ?? input.reads?.[sourceId]?.source ?? null;
    const sourceOf = (summary: ReadSourceSummary): ProjectionSource => {
      const readResult = input.reads?.[summary.id];
      return { id: `source:${summary.id}`, kind: summary.kind === "plan" ? "plan" : summary.kind === "jira" ? "jira" : "source",
        detail: `${summary.title} · ${readResult?.status ?? "not read"}`, observedAt: readResult?.readAt ?? null,
        revision: readResult?.revision ?? summary.expectedSha256 ?? null, fresh: readResult?.status === "ready" ? "current" : "unknown" };
    };
    const intentOf = (id: string): ArchiveIntentObservation => {
      if (hosted) for (const review of Object.values(receipts.reviews)) {
        const row = review.rows.find((entry) => entry.id === id);
        if (row && unresolvedArchive(row)) return { state: "unsettled", reviewId: review.id, sessionId: id, observedAt: review.createdAt, detail: `${row.outcome}: ${row.message ?? row.reason}` };
      }
      return unknownAll || hosted && receipts.unknownIntent.has(id)
        ? { state: "unknown", reviewId: null, sessionId: id, observedAt: null, detail: receipts.error ?? "Archive receipt coverage is unknown." }
        : { state: "none", reviewId: null, sessionId: id, observedAt: null, detail: "No unresolved archive receipt is recorded." };
    };
    const promotionOf = (entry: DirectoryEntry) => {
      if (promotions.hostId !== hostId) return null;
      const entryRecord = promotions.rows[entry.id];
      if (!entryRecord) return null;
      const record = entryRecord.record;
      const validation = entryRecord.validation;
      if (record.state !== "promoted" && record.state !== "handoff") {
        return { agentId: entry.id, epic: record.epic, native: { workspaceId: entry.workspaceId ?? "", workspace: entry.workspaceName ?? "",
            title: entry.title, observedAt: entry.updatedAt, revision: entry.updatedAt }, logical: record.logical,
          source: { id: `promotion:${record.requestId}`, kind: "promotion" as const,
            detail: `${record.state} promotion record: ${validation.message}${workstreamDetail(entryRecord.workstream)}`, observedAt: record.updatedAt, revision: record.logical.bindingRevision,
            fresh: "unknown" as const } };
      }
      const localProblem = (() => {
        if (entry.archivedAt !== null) return "The native owner is archived.";
        if (validation.revision !== null && entry.updatedAt !== validation.revision) return "The native owner changed after validation.";
        if (entry.labels.role !== "LSA" || entry.labels.ticket) return "The native owner is no longer an epic LSA.";
        if (record.state === "promoted") {
          if (entry.workspaceId !== record.native.workspaceId) return "The promoted session moved native workspace.";
          if ((entry.labels.persona ?? "") !== record.persona.effective) return "The promoted session persona changed.";
        } else if (record.state === "handoff" && entry.labels.epic !== record.epic) return "The handoff receiver lost its epic label.";
        return null;
      })();
      const fresh = promotions.state !== "ready" ? "unknown" as const
        : validation.state === "current" && !localProblem ? "current" as const : localProblem || validation.state === "stale" ? "stale" as const : "unknown" as const;
      const coverage = promotions.state === "ready" ? "" : ` Promotion read coverage is ${promotions.state}${promotions.error ? `: ${promotions.error}` : ""}.`;
      return { agentId: entry.id, epic: record.epic, native: { workspaceId: entry.workspaceId ?? "", workspace: entry.workspaceName ?? "",
          title: entry.title, observedAt: entry.updatedAt, revision: entry.updatedAt }, logical: record.logical,
        source: { id: `promotion:${record.requestId}`, kind: "promotion" as const,
        detail: `${record.state} promotion record: ${localProblem ?? validation.message}${workstreamDetail(entryRecord.workstream)}${coverage}`, observedAt: record.updatedAt, revision: record.logical.bindingRevision,
        fresh } };
    };
    const projections = new Map<string, SessionProjection>();
    for (const entry of input.entries) {
      const observedAt = inventoryObservedAt ?? entry.updatedAt, archive = nativeArchiveMembership(entry), availability = freshAvailability(entry);
      const nativeSource: ProjectionSource = { id: `native:${entry.id}`, kind: "native", detail: `native ${entry.status}; ${archive.archived ? "archived" : "not archived"}`, observedAt, revision: entry.updatedAt, fresh: "current" };
      const workClaims: ScopeClaim[] = [], roleClaims: ScopeClaim[] = [], evidenceConflicts: ProjectionConflict[] = [];
      const claim = (kind: ScopeClaim["kind"], value: string, binding: ScopeClaim["binding"], source: ProjectionSource): ScopeClaim => ({ kind, value, binding, source });
      if (entry.projectKey) workClaims.push(claim("project", entry.projectKey, "placement", { id: `placement:project:${entry.id}`, kind: "project", detail: `native project ${entry.projectKey}`, observedAt, revision: entry.updatedAt, fresh: "current" }));
      if (entry.workspaceId) workClaims.push(claim("workspace", entry.workspaceId, "placement", { id: `placement:workspace:${entry.id}`, kind: "workspace", detail: `native workspace ${entry.workspaceId}`, observedAt, revision: entry.updatedAt, fresh: "current" }));
      const label = (key: string, kind: ScopeClaim["kind"], target: ScopeClaim[]) => {
        const value = entry.labels[key];
        if (typeof value !== "string" || !value.trim()) return;
        target.push(claim(kind, value.trim(), "claimed", { id: `label:${key}:${entry.id}`, kind: "label", detail: `native label ${key}`, observedAt, revision: entry.updatedAt, fresh: "current" }));
      };
      for (const key of ["epic", "jira.epic", "origin.epic"]) label(key, "epic", workClaims);
      for (const key of ["ticket", "jira.issue"]) label(key, "ticket", workClaims);
      label("desk", "desk", workClaims);
      label("workstream", "workstream", workClaims);
      for (const key of ["role", "kontor.role"]) label(key, "role", roleClaims);
      const [titleRole = "", ...titleRest] = entry.title.split("•").map((part) => part.trim());
      if (titleRest.length > 0 && titleRole.length > 0) roleClaims.push(claim("role", titleRole, "claimed", { id: `title:${entry.id}`, kind: "title", detail: "native title prefix", observedAt, revision: entry.updatedAt, fresh: "current" }));
      const capturedEpic = entry.jira?.epics.get(entry.id), capturedAt = entry.jira?.observed[0] ?? null;
      if (capturedEpic === null) evidenceConflicts.push({ kind: "stale-or-mismatched-evidence", detail: "Historical Jira captures disagree about this session's epic; neither is a binding.", sources: [{ id: `jira:capture:${entry.id}`, kind: "jira", detail: "captured epics disagree", observedAt: capturedAt, revision: null, fresh: "unknown" }] });
      else if (capturedEpic) workClaims.push(claim("epic", capturedEpic, "claimed", { id: `jira:capture:${entry.id}`, kind: "jira", detail: "historical Jira capture", observedAt: capturedAt, revision: null, fresh: capturedAt ? "current" : "unknown" }));
      for (const sourceId of input.associations?.[entry.id] ?? []) {
        const summary = summaryOf(sourceId);
        if (summary?.epic) workClaims.push(claim("epic", summary.epic, "claimed", sourceOf(summary)));
      }
      if (entry.availability && (entry.availability.agentId !== entry.id || entry.availability.revision !== entry.updatedAt)) {
        evidenceConflicts.push({ kind: "stale-or-mismatched-evidence", detail: "An exact-ID read belongs to another native identity or revision.", sources: [{ id: `availability:${entry.id}`, kind: "native", detail: entry.availability.reason, observedAt: entry.availability.checkedAt, revision: entry.availability.revision, fresh: "stale" }] });
      }
      projections.set(entry.id, deriveSessionProjection({
        hostId, workClaims, roleClaims, evidenceConflicts, coverage, receiptObservedAt: hosted ? receipts.readAt : null, intent: intentOf(entry.id), promotion: promotionOf(entry),
        session: { id: entry.id, status: entry.status, archived: archive.archived, archivedAt: entry.archivedAt ?? availability?.archivedAt ?? null,
          activeTurn: entry.activeTurn === true || entry.activeTurnStartedAt !== null && entry.activeTurnStartedAt !== undefined,
          pendingInteraction: entry.pendingPermissionCount > 0 || entry.attentionReason === "permission", title: entry.title,
          workspaceId: entry.workspaceId, projectKey: entry.projectKey, provider: entry.provider, model: entry.model, updatedAt: entry.updatedAt,
          observedAt },
        evidence: [nativeSource, ...(entry.jira ? [{ id: `jira:${entry.id}`, kind: "jira" as const, detail: "historical Jira capture", observedAt: entry.jira.observed[0] ?? null, revision: null, fresh: "unknown" as const }] : [])],
      }));
    }
    return projections;
  }, [hostId, input.entries, input.directory, input.sources, input.reads, input.associations, receipts, promotions]);
  const current = receipts.hostId === hostId ? receipts : emptyReceipts(hostId);
  return { projections, receipts: { state: current.state, complete: current.state === "ready", error: current.error, readAt: current.readAt },
    promotionRead: { state: promotions.hostId === hostId ? promotions.state : "idle", error: promotions.hostId === hostId ? promotions.error : null }, reload: () => { void load(); } };
}

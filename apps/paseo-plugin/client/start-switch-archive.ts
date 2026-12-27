import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { unresolvedArchive, type LifecycleReview, type LifecycleRow, type SessionAvailability } from "../shared/session-lifecycle";
import { notifyArchive } from "./archive-feedback";
import type { DirectoryEntry, DirectoryState } from "./session-directory";
import { bindAvailability, withLocalDispositions } from "./use-session-availability";
import type { SessionFolder } from "./use-session-folder";
import { useSessionLifecycle } from "./use-session-lifecycle";

/** Bind only the requested snapshot: a newer native row wins over this archive reply. */
export function archiveDispositions(entries: readonly DirectoryEntry[], rows: readonly LifecycleRow[], request: Pick<DirectoryEntry, "id" | "updatedAt">): Record<string, SessionAvailability> {
  const values: Record<string, SessionAvailability> = {};
  for (const row of rows) {
    const entry = entries.find((candidate) => candidate.id === row.id);
    if (entry && entry.id === request.id && entry.updatedAt === request.updatedAt && row.availability && (row.availability.state === "readable" && row.availability.archivedAt || row.outcome === "absent" && row.availability.state === "missing" && row.availability.localRemoval)) {
      values[row.id] = bindAvailability(entry, row.availability);
    }
  }
  return values;
}

/** Each branch result binds to the revision its session had when the branch was confirmed; a newer native row wins. */
export function branchDispositions(entries: readonly DirectoryEntry[], rows: readonly LifecycleRow[], revisions: Readonly<Record<string, string>>): Record<string, SessionAvailability> {
  return Object.assign({}, ...rows.filter((row) => row.id in revisions).map((row) => archiveDispositions(entries, [row], { id: row.id, updatedAt: revisions[row.id]! })));
}

/** One existing archive controller for the body. Mounting this adapter issues no reads or effects. */
export function useStartSwitchArchive(hostId: string, directory: DirectoryState, online: boolean, folder?: SessionFolder) {
  const entries = useRef(directory.entries); entries.current = directory.entries;
  const [settled, setSettled] = useState<{ hostId: string; values: Record<string, SessionAvailability> }>({ hostId, values: {} });
  const [held, setHeld] = useState<{ hostId: string; revisions: Record<string, string> }>({ hostId, revisions: {} });
  const [notice, setNotice] = useState<{ hostId: string; message: string; error: boolean; review: boolean } | null>(null);
  type Ticket = { hostId: string; id: string; updatedAt: string; folderId?: string };
  const [pending, setPending] = useState<Ticket | null>(null);
  /** The parent whose fresh host preview found active children: archiving it waits for the operator's choice. */
  const [family, setFamily] = useState<{ ticket: Ticket; entry: DirectoryEntry } | null>(null);
  // Losing the original parent revokes the children choice, even before the initial preview returns.
  // A single archive already sent keeps its own active ticket and outcome reconciliation.
  const parent = useRef<Ticket | null>(null);
  const belongs = (ticket: Ticket) => ticket.hostId === hostId && ticket.folderId === folder?.project?.id &&
    (!folder || directory.entries.some(entry => entry.id === ticket.id && folder.includes(entry)));
  const closeFamily = () => { parent.current = null; setFamily(null); };
  useLayoutEffect(() => { if (parent.current && !belongs(parent.current)) closeFamily(); }, [hostId, directory.entries, folder]);
  useLayoutEffect(() => () => { parent.current = null; }, []);
  /** The confirmed branch's sessions at the revisions this view showed, so its results apply without a live update. */
  const branch = useRef<{ hostId: string; revisions: Record<string, string> } | null>(null);
  const active = useRef<typeof pending>(null);
  useEffect(() => () => { active.current = null; }, [hostId]);
  const bind = (values: Record<string, SessionAvailability>) => setSettled((current) => ({ hostId, values: { ...(current.hostId === hostId ? current.values : {}), ...values } }));
  const lifecycle = useSessionLifecycle(hostId, (rows) => {
    if (branch.current?.hostId === hostId) bind(branchDispositions(entries.current, rows, branch.current.revisions));
    const request = active.current;
    if (!request || request.hostId !== hostId) return;
    bind(archiveDispositions(entries.current, rows, request));
  });
  const onArchive = async (entry: DirectoryEntry) => {
    if (!online || active.current || lifecycle.busy || lifecycle.running || entry.archivedAt !== null || held.hostId === hostId && held.revisions[entry.id] === entry.updatedAt) return;
    // A row from before a project change must not archive a session this project no longer shows.
    if (folder && !folder.includes(entry)) return;
    const ticket = { hostId, id: entry.id, updatedAt: entry.updatedAt, folderId: folder?.project?.id };
    active.current = ticket; parent.current = ticket; setPending(ticket); setNotice(null);
    const result = await lifecycle.prepare("archive", "filtered", [entry.id]);
    if (active.current !== ticket) return;
    active.current = null; setPending(null);
    const mayReview = parent.current === ticket;
    parent.current = null;
    if (!entries.current.some((current) => current.id === ticket.id && current.updatedAt === ticket.updatedAt)) {
      setNotice({ hostId, message: "The session changed while archiving. Showing its current native state.", error: false, review: true });
      return;
    }
    // The host's exact preview found active children, so nothing was sent: the operator chooses what happens to them.
    if (result !== null && typeof result !== "string" && result.outcome === "pending" && result.children.length) {
      if (mayReview) { parent.current = ticket; setFamily({ ticket, entry }); }
      return;
    }
    const review = typeof result === "string" || result !== null && unresolvedArchive(result);
    if (review) setHeld((current) => ({ hostId, revisions: { ...(current.hostId === hostId ? current.revisions : {}), [entry.id]: entry.updatedAt } }));
    // Reuse the existing structured outcome wording; a missing reply never becomes success.
    notifyArchive({
      show: (message) => setNotice({ hostId, message, error: false, review: false }),
      error: (message) => setNotice({ hostId, message, error: true, review }),
    }, result);
  };
  return {
    directory: settled.hostId === hostId && Object.keys(settled.values).length ? { ...directory, entries: withLocalDispositions(directory.entries, settled.values) } : directory,
    pendingId: pending?.hostId === hostId && active.current === pending ? pending.id : null,
    disabled: !online || lifecycle.busy || lifecycle.running || active.current !== null,
    held: (entry: DirectoryEntry) => held.hostId === hostId && held.revisions[entry.id] === entry.updatedAt,
    notice: notice?.hostId === hostId ? notice : null,
    onArchive,
    family: family && belongs(family.ticket) ? family.entry : null,
    closeFamily,
    /** Archive children too confirmed `review`: its results now bind to the rows this view shows. */
    confirmFamily: (review: LifecycleReview) => {
      if (!family || parent.current !== family.ticket) return false;
      branch.current = { hostId, revisions: Object.fromEntries(review.rows.flatMap((row) => entries.current.filter((entry) => entry.id === row.id).map((entry) => [row.id, entry.updatedAt]))) };
      closeFamily(); return true;
    },
    /** The same controller for a reviewed batch of selected sessions. */
    lifecycle,
  };
}

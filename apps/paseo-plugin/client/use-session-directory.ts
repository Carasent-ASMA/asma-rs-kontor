import type { PluginHostSummary } from "@getpaseo/plugin/client";
import { getPaseoClient } from "@getpaseo/plugin/client";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  emptyDirectoryState,
  isArchivedSession,
  SessionDirectory,
  type DirectoryState,
} from "./session-directory";
import { sessionPageClient } from "./session-pages";

export type HostStatus = PluginHostSummary["status"];

function offlineReason(status: HostStatus): string {
  if (status === "offline" || status === "error") {
    return "The Paseo host is disconnected. Showing the last inventory.";
  }
  return "The Paseo host is reconnecting. Showing the last inventory.";
}

type DirectoryListener = (state: DirectoryState) => void;

type ConnectionAttempt = {
  readonly token: number;
  readonly promise: Promise<void>;
  settled: boolean;
};

type RetainedDirectory = {
  readonly hostId: string;
  readonly directory: SessionDirectory;
  readonly listeners: Set<DirectoryListener>;
  /** One token per mount that asks for archived sessions: the shared read holds them while any mount asks. */
  readonly archiveAsks: Set<object>;
  state: DirectoryState;
  /** The host status last applied to the directory; null before its first start. */
  appliedStatus: HostStatus | null;
  /** The reconnect in flight for this host; a second online caller joins it. */
  connection: ConnectionAttempt | null;
  connectionToken: number;
};

type DirectoryBinding = {
  readonly listener: DirectoryListener;
  record: RetainedDirectory | null;
};

/**
 * One live directory per host, kept across screen remounts. Opening a session
 * unmounts the Kontor screen, but the host evaluates this bundle once per host
 * connection, so a return reuses the live rows instead of walking every page.
 * The plugin cleanup disposes them; a host disconnect discards the bundle.
 */
const retained = new Map<string, RetainedDirectory>();

/**
 * `PluginClientContext` carries no host id, and `useHosts()` only lists hosts
 * without saying which installation is rendering. Two sources name the
 * installation's own host: its server's answer when the plugin starts, and
 * `props.host.id` of a host-bearing contribution (the sidebar item or a
 * HostScreen), which Paseo may never draw. The first of them claims this
 * runtime's host. Controls contributed before that wait for the claim; they
 * never guess a host id or attach to a later host.
 */
let ownerHostId: string | null = null;
const pendingBindings = new Set<DirectoryBinding>();
const reportedListenerFailures = new Set<DirectoryListener>();

function notifyListener(
  record: RetainedDirectory,
  listener: DirectoryListener,
  state: DirectoryState,
): void {
  try {
    listener(state);
  } catch (error) {
    if (reportedListenerFailures.has(listener)) {
      return;
    }
    reportedListenerFailures.add(listener);
    console.error(
      `Kontor host directory listener failed for ${record.hostId}`,
      error,
    );
  }
}

function invalidateConnection(record: RetainedDirectory): void {
  record.connectionToken += 1;
  record.connection = null;
}

function startConnection(record: RetainedDirectory): void {
  record.connectionToken += 1;
  const token = record.connectionToken;
  const promise = record.directory
    .reconnect()
    .catch(() => undefined)
    .finally(() => {
      const connection = record.connection;
      if (connection?.token !== token) {
        return;
      }
      connection.settled = true;
      if (!record.directory.hasPendingConnection()) {
        record.connection = null;
      }
    });
  record.connection = { token, promise, settled: false };
}

function claimOwnerFor(record: RetainedDirectory): void {
  if (ownerHostId !== null) {
    return;
  }
  ownerHostId = record.hostId;
  try {
    for (const binding of [...pendingBindings]) {
      binding.record = record;
      record.listeners.add(binding.listener);
      notifyListener(record, binding.listener, record.state);
    }
  } finally {
    pendingBindings.clear();
  }
}

function retain(hostId: string, includeArchived: boolean, claimOwner = true): RetainedDirectory {
  const existing = retained.get(hostId);
  if (existing) {
    // A read-only mount may have created the record first. A later host-bearing mount still claims it.
    if (claimOwner) claimOwnerFor(existing);
    return existing;
  }
  const listeners = new Set<(state: DirectoryState) => void>();
  const record: RetainedDirectory = {
    hostId,
    listeners,
    archiveAsks: new Set(),
    state: emptyDirectoryState(includeArchived),
    appliedStatus: null,
    connection: null,
    connectionToken: 0,
    directory: new SessionDirectory({
      client: () => sessionPageClient(hostId, getPaseoClient(hostId)),
      includeArchived,
      onChange: (next) => {
        record.state = next;
        if (
          record.connection?.settled &&
          !record.directory.hasPendingConnection()
        ) {
          record.connection = null;
        }
        for (const listener of [...listeners]) {
          notifyListener(record, listener, next);
        }
      },
    }),
  };
  retained.set(hostId, record);
  if (claimOwner) claimOwnerFor(record);
  return record;
}

/** Applies the asks of every mount. A host that is away keeps its last rows, so its scope waits for the reconnect. */
function applyArchiveScope(record: RetainedDirectory): void {
  if (record.appliedStatus !== "online") return;
  void record.directory.setIncludeArchived(record.archiveAsks.size > 0);
}

function applyHostStatus(
  record: RetainedDirectory,
  hostStatus: HostStatus,
): void {
  if (hostStatus === "online") {
    // The sidebar and the first HostScreen can both observe the same
    // offline-to-online transition. A second caller joins the reconnect that
    // is already in flight, even while the retained rows still read stale.
    if (record.connection !== null) {
      if (!record.connection.settled || record.directory.hasPendingConnection()) {
        return;
      }
      record.connection = null;
    }
    // A remount over a live or still-loading directory reuses it; a new,
    // offline or degraded one reconnects and walks every page.
    if (
      record.appliedStatus === "online" &&
      (record.state.live || record.state.status === "loading")
    ) {
      return;
    }
    record.appliedStatus = hostStatus;
    // Leaving the archive out is local, so it goes before the read; adding it goes after, when the host counts as online.
    if (record.archiveAsks.size === 0) applyArchiveScope(record);
    startConnection(record);
    applyArchiveScope(record);
    return;
  }
  if (record.appliedStatus !== hostStatus) {
    record.appliedStatus = hostStatus;
    // A disconnect fences the connection that was in flight; the next online
    // transition must be free to start its own.
    invalidateConnection(record);
    record.directory.markHostOffline(offlineReason(hostStatus));
  }
}

/** Starts this runtime's retained directory once its own host is known, drawn or not. */
export function startHostDirectory(
  hostId: string,
  hostStatus: HostStatus = "online",
  includeArchived = false,
): void {
  const record = retain(hostId, includeArchived);
  if (includeArchived) record.archiveAsks.add(record);
  applyHostStatus(record, hostStatus);
}

/**
 * Binds a composer control to the directory owned by this plugin runtime.
 * The listener receives the current state immediately and every later state.
 */
export function bindHostDirectory(
  listener: (state: DirectoryState) => void,
): () => void {
  if (ownerHostId === null) {
    const binding: DirectoryBinding = { listener, record: null };
    pendingBindings.add(binding);
    return () => {
      pendingBindings.delete(binding);
      binding.record?.listeners.delete(listener);
      binding.record = null;
    };
  }
  const record = retained.get(ownerHostId);
  if (!record) {
    return () => undefined;
  }
  record.listeners.add(listener);
  notifyListener(record, listener, record.state);
  return () => {
    record.listeners.delete(listener);
  };
}

export async function disposeRetainedDirectories(): Promise<void> {
  const records = [...retained.values()];
  retained.clear();
  ownerHostId = null;
  for (const binding of pendingBindings) binding.record = null;
  pendingBindings.clear();
  for (const record of records) record.listeners.clear();
  reportedListenerFailures.clear();
  await Promise.all(records.map((record) => record.directory.dispose()));
}

export function useSessionDirectory(input: {
  readonly hostId: string;
  readonly hostStatus: HostStatus;
  /**
   * True asks for archived sessions while this mount lives; false reads ordinary sessions only, whatever another mount
   * asks for; omit to read the shared directory as it is.
   */
  readonly includeArchived?: boolean;
  readonly enabled?: boolean;
  /**
   * A host-bearing mount claims this runtime's installation host for the composer controls. The sidebar view
   * sets this false: it may show another connected host, and only this installation's own host may own the pills.
   */
  readonly claimOwner?: boolean;
}): {
  readonly state: DirectoryState;
  readonly refresh: () => void;
  readonly retry?: () => void;
} {
  const { hostId, hostStatus, includeArchived, enabled = true, claimOwner = true } = input;
  const initialArchived = includeArchived ?? false;
  const [stateForHost, setStateForHost] = useState<{
    readonly hostId: string;
    readonly state: DirectoryState;
  }>(() => ({ hostId, state: retained.get(hostId)?.state ?? emptyDirectoryState(initialArchived) }));
  const state =
    stateForHost.hostId === hostId
      ? stateForHost.state
      : retained.get(hostId)?.state ?? emptyDirectoryState(initialArchived);
  const directoryRef = useRef<RetainedDirectory | null>(null);
  const includeArchivedRef = useRef(includeArchived);
  includeArchivedRef.current = includeArchived;

  useEffect(() => {
    if (!enabled) return;
    const record = retain(hostId, includeArchivedRef.current ?? false, claimOwner);
    const listener = (next: DirectoryState) => setStateForHost({ hostId, state: next });
    record.listeners.add(listener);
    directoryRef.current = record;
    setStateForHost({ hostId, state: record.state });
    return () => {
      record.listeners.delete(listener);
      if (directoryRef.current === record) {
        directoryRef.current = null;
      }
    };
  }, [hostId, enabled, claimOwner]);

  // Before the host status, so a first read already covers what this mount asks for.
  useEffect(() => {
    const record = directoryRef.current;
    if (!record || includeArchived !== true) return;
    const ask = {};
    record.archiveAsks.add(ask);
    applyArchiveScope(record);
    return () => {
      record.archiveAsks.delete(ask);
      applyArchiveScope(record);
    };
  }, [includeArchived, hostId, enabled, claimOwner]);

  useEffect(() => {
    const record = directoryRef.current;
    if (!record) {
      return;
    }
    applyHostStatus(record, hostStatus);
  }, [hostId, hostStatus, enabled]);

  const refresh = useCallback(() => {
    void directoryRef.current?.directory.refresh("Refreshing at your request.");
  }, []);
  const retry = useCallback(() => {
    void directoryRef.current?.directory.retry();
  }, []);

  const shown = useMemo(() => includeArchived === false && state.includeArchived
    ? { ...state, includeArchived: false, entries: state.entries.filter((entry) => !isArchivedSession(entry)) }
    : state, [state, includeArchived]);
  return { state: shown, refresh, retry };
}

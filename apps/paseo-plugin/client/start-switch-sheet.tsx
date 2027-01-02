import { openSessionServer, selectSessionServer, useSessionServer } from "./session-server";
import { directoryReadComplete, useSessionFolder } from "./use-session-folder";
import { isFolderProject, readProjectHost } from "../shared/project-folders";
import { ProjectChip, ProjectPanel, type ProjectMode } from "./project-panel";
import { Capacity } from "./ai-capacity";
import type { TakeoverOutcome } from "../shared/session-lifecycle";
import { SummaryAttachmentHelp } from "./summary-attachments";
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode, type Ref, type RefObject } from "react";
import { AccessibilityInfo, Animated, Easing, PanResponder, Platform, Pressable, ScrollView, Text, View, useWindowDimensions, type GestureResponderEvent } from "react-native";
import { Icon, TextInput, useToast } from "@getpaseo/plugin/client/react-native";
import { getPaseoClient, useHosts, useRpc, type PluginHostProps, type PluginHostSummary, type PluginOpenScreenInput } from "@getpaseo/plugin/client";
import { organizationPresentation, DEFAULT_ORGANIZATION_SETTINGS } from "../shared/organization";
import { readCreateOptions, type CreateOptions, type CreateOutcome, type CreateScope } from "../shared/session-create";
import { handOffOpen, withdrawHandOff, type HandOffTarget, type OpenSessionResult } from "./session-actions";
import { AnchoredMenu, type MenuPlacement, type MenuSize } from "./anchored-menu";
import { ControlHelpProvider, useActionHelp, useControlHelp } from "./control-help";
import { DenseSessionRow, ROW_TITLE, rowTimeLines } from "./dense-session-row";
import { NewLsaForm } from "./new-lsa-form";
import { focusControl } from "./mobile-filters";
import { StateToolbar } from "./mobile-quick-toolbar";
import { quickFilterLabel, QUICK_FILTER_ICONS, QUICK_FILTER_MEANINGS } from "./mobile-quick-filter-options";
import { ComposerPulse } from "./composer-pulse";
import { useRowVisibility, type MeasurableView } from "./row-visibility";
import { nativeFreshnessLabel } from "./native-freshness";
import { OrganizationRowView } from "./organization-row";
import { Action, COARSE_POINTER, CONTROL_HEIGHT, IconButton, NO_PRESS_DELAY, type Colors } from "./page-controls";
import { clearRecent, readSavedEntries, recentRows, RECENT_SHOWN, useRecent, type RecentRecord, type RecentState } from "./recent-sessions";
import { copySessionId, SessionActionsMenu, type SessionAction } from "./session-actions-menu";
import type { DirectoryEntry, DirectoryState } from "./session-directory";
import { buildOrganizationTree, filterOrganizationTree, flattenOrganizationTree, sessionState, type OrganizationProject, type OrganizationRow, type OrganizationWorkspace } from "./session-organization";
import { byArchiveTime, byLastActivity, totalsDetail, type SessionTotals } from "./session-row-format";
import { heldOrder, type HeldOrder } from "./list-order";
import { sessionSeparated } from "./organization-order";
import { backgroundUnavailable, type SessionStateCount } from "./session-state-counts";
import { SessionPulseContext, SessionStateMarker } from "./session-state-marker";
import { startSwitchCounts, type SwitchView } from "./session-state-shortcuts";
import { SessionLayoutControl } from "./session-layout-control";
import { groupStatusInk, nativeFocus, outlineFrame, selectedBorder, textPrimary } from "./session-status-ink";
import { ageInWords, useClock, type Clock } from "./session-time";
import { matchesQuery, matchesStatus, type StatusFilter } from "./session-view";
import { applyVisibleGroupOrder, moveGroup, saveSessionGroupOrder, STANDARD_GROUP_ORDER, useSessionGroupOrder } from "./session-group-order";
import { GROUP_GRID_GAP, groupCellPosition, groupGridHeight, groupRowHeights, nearestGroupCell } from "./group-grid-layout";
import { firstPointerId, pointerPosition, touchIsDown } from "./group-drag-touch";
import { useOrganizationSettings } from "./use-organization-settings";
import { GoalQuestion } from "./goal-control";
import { useGoalRows } from "./goal-store";
import { useSessionDirectory } from "./use-session-directory";
import { useStartSwitchArchive } from "./start-switch-archive";
import { ARCHIVE_BATCH_LIMIT } from "../shared/session-lifecycle";
import { BulkArchiveDialog, useArchiveSelection, useBulkArchiveReview } from "./bulk-archive";
import { ArchiveChildrenDialog } from "./archive-children";
import { SwipeToArchive } from "./swipe-archive";
import type { LeadSource } from "./new-lead-source";
import { useSessionOperations } from "./session-operations";
import { SelectionBar, SelectionHeader } from "./session-selection";
import { useUsageTotals } from "./use-navigator";
import { OperationSheet, SheetFooter } from "./operation-sheet";
import { SessionNativeDetails } from "./session-compact-content";
import { SessionDetailSection } from "./session-detail-section";
import { SubagentScope } from "./session-subagents";
import { SessionMetadataGuide, SessionUsageLines } from "./session-usage-view";

/** The Kontor screen param that opens this sheet, from the Command Center item. */
export const SWITCH_SHEET = "switch";
/** Six states, Filter and Kontor in Paseo's 320-wide desktop sidebar: 6 tiles of 32, Filter and Kontor as wide as their 12px captions and 7 gaps of 4 fit its 304. */
export const SIDEBAR_TILE = 32;
/** A root this short, such as a phone with its keyboard open, keeps its last lines for the selection bar. */
const SHORT_ROOT = 420;
const MATCHES_SHOWN = 20;
// Leave room for the host's 15 s provider refresh, but recover before Paseo's 60 s RPC timeout.
const OPTIONS_READ_MS = 20_000;
const OPTIONS_TIMEOUT = "The host did not answer. Refresh to try again.";

export type CreateOptionsState =
  | { readonly status: "offline" }
  | { readonly status: "loading" }
  | { readonly status: "error"; readonly message: string }
  | { readonly status: "ready"; readonly options: CreateOptions };

const errorText = (error: unknown) => error instanceof Error ? error.message : String(error);

// Only the schema's keys travel: a caller may hand its whole draft for convenience.
const clean = (next?: CreateScope): CreateScope => next ? {
  ...(next.projectId !== undefined ? { projectId: next.projectId } : {}),
  ...(next.workspaceId !== undefined ? { workspaceId: next.workspaceId } : {}),
  ...(next.role !== undefined ? { role: next.role } : {}),
  ...(next.start !== undefined ? { start: next.start } : {}),
  ...(next.issueKey !== undefined ? { issueKey: next.issueKey } : {}),
} : {};

/** The host's create options, read when the sheet opens and again on `refresh`; never while the host is offline. */
export function useCreateOptions(online: boolean, initial: CreateScope = {}): { state: CreateOptionsState; refresh: (scope?: CreateScope) => void } {
  const read = useRpc(readCreateOptions);
  const [state, setState] = useState<CreateOptionsState>({ status: online ? "loading" : "offline" });
  const [revision, setRevision] = useState(0);
  const [scope, setScope] = useState<CreateScope>(clean(initial));
  const target = isFolderProject(initial.projectId) ? initial.projectId : undefined;
  const [bound, setBound] = useState(target);
  // A selected folder is an explicit destination, never a hint. Withhold stale choices even on the first paint.
  if (bound !== target) {
    setBound(target); setScope(clean(initial)); setRevision(0); setState({ status: online ? "loading" : "offline" });
  }
  useEffect(() => {
    if (!online) { setState({ status: "offline" }); return; }
    let live = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    setState({ status: "loading" });
    // Only repeat the unanswered read, with its exact scope. A late answer loses the race
    // and cannot replace a newer selection or start a session.
    async function readOptions(input: CreateScope): Promise<CreateOptions> {
      for (let attempt = 0; ; attempt++) {
        try {
          const deadline = new Promise<never>((_, reject) => {
            timer = setTimeout(() => reject(new Error(OPTIONS_TIMEOUT)), OPTIONS_READ_MS);
          });
          return await Promise.race([read(input), deadline]);
        } catch (error) {
          const message = errorText(error);
          if (!live || (message !== OPTIONS_TIMEOUT && !/no response to plugin\.rpc\.invoke\.request|timed out|timeout/i.test(message))) throw error;
          if (attempt > 0) throw new Error(OPTIONS_TIMEOUT);
        } finally {
          clearTimeout(timer);
        }
      }
    }
    async function load() {
      const options = await readOptions(scope);
      // Only the opening workspace/project is a hint. Explicit desk choices must never fall back.
      if (live && !target && revision === 0 && (scope.workspaceId || scope.projectId) && options.enabled && !options.pending
        && options.catalogProjectId === null && options.desks[0]) {
        return readOptions({ projectId: options.desks[0].projectId });
      }
      if (target && options.enabled && !options.pending && (options.desks.length !== 1 ||
          !options.catalogProjectId?.startsWith(target + ":") || options.desks[0]?.projectId !== options.catalogProjectId))
        throw new Error("The selected folder did not match the returned workspace. Refresh the project.");
      return options;
    }
    load().then((options) => { if (live) setState({ status: "ready", options }); }, (error: unknown) => { if (live) setState({ status: "error", message: errorText(error) }); });
    return () => { live = false; clearTimeout(timer); };
  }, [online, revision, scope, target]);
  return { state: bound === target ? state : { status: "loading" }, refresh: (next) => {
    setScope(target ? { ...clean(next), projectId: target } : clean(next ?? initial)); setRevision((value) => value + 1); } };
}

/** What the sheet says about New lead when it cannot offer it; null when it can. */
export function createAvailability(state: CreateOptionsState): string | null {
  if (state.status === "offline") return "New lead: host offline. Nothing can be created until it reconnects.";
  if (state.status === "loading") return null;
  if (state.status === "error" && state.message === OPTIONS_TIMEOUT) return OPTIONS_TIMEOUT;
  if (state.status === "error") return `New lead unavailable: Kontor could not read this host's options (${state.message}).`;
  return state.options.enabled ? null : state.options.disabledReason;
}

/** "DESK • ADAM / ADAM", or the working directory when no workspace is named. */
export function sessionPlace(entry: DirectoryEntry): string {
  return [entry.projectName, entry.workspaceName].filter(Boolean).join(" / ") || entry.cwd || "No workspace";
}

export type SwitchRow = { readonly entry: DirectoryEntry; readonly detail: string };

/**
 * Last visited in its own order: the first 8 without a query, the first 20 of its matches with one, every one with
 * `all`. A search only narrows it, like every state, so `total` is the count its shortcut shows and the set Kontor's
 * Sessions opens with.
 */
export function switchRows(entries: readonly DirectoryEntry[], query: string, now: number, record: RecentRecord, all = false): { rows: SwitchRow[]; total: number } {
  const recent = recentRows(entries, record, now).filter((row) => matchesQuery(row.entry, query))
    .map((row) => ({ entry: row.entry, detail: `${row.reason} ${ageInWords(row.at, now)} · ${sessionPlace(row.entry)}` }));
  return { rows: all ? recent : recent.slice(0, query.trim() ? MATCHES_SHOWN : RECENT_SHOWN), total: recent.length };
}

/**
 * The switcher's list for one state: Last visited keeps its own order and search; every other state narrows
 * the sessions in place, Last activity by newest prompt and Archived by newest archive time. `total` counts every match, `rows` the shown ones;
 * the rest are one Show more away, never silently dropped.
 */
export function switchList(entries: readonly DirectoryEntry[], status: StatusFilter, query: string, now: number, record: RecentRecord, favorites: readonly string[], all = false): { rows: DirectoryEntry[]; total: number } {
  if (status === "recent") {
    const { rows, total } = switchRows(entries, query, now, record, all);
    return { rows: rows.map((row) => row.entry), total };
  }
  const matched = entries.filter((entry) => matchesStatus(entry, status, favorites) && matchesQuery(entry, query));
  const ordered = status === "activity" ? byLastActivity(matched) : status === "archived" ? byArchiveTime(matched) : matched;
  return { rows: all ? ordered : ordered.slice(0, MATCHES_SHOWN), total: ordered.length };
}

export function persistenceNote(persistence: RecentState["persistence"]): string | null {
  if (persistence === "session") return "Remembered until Paseo restarts on this device.";
  if (persistence === "failed") return "Recent could not be saved on this device; it lasts until Paseo restarts.";
  if (persistence === "unreadable") return "Recent could not be read on this device. Clear recent replaces it.";
  return null;
}

const COVERAGE = "Opened from Kontor or shown in the focused pane while Kontor's sidebar is visible · this host and app profile only. Other devices are not included.";
const stateHelp = (status: StatusFilter, count: SessionStateCount | undefined) => `${quickFilterLabel(status)} · ${count?.label ?? "count unknown"}. ${QUICK_FILTER_MEANINGS[status]}`;

/** States only the original server can tell: its favorites, its provider refusals, and its archive, which Kontor reads there. */
const NOT_REMOTE: readonly StatusFilter[] = ["favorites", "archived", "provider_blocked"];

/** Kontor's state toolbar, with Kontor at the end in place of Filters; Filter opens the list of every state and keeps its normal look; the name over the search says which is chosen. */
function SwitchStrip({ colors, status, counts, more, onStatus, onMore, onKontor, chosenRef, filterRef, tileSize, remote, otherServer, quick }: {
  colors: Colors; status: StatusFilter; counts: Readonly<Record<StatusFilter, SessionStateCount>>; more: boolean;
  onStatus(status: StatusFilter): void; onMore(): void; onKontor(): void; chosenRef: RefObject<View | null>; filterRef: RefObject<View | null>; tileSize?: number; remote: boolean; otherServer: boolean;
  /** The first ten groups of the device's saved order, after another server's unsupported groups are left out. */
  quick: readonly StatusFilter[];
}) {
  const extra = quick.includes(status) ? null : status;
  return <StateToolbar testID="kontor-switch-states" stateTestID="kontor-switch-state-" colors={colors} status={status} counts={counts} onStatus={onStatus} chosenRef={chosenRef} tileSize={tileSize} omit={remote ? NOT_REMOTE : undefined} order={quick}
    more={{ ref: filterRef, testID: "kontor-switch-more", label: extra ? `Filter: ${quickFilterLabel(extra)}` : "Filter", help: extra ? stateHelp(extra, counts[extra]) : "Every state",
      icon: "ListFilter", expanded: more, caption: "Filter", onPress: onMore }}
    trailing={{ testID: "kontor-switch-kontor", ...(otherServer ? { label: "Kontor on the original server", help: "Return to the original server's Kontor." }
      : remote ? { label: "Open Kontor", help: "Open the full Kontor screen." }
      : { label: "Open Mission Control", help: "Open Mission Control for all projects on this host." }),
      icon: "Building2", caption: "Kontor", onPress: onKontor }} />;
}

export const GROUP_HOLD_MS = 400;
export const GROUP_DRAG_START = 4;
export const GROUP_GRID_PADDING = 3;
export const GROUP_ANIMATION_MS = 170;
export { GROUP_GRID_GAP, nearestGroupCell, groupRowHeights };

function useReducedMotion(): boolean {
  const [reduce, setReduce] = useState(false);
  useEffect(() => {
    let live = true;
    const info = AccessibilityInfo as unknown as {
      isReduceMotionEnabled?: () => Promise<boolean>;
      addEventListener?: (event: string, listener: (enabled: boolean) => void) => { remove(): void };
    } | undefined;
    try {
      const subscription = info?.addEventListener?.("reduceMotionChanged", (enabled) => { if (live) setReduce(enabled); });
      void info?.isReduceMotionEnabled?.().then((enabled) => { if (live) setReduce(enabled); }, () => undefined);
      const matchMedia = Platform.OS === "web" ? (globalThis as { matchMedia?: (query: string) => { matches: boolean; addEventListener?: (type: string, listener: (event: { matches: boolean }) => void) => void; removeEventListener?: (type: string, listener: (event: { matches: boolean }) => void) => void } }).matchMedia : undefined;
      const media = matchMedia?.("(prefers-reduced-motion: reduce)");
      if (media) {
        setReduce(media.matches);
        const listener = (event: { matches: boolean }) => { if (live) setReduce(event.matches); };
        media.addEventListener?.("change", listener);
        return () => { live = false; subscription?.remove(); media.removeEventListener?.("change", listener); };
      }
      return () => { live = false; subscription?.remove(); };
    } catch {
      return () => { live = false; };
    }
  }, []);
  return reduce;
}

type PressState = { group: StatusFilter; startX: number; startY: number; touchId: number | string | null; moved: boolean; held: boolean };
type DragState = {
  group: StatusFilter; startX: number; startY: number; startRootX: number; startRootY: number;
  startContentX: number; startContentY: number; startScroll: number; fromIndex: number; targetIndex: number;
  touchId: number | string | null; height: number;
  dx: number; dy: number; lastPageX: number; lastPageY: number; claiming: boolean; captured: boolean;
};
type MorePanelActions = {
  pressIn(group: StatusFilter, event: GestureResponderEvent): void;
  pressOut(group: StatusFilter, event?: GestureResponderEvent): void;
  touchCancel(group: StatusFilter, event: GestureResponderEvent): void;
  touchMove(group: StatusFilter, event: GestureResponderEvent): void;
  press(group: StatusFilter): void;
  holdFired(group: StatusFilter): void;
  moveCapture(event: GestureResponderEvent, gesture: { dx: number; dy: number; moveX?: number; moveY?: number }): boolean;
  grant(event: GestureResponderEvent, gesture: { moveX?: number; moveY?: number }): void;
  move(event: GestureResponderEvent, gesture: { moveX?: number; moveY?: number }): void;
  release(event: GestureResponderEvent, gesture: { moveX?: number; moveY?: number }): void;
  touchEnd(event: GestureResponderEvent): void;
  terminate(): void;
  autoScrollTick(): void;
  beginSort(): void;
  cancelSort(): void;
  resetSort(): void;
  saveSort(): void;
};
type WebEventTarget = {
  addEventListener(type: string, listener: (event: { cancelable?: boolean; preventDefault(): void }) => void, options?: boolean | { capture?: boolean; passive?: boolean }): void;
  removeEventListener(type: string, listener: (event: { cancelable?: boolean; preventDefault(): void }) => void, options?: boolean): void;
};
type ScrollMeasure = { measureInWindow?: (callback: (x: number, y: number, width: number, height: number) => void) => void; getNativeScrollRef?: () => ScrollMeasure | null };

/** Filter's popover: every state in one sortable grid, the link to Sessions and the reorder control beneath it. */
function MorePanel({ initialFocus, hostId, online, remote, colors, status, counts, archiveRead, query, scoped, order, sortInterceptor, onStatus, onSessions }: {
  /** The chosen state, which takes focus as the popover opens. */
  initialFocus: RefObject<View | null>; hostId: string; online: boolean;
  /** Another server: only the states its own sessions tell. Favorites, Archived, provider refusals and Kontor's Sessions belong to the original server. */
  remote: boolean;
  colors: Colors; status: StatusFilter; counts: Readonly<Record<StatusFilter, SessionStateCount>>;
  /** The list already covers archived sessions, so their count needs no request of its own. */
  archiveRead: boolean; query: string; scoped: boolean; onStatus(status: StatusFilter): void; onSessions(): void;
  /** This device's saved order for all sixteen groups. */
  order: readonly StatusFilter[];
  /** Escape and hardware Back ask here first while sort mode is open. */
  sortInterceptor: RefObject<(() => boolean) | null>;
}) {
  const toast = useToast();
  const reduceMotion = useReducedMotion();
  // The host knows only its whole archive, so a chosen project has no count before the read.
  const totalled = online && !remote && !archiveRead && !scoped;
  const [archived, setArchived] = useState("…");
  useEffect(() => {
    if (!totalled) return;
    const controller = new AbortController();
    const { signal } = controller;
    // The host reports totals on the first page. Never walk the archive or change the shared subscription.
    const total = async (includeArchived: boolean) => {
      const { pageInfo } = await getPaseoClient(hostId).agents.list({ filter: { includeArchived }, page: { limit: 1 }, signal });
      return "totalCount" in pageInfo && typeof pageInfo.totalCount === "number" ? pageInfo.totalCount : NaN;
    };
    setArchived("…");
    Promise.all([total(true), total(false)]).then(([all, active]) => {
      if (signal.aborted) return;
      setArchived(Number.isSafeInteger(all) && Number.isSafeInteger(active) && active >= 0 && all >= active ? String(all - active) : "—");
    }, () => { if (!signal.aborted) setArchived("—"); });
    return () => controller.abort();
  }, [hostId, totalled]);
  // Before the archive is read a search has no matches to count, only the host's total.
  const shown = !totalled ? counts : { ...counts, archived: { text: query.trim() ? `—/${archived}` : archived,
    label: `${archived} archived on this host${query.trim() ? ". The search is applied when Archived is chosen" : ""}` } };

  const savedVisible = useMemo(() => remote ? order.filter((filter) => !NOT_REMOTE.includes(filter)) : [...order], [order, remote]);
  const visibleOf = (source: readonly StatusFilter[]) => remote ? source.filter((filter) => !NOT_REMOTE.includes(filter)) : [...source];

  const [sorting, setSorting] = useState(false);
  const sortingRef = useRef(false);
  const [draft, setDraft] = useState<readonly StatusFilter[]>(savedVisible);
  const draftRef = useRef<readonly StatusFilter[]>(savedVisible);
  const [selectedGroup, setSelectedGroup] = useState<StatusFilter | null>(null);
  const [draggingGroup, setDraggingGroup] = useState<StatusFilter | null>(null);
  const draggingRef = useRef<StatusFilter | null>(null);
  const [announcement, setAnnouncement] = useState("");
  const sortBaseline = useRef<readonly StatusFilter[]>(order);
  const sortBaselineVisible = useRef<readonly StatusFilter[]>(savedVisible);
  const dragStartOrderRef = useRef<readonly StatusFilter[] | null>(null);
  const dragRef = useRef<DragState | null>(null);
  const pressRef = useRef<PressState | null>(null);
  const holdTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const suppressClickRef = useRef(false);
  const autoScrollRef = useRef<ReturnType<typeof setInterval> | null>(null);
  const [gridWidth, setGridWidth] = useState(0);
  const [tileHeights, setTileHeights] = useState<Partial<Record<StatusFilter, number>>>({});
  const [countWidths, setCountWidths] = useState<Partial<Record<StatusFilter, number>>>({});
  const scrollRef = useRef<ScrollView | null>(null);
  const scrollOffsetRef = useRef(0);
  const viewportRef = useRef({ top: 0, height: 0 });
  const cellAnimations = useRef(new Map<StatusFilter, { x: Animated.Value; y: Animated.Value }>());
  const previousCells = useRef(new Map<StatusFilter, { x: number; y: number }>());
  const liftXRef = useRef<Animated.Value | null>(null);
  const liftYRef = useRef<Animated.Value | null>(null);
  if (liftXRef.current === null) liftXRef.current = new Animated.Value(0);
  if (liftYRef.current === null) liftYRef.current = new Animated.Value(0);
  const liftX = liftXRef.current, liftY = liftYRef.current;
  const tileRefs = useRef(new Map<StatusFilter, View>());
  const tileRefCallbacks = useRef(new Map<StatusFilter, (node: View | null) => void>());
  const reorderRef = useRef<View | null>(null);
  const activeFilterRef = useRef(status);
  activeFilterRef.current = status;
  const actionsRef = useRef<MorePanelActions | null>(null);

  const displayOrder = sorting ? draft : savedVisible;
  const total = displayOrder.length;
  const gridWidthValue = gridWidth || 288;
  const cellWidth = Math.max(0, (gridWidthValue - GROUP_GRID_GAP) / 2);
  const rowHeights = useMemo(() => groupRowHeights(displayOrder.map((group) => tileHeights[group]), CONTROL_HEIGHT), [displayOrder, tileHeights]);
  const rowHeightsRef = useRef(rowHeights);
  rowHeightsRef.current = rowHeights;
  const gridHeight = groupGridHeight(rowHeights, GROUP_GRID_GAP);
  const gridHeightRef = useRef(gridHeight);
  gridHeightRef.current = gridHeight;
  const gridHeightAnimRef = useRef<Animated.Value | null>(null);
  if (gridHeightAnimRef.current === null) gridHeightAnimRef.current = new Animated.Value(gridHeight);
  const gridHeightAnim = gridHeightAnimRef.current;
  const previousGridHeightRef = useRef(gridHeight);
  const cellPosition = (index: number) => groupCellPosition(index, cellWidth, rowHeights, GROUP_GRID_GAP);
  const rowHeightAt = (index: number) => rowHeights[Math.floor(index / 2)] ?? CONTROL_HEIGHT;
  const measureTile = (filter: StatusFilter, height: number) => {
    if (!Number.isFinite(height) || height <= 0) return;
    setTileHeights((previous) => Math.abs((previous[filter] ?? -1) - height) < 0.05 ? previous : { ...previous, [filter]: height });
  };
  const measureCount = (filter: StatusFilter, width: number) => {
    if (!Number.isFinite(width) || width <= 0) return;
    setCountWidths((previous) => Math.abs((previous[filter] ?? -1) - width) < 0.05 ? previous : { ...previous, [filter]: width });
  };
  const animatedCell = (group: StatusFilter) => {
    let pair = cellAnimations.current.get(group);
    if (!pair) { pair = { x: new Animated.Value(0), y: new Animated.Value(0) }; cellAnimations.current.set(group, pair); }
    return pair;
  };
  const tileRefFor = (filter: StatusFilter) => {
    let callback = tileRefCallbacks.current.get(filter);
    if (!callback) {
      callback = (node: View | null) => {
        if (node) tileRefs.current.set(filter, node); else tileRefs.current.delete(filter);
        if (activeFilterRef.current === filter) initialFocus.current = node;
      };
      tileRefCallbacks.current.set(filter, callback);
    }
    return callback;
  };

  const stopHoldTimer = () => { if (holdTimerRef.current !== null) { clearTimeout(holdTimerRef.current); holdTimerRef.current = null; } };
  const stopAutoScroll = () => { if (autoScrollRef.current !== null) { clearInterval(autoScrollRef.current); autoScrollRef.current = null; } };
  const setDraftOrder = (next: readonly StatusFilter[]) => { draftRef.current = next; setDraft(next); };
  const setDragging = (group: StatusFilter | null) => { draggingRef.current = group; setDraggingGroup(group); };
  const measureViewport = () => {
    const scroll = scrollRef.current as unknown as ScrollMeasure | null;
    const target = scroll?.getNativeScrollRef?.() ?? scroll;
    target?.measureInWindow?.((_x, y, _width, height) => { viewportRef.current = { top: y, height }; });
  };
  const beginLift = (group: StatusFilter, startX: number, startY: number, visible: readonly StatusFilter[]) => {
    const index = visible.indexOf(group);
    if (index < 0 || cellWidth <= 0) return false;
    const position = cellPosition(index), scroll = scrollOffsetRef.current;
    const rowHeight = rowHeightAt(index);
    // Lift the preview a little above the finger so the empty target cell stays visible underneath it.
    const liftRaise = Math.min(18, Math.round(rowHeight * 0.32));
    dragStartOrderRef.current = visible;
    const liftYStart = GROUP_GRID_PADDING + position.y - scroll - liftRaise;
    dragRef.current = {
      group, startX, startY, startRootX: GROUP_GRID_PADDING + position.x, startRootY: liftYStart,
      startContentX: position.x + cellWidth / 2, startContentY: position.y + rowHeight / 2 - liftRaise, startScroll: scroll,
      touchId: pressRef.current?.touchId ?? null, height: rowHeight,
      fromIndex: index, targetIndex: index, dx: 0, dy: 0, lastPageX: startX, lastPageY: startY, claiming: false, captured: false,
    };
    setDragging(group);
    liftX.setValue(GROUP_GRID_PADDING + position.x);
    liftY.setValue(liftYStart);
    measureViewport();
    return true;
  };
  const updateDragPosition = (pageX: number, pageY: number, manageAutoScroll: boolean) => {
    const drag = dragRef.current;
    if (!drag) return;
    const dx = pageX - drag.startX, dy = pageY - drag.startY;
    drag.dx = dx; drag.dy = dy; drag.lastPageX = pageX; drag.lastPageY = pageY;
    liftX.setValue(drag.startRootX + dx);
    liftY.setValue(drag.startRootY + dy);
    const target = nearestGroupCell(drag.startContentX + dx, drag.startContentY + dy + (scrollOffsetRef.current - drag.startScroll), draftRef.current.length, cellWidth, rowHeightsRef.current, GROUP_GRID_GAP);
    if (target !== drag.targetIndex) {
      const from = draftRef.current.indexOf(drag.group);
      if (from >= 0 && from !== target) setDraftOrder(moveGroup(draftRef.current, from, target));
      drag.targetIndex = target;
    }
    if (manageAutoScroll) updateAutoScroll();
  };
  const updateAutoScroll = () => {
    const drag = dragRef.current;
    if (!drag) { stopAutoScroll(); return; }
    const { top, height } = viewportRef.current;
    if (height <= 0) { stopAutoScroll(); return; }
    const direction = drag.lastPageY < top + 36 ? -1 : drag.lastPageY > top + height - 36 ? 1 : 0;
    if (!direction) { stopAutoScroll(); return; }
    if (autoScrollRef.current === null) autoScrollRef.current = setInterval(() => { actionsRef.current?.autoScrollTick(); }, 16);
  };
  const endDrag = (cancelled: boolean) => {
    const drag = dragRef.current;
    stopAutoScroll();
    stopHoldTimer();
    pressRef.current = null;
    if (!drag) return;
    if (cancelled) {
      const previous = dragStartOrderRef.current;
      if (previous) setDraftOrder(previous);
    } else {
      const index = draftRef.current.indexOf(drag.group);
      if (index >= 0 && drag.targetIndex !== drag.fromIndex) setAnnouncement(`${quickFilterLabel(drag.group)} moved to position ${index + 1} of ${draftRef.current.length}.`);
    }
    dragRef.current = null;
    dragStartOrderRef.current = null;
    setDragging(null);
    suppressClickRef.current = true;
  };
  const activateTile = (group: StatusFilter) => {
    if (selectedGroup === null) {
      setSelectedGroup(group);
      setAnnouncement(`${quickFilterLabel(group)} selected. Choose another position to move it.`);
      return;
    }
    if (selectedGroup === group) {
      setSelectedGroup(null);
      setAnnouncement(`${quickFilterLabel(group)} deselected.`);
      return;
    }
    const from = draftRef.current.indexOf(selectedGroup), to = draftRef.current.indexOf(group);
    if (from < 0 || to < 0 || from === to) return;
    const next = moveGroup(draftRef.current, from, to);
    setDraftOrder(next);
    setAnnouncement(`${quickFilterLabel(selectedGroup)} moved to position ${to + 1} of ${next.length}.`);
    setTimeout(() => focusControl(tileRefs.current.get(selectedGroup) ?? null), 0);
  };

  /** Ends the press, hold or drag for this tile when its first finger is no longer down. */
  const endTracked = (group: StatusFilter, event: GestureResponderEvent | undefined, cancelled: boolean) => {
    const drag = dragRef.current, press = pressRef.current;
    if ((drag?.group ?? press?.group) !== group) return;
    const touchId = drag?.touchId ?? press?.touchId ?? null;
    if (drag) {
      if (event && touchId !== null && touchIsDown(event, touchId)) return;
      if (cancelled) endDrag(true);
      else {
        const point = pointerPosition(event, touchId);
        if (point) updateDragPosition(point.x, point.y, false);
        endDrag(false);
      }
      return;
    }
    if (!press || (event && touchId !== null && touchIsDown(event, touchId))) return;
    stopHoldTimer();
    pressRef.current = null;
    if (cancelled) suppressClickRef.current = true;
  };

  const actions: MorePanelActions = {
    pressIn(group, event) {
      const touchId = firstPointerId(event);
      const point = pointerPosition(event, touchId) ?? { x: 0, y: 0 };
      const drag = dragRef.current;
      if (drag) {
        if (drag.touchId !== null && touchIsDown(event, drag.touchId)) return;
        endDrag(false);
      }
      const current = pressRef.current;
      if (current) {
        if (current.touchId !== null && touchIsDown(event, current.touchId)) return;
        stopHoldTimer();
        pressRef.current = null;
      }
      stopHoldTimer();
      suppressClickRef.current = false;
      pressRef.current = { group, startX: point.x, startY: point.y, touchId, moved: false, held: false };
      if (!sortingRef.current) holdTimerRef.current = setTimeout(() => { actionsRef.current?.holdFired(group); }, GROUP_HOLD_MS);
    },
    pressOut(group, event) { endTracked(group, event, false); },
    touchCancel(group, event) { endTracked(group, event, true); },
    touchMove(group, event) {
      const press = pressRef.current;
      if (!press || press.group !== group || sortingRef.current || press.held) return;
      if (press.touchId !== null && !touchIsDown(event, press.touchId)) {
        stopHoldTimer();
        pressRef.current = null;
        return;
      }
      const point = pointerPosition(event, press.touchId);
      if (!point) return;
      const distance = Math.hypot(point.x - press.startX, point.y - press.startY);
      if (distance > 10) { stopHoldTimer(); press.moved = true; suppressClickRef.current = true; }
    },
    press(group) {
      if (suppressClickRef.current) return;
      if (sortingRef.current) activateTile(group); else onStatus(group);
    },
    holdFired(group) {
      holdTimerRef.current = null;
      const press = pressRef.current;
      if (!press || press.group !== group || press.moved || sortingRef.current) return;
      press.held = true;
      suppressClickRef.current = true;
      const visible = visibleOf(order);
      sortBaseline.current = order;
      sortBaselineVisible.current = visible;
      sortingRef.current = true;
      setSorting(true);
      setSelectedGroup(null);
      setAnnouncement("");
      setDraftOrder(visible);
      beginLift(group, press.startX, press.startY, visible);
    },
    moveCapture(event, gesture) {
      const press = pressRef.current, drag = dragRef.current;
      const anchor = drag ?? press;
      if (anchor && anchor.touchId !== null && !touchIsDown(event, anchor.touchId)) {
        endTracked(anchor.group, event, false);
        return false;
      }
      const point = anchor ? pointerPosition(event, anchor.touchId, gesture) : null;
      const distance = point && anchor ? Math.hypot(point.x - anchor.startX, point.y - anchor.startY)
        : anchor && anchor.touchId === null ? Math.hypot(gesture.dx, gesture.dy) : 0;
      if (!sortingRef.current) {
        if (press && distance > 10) { stopHoldTimer(); press.moved = true; suppressClickRef.current = true; }
        return false;
      }
      if (drag) {
        if (drag.captured) return false;
        if (distance > 1 || drag.claiming) { drag.claiming = true; return true; }
        return false;
      }
      if (press && distance > GROUP_DRAG_START && beginLift(press.group, press.startX, press.startY, draftRef.current)) {
        dragRef.current!.claiming = true;
        setSelectedGroup(null);
        const startPoint = pointerPosition(event, dragRef.current!.touchId, gesture);
        if (startPoint) updateDragPosition(startPoint.x, startPoint.y, false);
        return true;
      }
      return false;
    },
    grant(event, gesture) {
      const drag = dragRef.current;
      if (!drag) return;
      drag.captured = true; drag.claiming = false;
      measureViewport();
      const point = pointerPosition(event, drag.touchId, gesture);
      if (point) updateDragPosition(point.x, point.y, true);
    },
    move(event, gesture) {
      const drag = dragRef.current;
      if (!drag) return;
      if (drag.touchId !== null && !touchIsDown(event, drag.touchId)) {
        endTracked(drag.group, event, false);
        return;
      }
      const point = pointerPosition(event, drag.touchId, gesture);
      if (point) updateDragPosition(point.x, point.y, true);
    },
    release(event, gesture) {
      const drag = dragRef.current;
      if (!drag) return;
      if (drag.touchId !== null && touchIsDown(event, drag.touchId)) return;
      const point = pointerPosition(event, drag.touchId, gesture);
      if (point) updateDragPosition(point.x, point.y, false);
      endDrag(false);
    },
    touchEnd(event) {
      const drag = dragRef.current, press = pressRef.current;
      const native = event.nativeEvent as { type?: string } | undefined;
      if (native?.type === "touchcancel") return;
      if (drag) {
        if (drag.touchId !== null && touchIsDown(event, drag.touchId)) return;
        const point = pointerPosition(event, drag.touchId);
        if (point) updateDragPosition(point.x, point.y, false);
        endDrag(false);
        return;
      }
      if (press && (press.touchId === null || !touchIsDown(event, press.touchId))) {
        stopHoldTimer();
        pressRef.current = null;
      }
    },
    terminate() {
      stopHoldTimer();
      stopAutoScroll();
      if (dragRef.current) endDrag(true);
      else {
        pressRef.current = null;
        suppressClickRef.current = true;
      }
    },
    autoScrollTick() {
      const drag = dragRef.current;
      if (!drag) { stopAutoScroll(); return; }
      const { top, height } = viewportRef.current;
      if (height <= 0) return;
      const direction = drag.lastPageY < top + 36 ? -1 : drag.lastPageY > top + height - 36 ? 1 : 0;
      if (!direction) { stopAutoScroll(); return; }
      const maxScroll = Math.max(0, GROUP_GRID_PADDING * 2 + gridHeightRef.current - height);
      const next = Math.max(0, Math.min(maxScroll, scrollOffsetRef.current + direction * 8));
      if (next === scrollOffsetRef.current) return;
      scrollOffsetRef.current = next;
      scrollRef.current?.scrollTo?.({ y: next, animated: false });
      updateDragPosition(drag.lastPageX, drag.lastPageY, false);
    },
    beginSort() {
      if (sortingRef.current) return;
      stopHoldTimer();
      stopAutoScroll();
      pressRef.current = null;
      if (dragRef.current) { dragRef.current = null; dragStartOrderRef.current = null; setDragging(null); }
      const visible = visibleOf(order);
      sortBaseline.current = order;
      sortBaselineVisible.current = visible;
      sortingRef.current = true;
      setSorting(true);
      setSelectedGroup(null);
      setAnnouncement("");
      setDraftOrder(visible);
      const first = visible[0];
      if (first) setTimeout(() => focusControl(tileRefs.current.get(first) ?? null), 0);
    },
    cancelSort() {
      stopHoldTimer();
      stopAutoScroll();
      if (dragRef.current) { dragRef.current = null; dragStartOrderRef.current = null; setDragging(null); }
      sortingRef.current = false;
      setSorting(false);
      setSelectedGroup(null);
      setAnnouncement("");
      pressRef.current = null;
      setDraftOrder(sortBaselineVisible.current);
      setTimeout(() => focusControl(reorderRef.current), 0);
    },
    resetSort() {
      if (!sortingRef.current) return;
      stopHoldTimer();
      stopAutoScroll();
      pressRef.current = null;
      if (dragRef.current) { dragRef.current = null; dragStartOrderRef.current = null; setDragging(null); }
      const standard = visibleOf(STANDARD_GROUP_ORDER);
      setDraftOrder(standard);
      setSelectedGroup(null);
      setAnnouncement("Standard order shown. Save to keep it.");
    },
    saveSort() {
      if (!sortingRef.current) return;
      stopHoldTimer();
      stopAutoScroll();
      pressRef.current = null;
      if (dragRef.current) { dragRef.current = null; dragStartOrderRef.current = null; setDragging(null); }
      const full = remote ? applyVisibleGroupOrder(sortBaseline.current, sortBaselineVisible.current, draftRef.current) : [...draftRef.current];
      const saved = saveSessionGroupOrder(full);
      if (saved.persistence === "session") toast.show("Group order is kept for this app session only.");
      else if (saved.persistence !== "device") toast.show("Group order could not be saved on this device; it lasts until Paseo restarts.");
      sortingRef.current = false;
      setSorting(false);
      setSelectedGroup(null);
      setAnnouncement("");
      setTimeout(() => focusControl(reorderRef.current), 0);
    },
  };
  actionsRef.current = actions;

  const responder = useMemo(() => PanResponder.create({
    onStartShouldSetPanResponder: () => false,
    onStartShouldSetPanResponderCapture: () => false,
    onMoveShouldSetPanResponder: () => false,
    onMoveShouldSetPanResponderCapture: (event, gesture) => actionsRef.current?.moveCapture(event, gesture) ?? false,
    onPanResponderGrant: (event, gesture) => { actionsRef.current?.grant(event, gesture); },
    onPanResponderMove: (event, gesture) => { actionsRef.current?.move(event, gesture); },
    onPanResponderRelease: (event, gesture) => { actionsRef.current?.release(event, gesture); },
    onPanResponderEnd: (event) => { actionsRef.current?.touchEnd(event); },
    onPanResponderTerminate: () => { actionsRef.current?.terminate(); },
    onPanResponderTerminationRequest: () => false,
  }), []);

  useEffect(() => {
    displayOrder.forEach((group, index) => {
      const pair = animatedCell(group), position = cellPosition(index);
      const previous = previousCells.current.get(group);
      const changed = !previous || Math.abs(previous.x - position.x) > 0.5 || Math.abs(previous.y - position.y) > 0.5;
      previousCells.current.set(group, position);
      pair.x.stopAnimation?.(); pair.y.stopAnimation?.();
      if (!changed || reduceMotion || !sortingRef.current || draggingRef.current === group) {
        pair.x.setValue(position.x); pair.y.setValue(position.y);
      } else {
        Animated.parallel([
          Animated.timing(pair.x, { toValue: position.x, duration: GROUP_ANIMATION_MS, easing: Easing.out(Easing.cubic), useNativeDriver: false }),
          Animated.timing(pair.y, { toValue: position.y, duration: GROUP_ANIMATION_MS, easing: Easing.out(Easing.cubic), useNativeDriver: false }),
        ]).start();
      }
    });
  }, [displayOrder, gridWidthValue, rowHeights, reduceMotion]);

  useEffect(() => {
    const previous = previousGridHeightRef.current;
    previousGridHeightRef.current = gridHeight;
    gridHeightAnim.stopAnimation?.();
    if (!sortingRef.current || reduceMotion || Math.abs(previous - gridHeight) <= 0.5) {
      gridHeightAnim.setValue(gridHeight);
    } else {
      Animated.timing(gridHeightAnim, { toValue: gridHeight, duration: GROUP_ANIMATION_MS, easing: Easing.out(Easing.cubic), useNativeDriver: false }).start();
    }
  }, [gridHeight, reduceMotion]);

  useEffect(() => {
    if (!sorting) { sortInterceptor.current = null; return undefined; }
    const intercept = () => { actionsRef.current?.cancelSort(); return true; };
    sortInterceptor.current = intercept;
    return () => { if (sortInterceptor.current === intercept) sortInterceptor.current = null; };
  }, [sorting, sortInterceptor]);

  useEffect(() => {
    if (Platform.OS !== "web") return undefined;
    const document = (globalThis as { document?: WebEventTarget }).document;
    if (!document) return undefined;
    // Keep the non-passive touchmove listener present from before the touch starts: mobile Safari decides whether a
    // gesture may scroll at its start, so adding it only after the 400 ms hold is too late to cancel that touch.
    const prevent = (event: { cancelable?: boolean; preventDefault(): void }) => {
      if (sortingRef.current && event.cancelable !== false) event.preventDefault();
    };
    document.addEventListener("contextmenu", prevent, true);
    document.addEventListener("selectstart", prevent, true);
    document.addEventListener("touchmove", prevent, { passive: false, capture: true });
    return () => {
      document.removeEventListener("contextmenu", prevent, true);
      document.removeEventListener("selectstart", prevent, true);
      document.removeEventListener("touchmove", prevent, true);
    };
  }, []);

  useEffect(() => () => {
    stopHoldTimer();
    stopAutoScroll();
    pressRef.current = null;
    dragRef.current = null;
    dragStartOrderRef.current = null;
  }, []);

  const renderTile = (filter: StatusFilter, index: number) => <MoreItem key={filter} ref={tileRefFor(filter)} testID={`kontor-switch-more-${filter}`}
    label={quickFilterLabel(filter)} icon={QUICK_FILTER_ICONS[filter]} iconColor={groupStatusInk(filter, colors)}
    iconNode={filter === "running" ? <ComposerPulse colors={colors} size={16} name="Play" /> : undefined}
    help={stateHelp(filter, shown[filter])} selected={status === filter} count={shown[filter]?.text} colors={colors}
    trailingWidth={countWidths[filter]}
    sorting={sorting} position={index} total={total} selectedForMove={selectedGroup === filter}
    onPress={() => { actionsRef.current?.press(filter); }}
    onPressIn={(event) => { actionsRef.current?.pressIn(filter, event); }}
    onPressOut={(event) => { actionsRef.current?.pressOut(filter, event); }}
    onTouchEnd={(event) => { actionsRef.current?.pressOut(filter, event); }}
    onTouchCancel={(event) => { actionsRef.current?.touchCancel(filter, event); }}
    onTouchMove={(event) => { actionsRef.current?.touchMove(filter, event); }} />;

  const sortButton = (label: string, testID: string, onPress: () => void, primary = false) => <Pressable key={testID} testID={testID} accessibilityRole="button" accessibilityLabel={label} onPress={onPress}
    style={({ pressed, focused }: { pressed: boolean; focused?: boolean }) => ({ flexGrow: 1, flexShrink: 0, minHeight: CONTROL_HEIGHT, paddingHorizontal: 8, borderRadius: 8,
      alignItems: "center", justifyContent: "center", borderWidth: primary ? 2 : 1, opacity: pressed ? 0.85 : 1,
      borderColor: focused ? colors.foreground : primary ? colors.accent : colors.border,
      backgroundColor: primary ? colors.accent : undefined })}>
    <Text style={{ color: primary ? colors.accentForeground : colors.foreground, fontSize: 13, fontWeight: "600", textAlign: "center" }}>{label}</Text>
  </Pressable>;

  const noSelect = Platform.OS === "web" ? { userSelect: "none" as const } : {};
  const trailingFor = (group: StatusFilter) => countWidths[group] && countWidths[group]! > 0 ? countWidths[group]! : 16;
  const liftedContents = (group: StatusFilter) => {
    const ink = textPrimary(colors);
    return <>
      <Icon name={QUICK_FILTER_ICONS[group]} size={16} color={ink} />
      <Text style={{ flex: 1, color: ink, fontSize: 12, lineHeight: 16 }}>{quickFilterLabel(group)}</Text>
      <View style={{ width: trailingFor(group), flexShrink: 0, alignItems: "center", justifyContent: "center", overflow: "visible" }}>
        <Icon name="GripVertical" size={16} color={ink} />
      </View>
    </>;
  };

  return <View testID="kontor-switch-more-panel" style={{ flexShrink: 1, minHeight: 0, position: "relative" }}>
    <ScrollView ref={scrollRef} keyboardShouldPersistTaps="handled" scrollEventThrottle={16}
      scrollEnabled={Platform.OS === "web" ? true : !sorting}
      onScroll={(event) => { scrollOffsetRef.current = event.nativeEvent.contentOffset.y; }}
      onLayout={(event) => { viewportRef.current = { ...viewportRef.current, height: event.nativeEvent.layout.height }; }}
      style={{ flexGrow: 0, flexShrink: 1 }} contentContainerStyle={{ padding: GROUP_GRID_PADDING }}>
      <Animated.View
        testID="kontor-switch-more-grid"
        role="group"
        accessibilityLabel="Session groups"
        {...(Platform.OS === "web" ? { onContextMenu: (event: { preventDefault(): void }) => event.preventDefault() } as object : {})}
        {...responder.panHandlers}
        onLayout={(event) => { const next = event.nativeEvent.layout.width; if (Math.abs(next - gridWidth) > 0.5) setGridWidth(next); }}
        style={{ height: gridHeightAnim, position: "relative", ...noSelect, ...(Platform.OS === "web" ? { touchAction: sorting ? "none" : "auto" } : {}) }}>
        {displayOrder.flatMap((filter, index) => {
          const position = cellPosition(index), height = rowHeightAt(index), cell = animatedCell(filter), lifted = draggingGroup === filter;
          return [
            ...(lifted ? [<View key={`${filter}:placeholder`} testID={`kontor-switch-more-placeholder-${filter}`} accessible accessibilityLabel={`Empty cell, position ${index + 1} of ${total}`}
              pointerEvents="none" style={{ position: "absolute", left: position.x, top: position.y, width: cellWidth, height, borderRadius: 7, overflow: "hidden",
                borderWidth: selectedBorder(colors), borderStyle: "dashed", borderColor: textPrimary(colors) }}>
              <View style={{ position: "absolute", left: 0, top: 0, right: 0, bottom: 0, backgroundColor: colors.accent, opacity: 0.18 }} />
            </View>] : []),
            <Animated.View key={filter} testID={`kontor-switch-more-cell-${filter}`} style={{ position: "absolute", left: 0, top: 0, width: cellWidth, height,
              opacity: lifted ? 0 : 1, transform: [{ translateX: cell.x }, { translateY: cell.y }], ...noSelect }}>
              {renderTile(filter, index)}
            </Animated.View>,
          ];
        })}
        {savedVisible.map((filter) => {
          const active = status === filter, ink = active ? textPrimary(colors) : undefined;
          return <View key={`measure:${filter}`} testID={`kontor-switch-measure-${filter}`}
            pointerEvents="none" accessible={false} accessibilityElementsHidden importantForAccessibility="no-hide-descendants"
            {...(Platform.OS === "web" ? { "aria-hidden": true } as object : {})}
            onLayout={(event) => { measureTile(filter, event.nativeEvent.layout.height); }}
            style={{ position: "absolute", left: 0, top: 0, width: cellWidth, minHeight: CONTROL_HEIGHT, opacity: 0, flexDirection: "row", alignItems: "center", gap: 6, borderRadius: 7,
              ...outlineFrame(colors, active, 8), backgroundColor: active ? colors.surface2 : colors.surface1 }}>
            {ink ? <Icon name={QUICK_FILTER_ICONS[filter]} size={16} color={ink} />
              : filter === "running" ? <ComposerPulse colors={colors} size={16} name="Play" />
              : <Icon name={QUICK_FILTER_ICONS[filter]} size={16} color={groupStatusInk(filter, colors)} />}
            <Text style={{ flex: 1, color: ink ?? colors.foreground, fontSize: 12, lineHeight: 16 }}>{quickFilterLabel(filter)}</Text>
            {shown[filter]?.text ? <Text testID={`kontor-switch-measure-count-${filter}`} onLayout={(event) => { measureCount(filter, event.nativeEvent.layout.width); }}
              style={{ color: ink ?? colors.foregroundMuted, fontSize: 12, lineHeight: 16, fontVariant: ["tabular-nums"] }}>{shown[filter].text}</Text> : null}
          </View>;
        })}
      </Animated.View>
    </ScrollView>
    {sorting
      ? <View testID="kontor-switch-more-sort-actions" style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", gap: 6, minHeight: CONTROL_HEIGHT, marginTop: 4, paddingHorizontal: GROUP_GRID_PADDING }}>
          {sortButton("Reset", "kontor-switch-sort-reset", () => actionsRef.current?.resetSort())}
          {sortButton("Cancel", "kontor-switch-sort-cancel", () => actionsRef.current?.cancelSort())}
          {sortButton("Save", "kontor-switch-sort-save", () => actionsRef.current?.saveSort(), true)}
        </View>
      : <View testID="kontor-switch-more-actions" style={{ flexDirection: "row", alignItems: "center", gap: 4, minHeight: CONTROL_HEIGHT, marginTop: 4, paddingHorizontal: GROUP_GRID_PADDING }}>
          {remote ? <View style={{ flex: 1 }} /> : <View style={{ flex: 1, minHeight: CONTROL_HEIGHT }}>
            <MoreItem testID="kontor-switch-more-sessions" label="Open in Sessions" icon="List" help="Open this list in Sessions with the current filter and search."
              selected={false} colors={colors} onPress={onSessions} />
          </View>}
          <IconButton ref={reorderRef} testID="kontor-switch-reorder-groups" label="Reorder groups" icon="GripVertical" colors={colors} onPress={() => actionsRef.current?.beginSort()} />
        </View>}
    <Text testID="kontor-switch-sort-announcement" role="status" aria-live="polite" accessibilityLiveRegion="polite"
      style={{ position: "absolute", width: 1, height: 1, overflow: "hidden", opacity: 0 }}>{announcement}</Text>
    {draggingGroup ? <Animated.View pointerEvents="none" testID="kontor-switch-more-lifted" style={{ position: "absolute", left: 0, top: 0, width: cellWidth, height: dragRef.current?.height ?? CONTROL_HEIGHT,
      zIndex: 20, elevation: 16, transform: [{ translateX: liftX }, { translateY: liftY }, { scale: 1.06 }],
      shadowColor: "#000", shadowOpacity: 0.3, shadowRadius: 10, shadowOffset: { width: 0, height: 6 }, ...noSelect }}>
      <View style={{ flex: 1, flexDirection: "row", alignItems: "center", gap: 6, borderRadius: 7, ...outlineFrame(colors, true, 8), backgroundColor: colors.surface2 }}>
        {liftedContents(draggingGroup)}
      </View>
    </Animated.View> : null}
  </View>;
}

function MoreItem({ label, icon, iconNode, iconColor, help, selected, count, colors, onPress, testID, ref, sorting = false, position = 0, total = 0, selectedForMove = false, trailingWidth, onPressIn, onPressOut, onTouchEnd, onTouchCancel, onTouchMove }: {
  label: string; icon: string; iconNode?: ReactNode; iconColor?: string; help: string; selected: boolean; count?: string; colors: Colors; onPress(): void; testID: string; ref?: Ref<View>;
  sorting?: boolean; position?: number; total?: number; selectedForMove?: boolean; trailingWidth?: number;
  onPressIn?(event: GestureResponderEvent): void; onPressOut?(event: GestureResponderEvent): void; onTouchEnd?(event: GestureResponderEvent): void;
  onTouchCancel?(event: GestureResponderEvent): void; onTouchMove?(event: GestureResponderEvent): void;
}) {
  const hint = useControlHelp(sorting ? "" : help, ref), active = sorting ? selectedForMove : selected, ink = active ? textPrimary(colors) : undefined;
  const labelText = sorting ? `${label}, position ${position + 1} of ${total}` : count ? `${label}, ${count}` : label;
  // Sort mode keeps the exact trailing room the count has in normal mode, so the label wraps and the row keeps its height.
  const trailing = sorting ? (trailingWidth && trailingWidth > 0 ? trailingWidth : 16) : 0;
  // Only a group tile fills its cell, which has a fixed height. "Open in Sessions" sits in a row without one: there the
  // phone's layout engine takes 100% of the whole panel, and the groups get no room. Browsers ignore the percentage.
  return <Pressable {...hint.bindings} {...NO_PRESS_DELAY} testID={testID} accessibilityRole="button" accessibilityLabel={labelText} aria-pressed={active} accessibilityState={{ selected: active }}
    onPressIn={onPressIn} onPressOut={onPressOut} onPress={() => { hint.dismiss(); onPress(); }} onTouchMove={onTouchMove}
    onTouchEnd={onTouchEnd ?? onPressOut} onTouchCancel={onTouchCancel ?? onPressOut}
    onPointerCancel={(event) => {
      // A second finger's pointercancel must not end the first finger's press or drag.
      const primary = (event as unknown as { nativeEvent?: { isPrimary?: boolean } }).nativeEvent?.isPrimary;
      if (primary === false) return;
      (onTouchCancel ?? onPressOut)?.(event as unknown as GestureResponderEvent);
    }}
    style={({ pressed, focused }: { pressed: boolean; focused?: boolean }) => ({ width: "100%", ...(total ? { height: "100%" as const } : {}), minHeight: CONTROL_HEIGHT, flexDirection: "row", alignItems: "center", gap: 6,
      borderRadius: 7, ...outlineFrame(colors, active || nativeFocus(focused), 8), backgroundColor: pressed || active ? colors.surface2 : colors.surface1 })}>
    {ink ? <Icon name={icon} size={16} color={ink} /> : iconNode ?? <Icon name={icon} size={16} color={iconColor ?? colors.foreground} />}
    <Text style={{ flex: 1, color: ink ?? colors.foreground, fontSize: 12, lineHeight: 16 }}>{label}</Text>
    {sorting ? <View style={{ width: trailing, flexShrink: 0, alignItems: "center", justifyContent: "center", overflow: "visible" }}>
        <Icon name="GripVertical" size={16} color={ink ?? colors.foregroundMuted} />
      </View>
      : count ? <Text style={{ color: ink ?? colors.foregroundMuted, fontSize: 12, lineHeight: 16, fontVariant: ["tabular-nums"] }}>{count}</Text> : null}
  </Pressable>;
}

function DeviceNote({ colors, help }: { colors: Colors; help: string }) {
  const hint = useActionHelp(help);
  return <Pressable {...hint.bindings} testID="kontor-switch-device" accessibilityRole="text" accessibilityLabel={`This device. ${help}`}
    style={{ minHeight: 28, flexDirection: "row", alignItems: "center", gap: 6, paddingHorizontal: 10 }}>
    <Icon name="Clock" size={14} color={colors.foregroundMuted} />
    <View style={{ flex: 1 }} />
    <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>This device</Text>
  </Pressable>;
}

type StartSwitchProps = {
  compact: boolean; colors: Colors; hostId: string; hostStatus: PluginHostSummary["status"]; directory: DirectoryState;
  /** Whether this Paseo app exposes native navigation to plugins. */
  canOpen: boolean;
  isListed?: (agentId: string) => boolean;
  onOpenCreated: (outcome: CreateOutcome) => OpenSessionResult;
  onOpenTakeover?: (outcome: TakeoverOutcome) => OpenSessionResult;
  onOpen: (entry: DirectoryEntry) => void;
  onOverview: () => void;
  /** Kontor's Sessions with this state and search. */
  onShowView: (view: SwitchView) => void;
  onClose: () => void;
  /** Inside the host's own popover or bottom sheet, which owns dismissal and scrolling; the compact sheet also shows the title. */
  popover?: boolean;
  /** Paseo 0.16's sidebar slot: the host owns dismissal, so there is no Close; the list fills the slot and scrolls, and with a mouse the tiles shrink so all six states fit the sidebar's width. */
  sidebar?: boolean;
  /** This list is for a server other than the installation's own. The sidebar finds that out itself. */
  otherServer?: boolean;
  /** The session this was opened from, marked in the list. */
  currentId?: string | null;
  /** The composer workspace, when a native session is open. */
  currentWorkspaceId?: string;
  /** The workspace or project the dialog was opened in; its desk becomes the default. */
  initialScope?: CreateScope;
  /** Opens New lead at once with this source and its saved revision pinned. */
  initialSource?: LeadSource | null;
  /** The view that Filter's popover opens over, and its measured size. */
  root?: RefObject<View | null>; rootSize?: MenuSize;
  /** The height the sheet's menu frame is derived from — the MEASURED screen root, which
    * StartSwitchSheet passes as rootSize.height (R6-F1: the keyboard shrinks this root while
    * useWindowDimensions stays tall, so the bar's bound must follow it). The composer popover
    * has no measured root and omits it. */
  frameHeight?: number;
  /** Native workspaces/projects for the shared Kontor folder projection (including empty ones). */
  workspaces?: readonly OrganizationWorkspace[];
  projects?: readonly OrganizationProject[];
  /** Kontor Sessions shows workstream wrappers and lead references; the Paseo sidebar contribution keeps them out. */
  treeMode?: "kontor" | "paseo";
};

/**
 * The height a body may take in the host's composer popover before the host's own scroll moves it, after Paseo's
 * PluginPopoverSurface: the wide surface is at most 440 and the window less 16; the compact sheet at most 80% of the
 * window, less its borders, handle and a title row of one `line`, the height one line of the body's own 14-point title
 * takes as drawn, so it follows the text size wherever that comes from. Both pad the body by 12. The host's safe-area
 * and keyboard insets are its own; plugins cannot read them.
 */
export function popoverBodyHeight(window: number, compact: boolean, line: number): number {
  return Math.max(0, Math.floor((compact ? window * 0.8 - 46 - line : Math.min(440, window - 16)) - 24));
}

/**
 * One body for switching and starting, drawn by the Kontor screen's sheet and by the composer pill's popover: the
 * state strip, search and layout over this host's sessions, plus New lead as a header action when the host allows it.
 * Rows open only through `onOpen`, so each surface keeps its own single open path and its refusals.
 */
export function useStartSwitch({ compact, colors, hostId, hostStatus, directory: shared, canOpen, isListed, onOpenCreated, onOpenTakeover, onOpen, onOverview, onShowView, onClose, popover = false, sidebar = false, otherServer = false, currentId = null, currentWorkspaceId, initialScope, initialSource = null, frameHeight = 0, root, rootSize, workspaces = [], projects = [], treeMode = "kontor" }: StartSwitchProps) {
  const [mode, setMode] = useState<"switch" | "new">(initialSource ? "new" : "switch");
  const creation = useRef({ hostId, open: !!initialSource });
  const scope = creation.current;
  // The source New lead opens with; each start gets a fresh form, so a pinned source never leaks into the next one.
  const [lead, setLead] = useState({ key: 0, source: initialSource, quick: false,
    quickTarget: undefined as { projectId: string; workspaceId: string | null } | undefined });
  const startNew = (source: LeadSource | null = null, quick = false) => {
    creation.current = { hostId, open: true };
    // Pin the workspace token the user actually clicked, even across a loading render.
    const options = quick && create.state.status === "ready" ? create.state.options : undefined;
    const desk = options?.desks.find(d => isFolderProject(options.catalogProjectId)
      ? d.projectId === options.catalogProjectId : d.kind === "adam");
    const quickTarget = quick ? { projectId: desk?.projectId ?? "", workspaceId: desk?.lead.ADHOC ?? null } : undefined;
    setLead((current) => ({ key: current.key + 1, source, quick, quickTarget }));
    setMode("new");
  };
  const leaveNew = () => { creation.current.open = false; setMode("switch"); };
  const [query, setQuery] = useState("");
  // A switcher asks "where was I", so it opens on Recent; the sidebar is a standing navigator and opens on Last activity.
  const [picked, setStatus] = useState<StatusFilter | null>(null);
  const [more, setMore] = useState(false);
  const groupOrder = useSessionGroupOrder();
  const sortInterceptor = useRef<(() => boolean) | null>(null);
  const chosen = useRef<View | null>(null), filter = useRef<View | null>(null), firstFocus = useRef<View | null>(null);
  const [searching, setSearching] = useState(false);
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});
  // Show more reveals the list it was pressed for; a change of state or search starts short again.
  const [revealed, setRevealed] = useState(false);
  const find = (next: string) => { setQuery(next); setRevealed(false); };
  const recent = useRecent(hostId);
  const saved = readSavedEntries(recent.record);
  const organization = useOrganizationSettings();
  const settings = organization.state.status === "ready" ? organization.state.values : DEFAULT_ORGANIZATION_SETTINGS;
  const presentation = organizationPresentation(settings);
  const toast = useToast();
  const library = settings.projectLibrary;
  const hosts = useHosts();
  const verifyHost = useRpc(readProjectHost);
  // Once a second server is visible, a disconnect must never turn a foreign sidebar into a local one.
  const [multiServer, setMultiServer] = useState(sidebar && hosts.length > 1);
  useEffect(() => { if (sidebar && hosts.length > 1) setMultiServer(true); }, [sidebar, hosts.length]);
  // The sidebar can remount after the installation disappears, losing its local host history.
  const pinned = useSessionServer();
  const verifySidebar = sidebar && !otherServer && (pinned !== undefined || multiServer || hosts.length !== 1 || hosts[0]?.serverId !== hostId);
  const [installation, setInstallation] = useState<string | null>(null);
  const [check, setCheck] = useState(0);
  useEffect(() => {
    let live = true;
    if (verifySidebar) setInstallation(null);
    if (verifySidebar && hostStatus === "online") {
      void verifyHost({}).then(id => { if (live) setInstallation(id); }, () => { if (live) setInstallation(""); });
    }
    return () => { live = false; };
  }, [hostId, verifyHost, verifySidebar, hostStatus, check]);
  const hostMismatch = otherServer || (verifySidebar && (hostStatus !== "online" || installation !== hostId));
  const pendingHost = !otherServer && hostMismatch && installation === null && hostStatus === "online";
  // Another server gets the same list from its own native sessions. Only opening one crosses servers: this
  // installation's projects, favorites, labels, usage and commands belong to its own server.
  const remote = hostMismatch && !pendingHost;
  const preferences = hostMismatch ? DEFAULT_ORGANIZATION_SETTINGS : settings;
  // Archived is read only while it is chosen here. The host's one directory then holds it for every view, and each keeps its own scope.
  const archiving = picked === "archived" && !remote;
  const archiveInventory = useSessionDirectory({ hostId, hostStatus, includeArchived: archiving, enabled: archiving, claimOwner: false });
  const directory = archiving ? archiveInventory.state : shared;
  // A server that reports no prompt times would open on an empty Last activity, so its list opens on All instead.
  const promptless = remote && directory.entries.length > 0 && !directory.entries.some((entry) => matchesStatus(entry, "activity"));
  // Once such a list is read it stays on All, so a first prompt never swaps the view being read.
  const [opensOnAll, setOpensOnAll] = useState<string | null>(null);
  const promptlessRead = promptless && directory.live;
  useEffect(() => { if (promptlessRead) setOpensOnAll(hostId); }, [promptlessRead, hostId]);
  // A state only the original server can tell, chosen before it went away, must not leave this list empty.
  const chosenState = remote && picked !== null && NOT_REMOTE.includes(picked) ? null : picked;
  const status = chosenState ?? (!sidebar ? "recent" : promptless || (remote && opensOnAll === hostId) ? "all" : "activity");
  const visibleGroupOrder = useMemo(() => remote ? groupOrder.order.filter((filter) => !NOT_REMOTE.includes(filter)) : [...groupOrder.order], [groupOrder.order, remote]);
  const quickGroupOrder = useMemo(() => visibleGroupOrder.slice(0, 10), [visibleGroupOrder]);
  const sameHost = !hostMismatch && (!library || library.hostId === hostId);
  const folder = useSessionFolder(hostId, sameHost ? library : undefined, hostMismatch ? undefined : library?.selected ?? undefined, directory);
  const readComplete = directoryReadComplete(directory);
  const project = folder?.project;
  const [panel, setPanel] = useState<ProjectMode | null>(null);
  const [requested, setRequested] = useState<{ id: string; quick: boolean } | null>(null);
  const connected = hostStatus === "online" && sameHost && (!folder || !!project) && organization.state.status === "ready";
  const create = useCreateOptions(connected, project ? { projectId: project.id } : initialScope);
  const newSession = (quick: boolean) => {
    if (!project && library?.projects.length) { setPanel(quick ? "chat" : "lead"); return; }
    startNew(null, quick);
  };
  useEffect(() => {
    if (!requested) return;
    if (!connected || (requested.quick && !canOpen) || requested.id !== project?.id) { setRequested(null); return; }
    if (create.state.status === "loading") return;
    setRequested(null);
    if (create.state.status === "ready" && create.state.options.enabled && create.state.options.catalogProjectId?.startsWith(requested.id + ":"))
      startNew(null, requested.quick);
  }, [requested, project?.id, create.state, connected, canOpen]);
  const archive = useStartSwitchArchive(hostId, directory, hostStatus === "online" && sameHost, folder);
  const clock = useClock();
  // Native scroll bodies give running marks no viewport observer, so measured row bounds gate their motion
  // the same way Sessions' FlatList viewability does; web keeps each mark's own observer. The host-scrolls
  // the popover/bottom-sheet body itself and gives no scroll signal, so on native those rows are NEVER known
  // visible: they stay conservatively static (D3 — a mark animates only when live AND known visible).
  const nativeGated = Platform.OS !== "web";
  const nativeHostScrolls = popover && nativeGated;
  const pulseGate = useRowVisibility();
  const pulseBody = useRef<ScrollView>(null);
  const pulseEvaluate = useCallback(() => {
    if (!nativeGated || nativeHostScrolls) return;
    // react-native's ScrollView type omits measureInWindow, but every mounted instance carries it.
    pulseGate.measure(pulseBody.current as MeasurableView | null);
  }, [nativeGated, nativeHostScrolls, pulseGate]);
  // Filter display only. Archive preflight still needs every child on the host.
  const directoryEntries = useGoalRows(archive.directory.entries, sameHost && hostStatus === "online", directory.live && directory.inventoryComplete === true);
  const entries = useMemo(() => folder ? directoryEntries.filter(folder.includes) : directoryEntries, [directoryEntries, folder]);
  const recentIds = recentRows(entries, recent.record).map((row) => row.entry.id);
  const opened = new Map(recent.record.visits.map((visit) => [visit.id, visit.at]));
  const freshness = nativeFreshnessLabel({ hostStatus, status: directory.status, live: directory.live, source: directory.source, inventoryComplete: directory.inventoryComplete });
  const counts = startSwitchCounts({ ...archive.directory, entries }, freshness, { query, recent: recentIds, favorites: preferences.favorites });
  const listed = switchList(entries, status, query, clock.now, recent.record, preferences.favorites, revealed), total = listed.total;
  // Last activity's shown rows hold their places, so a refresh never moves one under the pointer; arrivals and
  // departures show at once, and a host, project, state, search or Show more change re-sorts at once. Every other state keeps the
  // live order: Recent must move a session the operator just opened to the top at once. The order is read from the
  // last committed draw and stored after commit, so a draw React discards leaves no trace.
  // ponytail: ORDER_HOLD_MS (30 s) is the floor. The hold is judged on the shared clock, which moves once a minute,
  // so a held move lands 30–90 s after the order was taken; add a hold-expiry timer if that ever reads as slow.
  const order = useRef<HeldOrder | null>(null);
  const held = heldOrder(status === "activity" ? order.current : null, listed.rows.map((entry) => entry.id), JSON.stringify([hostId, project?.id, status, query, revealed]), clock.now);
  useEffect(() => { order.current = held; });
  const listedById = new Map(listed.rows.map((entry) => [entry.id, entry]));
  const rows = held.ids.map((id) => listedById.get(id)!);
  // Selection and the grouped tree cover every known match, shown or not; the flat list still caps its rows.
  const matchedEntries = useMemo(() => switchList(entries, status, query, clock.now, recent.record, preferences.favorites, true).rows,
    [entries, status, query, clock.now, recent.record, preferences.favorites]);
  // Archived sessions are never selected.
  const matches = status === "archived" ? [] : matchedEntries.map((entry) => entry.id);
  const groupedOrder = useRef<HeldOrder | null>(null);
  const heldGroups = heldOrder(status === "activity" ? groupedOrder.current : null, matchedEntries.map((entry) => entry.id), JSON.stringify([hostId, project?.id, status, query]), clock.now);
  useEffect(() => { groupedOrder.current = heldGroups; });
  const heldKey = heldGroups.ids.join("\n");
  const [detailsId, setDetailsId] = useState<string | null>(null);
  const selectionScope = JSON.stringify([hostId, project?.id]);
  const selection = useArchiveSelection(selectionScope, matches, folder ? entries : undefined);
  const bulkReview = useBulkArchiveReview(selectionScope, selection.selected, archive.lifecycle);
  const lastProject = useRef(project?.id);
  useEffect(() => {
    if (lastProject.current === project?.id) return;
    lastProject.current = project?.id;
    setDetailsId(null); setRevealed(false); setQuery("");
    if (creation.current.open && !initialSource) leaveNew();
  }, [project?.id]);
  // Archive children too already confirmed a branch independently of the multi-selection.
  const [runFamily, setRunFamily] = useState(false);
  const bulkOpen = bulkReview.open || runFamily;
  const ops = useSessionOperations({ hostId, online: hostStatus === "online" && sameHost, colors, compact, entries, opened,
    newLead: (source, revision) => startNew({ entry: source, summary: revision }), onOpenTakeover, onTakeoverStart: () => selection.clear() });
  const totals = useUsageTotals(ops.totals, hostId, rows,
    { paused: !sameHost || mode === "new", coalesceMs: 300 });
  const seats = selection.selected.flatMap((id) => entries.filter((entry) => entry.id === id));
  const takeover = ops.takeover(seats);
  const complete = directory.status === "ready" && directory.inventoryComplete === true;
  const allSelected = matches.length > 0 && matches.every((id) => selection.selected.includes(id));
  const selectAllUnavailable = !matches.length ? "No session matches." : !complete ? "The session list is not complete yet; select sessions one by one."
    : new Set([...selection.selected, ...matches]).size > ARCHIVE_BATCH_LIMIT ? `More than ${ARCHIVE_BATCH_LIMIT} sessions: narrow the state or search, or select one by one.` : null;
  const select = (entry: DirectoryEntry) => { if (entry.archivedAt === null && !bulkOpen) selection.toggle(entry.id); };
  const archiveSelected = () => {
    if (!archive.disabled && !runFamily) bulkReview.begin();
  };
  // Grouped, these keep their own order inside each group, held in Last activity like the flat rows.
  const chronological = status === "recent" || status === "activity" || status === "archived";
  const layout = presentation.layout;
  const unavailable = remote ? hostStatus === "online" ? "You can open sessions on this server. To start or change them, install or update Kontor there." : "Sessions open again when this server reconnects."
    : !sameHost ? "These project settings belong to a different host. Reconnect before creating a session."
    : organization.state.status !== "ready" ? "Waiting for this host’s project settings." : createAvailability(create.state);
  const tall = compact || COARSE_POINTER;
  const window = useWindowDimensions();
  // F-SHEET-SHORT (R6-F1): the bar's bound follows the MEASURED root — the keyboard
  // (KeyboardAvoidingView, kontor-screen.tsx) shrinks the root while the window height stays, so a
  // window-derived bound never engages on a real phone. The composer popover has no measured root;
  // there the window height stands in. frameHeight guards the unmeasured {0,0} root.
  const boundHeight = frameHeight > 0 ? frameHeight : window.height;
  // The sheet hears Escape before Filter's popover over it does, so its first Escape closes only that popover.
  const dismiss = () => {
    if (more) { setMore(false); setTimeout(() => focusControl(filter.current), 0); return; }
    creation.current.open = false; onClose();
  };
  const beforeDismiss = () => sortInterceptor.current?.() ?? false;
  const showView = (next: StatusFilter = status, search = query.trim()) =>
    onShowView({ status: next, query: search, ...(project ? { folderId: project.id } : {}) });
  // Provider blocked is answered by exact-ID refusal reads, which only Kontor's Sessions makes.
  const choose = (next: StatusFilter) => { if (next === "provider_blocked") { showView(next); return; } setStatus(next); setMore(false); setRevealed(false);
    // ASMA-8851-D3: closing the popover takes focus to the chosen state's tile, or to Filter for a state outside the ten quick groups.
    if (more) setTimeout(() => focusControl((!quickGroupOrder.includes(next) ? filter : chosen).current), 0); };
  const favorite = async (entry: DirectoryEntry) => {
    const has = preferences.favorites.includes(entry.id);
    const ok = await organization.save({ favorites: has ? preferences.favorites.filter((id) => id !== entry.id) : [...preferences.favorites, entry.id] });
    if (!ok) toast.error(`${has ? "Removing" : "Adding"} the favorite was not saved; this host's settings are not writable right now.`);
  };
  const actionsFor = (entry: DirectoryEntry): SessionAction[] => {
    const starred = preferences.favorites.includes(entry.id);
    const reads: SessionAction[] = [
      { key: "copy-id", label: "Copy exact session ID", icon: "Copy", perform: () => copySessionId(entry, toast) },
      { key: "details", label: "Details", icon: "Info", opens: true, perform: () => setDetailsId(entry.id) },
    ];
    if (remote) return reads;
    return [
      ...ops.actions(entry),
      { key: "select", label: "Select sessions", icon: "SquareCheck", unavailable: entry.archivedAt !== null ? "Archived sessions are not selected." : null, perform: () => select(entry) },
      { key: "favorite", label: starred ? "Remove from favorites" : "Add to favorites", icon: "Star", unavailable: organization.state.status === "ready" ? null : "Favorites are not readable yet.", perform: () => favorite(entry) },
      ...reads,
      { key: "archive", label: "Archive", icon: "Archive", unavailable: entry.archivedAt !== null ? "Already archived." : archive.disabled || archive.held(entry) ? "Archive is not available for this session right now." : null,
        perform: () => archive.onArchive(entry) },
    ];
  };
  const row = (entry: DirectoryEntry, separated: boolean, testID?: string) => {
    // A selection started before this server's connection dropped waits, so a remote row always opens.
    const selecting = selection.selecting && !remote;
    const openable = !remote || (hostStatus === "online" && canOpen && isListed?.(entry.id) === true);
    const dense = <DenseSessionRow key={entry.id} testID={testID} separated={separated} entry={entry} colors={colors} clock={clock} opened={opened.get(entry.id) ?? null} originTime={status === "activity" ? "asked" : status === "archived" ? "archived" : undefined}
      current={entry.id === currentId} totals={totals.get(entry.id) ?? null} onSelectStart={entry.archivedAt === null && !remote ? () => select(entry) : undefined} note={openable ? null : "Unavailable"}
      mode={selecting ? { kind: "select", selected: selection.selected.includes(entry.id), unavailable: entry.archivedAt !== null ? "Archived sessions are not selected." : null }
        : { kind: "open", actions: <SessionActionsMenu entry={entry} colors={colors} actions={actionsFor(entry)} /> }}
      onPress={() => selecting ? select(entry) : openable ? onOpen(entry) : toast.error("This session cannot be opened until its server is connected and lists it.")} />;
    // On a phone a deliberate leftward swipe is the row menu's Archive; selection and an unavailable Archive leave the row still.
    const swipeRow = compact ? <SwipeToArchive key={entry.id} colors={colors} onArchive={() => { void archive.onArchive(entry); }}
      enabled={!selecting && entry.archivedAt === null && !archive.disabled && !archive.held(entry)}>{dense}</SwipeToArchive> : dense;
    // Keep review outside the row's navigation, long press and archive gestures.
    const inner = status === "needs_input" && !selecting && entry.goal?.question ? <View key={entry.id}>
      {swipeRow}
      <GoalQuestion agentId={entry.id} colors={colors} chat={entry.title} />
    </View> : swipeRow;
    if (!nativeGated || nativeHostScrolls) return inner;
    return <View key={entry.id} testID={testID ? `${testID}-gate` : `session-row-gate-${entry.id}`}
      ref={(node) => { if (node) pulseGate.register(entry.id, node); else pulseGate.forget(entry.id); }}
      onLayout={pulseEvaluate}>
      <SessionPulseContext.Provider value={{ live: directory.live, visible: pulseGate.visible.has(entry.id) }}>{inner}</SessionPulseContext.Provider>
    </View>;
  };
  const current = currentId === null ? null : directory.entries.find((entry) => entry.id === currentId && (currentWorkspaceId === undefined || entry.workspaceId === currentWorkspaceId));
  const sessionTitle = project && !entries.some(entry => entry.id === currentId) ? project.name : currentId === null ? "Start or switch session" : current?.title.trim() || "Untitled session";
  const headingTitle = mode === "new" ? (lead.quick ? "New chat" : "New lead") : sessionTitle;
  const heading = <View style={{ flex: 1, minWidth: 0 }}>
    {/* The compact host sheet already shows this title, so there the body keeps only its scope; the desktop host popover shows none.
        The sidebar stands beside the open session, so it leaves that name out too. */}
    {(sidebar || popover && compact) && mode !== "new" ? null : <Text testID="kontor-switch-heading" accessibilityRole="header" accessibilityLabel={headingTitle} numberOfLines={1} ellipsizeMode="tail" style={{ color: colors.foreground, fontSize: 15, fontWeight: "600", flexShrink: 1 }}>{headingTitle}</Text>}
    {mode === "new" ? null : sidebar || !!library?.projects.length
      ? <ProjectChip project={project} colors={colors} onPress={() => setPanel("choose")} />
      : <Text numberOfLines={1} style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>This host</Text>}
  </View>;
  const close = popover || sidebar ? null : <Action small label="Close" accessibilityLabel="Close start or switch" colors={colors} onPress={dismiss} />;
  const pending = connected && create.state.status === "ready" && create.state.options.pending;
  const loading = pendingHost || create.state.status === "loading" || organization.state.status === "loading";
  const canPickProject = !project && !!library?.projects.length;
  const disabled = !connected || create.state.status !== "ready" || (!pending && !create.state.options.enabled && !canPickProject);
  const controlState = { disabled, busy: loading };
  const newLead = <View style={{ flexDirection: "row", borderRadius: 7, backgroundColor: colors.accent, opacity: disabled ? 0.65 : 1 }}>
      <Pressable testID={pending ? "kontor-switch-new-lead" : "kontor-switch-new-chat"} accessibilityRole="button"
        disabled={disabled} aria-disabled={disabled || undefined} accessibilityState={controlState} accessibilityLabel={pending ? "Check pending session creation" : "New chat"}
        onPress={disabled ? undefined : () => pending ? startNew() : newSession(true)}
        style={({ pressed }) => ({ minHeight: CONTROL_HEIGHT, flexDirection: "row", alignItems: "center", gap: 4, paddingHorizontal: 9, opacity: pressed ? 0.75 : 1 })}>
        <Icon name={pending || loading ? "Loader" : "Plus"} size={16} color={colors.accentForeground} />
        <Text style={{ color: colors.accentForeground, fontSize: 13, fontWeight: "600" }}>{pending ? "Check creation" : "New chat"}</Text>
      </Pressable>
      {pending ? null : <Pressable testID="kontor-switch-new-lead" accessibilityRole="button" accessibilityLabel="New lead"
        disabled={disabled} aria-disabled={disabled || undefined} accessibilityState={controlState}
        accessibilityHint="Choose a desk, model, topic or Jira issue" onPress={disabled ? undefined : () => newSession(false)}
        style={({ pressed }) => ({ width: CONTROL_HEIGHT, minHeight: CONTROL_HEIGHT, alignItems: "center", justifyContent: "center",
          borderLeftWidth: 1, borderLeftColor: colors.surface0, opacity: pressed ? 0.75 : 1 })}>
        <Icon name="ChevronDown" size={16} color={colors.accentForeground} />
      </Pressable>}
    </View>;
  // 8px above and below the tiles: the header's own 6px gap and these 2px.
  const tools = <>
    <View style={{ paddingVertical: 2 }}><SwitchStrip remote={remote} otherServer={otherServer} colors={colors} status={status} counts={counts} more={more} quick={quickGroupOrder} chosenRef={chosen} filterRef={filter} tileSize={sidebar && !tall ? SIDEBAR_TILE : undefined} onStatus={choose} onMore={() => setMore((value) => !value)} onKontor={onOverview} /></View>
    {/* Names the chosen state over the search, in the rows' own title style; the tiles show it only as an icon. */}
    {selection.selecting && boundHeight <= SHORT_ROOT ? null
      : <Text testID="kontor-switch-view-name" accessibilityRole="header" style={{ ...ROW_TITLE, color: colors.foreground, fontWeight: "400" }}>{quickFilterLabel(status)}</Text>}
    <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
      <View style={{ flex: 1, minWidth: 0, flexDirection: "row", alignItems: "center", gap: 6, minHeight: CONTROL_HEIGHT, paddingHorizontal: 9, borderWidth: searching ? 2 : 1, borderColor: searching ? colors.accent : colors.border, borderRadius: 6 }}>
        <Icon name="Search" size={16} color={colors.foregroundMuted} />
        <TextInput testID="kontor-switch-search" accessibilityLabel="Find a session" placeholder="Find a session…" autoFocus={!compact && !sidebar} value={query} onChangeText={find}
          onFocus={() => setSearching(true)} onBlur={() => setSearching(false)} placeholderTextColor={colors.foregroundMuted}
          // The box shows focus in the accent; the browser's own blue ring would sit inside it.
          style={{ flex: 1, minWidth: 0, color: colors.foreground, fontSize: 13, minHeight: CONTROL_HEIGHT - 4, ...(Platform.OS === "web" ? { outlineStyle: "solid", outlineWidth: 0 } : {}) }} />
      </View>
      {query ? <IconButton label="Clear search" icon="X" colors={colors} onPress={() => find("")} /> : null}
      <SessionLayoutControl value={layout} colors={colors} onChange={(next) => void organization.save({ layout: next })}
        disabled={remote ? "Grouped view can only be changed on the original server."
          : organization.state.status === "ready" ? undefined : "Grouped view is not ready: the saved view is not readable yet."} />
    </View>
  </>;
  // The host's popover shows no more than its own body height, so Filter's list scrolls inside what is left under the tiles.
  const placement: MenuPlacement = popover ? { align: "stretch", width: 0, margin: 0, maxHeight: Math.max(200, popoverBodyHeight(window.height, compact, 20) - 110) }
    : compact || sidebar && !otherServer ? { align: "stretch", width: 0, margin: 8 } : { align: "end", width: 360 };
  const overlay = more && root && rootSize ? <AnchoredMenu dialog testID="kontor-switch-filters" label="All filters" anchor={filter} root={root} rootSize={rootSize} initialFocus={firstFocus}
    placement={placement} colors={colors} beforeDismiss={beforeDismiss} overflowVisible onClose={() => setMore(false)}>
    <MorePanel key={hostId} initialFocus={firstFocus} hostId={hostId} online={hostStatus === "online"} remote={remote} colors={colors} status={status} counts={counts}
      archiveRead={directory.includeArchived} query={query} scoped={!!project} order={groupOrder.order} sortInterceptor={sortInterceptor} onStatus={choose} onSessions={() => showView()} />
  </AnchoredMenu> : null;
  // New lead's heading goes to the form, which sets its model chip at the right (board B1); Back returns to the list.
  // A pending decision must be visible even if its chat has dropped out of Last visited.
  const proposals = selection.selecting || status === "needs_input" || status === "archived" || query.trim()
    ? [] : entries.filter(entry => entry.goal?.proposal);
  const header = mode === "new" ? null
    : <View style={{ gap: 6, paddingBottom: 4 }}>
      {selection.selecting ? <SelectionHeader count={selection.selected.length} total={matches.length} hidden={selection.hidden} colors={colors} onDone={selection.clear}
        selectAll={{ checked: allSelected, unavailable: allSelected ? null : selectAllUnavailable, onPress: () => allSelected ? selection.remove(matches) : selection.selectAll(matches) }} />
        : <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>{heading}{newLead}{close}</View>}
      {project && unavailable ? <View style={{ gap: 3 }}>
        <Text testID="kontor-switch-create-status" style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{unavailable}</Text>
        {connected ? <Action small label="Refresh project" colors={colors} onPress={() => create.refresh()} /> : null}
      </View> : null}
      {proposals.length === 1 ? <GoalQuestion key={proposals[0]!.id} shortcut agentId={proposals[0]!.id} chat={proposals[0]!.title} colors={colors} />
        : proposals.length > 1 ? <Action small colors={colors} icon="Target" label={`Review ${proposals.length} goal proposals`} onPress={() => choose("needs_input")} /> : null}
      {tools}
    </View>;
  const muted = { color: colors.foregroundMuted, fontSize: 12, lineHeight: 16, paddingHorizontal: 10, paddingVertical: 4 } as const;
  let empty: string | null = null;
  const backgroundGap = status === "background" ? backgroundUnavailable(archive.directory) : null;
  // An empty list proves nothing until the host was read: loading, connecting and offline are not "no sessions".
  const archiveUnread = status === "archived" && !rows.length && !(directory.includeArchived && directory.inventoryComplete);
  const unread = archiveUnread || status !== "recent" && !directory.entries.length && directory.lastUpdatedAt === null;
  if (archiveUnread) empty = directory.error ? "Archived sessions could not be read." : hostStatus !== "online" ? "Archived sessions have not been read from this host yet." : "Reading archived sessions…";
  else if (unread) empty = "No sessions have been read from this host yet.";
  else if (!rows.length && backgroundGap) empty = `No Background tasks shown: ${backgroundGap}.`;
  else if (!rows.length && !readComplete && status !== "recent") empty = "No match yet. The session list is not complete.";
  else if (!rows.length && query.trim()) empty = `No ${status === "recent" ? "" : `${quickFilterLabel(status)} `}session matches “${query.trim()}”.`;
  else if (!rows.length && project) empty = "No sessions in this view for " + project.name + ".";
  else if (!rows.length && status === "archived") empty = "No archived sessions.";
  else if (!rows.length && status !== "recent") empty = `No ${quickFilterLabel(status)} sessions on this host.`;
  else if (!rows.length && recent.record.clearedAt !== null) empty = `Cleared on this device at ${new Date(recent.record.clearedAt).toLocaleTimeString()}. Sessions you open from Kontor after that appear here.`;
  else if (!rows.length) empty = "Sessions you open from Kontor appear here, most recent first.";
  const persistence = persistenceNote(recent.persistence);
  const closeTopLevel = matchedEntries.length > (presentation.grouping === "folders" ? 200 : MATCHES_SHOWN);
  const tree = useMemo(() => layout === "grouped"
    ? flattenOrganizationTree(filterOrganizationTree(buildOrganizationTree({ entries: matchedEntries, favorites: preferences.favorites, siblingOrder: preferences.siblingOrder, displayMappings: preferences.displayMappings, grouping: presentation.grouping,
      treeMode, workspaces, projects,
      leafOrder: chronological ? new Map(heldKey.split("\n").map((id, index) => [id, index])) : undefined }), () => true),
      // Long lists start with top-level groups closed so every desk fits; choices made here win.
      expanded, false, (group) => !(closeTopLevel && group.depth === 0) && (group.defaultExpanded ?? true))
    : null, [layout, matchedEntries, preferences.favorites, preferences.siblingOrder, preferences.displayMappings, presentation.grouping, treeMode, workspaces, projects, expanded, closeTopLevel, chronological, heldKey]);
  // Top-level groups always show with their complete numbers; each open group caps its own descendants until Show more.
  const grouped = useMemo(() => {
    if (!tree) return null;
    const all: Exclude<OrganizationRow, { readonly kind: "empty" }>[] = tree.filter((item): item is Exclude<OrganizationRow, { readonly kind: "empty" }> => item.kind !== "empty");
    if (revealed) return { rows: all, hidden: 0 };
    const rows: typeof all = [];
    const counts = new Map<string, number>();
    let parent = "";
    for (const item of all) {
      if (item.kind === "group" && item.depth === 0) {
        parent = item.group.key;
        rows.push(item);
      } else if ((counts.get(parent) ?? 0) < MATCHES_SHOWN) {
        rows.push(item);
        counts.set(parent, (counts.get(parent) ?? 0) + 1);
      }
    }
    return { rows, hidden: all.length - rows.length };
  }, [tree, revealed]);
  const shownCount = tree ? matchedEntries.length : rows.length;
  const hiddenCount = grouped ? grouped.hidden : total - rows.length;
  const groupedCount = `${matchedEntries.length} ${matchedEntries.length === 1 ? "session" : "sessions"}${readComplete ? "" : " so far"}`;
  const items = <>
    {freshness === "Live" ? null : <Text testID="kontor-switch-freshness" style={muted}>Last known · {freshness}</Text>}
    {canOpen ? null : <Text style={muted}>This Paseo app does not let plugins open sessions; rows are listed only.</Text>}
    {/* The row keeps its menu while one archive runs, so progress is said here until its result replaces it. */}
    {archive.pendingId ? <Text testID="kontor-switch-archiving" role="status" aria-busy accessibilityState={{ busy: true }} accessibilityLiveRegion="polite" style={muted}>
      {`Archiving ${entries.find((entry) => entry.id === archive.pendingId)?.title ?? "the session"}…`}</Text> : null}
    {archive.notice ? <Text testID="kontor-switch-archive-result" accessibilityRole={archive.notice.error ? "alert" : undefined} role={archive.notice.error ? undefined : "status"} accessibilityLiveRegion="polite" style={{ ...muted, color: archive.notice.error ? colors.statusWarning : colors.foreground }}>{archive.notice.message}</Text> : null}
    {archive.notice?.review ? <Action small label="Open Sessions to review archive" colors={colors} onPress={() => showView("all", "")} /> : null}
    {status === "recent" ? <DeviceNote colors={colors} help={COVERAGE} /> : null}
    {grouped ? grouped.rows.map((item, index) => {
      const key = item.kind === "group" ? item.group.key : item.kind === "reference" ? `ref:${item.referenceKey}` : `${item.parentKey}:${item.entry.id}`;
      const referenceEntry = item.kind === "reference" ? item.entry : null;
      const referenceOpen = referenceEntry ? () => {
        const selectingNow = selection.selecting && !remote;
        if (selectingNow) select(referenceEntry);
        else onOpen(referenceEntry);
      } : undefined;
      return <OrganizationRowView key={key} row={item} colors={colors} compact={compact} disabled={false} arranging={false} selected={false} favorite={false}
        onOpenReference={referenceOpen}
        onToggle={() => { if (item.kind === "group") setExpanded((current) => ({ ...current, [item.group.key]: !item.expanded })); }} onMove={() => undefined} onSelect={() => undefined}>
        {item.kind === "session" ? row(item.entry, sessionSeparated(grouped.rows[index + 1]), `session-row-${item.entry.id}`) : null}
      </OrganizationRowView>;
    }) : rows.map((entry, index) => row(entry, index < rows.length - 1))}
    {empty ? <Text testID="kontor-switch-empty" style={{ ...muted, fontSize: 12, lineHeight: 16, paddingVertical: 10 }}>{empty}</Text> : null}
    {archiving && directory.error ? <Action small label="Retry" accessibilityLabel="Retry reading archived sessions" colors={colors} onPress={() => archiveInventory.retry?.()} /> : null}
    <View style={{ borderTopWidth: 1, borderColor: colors.border, marginTop: 6, paddingTop: 4, gap: 2 }}>
      <View style={{ flexDirection: "row", alignItems: "center", gap: 6, minHeight: 32 }}>
        <Text testID="kontor-switch-count" style={{ ...muted, flex: 1 }}>{unread ? "Total unavailable" : backgroundGap ? `${shownCount} shown · total unavailable` : tree ? groupedCount : `${shownCount} of ${total}`}</Text>
        {hiddenCount > 0 ? <Action small label={tree ? "Show more" : `Show ${hiddenCount} more`}
          accessibilityLabel={tree ? "Show all hidden rows in the open groups" : `Show the other ${hiddenCount} of ${total}`} colors={colors} onPress={() => setRevealed(true)} /> : null}
        {status === "recent" ? <Action small label="Clear recent" accessibilityLabel="Clear recent on this device" colors={colors} onPress={() => clearRecent(hostId)} /> : null}
      </View>
      {saved.ids.length ? <Text style={muted}>{`Saved entries from an earlier version (${saved.ids.length}), visit time and host unknown, are listed under Last visited in Sessions.`}</Text> : null}
      {saved.unreadable ? <Text style={muted}>Saved entries from an earlier version could not be read and are left untouched.</Text> : null}
      {persistence ? <Text style={muted}>{persistence}</Text> : null}
      {unavailable && !project ? <Text testID="kontor-switch-create-status" style={muted}>{unavailable}</Text> : null}
      {!project && connected && create.state.status === "error" ? <Action small label="Refresh options" colors={colors} onPress={() => create.refresh()} /> : null}
    </View>
  </>;
  const list = { testID: "kontor-switch-list", role: "list", accessibilityLabel: `${quickFilterLabel(status)} sessions${query.trim() ? ` matching ${query.trim()}` : ""}` } as const;
  const offered = project && create.state.status === "ready" ? create.state.options.desks[0] : null;
  // The host's popover already scrolls; a second vertical scroller inside it would fight it on touch.
  const sessions = popover ? <View {...list}>{items}</View>
    : <ScrollView {...list} ref={pulseBody} keyboardShouldPersistTaps="handled" scrollEventThrottle={120} onScroll={pulseEvaluate} onLayout={pulseEvaluate} style={{ flexGrow: sidebar ? 1 : 0, flexShrink: 1 }}>{items}</ScrollView>;
  const body = mode === "new"
    ? <NewLsaForm key={lead.key} quickChat={lead.quick} quickTarget={lead.quickTarget} initialSource={lead.source}
      hostId={hostId} colors={colors} compact={compact} hostScrolls={popover} options={create.state} onRefresh={create.refresh} canOpen={canOpen}
      isActive={() => scope === creation.current && scope.open && scope.hostId === hostId}
      isListed={isListed} onOpenCreated={(outcome) => {
        if (outcome.routeNotice) toast.show(outcome.routeNotice);
        const result = onOpenCreated(outcome);
        if (sidebar && result.ok) leaveNew();
        return result;
      }} onCancel={leaveNew} sources={entries.filter(entry => entry.archivedAt === null &&
        (!project || (!!offered && offered.cwd === entry.cwd && offered.lead.ADHOC === entry.workspaceId)))} opened={opened}
      pickerHeight={popover ? (line) => popoverBodyHeight(window.height, compact, line) : undefined}
      header={<><IconButton label="Back to sessions" icon="ChevronLeft" colors={colors} onPress={leaveNew} />{heading}</>} />
    : sessions;
  // Board D1's sticky bar under the list, and the sheets the row menu and the bar open.
  // An unfinished takeover stays reachable here even after its results closed and its archived predecessor left the list.
  const footer = mode === "switch" && selection.selecting ? <SelectionBar count={seats.length} colors={colors} disclosure={takeover.disclosure} hasLimits={takeover.limits} yields={false}
    // F-SHEET-SHORT: a definite pixel bound computed as max(0, round((boundHeight − 12) × 0.45)),
    // where boundHeight is the MEASURED root height the cover frame itself derives from
    // (rootSize.height − 2×margin, anchored-menu.tsx:17; StartSwitchSheet passes it as frameHeight,
    // the composer popover falls back to window.height). 0.45 of it leaves the sheet's fixed chrome
    // above the bar (header, states strip, search, selection header — up to ~0.5 of the frame at the
    // smallest root with doubled text) inside the cover, so the bar's own scroller and the D2-r3
    // rest pin engage instead of the frame clipping the buttons away; the F-SHEET-SHORT and
    // keyboard gates verify it.
    barMaxHeight={Math.max(0, Math.round((boundHeight - 12) * 0.45))}
    takeover={{ unavailable: takeover.unavailable, onPress: takeover.start }} auto={{ unavailable: takeover.auto, onPress: takeover.choose }}
    archive={{ unavailable: archive.disabled ? "Archive waits for the host and any running archive." : null, onPress: archiveSelected }} /> : mode === "switch" ? ops.notice : null;
  const detailsEntry = detailsId === null ? null : entries.find((entry) => entry.id === detailsId) ?? null;
  const details = detailsEntry ? <SwitchDetails capacity={remote ? null : <Capacity hostId={hostId} online={hostStatus === "online"} colors={colors}
      session={{ entry: detailsEntry, entries, onOpen: canOpen && directory.live ? entry => { setDetailsId(null); onOpen(entry); } : undefined }} />}
      entry={detailsEntry} colors={colors} clock={clock} opened={opened.get(detailsEntry.id) ?? null} totals={totals.get(detailsEntry.id) ?? null}
      stale={freshness !== "Live"} onClose={() => setDetailsId(null)} /> : null;
  const layers = <>
    {ops.layer}
    {details}
    {archive.family ? <ArchiveChildrenDialog entry={archive.family} lifecycle={archive.lifecycle} colors={colors} online={hostStatus === "online"} onClose={archive.closeFamily}
      onArchive={(review) => { if (archive.confirmFamily(review)) setRunFamily(true); }} /> : null}
    {bulkOpen ? <BulkArchiveDialog lifecycle={runFamily ? archive.lifecycle : bulkReview.lifecycle} colors={colors} compact={compact} autoRun={runFamily} onFinished={(summary) => toast.show(summary)} onClose={(archived) => {
      // Archived sessions leave the selection; a blocked one stays selected for another review.
      selection.remove(archived); bulkReview.close(); setRunFamily(false);
    }} /> : null}
  </>;
  // The rows, the source picker and Details name each session's working subagents. Archived rows have none, so their list asks for none.
  const counted = (content: ReactNode) => <SubagentScope hostId={hostId} entries={directory.entries} live={directory.live} enabled={!archiving || mode === "new"}>{content}</SubagentScope>;
  // The outer provider is the conservative fallback for every descendant the per-row gate does not wrap
  // (source-picker rows, mode bodies). On the web each mark observes its own viewport; on native an
  // unmeasured descendant is not known visible, so it stays static.
  if (remote) {
    return { label: "Server sessions", footer: null, overlay, dismiss, beforeDismiss, header: <View style={{ gap: 6, paddingBottom: 4 }}>
      {installation === "" && hostStatus === "online" ? <Action small colors={colors} label="Retry Kontor connection" onPress={() => setCheck(n => n + 1)} /> : null}
      {tools}
    </View>, body: <SessionPulseContext.Provider value={{ live: directory.live, visible: Platform.OS === "web" }}>
      {counted(<><View testID="kontor-remote-sessions" style={{ flexGrow: 1, flexShrink: 1, minHeight: 0 }}>{sessions}</View>{details}</>)}
    </SessionPulseContext.Provider> };
  }
  if (pendingHost || (folder && !project)) {
    return { label: "Kontor host", header: <View style={{ alignItems: "flex-end" }}>{newLead}</View>, footer: null, overlay: null, dismiss, beforeDismiss, body:
      <View style={{ gap: 8, padding: 10 }}>
        <Text style={{ color: colors.foregroundMuted }}>{pendingHost ? "Checking the Kontor host…" :
          sameHost ? "Saved project unavailable on this host." : unavailable}</Text>
        <Action label="Open Kontor" colors={colors} onPress={onOverview} />
        {!pendingHost ? <Action label="Retry" colors={colors} onPress={() => setCheck(n => n + 1)} /> : null}
      </View> };
  }
  if (panel) {
    const content = <ProjectPanel initial={panel} state={organization.state} hostId={hostId} online={hostStatus === "online"} colors={colors}
      onSelectServer={popover ? undefined : id => { setPanel(null); if (sidebar) selectSessionServer(id); else openSessionServer(id, hostId); }}
      onDesk={!project ? () => { setPanel(null); startNew(); } : undefined}
      onClose={id => {
        setPanel(null);
        if (id && (panel === "chat" || panel === "lead")) setRequested({ id, quick: panel === "chat" });
      }} />;
    return { label: "Projects", header: null, body: popover ? content :
      <ScrollView keyboardShouldPersistTaps="handled" contentContainerStyle={{ padding: 5, paddingBottom: 20 }}>{content}</ScrollView>,
      footer: null, overlay: null, dismiss: () => setPanel(null), beforeDismiss };
  }
  return { label: mode === "switch" && selection.selecting ? "Select sessions" : headingTitle, header, body: <SessionPulseContext.Provider value={{ live: directory.live, visible: Platform.OS === "web" }}>{counted(<>{body}{layers}</>)}</SessionPulseContext.Provider>, footer, overlay: mode === "switch" ? overlay : null, dismiss, beforeDismiss };
}

/** Board C1's Details for a switcher row: its full values, read-only. Kontor's own Details adds placement, plan and retirement. */
function SwitchDetails({ capacity, entry, colors, clock, opened, totals, stale, onClose }: {
  capacity: ReactNode; entry: DirectoryEntry; colors: Colors; clock: Clock; opened: number | null; totals: SessionTotals | null; stale: boolean; onClose: () => void;
}) {
  return <OperationSheet testID="kontor-switch-details" title="Details" subtitle={entry.title} colors={colors} onClose={onClose}
    footer={<SheetFooter colors={colors} secondary={{ testID: "kontor-switch-details-close", label: "Close", accessibilityLabel: `Close details: ${entry.title}`, onPress: onClose }} />}>
    <SessionDetailSection title="Session" colors={colors} values={[{ label: "Title", value: entry.title }, { label: "Session ID", value: entry.id }, ...rowTimeLines(entry, opened, clock)]} />
    {capacity}
    <SessionUsageLines entry={entry} colors={colors} stale={stale} />
    <SessionDetailSection title="Session totals" values={[totalsDetail(totals)]} colors={colors} />
    <SessionNativeDetails entry={entry} colors={colors} />
    <SessionMetadataGuide entry={entry} colors={colors} />
  </OperationSheet>;
}

/** The Kontor screen's sheet around the shared body; closing it returns focus to its trigger. */
export function StartSwitchSheet({ anchor, root, rootSize, onClose, ...props }: Omit<StartSwitchProps, "popover"> & { anchor: RefObject<View | null>; root: RefObject<View | null>; rootSize: MenuSize }) {
  const { label, header, body, footer, overlay, dismiss, beforeDismiss } = useStartSwitch({ ...props, root, rootSize, frameHeight: rootSize.height, onClose: () => { onClose(); setTimeout(() => focusControl(anchor.current), 0); } });
  return <><AnchoredMenu testID="kontor-switch-sheet" dialog anchor={anchor} root={root} rootSize={rootSize} colors={props.colors} label={label} beforeDismiss={beforeDismiss} onClose={dismiss}
    placement={props.compact ? { align: "stretch", width: 0, cover: true } : { align: "end", width: 420, maxHeight: 640 }} header={header}>
    {body}
    {footer}
  </AnchoredMenu>{overlay}</>;
}

/**
 * The composer pill's popover: the same body inside the host's popover or bottom sheet. A plugin popover gets no
 * session navigation, so each open is handed once to the Kontor screen, which opens it by exact ID (`openHandOff`).
 * Whether this app lets plugins open sessions is the screen's to say, so rows stay openable here.
 */
export type StartSwitchPopoverProps = PluginHostProps & {
  /** Paseo's composer pill popover passes the agent and workspace without the button's `context` union. */
  context?: "agent" | "workspace";
  workspaceId: string;
  agentId?: string;
  close(): void;
  openScreen: (input: PluginOpenScreenInput) => void;
  screenId: string;
  summaryAttachmentAvailable?: boolean;
};
export function StartSwitchPopover(props: StartSwitchPopoverProps) {
  const { host, theme, layout, workspaceId, close, openScreen, screenId } = props;
  const hostStatus = useHosts().find((candidate) => candidate.serverId === host.id)?.status ?? "offline";
  // Reads the shared directory as it is; the switcher asks for archived sessions itself while Archived is chosen.
  const directory = useSessionDirectory({ hostId: host.id, hostStatus });
  const toast = useToast();
  const viewOpened = useRef(false);
  // Late native-open acknowledgements belong only to their original mounted host.
  const openingOwner = useRef({ hostId: host.id, mounted: true });
  openingOwner.current.hostId = host.id;
  useEffect(() => { openingOwner.current.mounted = true; return () => { openingOwner.current.mounted = false; }; }, [host.id]);
  const go = (key: string, closeAfter = true): string | null => {
    try { openScreen({ screenId, params: { target: key } }); }
    catch (error) { withdrawHandOff(key); return errorText(error) || "Paseo could not open Kontor."; }
    if (closeAfter) close();
    return null;
  };
  const handOff = (target: HandOffTarget) => {
    const opensPage = target.kind === "overview" || target.kind === "view";
    if (opensPage && viewOpened.current) return null;
    if (opensPage) viewOpened.current = true;
    const failure = go(handOffOpen(host.id, target), target.kind !== "takeover");
    if (failure && opensPage) viewOpened.current = false;
    return failure;
  };
  const report = (failure: string | null) => { if (failure) toast.error(failure); };
  const root = useRef<View | null>(null), [rootSize, setRootSize] = useState<MenuSize>({ width: 0, height: 0 });
  const { header, body, footer, overlay } = useStartSwitch({ root, rootSize, compact: layout.compact, colors: theme.colors, hostId: host.id, hostStatus, directory: directory.state, canOpen: true,
    onOpen: (entry) => report(handOff({ kind: "session", agentId: entry.id, ...(entry.archivedAt === null ? {} : { archived: entry }) })),
    onOverview: () => report(handOff({ kind: "overview" })),
    onShowView: (view) => report(handOff({ kind: "view", ...view })),
    onOpenTakeover: (outcome) => {
      if (!openingOwner.current.mounted || openingOwner.current.hostId !== host.id) return { ok: false, reason: "navigation", message: "The original host view changed before the replacement could open." };
      const failure = handOff({ kind: "takeover", outcome, onOpened: (result) => {
        if (openingOwner.current.mounted && openingOwner.current.hostId === host.id && result.ok) close();
      } });
      return failure ? { ok: false, reason: "navigation", message: failure } : { ok: true, handoff: true };
    },
    onOpenCreated: (outcome) => {
      const failure = handOff({ kind: "created", outcome });
      return failure ? { ok: false, reason: "navigation", message: failure } : { ok: true, handoff: true };
    },
    // The composer pill always belongs to one agent; Paseo 0.22 hands its id in the popover props without `context`.
    onClose: close, initialScope: { workspaceId }, popover: true,
    currentId: props.context === undefined || props.context === "agent" ? props.agentId ?? null : null, currentWorkspaceId: workspaceId });
  return <ControlHelpProvider colors={theme.colors}><View ref={root} collapsable={false} testID="kontor-switch-popover" onLayout={({ nativeEvent: { layout: { width, height } } }) => setRootSize({ width, height })}
    // A short list leaves Filter's popover too little room of its own.
    style={{ gap: 4, minHeight: overlay ? 400 : undefined }}>{header}{body}{footer}<SummaryAttachmentHelp available={props.summaryAttachmentAvailable ?? false} colors={theme.colors} />{overlay}</View></ControlHelpProvider>;
}

/** Open and the shared archive X have independent hit areas; the action is never nested in Open. */
export function SwitchRowItem({ row, colors, tall, onPress, role = "menuitem", action }: { row: SwitchRow; colors: Colors; tall: boolean; onPress: () => void; role?: "menuitem" | "button"; action?: ReactNode }) {
  return <View style={{ flexDirection: "row", alignItems: "center" }}><Pressable testID={`kontor-switch-row-${row.entry.id}`} role={role} accessibilityLabel={`${row.entry.title}, ${row.detail}`} onPress={onPress}
    style={({ pressed, hovered, focused }: { pressed: boolean; hovered?: boolean; focused?: boolean }) => ({ minHeight: tall ? 44 : 36, flexDirection: "row", alignItems: "flex-start", gap: 8, paddingHorizontal: 10, paddingVertical: 6, borderRadius: 5,
      flex: 1, minWidth: 0, backgroundColor: pressed || hovered || focused ? colors.surface2 : undefined })}>
    <SessionStateMarker state={sessionState(row.entry)} colors={colors} session />
    <View style={{ flex: 1, minWidth: 0 }}>
      <Text numberOfLines={2} style={{ color: colors.foreground, fontSize: 13 }}>{row.entry.title}</Text>
      <Text numberOfLines={1} style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16, marginTop: 2 }}>{row.detail}</Text>
    </View>
  </Pressable>{action}</View>;
}

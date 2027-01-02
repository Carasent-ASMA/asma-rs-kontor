import { SUMMARY_ATTACHMENT_UNAVAILABLE } from "../client/summary-attachments";
import { Fragment, isValidElement, type ReactElement, type ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { CreateOptions, CreateOutcome } from "../shared/session-create";
import type { DirectoryEntry, DirectoryState } from "../client/session-directory";

type HookStore = { slots: unknown[]; deps: (readonly unknown[] | undefined)[]; cleanups: (void | (() => void))[] };
const model = vi.hoisted(() => ({
  slots: [] as unknown[], cursor: 0, effect: 0, deps: [] as (readonly unknown[] | undefined)[],
  cleanups: [] as (void | (() => void))[],
  /** Each drawn child's own hook slots, kept across renders as React keeps a mounted instance's state. */
  stores: {} as Record<string, HookStore>,
  rpc: {} as Record<string, ReturnType<typeof vi.fn>>,
  operationCallbacks: [] as Array<{ onOpenTakeover?: (outcome: import("../shared/session-lifecycle").TakeoverOutcome) => import("../client/session-actions").OpenSessionResult }>,
  focusControl: vi.fn(), list: vi.fn(),
  workspaces: [] as { id: string; hostId: string; projectRootPath: string }[],
  platform: "web",
  hosts: [] as { serverId: string; label: string; status: string }[],
  toast: { error: vi.fn(), show: vi.fn() },
  directory: null as unknown as DirectoryState,
  /** What a mount that asks for archived sessions reads; the shared directory when null. */
  archive: null as DirectoryState | null, retry: vi.fn(),
  directoryArgs: [] as object[],
  settings: null as unknown as { status: string; values?: object; revision?: string; save: ReturnType<typeof vi.fn> },
  copyText: vi.fn(async (_text: string) => {}),
  useState<T>(initial: T | (() => T)): [T, (next: T | ((previous: T) => T)) => void] {
    const slots = this.slots, index = this.cursor++;
    if (!(index in slots)) slots[index] = typeof initial === "function" ? (initial as () => T)() : initial;
    return [slots[index] as T, (next) => { slots[index] = typeof next === "function" ? (next as (previous: T) => T)(slots[index] as T) : next; }];
  },
  /** Runs an effect when its dependencies change, as React would after a render. */
  useEffect(effect: () => void | (() => void), deps?: readonly unknown[]) {
    const index = this.effect++, previous = this.deps[index];
    if (previous && deps && deps.length === previous.length && deps.every((value, at) => Object.is(value, previous[at]))) return;
    this.cleanups[index]?.();
    this.deps[index] = deps;
    this.cleanups[index] = effect();
  },
  unmount() { this.cleanups.forEach((cleanup) => cleanup?.()); this.cleanups = []; },
  /** Draws a child on its own hook store, then returns to the caller's. */
  scoped<T>(key: string, draw: () => T): T {
    const outer = { slots: this.slots, cursor: this.cursor, deps: this.deps, effect: this.effect, cleanups: this.cleanups };
    const store = this.stores[key] ??= { slots: [], deps: [], cleanups: [] };
    Object.assign(this, { slots: store.slots, cursor: 0, deps: store.deps, effect: 0, cleanups: store.cleanups });
    try { return draw(); } finally { Object.assign(this, outer); }
  },
}));
vi.mock("react", async (original) => ({ ...await original<typeof import("react")>(),
  useState: <T,>(initial: T | (() => T)) => model.useState(initial),
  useRef: <T,>(initial: T) => model.useState(() => ({ current: initial }))[0],
  useEffect: (effect: () => void | (() => void), deps?: readonly unknown[]) => model.useEffect(effect, deps),
  useLayoutEffect: (effect: () => void | (() => void), deps?: readonly unknown[]) => model.useEffect(effect, deps),
  useCallback: <T,>(callback: T) => callback,
  useMemo: <T,>(factory: () => T) => factory(),
  useContext: () => undefined,
  useSyncExternalStore: <T,>(_subscribe: unknown, read: () => T) => read() }));
vi.mock("react-native", () => ({ Easing: { linear: (t: number) => t, cubic: (t: number) => t, out: (easing: (t: number) => number) => easing }, Platform: { get OS() { return model.platform; } }, useWindowDimensions: () => ({ width: 390, height: 844, fontScale: 1 }), ScrollView: "ScrollView", View: "View", Text: "Text",
  Pressable: "Pressable", Image: "Image", PanResponder: { create: (config: Record<string, (event: never, gesture: never) => unknown>) => {
    const call = (name: string, event: unknown, gesture?: unknown) => {
      const handler = config[name] as ((event: unknown, gesture?: unknown) => unknown) | undefined;
      return handler?.(event, gesture);
    };
    return { panHandlers: {
      onMoveShouldSetResponderCapture: (event: unknown, gesture?: unknown) => Boolean(call("onMoveShouldSetPanResponderCapture", event, gesture)),
      onResponderGrant: (event: unknown, gesture?: unknown) => { call("onPanResponderGrant", event, gesture); },
      onResponderMove: (event: unknown, gesture?: unknown) => { call("onPanResponderMove", event, gesture); },
      onResponderRelease: (event: unknown, gesture?: unknown) => { call("onPanResponderRelease", event, gesture); },
      onResponderEnd: (event: unknown) => { call("onPanResponderEnd", event); },
      onResponderTerminate: (event: unknown) => { call("onPanResponderTerminate", event); },
    } };
  } }, BackHandler: { addEventListener: () => ({ remove() {} }) },
  AccessibilityInfo: { isReduceMotionEnabled: () => Promise.resolve(false), addEventListener: () => ({ remove() {} }) },
  Animated: {
    Value: class { value: number; constructor(value: number) { this.value = value; } setValue(value: number) { this.value = value; } stopAnimation() {} },
    View: "Animated.View",
    timing: (value: { setValue(value: number): void }, config: { toValue: number }) => ({ start: () => { value.setValue(config.toValue); } }),
    parallel: (animations: Array<{ start(): void }>) => ({ start: () => { for (const animation of animations) animation.start(); } }),
  } }));
vi.mock("@getpaseo/plugin/client", () => ({ useRpc: (contract: { name: string }) => model.rpc[contract.name], useHosts: () => model.hosts,
  useWorkspaces: ({ hosts, where }: { hosts: string[]; where: (workspace: typeof model.workspaces[number]) => boolean }) =>
    model.workspaces.filter(w => hosts.includes(w.hostId) && where(w)).map(({ id, hostId }) => ({ id, hostId })),
  useSettings: () => model.settings, getPaseoClient: () => ({ agents: { list: model.list } }) }));
vi.mock("@getpaseo/plugin/client/react-native", () => ({ TextInput: "TextInput", Icon: "Icon", ScrollView: "ScrollView", useToast: () => model.toast,
  Modal: Object.assign(function Modal() { return null; }, { Content: function ModalContent() { return null; } }), copyText: (text: string) => model.copyText(text) }));
vi.mock("../client/mobile-filters", () => ({ focusControl: model.focusControl }));
vi.mock("../client/use-session-directory", () => ({ useSessionDirectory: (args: { includeArchived?: boolean }) => { model.directoryArgs.push(args); return { state: args.includeArchived && model.archive || model.directory, refresh: () => {}, retry: model.retry }; } }));

import { SessionPulseContext } from "../client/session-state-marker";
import { createAvailability, popoverBodyHeight, StartSwitchPopover, StartSwitchSheet, switchList, switchRows, useStartSwitch } from "../client/start-switch-sheet";
import { SelectionBar } from "../client/session-selection";
import { TAKEOVER_EFFECTS } from "../client/session-takeover";
import { NewLsaForm } from "../client/new-lsa-form";
import { DenseSessionRow } from "../client/dense-session-row";
import { SubagentScope } from "../client/session-subagents";
import { OrganizationRowView } from "../client/organization-row";
vi.mock("../client/session-operations", async original => {
  const actual = await original<typeof import("../client/session-operations")>();
  return { ...actual, useSessionOperations: (props: Parameters<typeof actual.useSessionOperations>[0]) => { model.operationCallbacks.push(props); return actual.useSessionOperations(props); } };
});

import { openHandOff, takeHandOff, withdrawHandOff, type OpenSessionResult, type SessionNavigation } from "../client/session-actions";
import { AnchoredMenu } from "../client/anchored-menu";
import { ArchiveChildrenDialog } from "../client/archive-children";
import { BulkArchiveDialog } from "../client/bulk-archive";
import { SwipeToArchive } from "../client/swipe-archive";
import { configureRecentStorage, recentRows, recordVisit, readRecent } from "../client/recent-sessions";
import { configureSessionGroupOrderStorage, GROUP_ORDER_STORAGE_KEY, moveGroup, readSessionGroupOrder, saveSessionGroupOrder, STANDARD_GROUP_ORDER } from "../client/session-group-order";
import { QUICK_FILTER_MEANINGS, quickFilterLabel } from "../client/mobile-quick-filter-options";
import { startSwitchCounts, type SwitchView } from "../client/session-state-shortcuts";
import { matchesQuery, matchesStatus } from "../client/session-view";
import { Action, CONTROL_HEIGHT, IconButton } from "../client/page-controls";
import { ProjectChip, ProjectPanel } from "../client/project-panel";
import { SessionActionsMenu, type SessionAction } from "../client/session-actions-menu";
import { SessionLayoutControl } from "../client/session-layout-control";
import type { OrganizationGroup } from "../client/session-organization";
import { joinInstallations } from "../client/installations";
import { selectSessionServer, ServerChoices, sessionServer } from "../client/session-server";
import { setGoals } from "../client/goal-store";
import { GoalQuestion } from "../client/goal-control";
import { sessionEntry } from "./session-fixtures";
import { DEFAULT_RECOVERY_TARGET, type LifecycleRow } from "../shared/session-lifecycle";
import { DEFAULT_ORGANIZATION_SETTINGS } from "../shared/organization";
import { UNSUPPORTED } from "../shared/session-navigator";

type Element = ReactElement<Record<string, unknown>>;
/** Function components drawn in place, each on its own hook store, so their controls and labels are visible. */
const DRAWN = ["SwitchStrip", "StateToolbar", "MorePanel", "DeviceNote", "DenseSessionRow", "SessionActionsMenu", "ActionRow", "OrganizationRowView", "SwitchDetails", "SessionDetailSection"];
const drawn = new WeakMap<object, ReactNode>();
function elements(value: ReactNode): Element[] {
  if (Array.isArray(value)) return value.flatMap(elements);
  if (!isValidElement<Record<string, unknown>>(value)) return [];
  if (value.type === Fragment) return elements(value.props.children as ReactNode);
  const type = value.type as string | ((props: object) => ReactNode);
  if (typeof type === "function" && DRAWN.includes(type.name)) {
    if (!drawn.has(value)) drawn.set(value, model.scoped(`${type.name}:${value.key ?? (value.props.entry as DirectoryEntry | undefined)?.id ?? ""}`, () => type(value.props)));
    return [value, ...elements(drawn.get(value))];
  }
  return [value, ...elements(value.props.children as ReactNode), ...elements(value.props.header as ReactNode)];
}
const text = (tree: Element[]) => tree.filter((node) => node.type === "Text").map((node) => [node.props.children].flat(Infinity).join("")).join("\n");
const byTestId = (tree: Element[], id: string) => tree.find((node) => node.props.testID === id);
const action = (tree: Element[], label: string) => tree.find((node) => node.type === Action && node.props.label === label);
const press = (node: Element | undefined) => (node!.props.onPress as () => void)();
/** The state toolbar's drawn row, which measures itself. */
const stateRow = (tree: Element[]) => tree.find((node) => node.props.testID === "kontor-switch-states" && node.props.onLayout)!;
/** Lays the state toolbar out at `width`, as its container measures it, and draws again. */
const measure = (view: { tree: Element[]; render(): unknown }, width: number) => { (stateRow(view.tree).props.onLayout as (event: object) => void)({ nativeEvent: { layout: { width } } }); view.render(); };
/** The drawn subtree under a testID, such as one session row. */
const within = (tree: Element[], id: string) => elements(byTestId(tree, id));
const rowIds = (tree: Element[]) => tree.filter((node) => node.type === DenseSessionRow).map((node) => (node.props.entry as DirectoryEntry).id);
const topGroups = (tree: Element[]) => tree.filter((node) => node.type === OrganizationRowView && (node.props.row as { kind: string }).kind === "group"
  && (node.props.row as { readonly group: OrganizationGroup }).group.depth === 0)
  .map((node) => (node.props.row as { readonly group: OrganizationGroup }).group);
const groupHeader = (tree: Element[], label: string) => {
  const node = tree.find((candidate) => candidate.type === OrganizationRowView && (candidate.props.row as { kind: string }).kind === "group"
    && (candidate.props.row as { readonly group: OrganizationGroup }).group.depth === 0
    && (candidate.props.row as { readonly group: OrganizationGroup }).group.label === label)!;
  return elements(node).find((child) => child.props["aria-expanded"] !== undefined)!;
};
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

const NOW = Date.parse("2026-10-22T12:00:00.000Z");
const OPEN_ONLY = "You can open sessions on this server. To start or change them, install or update Kontor there.";
const COLORS = { surface0: "#fff", surface1: "#eee", surface2: "#ddd", foreground: "#111", foregroundMuted: "#555", border: "#aaa", accent: "#00f", accentForeground: "#fff", statusSuccess: "#080", statusWarning: "#850", statusDanger: "#b00" } as never;
const OPTIONS: CreateOptions = {
  enabled: true, disabledReason: null, pending: null, notes: [], catalogProjectId: "prj-adam", issues: [], jiraProblem: null,
  desks: [{ projectId: "prj-adam", project: "DESK • ADAM", desk: "ADAM", kind: "adam", cwd: "/fixtures/adam", lead: { ADHOC: "wks-adhoc", LSA: "wks-lsa", TPM: "wks-tpm" } }],
  providers: [{ id: "codex", label: "Codex", status: "ready", available: true, note: null, persona: "supported", defaultModel: "gpt-6-astra", defaultMode: "auto",
    models: [{ id: "gpt-6-astra", label: "GPT-6 Astra", efforts: [], defaultEffort: null }], modes: [{ id: "auto", label: "Default permissions", dangerous: false }] }],
  profile: { name: "lsa", provider: "codex", model: "gpt-6-astra", modeId: "auto", effort: null },
};
const outcome = (state: CreateOutcome["state"], patch: Partial<CreateOutcome> = {}): CreateOutcome => ({ requestId: "00000000-0000-4000-8000-000000000001", state, title: "LSA • ADHOC • Route review",
  agentId: state === "verified" || state === "differences" ? "agent-new" : null, workspaceId: "wks-adhoc", message: `Fixture ${state}.`, differences: [], persona: "supported", checkedAt: "2026-10-22", ...patch });
const prompted = (id: string, at: number, overrides: Parameters<typeof sessionEntry>[1] = {}) => ({ ...sessionEntry(id, overrides), lastUserMessageAt: new Date(at).toISOString() });
const directory = (entries: DirectoryEntry[], live = true): DirectoryState => ({ entries, status: "ready", live, lastUpdatedAt: NOW, error: null, staleReason: null, pages: 1, includeArchived: false });
const complete = (entries: DirectoryEntry[]): DirectoryState => ({ ...directory(entries), inventoryComplete: true });
const firstPage = (entries: DirectoryEntry[]): DirectoryState => ({ ...directory(entries), status: "loading", live: false, lastUpdatedAt: null, inventoryComplete: false, source: "direct" });
const reconnected = (entries: DirectoryEntry[]): DirectoryState => ({ ...complete(entries), status: "stale", live: false, inventoryComplete: false, source: "direct" });
/** 23 running sessions, two of them Billing; one idle and one archived. */
const RUNNING = [
  ...Array.from({ length: 21 }, (_, index) => sessionEntry(`run-${index}`, { status: "running", title: `Route review ${index}` })),
  sessionEntry("billing-1", { status: "running", title: "Billing fix" }), sessionEntry("billing-2", { status: "running", title: "Billing audit" }),
  sessionEntry("idle", { title: "Route review idle" }), sessionEntry("archived", { status: "running", title: "Billing archived", archivedAt: "2026-10-22" }),
];

/** 25 "Route review N" sessions, Billing and an archived Route review; only agent-3, agent-17, agent-24, Billing and the archive were visited, agent-3 last. */
function visitedRoutes(): DirectoryEntry[] {
  const entries = Array.from({ length: 25 }, (_, index) => sessionEntry(`agent-${index}`, { title: `Route review ${index}` }));
  entries.push(sessionEntry("agent-other", { title: "Billing" }), sessionEntry("agent-archived", { title: "Route review old", archivedAt: "2026-10-22" }));
  ["agent-24", "agent-17", "agent-archived", "agent-other", "agent-3"].forEach((id, index) => recordVisit("host-a", id, NOW - (5 - index) * 60_000));
  return entries;
}

beforeEach(async () => {
  // A pick from the open grid returns focus on the next tick (ASMA-8851-D3); let a synchronous test's pending focus land before the count resets.
  await settle();
  model.unmount();
  model.slots = []; model.cursor = 0; model.effect = 0; model.deps = []; model.stores = {};
  model.focusControl.mockClear();
  model.list.mockReset().mockResolvedValue({ pageInfo: {} });
  model.workspaces = [];
  model.platform = "web";
  model.hosts = [{ serverId: "host-a", label: "Host A", status: "online" }];
  model.toast = { error: vi.fn(), show: vi.fn() };
  model.directoryArgs = []; model.directory = directory([]); model.archive = null; model.retry.mockClear();
  model.settings = { status: "ready", values: DEFAULT_ORGANIZATION_SETTINGS, revision: "rev-1", save: vi.fn(async () => true) };
  model.copyText = vi.fn(async () => {});
  withdrawHandOff();
  // The navigator's own owners are absent here, as on a host without them: every capability names why.
  model.rpc = { "sessions.create-options": vi.fn(async () => OPTIONS), "sessions.create": vi.fn(), "sessions.create-check": vi.fn(),
    "sessions.navigator-capabilities": vi.fn(async () => UNSUPPORTED), "sessions.usage-totals": vi.fn(async () => ({})) };
  configureRecentStorage(null);
  configureSessionGroupOrderStorage(null);
});

describe("project root editor", () => {
  const folder = (key: string) => "folder:" + key.repeat(64);
  const selected = { id: folder("a"), name: "ASMA", path: "/work/catalog", icon: "Building2", color: "#75bb8b" };
  const other = { ...selected, id: folder("b"), name: "Garden", path: "/work/garden" };
  const library = { hostId: "host-a", selected: selected.id, projects: [selected, other], roots: ["/work"], ignored: ["/skip"] };
  function panel(initial: "choose" | "chat" | "lead" = "choose") {
    const onClose = vi.fn();
    const verify = model.rpc["projects.folder"] = vi.fn(async () => ({ id: folder("c"), path: "/new" }));
    model.settings.values = { ...DEFAULT_ORGANIZATION_SETTINGS, projectLibrary: library };
    const render = (online = true) => {
      model.cursor = model.effect = 0;
      return elements(ProjectPanel({ colors: COLORS, hostId: "host-a", online, initial, onClose,
        state: model.settings as unknown as Parameters<typeof ProjectPanel>[0]["state"] }));
    };
    const input = () => render().find(n => n.props.accessibilityLabel === "Project root folder")!;
    const change = (path: string) => (input().props.onChangeText as (path: string) => void)(path);
    const edit = (name: string) => press(render().find(n => n.type === IconButton && n.props.label === "Edit " + name));
    const save = (label = "Save project") => (action(render(), label)!.props.onPress as () => Promise<void>)();
    return { render, input, edit, change, verify, save, onClose };
  }

  it.each(["choose", "chat", "lead"] as const)("shows a pencil per project in %s and keeps an alias on the selected project", async initial => {
    const p = panel(initial);
    expect(p.render().filter(n => n.props.icon === "Pencil").map(n => n.props.label)).toEqual(["Edit ASMA", "Edit Garden"]);
    expect(action(p.render(), "Manage projects")).toBeUndefined();
    p.edit("ASMA");
    expect(p.input().props).toMatchObject({ editable: true, value: selected.path });
    expect(model.settings.save).not.toHaveBeenCalled();
    const alias = { id: folder("c"), aliasId: folder("d"), path: "/physical/catalog" };
    p.verify.mockResolvedValue(alias);
    await p.save();
    expect(p.verify).toHaveBeenCalledExactlyOnceWith({ hostId: "host-a", path: selected.path, action: "verify" });
    expect(model.settings.save).not.toHaveBeenCalled();
    expect(p.render().some(n => [n.props.children].flat().includes(alias.path))).toBe(true);
    await p.save("Use new root and save");
    expect(p.verify).toHaveBeenCalledTimes(2);
    expect(model.settings.save).toHaveBeenCalledExactlyOnceWith({ ...DEFAULT_ORGANIZATION_SETTINGS,
      projectLibrary: { ...library, selected: alias.aliasId, projects: [{ ...selected, id: alias.aliasId }, other] } }, "rev-1");
    expect(p.onClose).toHaveBeenCalledExactlyOnceWith(undefined);
    expect(model.rpc["sessions.create"]).not.toHaveBeenCalled();
  });

  it.each(["direct", "workspacePath"] as const)
  ("saves an old-form %s project with its new-form ID without treating the folder as replaced", async kind => {
    const p = panel();
    const linked = { ...selected, path: "/volume/catalog", workspacePath: selected.path };
    if (kind === "workspacePath") model.settings.values = { ...DEFAULT_ORGANIZATION_SETTINGS,
      projectLibrary: { ...library, projects: [linked, other] } };
    p.edit("ASMA");
    if (kind === "direct") expect(p.input().props.value).toBe(selected.path);
    else expect(p.input().props.value).toBe(linked.path);
    const root = kind === "direct"
      ? { path: selected.path, id: folder("c"), matchingIds: [selected.id] }
      : { path: linked.path, id: folder("d"), matchingIds: [selected.id] };
    const newId = kind === "direct" ? folder("c") : folder("e");
    const migrated = { ...root, aliasId: newId };
    p.verify.mockResolvedValue(root);
    if (kind === "workspacePath") p.verify.mockResolvedValueOnce(root).mockResolvedValueOnce(migrated);
    await p.save();
    expect(model.settings.save).toHaveBeenCalledExactlyOnceWith({ ...DEFAULT_ORGANIZATION_SETTINGS,
      projectLibrary: { ...library, selected: newId,
        projects: [kind === "direct" ? { ...selected, id: newId } : { ...linked, id: newId }, other] } }, "rev-1");
    expect(p.onClose).toHaveBeenCalledExactlyOnceWith(undefined);
  });

  it("keeps the old workspace for an old-form alias project and saves its new alias ID", async () => {
    const p = panel();
    p.edit("ASMA");
    p.change("/volume/catalog");
    const root = { path: "/volume/catalog", id: folder("d"), matchingIds: [selected.id] };
    p.verify.mockResolvedValueOnce(root);
    await p.save();
    expect(model.settings.save).not.toHaveBeenCalled();
    expect(p.render().some(n => [n.props.children].flat().includes(selected.path))).toBe(true);
    const alias = { ...root, aliasId: folder("e") };
    p.verify.mockResolvedValueOnce(root).mockResolvedValueOnce(alias);
    await p.save("Keep workspace");
    expect(text(p.render())).not.toContain("must point to the same folder");
    expect(model.settings.save).toHaveBeenCalledExactlyOnceWith({ ...DEFAULT_ORGANIZATION_SETTINGS,
      projectLibrary: { ...library, selected: folder("e"),
        projects: [{ ...selected, id: folder("e"), path: root.path, workspacePath: selected.path }, other] } }, "rev-1");
    expect(p.onClose).toHaveBeenCalledExactlyOnceWith(undefined);
  });

  it("never treats a saved canonical ID alone as the workspace alias", async () => {
    const p = panel();
    const saved = { ...selected };
    model.settings.values = { ...DEFAULT_ORGANIZATION_SETTINGS,
      projectLibrary: { ...library, projects: [saved, other] } };
    p.edit("ASMA");
    p.change("/volume/catalog");
    const offered = { path: "/volume/catalog", id: folder("d"), matchingIds: [saved.id] };
    p.verify.mockResolvedValueOnce(offered);
    await p.save();
    expect(model.settings.save).not.toHaveBeenCalled();
    // The saved project now carries the checked folder's canonical ID, not its alias ID.
    saved.id = offered.id;
    const root = { path: "/volume/catalog", id: offered.id, matchingIds: [saved.id] };
    const alias = { ...root, aliasId: folder("e") };
    p.verify.mockResolvedValueOnce(root).mockResolvedValueOnce(alias);
    await p.save("Keep workspace");
    expect(text(p.render())).toContain("must point to the same folder");
    expect(model.settings.save).not.toHaveBeenCalled();
  });

  it("offers to retain the existing workspace when the operator enters its direct root", async () => {
    const p = panel();
    p.edit("ASMA"); p.change("/volume/catalog");
    const root = { path: "/volume/catalog", id: folder("d"), matchingIds: [selected.id] };
    p.verify.mockResolvedValue(root);
    await p.save();
    expect(model.settings.save).not.toHaveBeenCalled();
    expect(p.render().some(n => [n.props.children].flat().includes(selected.path))).toBe(true);
    const alias = { ...root, aliasId: selected.id };
    p.verify.mockResolvedValueOnce(root).mockResolvedValueOnce(alias);
    await p.save("Keep workspace");
    expect(model.settings.save).toHaveBeenCalledExactlyOnceWith({ ...DEFAULT_ORGANIZATION_SETTINGS, projectLibrary:
      { ...library, projects: [{ ...selected, path: root.path, workspacePath: selected.path }, other] } }, "rev-1");
    expect(model.rpc["sessions.create"]).not.toHaveBeenCalled();
  });

  it("does not bind a moved workspace or silently accept a changed destination", async () => {
    const p = panel();
    p.edit("ASMA"); p.change("/volume/catalog");
    const root = { path: "/volume/catalog", id: folder("d"), matchingIds: [selected.id] };
    p.verify.mockResolvedValue(root);
    await p.save();
    const moved = { ...root, path: "/elsewhere", aliasId: selected.id };
    p.verify.mockResolvedValueOnce(root).mockResolvedValueOnce(moved);
    await p.save("Keep workspace");
    expect(model.settings.save).not.toHaveBeenCalled();
    expect(text(p.render())).toContain("same folder");
    await p.save("Use root only");
    expect(model.settings.save).toHaveBeenCalledExactlyOnceWith({ ...DEFAULT_ORGANIZATION_SETTINGS, projectLibrary:
      { ...library, selected: root.id, projects: [{ ...selected, id: root.id, path: root.path }, other] } }, "rev-1");
  });

  it("requires a new choice if the direct root changes before saving", async () => {
    const p = panel();
    p.edit("ASMA"); p.change("/volume/catalog");
    const root = { path: "/volume/catalog", id: folder("d"), matchingIds: [selected.id] };
    p.verify.mockResolvedValueOnce(root);
    await p.save();
    p.verify.mockResolvedValueOnce({ path: root.path, id: folder("e") });
    await p.save("Keep workspace");
    expect(text(p.render())).toContain("root folder changed");
    expect(action(p.render(), "Keep workspace")).toBeUndefined();
    expect(model.settings.save).not.toHaveBeenCalled();
  });

  it("rechecks both paths and lets the operator disconnect an existing workspace", async () => {
    const p = panel();
    const root = { path: "/volume/catalog", id: folder("d"), matchingIds: [selected.id] };
    const alias = { ...root, aliasId: selected.id };
    const linked = { ...selected, path: root.path, workspacePath: selected.path };
    model.settings.values = { ...DEFAULT_ORGANIZATION_SETTINGS, projectLibrary: { ...library, projects: [linked, other] } };
    p.edit("ASMA");
    expect(p.input().props.value).toBe(root.path);
    p.verify.mockResolvedValueOnce(root).mockResolvedValueOnce(alias);
    await p.save();
    expect(p.verify.mock.calls).toHaveLength(2);
    expect(model.settings.save).toHaveBeenLastCalledWith(model.settings.values, "rev-1");
    p.verify.mockResolvedValue(root);
    await p.save("Use root only");
    await p.save("Use new root and save");
    expect(model.settings.save).toHaveBeenLastCalledWith({ ...DEFAULT_ORGANIZATION_SETTINGS, projectLibrary:
      { ...library, selected: root.id, projects: [{ ...selected, id: root.id, path: root.path }, other] } }, "rev-1");
  });

  it("requires new confirmation if the resolved target changes again", async () => {
    const p = panel();
    p.edit("ASMA");
    await p.save();
    p.verify.mockResolvedValue({ id: folder("e"), path: "/new" });
    await p.save("Use new root and save");
    expect(model.settings.save).not.toHaveBeenCalled();
    expect(action(p.render(), "Use new root and save")).toBeDefined();
    p.change("/another");
    expect(action(p.render(), "Use new root and save")).toBeUndefined();
  });

  it("rejects an existing alias of the requested root", async () => {
    const p = panel();
    p.edit("ASMA"); p.change("/new");
    const alias = { id: folder("d"), path: "/new", matchingIds: [other.id] };
    p.verify.mockResolvedValue(alias);
    await p.save();
    expect(text(p.render())).toContain("already saved as Garden");
    expect(model.settings.save).not.toHaveBeenCalled();
  });

  it("keeps the draft and allows retry after disconnect during verification", async () => {
    const p = panel();
    p.edit("ASMA"); p.change("/new");
    const late = p.save();
    p.render(false);
    await late;
    expect(model.settings.save).not.toHaveBeenCalled();
    p.render();
    expect(p.input().props).toMatchObject({ value: "/new", editable: true });
    await p.save();
    expect(model.settings.save).toHaveBeenCalledTimes(1);
  });

  it("moves only the unselected shortcut after verification", async () => {
    const p = panel();
    p.edit("Garden"); p.change("~/new");
    await p.save();
    expect(p.verify).toHaveBeenCalledExactlyOnceWith({ hostId: "host-a", path: "~/new", action: "verify" });
    expect(model.settings.save).toHaveBeenCalledExactlyOnceWith({ ...DEFAULT_ORGANIZATION_SETTINGS, projectLibrary:
      { ...library, projects: [selected, { ...other, id: folder("c"), path: "/new" }] } }, "rev-1");
  });

  it("blocks blank paths, unreadable folders and collisions without closing", async () => {
    const p = panel();
    p.edit("ASMA"); p.change(" ");
    expect(action(p.render(), "Save project")?.props.disabled).toBe(true);
    p.change("/missing");
    p.verify.mockRejectedValueOnce(new Error("Folder was not found"));
    await p.save();
    expect(text(p.render())).toContain("Folder was not found");
    p.change("/alias");
    p.verify.mockResolvedValue({ id: other.id, path: other.path });
    await p.save();
    expect(text(p.render())).toContain("already saved as Garden");
    expect(model.settings.save).not.toHaveBeenCalled();
    expect(p.onClose).not.toHaveBeenCalled();
  });

  it("discards late verification after Back", async () => {
    const p = panel();
    p.edit("ASMA"); p.change("/new");
    const saving = p.save();
    press(action(p.render(), "Back"));
    await saving;
    expect(model.settings.save).not.toHaveBeenCalled();
    expect(p.onClose).not.toHaveBeenCalled();
  });

  it("refuses a stale edit and keeps a failed save open", async () => {
    const p = panel();
    p.edit("ASMA"); p.change("/new");
    model.settings.save.mockResolvedValueOnce(false);
    await p.save();
    expect(text(p.render())).toContain("could not be saved");
    expect(p.onClose).not.toHaveBeenCalled();
    model.settings.values = { ...DEFAULT_ORGANIZATION_SETTINGS, projectLibrary: { ...library, projects: [other] } };
    expect(action(p.render(), "Save project")?.props.disabled).toBe(true);
    await p.save();
    expect(model.settings.save).toHaveBeenCalledTimes(1);
  });

  it("removes a shortcut only after confirmation and clears its selection", async () => {
    const p = panel();
    p.edit("ASMA"); p.change("/new");
    press(action(p.render(), "Remove shortcut…"));
    expect(model.settings.save).not.toHaveBeenCalled();
    press(action(p.render(), "Back"));
    expect(p.input().props.value).toBe("/new");
    press(action(p.render(), "Remove shortcut…"));
    press(action(p.render(), "Remove shortcut"));
    await settle();
    expect(model.settings.save).toHaveBeenCalledExactlyOnceWith({ ...DEFAULT_ORGANIZATION_SETTINGS,
      projectLibrary: { ...library, projects: [other], selected: null } }, "rev-1");
  });
});

describe("Start or switch rows", () => {
  it("lists the first eight Recent rows in saved open order with their place and reason, none archived, and counts them all", () => {
    const entries: DirectoryEntry[] = Array.from({ length: 10 }, (_, index) => prompted(`agent-${index}`, NOW - (index + 1) * 60_000, { projectName: "DESK • ADAM", workspaceName: "ADAM" }));
    entries.forEach((entry, index) => recordVisit("host-a", entry.id, NOW - (index + 1) * 60_000));
    entries.push(sessionEntry("agent-archived", { archivedAt: "2026-10-22" }));
    recordVisit("host-a", "agent-archived", NOW); recordVisit("host-a", "agent-9", NOW - 1000);
    const { rows, total } = switchRows(entries, "", NOW, readRecent("host-a", NOW).record);
    expect(total).toBe(10);
    expect(rows.map((row) => row.entry.id)).toEqual(["agent-9", "agent-8", "agent-7", "agent-6", "agent-5", "agent-4", "agent-3", "agent-2"]);
    expect(rows[0]!.detail).toMatch(/^Opened .+ · DESK • ADAM \/ ADAM$/);
    expect(rows[1]!.detail).toMatch(/^Opened .+ · DESK • ADAM \/ ADAM$/);
    expect(switchRows(entries, "", NOW, readRecent("host-a", NOW).record, true).rows.map((row) => row.entry.id))
      .toEqual(["agent-9", "agent-8", "agent-7", "agent-6", "agent-5", "agent-4", "agent-3", "agent-2", "agent-1", "agent-0"]);
  });

  it("narrows Last visited by every token in visit order, never adding unvisited or archived sessions", () => {
    const { rows, total } = switchRows(visitedRoutes(), "  review   ROUTE ", NOW, readRecent("host-a", NOW).record);
    expect(rows.map((row) => row.entry.id)).toEqual(["agent-3", "agent-17", "agent-24"]);
    expect(total).toBe(3);
  });

  it("says why New lead is not offered", () => {
    expect(createAvailability({ status: "offline" })).toBe("New lead: host offline. Nothing can be created until it reconnects.");
    expect(createAvailability({ status: "loading" })).toBeNull();
    expect(createAvailability({ status: "error", message: "timeout" })).toBe("New lead unavailable: Kontor could not read this host's options (timeout).");
    expect(createAvailability({ status: "ready", options: { ...OPTIONS, enabled: false, disabledReason: "New lead is off on this host." } })).toBe("New lead is off on this host.");
    expect(createAvailability({ status: "ready", options: OPTIONS })).toBeNull();
  });
});

describe("Start or switch sheet", () => {
  function sheet(props: Partial<Parameters<typeof StartSwitchSheet>[0]> = {}) {
    recordVisit("host-a", "agent-a", Date.now() - 60_000);
    const onOpen = vi.fn(), onOpenCreated = vi.fn(() => ({ ok: true } as const)), onShowView = vi.fn(), onClose = vi.fn();
    const all = { anchor: { current: null }, root: { current: null }, rootSize: { width: 1440, height: 900 }, compact: false, colors: COLORS, hostId: "host-a", hostStatus: "online" as const,
      directory: directory([prompted("agent-a", Date.now() - 60_000, { title: "LSA • ASMA-1 • Route" })]), canOpen: true, onOpen, onOpenCreated, onOverview: vi.fn(), onShowView, onClose, ...props };
    let tree: Element[] = [];
    const render = () => { model.cursor = 0; model.effect = 0; tree = elements(StartSwitchSheet(all)); return tree; };
    render();
    return { render, props: all, onOpen, onShowView, onClose, get tree() { return tree; } };
  }
  const choose = (s: ReturnType<typeof sheet>, testID: string) => { press(byTestId(s.tree, testID)); s.render(); };

  /** Walk with the effective pulse context: every provider overrides the scope for its subtree. */
  function scoped(value: ReactNode, scope: { live: boolean; visible: boolean }): Array<{ node: Element; scope: { live: boolean; visible: boolean } }> {
    if (Array.isArray(value)) return value.flatMap((node) => scoped(node, scope));
    if (!isValidElement<Record<string, unknown>>(value)) return [];
    const node = value;
    if (node.type === SessionPulseContext.Provider) {
      const next = { ...scope, ...(node.props.value as { live: boolean; visible: boolean }) };
      return [{ node, scope: next }, ...scoped(node.props.children as ReactNode, next)];
    }
    const type = node.type as string | ((props: object) => ReactNode);
    if (typeof type === "function" && DRAWN.includes(type.name)) {
      if (!drawn.has(node)) drawn.set(node, model.scoped(`${type.name}:${node.key ?? ""}`, () => type(node.props)));
      return [{ node, scope }, ...scoped(drawn.get(node), scope)];
    }
    return [{ node, scope }, ...scoped(node.props.children as ReactNode, scope), ...scoped(node.props.header as ReactNode, scope)];
  }

  it("keeps native popover tree rows conservatively static: nested marks read visible false from the body fallback (S2/D3)", () => {
    // iOS popover + grouped tree: the host-scrolls rule says those rows are NEVER known visible.
    // The organization rows themselves must not change that — their badges read only live (N9).
    // The scoped walk runs on the RAW hook output: the elements() flattener turns the tree into a
    // flat sibling list, which would erase the provider chain this test exists to check.
    model.platform = "ios";
    const all = { compact: false, colors: COLORS, hostId: "host-a", hostStatus: "online" as const,
      directory: complete(RUNNING), canOpen: true, onOpen: vi.fn(), onOpenCreated: vi.fn(() => ({ ok: true } as const)), onOverview: vi.fn(), onShowView: vi.fn(), onClose: vi.fn(), popover: true as const };
    const render = () => { model.cursor = 0; model.effect = 0; return useStartSwitch(all); };
    let out = render();
    press(byTestId(scoped([out.header, out.body], { live: false, visible: false }).map((entry) => entry.node), "kontor-switch-state-running"));
    out = render();
    const nested = scoped([out.header, out.body], { live: false, visible: false }).filter((entry) => (entry.node.type as { name?: string }).name === "DenseSessionRow");
    expect(nested.length).toBeGreaterThan(0);
    for (const entry of nested) expect(entry.scope).toEqual({ live: true, visible: false });
    // Web: the same grouped tree animates — the body fallback is known visible there.
    model.platform = "web";
    const webAll = { ...all, popover: undefined };
    const renderWeb = () => { model.cursor = 0; model.effect = 0; return useStartSwitch(webAll); };
    out = renderWeb();
    press(byTestId(scoped([out.header, out.body], { live: false, visible: false }).map((entry) => entry.node), "kontor-switch-state-running"));
    out = renderWeb();
    const webRows = scoped([out.header, out.body], { live: false, visible: false }).filter((entry) => (entry.node.type as { name?: string }).name === "DenseSessionRow");
    expect(webRows.length).toBeGreaterThan(0);
    for (const entry of webRows) expect(entry.scope).toEqual({ live: true, visible: true });
  });

  it("projects the directory's live flag over its organization tree, so the badge gate has one root cause (LSA-R2-S1)", () => {
    // Off the chronological default (Last visited): only the grouped states render the organization
    // tree at all, so the test switches to Running to reach the tree's badge wrapper.
    const entries = [
      prompted("agent-a", Date.now() - 60_000, { status: "running", title: "LSA • ASMA-1 • Route" }),
      prompted("agent-b", Date.now() - 120_000, { status: "running", title: "LSA • ASMA-2 • Route" }),
    ];
    model.settings.values = { ...DEFAULT_ORGANIZATION_SETTINGS, layout: "grouped" };
    for (const live of [false, true]) {
      const s = sheet({ directory: directory(entries, live) });
      choose(s, "kontor-switch-state-running");
      const orgProviders = s.tree.filter((node) => node.type === SessionPulseContext.Provider
        && elements(node.props.children as ReactNode).some((child) => child.type === OrganizationRowView));
      expect(orgProviders.length).toBeGreaterThan(0);
      for (const provider of orgProviders) expect((provider.props.value as { live: boolean }).live).toBe(live);
    }
  });
  const search = (s: ReturnType<typeof sheet>, value: string) => { (byTestId(s.tree, "kontor-switch-search")!.props.onChangeText as (value: string) => void)(value); s.render(); };

  it("is a labelled dialog with New lead, search and rows that open by exact ID beside their own actions", async () => {
    const s = sheet();
    await settle(); s.render();
    expect(s.tree[0]!.props).toMatchObject({ testID: "kontor-switch-sheet", dialog: true, label: "Start or switch session", placement: { align: "end", width: 420, maxHeight: 640 } });
    expect(text(s.tree)).toContain("Start or switch session\nThis host");
    expect(byTestId(s.tree, "kontor-switch-new-lead")?.props).toMatchObject({ accessibilityRole: "button", accessibilityLabel: "New lead" });
    expect(action(s.tree, "Close")?.props.accessibilityLabel).toBe("Close start or switch");
    expect(byTestId(s.tree, "kontor-switch-search")?.props).toMatchObject({ accessibilityLabel: "Find a session", placeholder: "Find a session…", autoFocus: true });
    expect(byTestId(s.tree, "kontor-switch-list")?.props).toMatchObject({ role: "list", accessibilityLabel: "Last visited sessions" });
    const row = within(s.tree, "session-row-agent-a");
    expect(byTestId(row, "session-row-body")?.props).toMatchObject({ role: "button", accessibilityLabel: expect.stringMatching(/^LSA • ASMA-1 • Route\./) });
    expect(byTestId(row, "session-actions-agent-a")?.props).toMatchObject({ accessibilityRole: "button", accessibilityLabel: "Actions for LSA • ASMA-1 • Route", "aria-haspopup": "menu" });
    press(byTestId(row, "session-row-body"));
    expect(s.onOpen).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ id: "agent-a" }));
  });

  it("gates native row motion on measured visibility, and leaves web rows to the mark's own observer", () => {
    model.platform = "ios";
    const native = sheet();
    native.render();
    // Every row draws behind a measuring gate: until a row measures into the viewport it stays static,
    // so offscreen marks never animate (D3) and an always-visible mutant cannot survive here.
    const gates = native.tree.filter((node) => typeof node.props.testID === "string" && node.props.testID.includes("-gate"));
    expect(gates.length).toBeGreaterThan(0);
    for (const gate of gates) {
      expect(gate.props.ref).toBeTypeOf("function");
      expect(gate.props.onLayout).toBeTypeOf("function");
      const provider = elements(gate).find((node) => node.type === SessionPulseContext.Provider || node.type === SessionPulseContext)!;
      expect(provider.props.value).toMatchObject({ live: true, visible: false });
    }
    // The sheet's own scroll body carries the measurement wiring the gate evaluates on.
    const list = byTestId(native.tree, "kontor-switch-list")!;
    expect(list.props.onScroll).toBeTypeOf("function");
    expect(list.props.onLayout).toBeTypeOf("function");
    // The outer fallback provider keeps unmeasured descendants (source-picker rows, mode bodies) static on
    // native: nothing animates before it is known visible.
    const nativeFallback = elements(native.tree).find((node) => node.type === SessionPulseContext.Provider || node.type === SessionPulseContext)!;
    expect(nativeFallback.props.value).toMatchObject({ live: true, visible: false });
    // Web keeps each mark's own viewport observer: no gate wrappers, and the body provider stays visible.
    model.platform = "web";
    const web = sheet();
    web.render();
    expect(web.tree.filter((node) => typeof node.props.testID === "string" && node.props.testID.includes("-gate"))).toHaveLength(0);
    const webProvider = elements(web.tree).find((node) => node.type === SessionPulseContext.Provider || node.type === SessionPulseContext)!;
    expect(webProvider.props.value).toMatchObject({ live: true, visible: true });
  });

  it("keeps native popover rows conservatively static: the host owns that scroll and gives no signal", () => {
    // F3/S4: on native the popover body is host-scrolled, so no row can be measured; every row inherits the
    // conservative fallback (visible:false) and never animates — before and after the host scrolls. The
    // hook runs exactly as StartSwitchPopover runs it, with popover:true.
    model.platform = "ios";
    recordVisit("host-a", "agent-a", Date.now() - 60_000);
    const onOpen = vi.fn(), onOpenCreated = vi.fn(() => ({ ok: true } as const)), onShowView = vi.fn(), onClose = vi.fn();
    const all = { compact: false, colors: COLORS, hostId: "host-a", hostStatus: "online" as const,
      directory: directory([prompted("agent-a", Date.now() - 60_000, { title: "LSA • ASMA-1 • Route" })]), canOpen: true, onOpen, onOpenCreated, onOverview: vi.fn(), onShowView, onClose, popover: true as const };
    let popoverTree: Element[] = [];
    const render = () => { model.cursor = 0; model.effect = 0; popoverTree = elements(useStartSwitch(all).body); return popoverTree; };
    render();
    expect(popoverTree.filter((node) => typeof node.props.testID === "string" && node.props.testID.includes("-gate"))).toHaveLength(0);
    const fallback = elements(popoverTree).find((node) => node.type === SessionPulseContext.Provider || node.type === SessionPulseContext)!;
    expect(fallback.props.value).toMatchObject({ live: true, visible: false });
    // The web popover keeps the mark's own observer (visible fallback), unchanged.
    model.platform = "web";
    render();
    const webFallback = elements(popoverTree).find((node) => node.type === SessionPulseContext.Provider || node.type === SessionPulseContext)!;
    expect(webFallback.props.value).toMatchObject({ live: true, visible: true });
  });

  it("orders a row's menu as the board does, keeps unsupported operations listed with their reason, and runs none until one is chosen", async () => {
    const s = sheet();
    await settle(); s.render();
    expect(byTestId(s.tree, "session-action-archive")).toBeUndefined();
    choose(s, "session-actions-agent-a");
    const items = within(s.tree, "session-row-agent-a").filter((node) => node.props.role === "menuitem");
    expect(items.map((node) => node.props.testID)).toEqual(["session-action-takeover", "session-action-replace", "session-action-rename", "session-action-favorite", "session-action-summarize",
      "session-action-attach", "session-action-copy-id", "session-action-details", "session-action-select", "session-action-archive"]);
    expect(items.filter((node) => !node.props["aria-disabled"]).map((node) => node.props.accessibilityLabel)).toEqual(["Add to favorites",
      "Copy exact session ID", "Details", "Select sessions", "Archive"]);
    // This host's server qualifies no takeover and has no summary store: each stays listed, refused with its reason.
    expect(items.filter((node) => node.props["aria-disabled"]).map((node) => node.props.accessibilityLabel)).toEqual([`Take over. ${UNSUPPORTED.providerSwitch.reason}`,
      `Replace session…. ${UNSUPPORTED.takeover.reason}`,
      `Change title. ${UNSUPPORTED.rename.reason}`,
      `Summarize & copy. ${UNSUPPORTED.summaries.reason}`, `Attach summary…. ${SUMMARY_ATTACHMENT_UNAVAILABLE}`]);
    press(byTestId(s.tree, "session-action-copy-id")); await settle(); s.render();
    expect(model.copyText).toHaveBeenCalledExactlyOnceWith("agent-a");
    expect(model.toast.show).toHaveBeenCalledExactlyOnceWith("Copied session ID agent-a");
    expect(byTestId(s.tree, "session-action-archive")).toBeUndefined();
    choose(s, "session-actions-agent-a");
    press(byTestId(s.tree, "session-action-favorite")); await settle();
    expect(model.settings.save).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ favorites: ["agent-a"] }), "rev-1");
    expect(s.onOpen).not.toHaveBeenCalled();
  });

  it("opens a row's Details from its menu with the full title, exact ID, exact times and unknown totals, and Close leaves the list", async () => {
    const s = sheet();
    await settle(); s.render();
    choose(s, "session-actions-agent-a");
    press(byTestId(s.tree, "session-action-details")); s.render();
    const details = within(s.tree, "kontor-switch-details");
    const shown = details.filter((node) => node.type === "Text").map((node) => [node.props.children].flat(Infinity).join(""));
    expect(shown).toEqual(expect.arrayContaining(["LSA • ASMA-1 • Route", "agent-a", "Last visited on this device", "Unknown: no supported read reports this session's totals."]));
    (byTestId(s.tree, "kontor-switch-details")!.props.footer as { props: { secondary: { onPress(): void } } }).props.secondary.onPress(); s.render();
    expect(byTestId(s.tree, "kontor-switch-details")).toBeUndefined();
    expect(s.onOpen).not.toHaveBeenCalled();
  });

  it("asks for the desk of the project context it was opened in", async () => {
    const s = sheet({ initialScope: { projectId: "prj-adam" } });
    await settle();
    expect(model.rpc["sessions.create-options"]).toHaveBeenCalledWith({ projectId: "prj-adam" });
    expect(s.tree[0]!.props.testID).toBe("kontor-switch-sheet");
  });

  const archiveRow = (patch: Partial<LifecycleRow> = {}) => ({ id: "agent-a", title: "LSA • ASMA-1 • Route", workspaceId: "wks-a", cwd: "/fixture", provider: "codex", model: null, effort: null, mode: null,
    nativeStatus: "idle", fingerprint: "fixture", category: "candidate", eligible: true, reason: "Fixture eligible.", children: [], outcome: "pending", message: null, ...patch }) as LifecycleRow;
  function archiveFixture(execute = vi.fn(async () => archiveRow({ outcome: "archived", runtime: "closed", availability: { agentId: "agent-a", state: "readable", archivedAt: "2026-10-25", checkedAt: "2026-10-25", revision: "fixture", reason: "Exact read." } })), previewRow = archiveRow()) {
    const preview = vi.fn(async () => ({ id: "00000000-0000-4000-8000-000000000002", action: "archive", scope: "filtered", createdAt: "2026-10-25", target: DEFAULT_RECOVERY_TARGET, rows: [previewRow] }));
    model.rpc["sessions.lifecycle-preview"] = preview; model.rpc["sessions.lifecycle-execute-item"] = execute;
    return { preview, execute };
  }
  /** Opens agent-a's menu and returns its Archive item as drawn. */
  const archiveItem = (s: ReturnType<typeof sheet>) => { choose(s, "session-actions-agent-a"); return byTestId(s.tree, "session-action-archive")!; };
  it("Archive reads nothing on mount and performs one exact-ID existing preview/execute despite repeated taps, leaving Open alone", async () => {
    let finish!: (value: LifecycleRow) => void;
    const execute = vi.fn(() => new Promise<LifecycleRow>((resolve) => { finish = resolve; }));
    const rpc = archiveFixture(execute), s = sheet();
    expect(rpc.preview).not.toHaveBeenCalled(); expect(execute).not.toHaveBeenCalled();
    const archive = archiveItem(s).props.onPress as () => void;
    archive(); archive(); await settle(); s.render();
    expect(archiveItem(s).props).toMatchObject({ "aria-disabled": true, disabled: true, accessibilityLabel: "Archive. Archive is not available for this session right now." });
    expect(byTestId(s.tree, "kontor-switch-archiving")?.props).toMatchObject({ role: "status", "aria-busy": true, children: "Archiving LSA • ASMA-1 • Route…" });
    expect(rpc.preview).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ action: "archive", scope: "filtered", agentIds: ["agent-a"] }));
    expect(execute).toHaveBeenCalledExactlyOnceWith({ reviewId: "00000000-0000-4000-8000-000000000002", agentId: "agent-a" });
    expect(s.onOpen).not.toHaveBeenCalled(); expect(s.onClose).not.toHaveBeenCalled();
    finish(archiveRow({ outcome: "archived", runtime: "closed", availability: { agentId: "agent-a", state: "readable", archivedAt: "2026-10-25", checkedAt: "2026-10-25", revision: "fixture", reason: "Confirmed." } }));
    await settle(); s.render();
    expect(rowIds(s.tree)).not.toContain("agent-a");
    expect(text(s.tree)).toContain("Archived LSA • ASMA-1 • Route.");
  });
  const childRef = (id: string, status = "idle") => ({ id, title: `Child ${id}`, status, workspaceId: "wks-a" });
  const parentPreview = (children = [childRef("child-a", "running")]) => archiveRow({ eligible: false, category: "excluded", reason: "Archive blocked: native archive can cascade to these children.", children });
  const swipeOf = (tree: Element[], id: string) => tree.find((node) => node.type === SwipeToArchive && ((node.props.children as Element).props.entry as DirectoryEntry).id === id);
  const familyDialog = (tree: Element[]) => tree.find((node) => node.type === ArchiveChildrenDialog);
  it("Archive and a deliberate swipe on a parent open the children choice from one fresh host preview, sending no archive", async () => {
    const rpc = archiveFixture(vi.fn(), parentPreview()), s = sheet({ compact: true });
    press(archiveItem(s)); await settle(); s.render();
    expect(rpc.preview).toHaveBeenCalledExactlyOnceWith({ action: "archive", scope: "filtered", agentIds: ["agent-a"], target: DEFAULT_RECOVERY_TARGET });
    expect(rpc.execute).not.toHaveBeenCalled();
    expect(familyDialog(s.tree)?.props).toMatchObject({ entry: { id: "agent-a" }, online: true });
    expect(byTestId(s.tree, "kontor-switch-archive-result")).toBeUndefined();
    (familyDialog(s.tree)!.props.onClose as () => void)(); s.render();
    expect(familyDialog(s.tree)).toBeUndefined(); expect(rowIds(s.tree)).toContain("agent-a");
    const swipe = swipeOf(s.tree, "agent-a")!;
    expect(swipe.props.enabled).toBe(true);
    (swipe.props.onArchive as () => void)(); await settle(); s.render();
    expect(rpc.preview).toHaveBeenCalledTimes(2); expect(rpc.execute).not.toHaveBeenCalled();
    expect(familyDialog(s.tree)?.props.entry).toMatchObject({ id: "agent-a" });
  });
  function linkedFolder() {
    const root = { id: "folder:" + "a".repeat(64), name: "Garden", path: "/garden", icon: "House", color: "#75bb8b" };
    model.settings.values = { ...DEFAULT_ORGANIZATION_SETTINGS,
      projectLibrary: { hostId: "host-a", selected: root.id, projects: [root], roots: [], ignored: [] } };
    const linked = { id: "linked", projectRootPath: root.path, hostId: "host-a" };
    model.workspaces = [linked];
    return linked;
  }
  it.each([true, false])("retires a parent archive choice when its linked workspace leaves (preview pending %s)", async pending => {
    const linked = linkedFolder();
    const rpc = archiveFixture(vi.fn(), parentPreview());
    let finish!: () => void;
    const preview = rpc.preview.getMockImplementation()!;
    if (pending) rpc.preview.mockImplementationOnce(async () => { await new Promise<void>(resolve => { finish = resolve; }); return preview(); });
    const s = sheet({ sidebar: true, directory: complete([prompted("agent-a", NOW, { cwd: "/external", workspaceId: linked.id })]) });
    await settle(); s.render();
    press(archiveItem(s)); await settle(); s.render();
    const old = familyDialog(s.tree);
    expect(!!old).toBe(!pending);
    model.workspaces = []; s.render();
    expect(familyDialog(s.tree)).toBeUndefined();
    model.workspaces = [linked]; s.render();
    if (pending) finish();
    await settle(); s.render();
    expect(familyDialog(s.tree)).toBeUndefined();
    if (old) (old.props.onArchive as (review: unknown) => void)(await preview());
    s.render();
    expect(s.tree.some(node => node.type === BulkArchiveDialog)).toBe(false);
    expect(rpc.execute).not.toHaveBeenCalled();
  });
  it("a deliberate swipe on a session without children takes the existing single archive unchanged", async () => {
    const rpc = archiveFixture(), s = sheet({ compact: true });
    (swipeOf(s.tree, "agent-a")!.props.onArchive as () => void)(); await settle(); s.render();
    expect(rpc.preview).toHaveBeenCalledExactlyOnceWith({ action: "archive", scope: "filtered", agentIds: ["agent-a"], target: DEFAULT_RECOVERY_TARGET });
    expect(rpc.execute).toHaveBeenCalledExactlyOnceWith({ reviewId: "00000000-0000-4000-8000-000000000002", agentId: "agent-a" });
    expect(familyDialog(s.tree)).toBeUndefined(); expect(rowIds(s.tree)).not.toContain("agent-a");
    expect(text(s.tree)).toContain("Archived LSA • ASMA-1 • Route.");
  });
  it.each([["a missing session", { category: "unknown", fingerprint: "missing", reason: "This session is no longer listed by the host." }],
    ["an excluded session", { category: "excluded", reason: "Managed child is protected." }]] as const)("a swipe on %s without children keeps the single path's refusal and never opens the choice", async (_label, patch) => {
    const rpc = archiveFixture(vi.fn(), archiveRow({ ...patch, eligible: false })), s = sheet({ compact: true });
    (swipeOf(s.tree, "agent-a")!.props.onArchive as () => void)(); await settle(); s.render();
    expect(rpc.preview).toHaveBeenCalledExactlyOnceWith({ action: "archive", scope: "filtered", agentIds: ["agent-a"], target: DEFAULT_RECOVERY_TARGET });
    expect(rpc.execute).not.toHaveBeenCalled(); expect(familyDialog(s.tree)).toBeUndefined();
    expect(rowIds(s.tree)).toContain("agent-a"); expect(text(s.tree)).toContain(patch.reason);
  });
  it("offers the swipe only on a phone layout, and holds it still while selecting", () => {
    archiveFixture();
    expect(swipeOf(sheet().tree, "agent-a")).toBeUndefined();
    const s = sheet({ compact: true });
    expect(rowIds(s.tree)).toEqual(["agent-a"]);
    choose(s, "session-actions-agent-a"); press(byTestId(s.tree, "session-action-select")); s.render();
    expect(swipeOf(s.tree, "agent-a")!.props.enabled).toBe(false);
  });
  it.each(["confirmed", "partial"] as const)("Archive children too archives the reviewed branch child-first and updates a list with no live updates (%s)", async (kind) => {
    recordVisit("host-a", "child-a", Date.now() - 30_000);
    const archived = (id: string) => archiveRow({ id, outcome: "archived", runtime: "closed", availability: { agentId: id, state: "readable", archivedAt: "2026-11-27", checkedAt: "2026-11-27", revision: "2026-10-18T10:00:00.000Z", reason: "Exact read." } });
    const branchReview = { id: "00000000-0000-4000-8000-000000000003", action: "archive", scope: "filtered", createdAt: "2026-11-27", target: DEFAULT_RECOVERY_TARGET,
      rows: [archiveRow({ id: "child-a", title: "Child A", nativeStatus: "running" }), archiveRow({ children: [childRef("child-a", "running")] })] };
    const execute = vi.fn(async ({ agentId }: { agentId: string }) => agentId === "child-a" ? archived("child-a")
      : kind === "confirmed" ? archived("agent-a") : archiveRow({ outcome: "blocked", message: "Selected children have not all archived with confirmed outcomes. No parent archive was sent." }));
    const rpc = archiveFixture(execute as never, parentPreview());
    rpc.preview.mockImplementationOnce(async () => ({ id: "00000000-0000-4000-8000-000000000002", action: "archive", scope: "filtered", createdAt: "2026-11-27", target: DEFAULT_RECOVERY_TARGET, rows: [parentPreview()] }))
      .mockImplementation(async () => branchReview as never);
    const s = sheet({ compact: true, directory: directory([prompted("agent-a", Date.now() - 60_000, { title: "LSA • ASMA-1 • Route" }), sessionEntry("child-a", { title: "Child A", status: "running" })], false) });
    expect(rowIds(s.tree)).toEqual(expect.arrayContaining(["agent-a", "child-a"]));
    press(archiveItem(s)); await settle(); s.render();
    const dialog = familyDialog(s.tree)!.props as { lifecycle: { branch(id: string): Promise<unknown> }; onArchive(review: unknown): void };
    const review = await dialog.lifecycle.branch("agent-a");
    expect(rpc.preview).toHaveBeenLastCalledWith({ action: "archive", scope: "filtered", agentIds: ["agent-a"], target: DEFAULT_RECOVERY_TARGET, descendants: true });
    dialog.onArchive(review); s.render();
    expect(familyDialog(s.tree)).toBeUndefined(); expect(execute).not.toHaveBeenCalled();
    // The confirmed batch runs by itself when it opens, once: drawing it again sends nothing more.
    const bulk = () => s.tree.find((node) => node.type === BulkArchiveDialog)!.props as Parameters<typeof BulkArchiveDialog>[0];
    for (let draw = 0; draw < 2; draw++) { model.scoped("bulk", () => BulkArchiveDialog(bulk())); for (let tick = 0; tick < 5; tick++) await settle(); s.render(); }
    expect(execute.mock.calls.map(([input]) => input.agentId)).toEqual(["child-a", "agent-a"]);
    expect(rowIds(s.tree)).toEqual(kind === "confirmed" ? [] : ["agent-a"]);
  });
  it("Archive retains a refused row and reports its existing reason without dispatch", async () => {
    const rpc = archiveFixture(undefined, archiveRow({ eligible: false, outcome: "blocked", reason: "A managed child is protected." })), s = sheet();
    press(archiveItem(s)); await settle(); s.render();
    expect(rpc.execute).not.toHaveBeenCalled(); expect(rowIds(s.tree)).toContain("agent-a");
    expect(byTestId(s.tree, "kontor-switch-archive-result")?.props).toMatchObject({ accessibilityRole: "alert", children: "A managed child is protected." });
  });
  it("Archive keeps a newer unarchived native row when an older archive response settles", async () => {
    let finish!: (value: LifecycleRow) => void;
    const original = sessionEntry("agent-a", { title: "Exact session", updatedAt: "2026-10-25T12:00:00Z" });
    const newer = { ...original, updatedAt: "2026-10-25T12:02:00Z" };
    const rpc = archiveFixture(vi.fn(() => new Promise<LifecycleRow>((resolve) => { finish = resolve; })));
    const s = sheet({ directory: directory([original]) });
    press(archiveItem(s)); await settle(); s.render();
    expect(archiveItem(s).props["aria-disabled"]).toBe(true);
    s.props.directory = directory([newer]); s.render();
    finish(archiveRow({ title: original.title, outcome: "archived", runtime: "closed", availability: { agentId: original.id, state: "readable", archivedAt: "2026-10-25T12:01:00Z", checkedAt: "2026-10-25T12:01:00Z", revision: original.updatedAt, reason: "Older exact-ID read." } }));
    await settle(); s.render();
    expect(byTestId(within(s.tree, "session-row-agent-a"), "session-row-body")?.props.accessibilityLabel).toContain("Exact session");
    expect(s.props.directory.entries[0]).toEqual(newer);
    expect(text(s.tree)).not.toContain("Archived Exact session");
    expect(text(s.tree)).toContain("current native state");
    expect(action(s.tree, "Open Sessions to review archive")).toBeDefined();
    expect(archiveItem(s).props["aria-disabled"]).toBeUndefined();
    expect(rpc.preview).toHaveBeenCalledTimes(1); expect(rpc.execute).toHaveBeenCalledTimes(1);
    expect(s.onOpen).not.toHaveBeenCalled(); expect(s.onClose).not.toHaveBeenCalled();
  });
  it("Archive never calls an uncertain reply success and offers the existing Sessions review path without resending", async () => {
    const rpc = archiveFixture(vi.fn(async () => archiveRow({ outcome: "uncertain", runtime: "unconfirmed", availability: { agentId: "agent-a", state: "readable", archivedAt: null, checkedAt: "2026-10-25", revision: "fixture", reason: "Not archived on this read." } }))), s = sheet();
    press(archiveItem(s)); await settle(); s.render();
    expect(archiveItem(s).props["aria-disabled"]).toBe(true); expect(rowIds(s.tree)).toContain("agent-a");
    expect(text(s.tree)).not.toContain("Archived LSA"); expect(text(s.tree)).toContain("archive result unknown");
    press(action(s.tree, "Open Sessions to review archive"));
    expect(s.onShowView).toHaveBeenCalledExactlyOnceWith({ status: "all", query: "" }); expect(rpc.execute).toHaveBeenCalledTimes(1);
  });
  it("Archive keeps a lost reply visible and requires review before another send", async () => {
    const rpc = archiveFixture(vi.fn(async () => { throw new Error("Reply lost"); })), s = sheet();
    press(archiveItem(s)); await settle(); s.render();
    expect(text(s.tree)).toContain("Archive did not report a result: Reply lost");
    expect(archiveItem(s).props["aria-disabled"]).toBe(true);
    press(archiveItem(s)); await settle(); s.render();
    expect(rpc.preview).toHaveBeenCalledTimes(1); expect(rpc.execute).toHaveBeenCalledTimes(1);
    expect(rowIds(s.tree)).toContain("agent-a");
    expect(action(s.tree, "Open Sessions to review archive")).toBeDefined();
  });
  it("Archive follows confirmed native archive membership while keeping runtime-unconfirmed wording", async () => {
    archiveFixture(vi.fn(async () => archiveRow({ outcome: "archived", runtime: "unconfirmed", availability: { agentId: "agent-a", state: "readable", archivedAt: "2026-10-25", checkedAt: "2026-10-25", revision: "fixture", reason: "Membership only." } })));
    const s = sheet(); press(archiveItem(s)); await settle(); s.render();
    expect(rowIds(s.tree)).not.toContain("agent-a");
    expect(text(s.tree)).toContain("runtime stop not confirmed"); expect(text(s.tree)).not.toContain("Archived LSA");
  });
  it.each([false, true])("Archive rejects late results after a host switch, including A→B→A (return=%s)", async (returnToFirstHost) => {
    let finish!: (value: LifecycleRow) => void;
    archiveFixture(vi.fn(() => new Promise<LifecycleRow>((resolve) => { finish = resolve; })));
    const s = sheet(); press(archiveItem(s)); await settle();
    s.props.hostId = "host-b"; s.render();
    if (returnToFirstHost) { s.props.hostId = "host-a"; s.render(); }
    finish(archiveRow({ outcome: "archived", runtime: "closed", availability: { agentId: "agent-a", state: "readable", archivedAt: "2026-10-25", checkedAt: "2026-10-25", revision: "fixture", reason: "Old host result." } }));
    await settle(); s.render();
    expect(byTestId(s.tree, "kontor-switch-archive-result")).toBeUndefined();
    expect(s.props.directory.entries[0]!.archivedAt).toBeNull();
  });

  it("shows an unvisited proposal before filtering, then keeps each Questions card with its own chat", () => {
    const goal = { owner: "proposal", id: "a", version: 4, status: "start" as const, name: "Publish", result: "Test it", merge: false,
      release: false as const, limit: null, now: "", epic: null, runs: 0, started: null, suggested: null, button: null, history: [] };
    const message = { ...goal, owner: "message", id: "b", status: "needs" as const, now: "Ask the other lead." };
    const entries = [message, goal].map(g => sessionEntry(g.owner, { labels: { role: "LSA" }, workspaceId: "wks" }));
    setGoals([message, goal]);
    try {
      const s = sheet({ directory: directory(entries) });
      const cards = () => s.tree.filter(node => node.type === GoalQuestion).map(node => node.props);
      expect(cards()).toMatchObject([{ agentId: "proposal", shortcut: true }]);
      expect(s.tree.find(node => node.type === GoalQuestion)).toMatchObject({ key: "proposal" }); // An open review never moves to another chat.
      measure(s, 366);
      choose(s, "kontor-switch-state-needs_input");
      expect(cards().map(c => c.agentId).sort()).toEqual(["message", "proposal"]);
      setGoals([message, { ...goal, status: "working" }]);
      s.render();
      expect(cards()).toMatchObject([{ agentId: "message" }]);
    } finally { setGoals([]); }
  });

  const STATES = ["recent", "activity", "running", "needs_input", "error", "all", "idle", "attention", "favorites", "archived"];
  const tiles = (s: ReturnType<typeof sheet>) => within(s.tree, "kontor-switch-states").filter((node) => String(node.props.testID).startsWith("kontor-switch-state-"));
  const ids = (s: ReturnType<typeof sheet>) => tiles(s).map((node) => String(node.props.testID).slice("kontor-switch-state-".length));

  it.each([[296, 4], [366, 6], [524, 10], [600, 10]] as const)("fits whole 40pt state tiles in a %ipx row, with More and Kontor pinned after them", (width, shown) => {
    const s = sheet();
    measure(s, width);
    const strip = stateRow(s.tree), [states, more, kontor] = strip.props.children as Element[];
    expect(strip.props).toMatchObject({ role: "toolbar", accessibilityLabel: "Session states", style: { flexDirection: "row", alignItems: "center", gap: 4 } });
    expect(ids(s)).toEqual(STATES.slice(0, shown));
    // Whole tiles only: each 40pt tile and its 4pt gap, then More and Kontor at 40pt each, fit the measured row.
    expect(shown * 44 + 2 * 44 - 4).toBeLessThanOrEqual(width);
    expect(tiles(s).map((node) => node.props.target)).toEqual(Array(shown).fill(40));
    expect([more!.props.testID, kontor!.props.testID, more!.props.target, kontor!.props.target]).toEqual(["kontor-switch-more", "kontor-switch-kontor", 40, 40]);
    // ASMA-8851-D3: the tiles fill the row but ask a shrink-to-fit host for no more than the 296pt row's four.
    expect(states!.props.style).toEqual({ flex: 1, width: 0, minWidth: 4 * 44 - 4, flexDirection: "row", gap: 4 });
    expect(within(s.tree, "kontor-switch-states").some((node) => node.type === "ScrollView")).toBe(false);
    expect(byTestId(s.tree, "kontor-switch-kontor")?.props).toMatchObject({ icon: "Building2", caption: "Kontor", label: "Open Mission Control" });
    expect(tiles(s).map((node) => [node.props.label, node.props.count])).toEqual(STATES.slice(0, shown).map((state) => [expect.stringMatching(/^[A-Z].*, .+/), expect.objectContaining({ label: expect.any(String) })]));
  });

  it("names each tile with its exact count and keeps the original icons and the selected check on Last visited", () => {
    const s = sheet();
    measure(s, 600);
    expect(tiles(s).map((node) => [String(node.props.label).split(",")[0], node.props.icon, node.props.selected])).toEqual([
      ["Last visited", "Clock", true], ["Last activity", "Activity", false], ["Running", "Play", false], ["Questions", "MessageCircleQuestion", false], ["Errors", "CircleAlert", false],
      ["All", "LayoutGrid", false], ["Idle", "Pause", false], ["Attention", "Bell", false], ["Favorites", "Star", false], ["Archived", "Archive", false]]);
  });

  it.each([["the sheet", {}], ["the sidebar", { sidebar: true }]])("names the chosen state between the state tiles and the search in %s, in the session names' own style", (_name, props) => {
    const s = sheet({ ...props, directory: complete(RUNNING) });
    measure(s, 600);
    const name = () => byTestId(s.tree, "kontor-switch-view-name")!;
    for (const [state, label] of [["recent", "Last visited"], ["activity", "Last activity"], ["running", "Running"], ["needs_input", "Questions"], ["error", "Errors"], ["all", "All"], ["idle", "Idle"], ["attention", "Attention"], ["favorites", "Favorites"]]) {
      choose(s, `kontor-switch-state-${state}`);
      expect(name().props.children).toBe(label);
    }
    choose(s, "kontor-switch-more"); choose(s, "kontor-switch-more-closed");
    expect(name().props.children).toBe("Closed");
    choose(s, "kontor-switch-state-running");
    const order = s.tree.map((node) => node.props.testID);
    expect(order.indexOf("kontor-switch-view-name")).toBeGreaterThan(order.indexOf("kontor-switch-more"));
    expect(order.indexOf("kontor-switch-view-name")).toBeLessThan(order.indexOf("kontor-switch-search"));
    // The pinned header holds it, so the list scrolls under it.
    expect(byTestId(within(s.tree, "kontor-switch-list"), "kontor-switch-view-name")).toBeUndefined();
    const title = elements(s.tree.find((node) => node.props.testID === "session-row-body")!).find((node) => node.type === "Text")!;
    const ink = (node: Element) => { const { fontSize, lineHeight, color, fontWeight } = node.props.style as Record<string, unknown>; return { fontSize, lineHeight, color, fontWeight }; };
    expect(ink(name())).toEqual(ink(title));
  });

  it("leaves the open session's name out of the sidebar header, which keeps the project, New chat and the new session's own heading", async () => {
    const s = sheet({ sidebar: true, currentId: RUNNING[0]!.id, directory: complete(RUNNING) });
    expect(byTestId(s.tree, "kontor-switch-heading")).toBeUndefined();
    expect(s.tree.some((node) => node.type === ProjectChip || node.props.testID === "kontor-project-switch")).toBe(true);
    expect(byTestId(s.tree, "kontor-switch-new-chat")).toBeDefined();
    expect(byTestId(sheet({ currentId: RUNNING[0]!.id, directory: complete(RUNNING) }).tree, "kontor-switch-heading")!.props.children).toBe(RUNNING[0]!.title);
    await settle(); s.render();
    choose(s, "kontor-switch-new-lead");
    expect(byTestId(s.tree, "kontor-switch-heading")!.props.children).toBe("New lead");
  });

  it.each([[330, false], [420, false], [421, true], [844, true]])("while selecting on a %s-high root, shows the state's name: %s", (height, shown) => {
    const s = sheet({ rootSize: { width: 390, height }, compact: true });
    expect(byTestId(s.tree, "kontor-switch-view-name")).toBeDefined();
    (s.tree.find((node) => node.type === DenseSessionRow)!.props.onSelectStart as () => void)(); s.render();
    expect(byTestId(s.tree, "kontor-switch-view-name") !== undefined).toBe(shown);
  });

  it("keeps a state chosen past the tiles that fit in the last tile, once, and through narrow, wide and narrow again", () => {
    const s = sheet({ directory: complete(RUNNING) });
    measure(s, 296);
    choose(s, "kontor-switch-more");
    choose(s, "kontor-switch-more-favorites");
    expect(byTestId(s.tree, "kontor-switch-more-panel")).toBeUndefined();
    expect(ids(s)).toEqual(["recent", "activity", "running", "favorites"]);
    expect(tiles(s).filter((node) => node.props.selected).map((node) => node.props.testID)).toEqual(["kontor-switch-state-favorites"]);
    search(s, " billing ");
    measure(s, 600);
    expect(ids(s)).toEqual(STATES);
    expect(byTestId(s.tree, "kontor-switch-state-favorites")?.props.selected).toBe(true);
    measure(s, 296);
    expect(ids(s)).toEqual(["recent", "activity", "running", "favorites"]);
    expect(byTestId(s.tree, "kontor-switch-search")?.props.value).toBe(" billing ");
    expect(byTestId(s.tree, "kontor-switch-list")?.props.accessibilityLabel).toBe("Favorites sessions matching billing");
  });

  /** The width a shrink-to-fit host such as the desktop popover gives the toolbar: the tiles' own width unless their row sets one, never under its minimum, then More and Kontor. */
  const intrinsic = (s: ReturnType<typeof sheet>) => {
    const style = (stateRow(s.tree).props.children as Element[])[0]!.props.style as { width?: number; minWidth: number };
    return Math.max(style.width ?? tiles(s).length * 44 - 4, style.minWidth) + 2 * 44;
  };
  it.each(["recent", "activity", "running", "needs_input"])("ASMA-8851-D3: a %s pick from Filter's popover closes it, takes focus to that state and leaves the width and tiles as they were", async (state) => {
    const s = sheet();
    measure(s, intrinsic(s));
    expect([intrinsic(s), ids(s)]).toEqual([260, STATES.slice(0, 4)]);
    choose(s, "kontor-switch-more");
    expect(byTestId(s.tree, "kontor-switch-more-panel")).toBeDefined();
    expect([intrinsic(s), ids(s)]).toEqual([260, STATES.slice(0, 4)]);
    choose(s, `kontor-switch-more-${state}`);
    expect(byTestId(s.tree, "kontor-switch-more-panel")).toBeUndefined();
    measure(s, intrinsic(s));
    expect([intrinsic(s), ids(s)]).toEqual([260, STATES.slice(0, 4)]);
    expect(byTestId(s.tree, "kontor-switch-more")!.props).toMatchObject({ label: "Filter", expanded: false });
    expect(byTestId(s.tree, "kontor-switch-more")!.props).not.toHaveProperty("selected");
    const node = {};
    (byTestId(s.tree, `kontor-switch-state-${state}`)!.props.ref as { current: unknown }).current = node;
    await settle();
    expect(model.focusControl).toHaveBeenLastCalledWith(node);
  });

  it("keeps Filter's normal look for a state chosen in its popover, which the name over the search shows", async () => {
    const s = sheet();
    measure(s, 296);
    choose(s, "kontor-switch-more"); choose(s, "kontor-switch-more-current");
    expect(byTestId(s.tree, "kontor-switch-more")?.props).toMatchObject({ label: "Filter: Current", icon: "ListFilter", caption: "Filter" });
    expect(byTestId(s.tree, "kontor-switch-more")!.props).not.toHaveProperty("selected");
    expect(byTestId(s.tree, "kontor-switch-view-name")?.props.children).toBe("Current");
    expect(ids(s)).toEqual(["recent", "activity", "running", "needs_input"]);
    expect(tiles(s).some((node) => node.props.selected)).toBe(false);
    // ASMA-8851-D3: a state without a tile takes focus back to Filter once the popover closes.
    const node = {};
    (byTestId(s.tree, "kontor-switch-more")!.props.ref as { current: unknown }).current = node;
    await settle();
    expect(model.focusControl).toHaveBeenLastCalledWith(node);
  });

  it("filters Running in place without a hand-off, showing at most 20 of every match", () => {
    const s = sheet({ directory: complete(RUNNING) });
    choose(s, "kontor-switch-state-running");
    expect(byTestId(s.tree, "kontor-switch-state-running")?.props.selected).toBe(true);
    expect(byTestId(s.tree, "kontor-switch-list")?.props.accessibilityLabel).toBe("Running sessions");
    expect(rowIds(s.tree)).toHaveLength(20);
    expect(rowIds(s.tree).filter((id) => !id.startsWith("run-") && !id.startsWith("billing-"))).toEqual([]);
    expect(byTestId(s.tree, "kontor-switch-count")?.props.children).toBe("20 of 23");
    expect(s.onShowView).not.toHaveBeenCalled(); expect(s.onOpen).not.toHaveBeenCalled();
  });

  it("reveals the rest of a capped list in place, in the same order, and starts short again for another state or search", () => {
    const s = sheet({ directory: complete(RUNNING) });
    choose(s, "kontor-switch-state-running");
    const first = rowIds(s.tree);
    press(action(s.tree, "Show 3 more")); s.render();
    expect(rowIds(s.tree)).toHaveLength(23);
    expect(rowIds(s.tree).slice(0, 20)).toEqual(first);
    expect(new Set(rowIds(s.tree)).size).toBe(23);
    expect(byTestId(s.tree, "kontor-switch-count")?.props.children).toBe("23 of 23");
    expect(action(s.tree, "Show 3 more")).toBeUndefined();
    choose(s, "kontor-switch-state-recent"); choose(s, "kontor-switch-state-running");
    expect(byTestId(s.tree, "kontor-switch-count")?.props.children).toBe("20 of 23");
  });

  it("never shows Background tasks as an empty zero on a read that cannot report background work", () => {
    const pick = (entries: DirectoryEntry[]) => {
      const s = sheet({ directory: complete(entries) });
      choose(s, "kontor-switch-more"); choose(s, "kontor-switch-more-background");
      return s;
    };
    // No row carries a summary: the host may not report it, so the chip, the list and its count all stay unknown.
    const silent = pick(RUNNING);
    choose(silent, "kontor-switch-more");
    expect(byTestId(silent.tree, "kontor-switch-more-background")?.props.count).toBe("—");
    choose(silent, "kontor-switch-more");
    expect(byTestId(silent.tree, "kontor-switch-empty")?.props.children).toBe("No Background tasks shown: no session in this read carries a background-work summary, so this host may not report it.");
    expect(byTestId(silent.tree, "kontor-switch-count")?.props.children).toBe("0 shown · total unavailable");
    // One reported zero shows the host reports summaries, so the empty list is a fact.
    const reported = pick([...RUNNING, sessionEntry("bg-none", { backgroundWork: { count: 0 } })]);
    expect(byTestId(reported.tree, "kontor-switch-empty")?.props.children).toBe("No Background tasks sessions on this host.");
    expect(byTestId(reported.tree, "kontor-switch-count")?.props.children).toBe("0 of 0");
  });

  it("narrows the chosen state by the search and refines its count", () => {
    const s = sheet({ directory: complete(RUNNING) });
    choose(s, "kontor-switch-state-running");
    search(s, " billing ");
    expect(rowIds(s.tree).sort()).toEqual(["billing-1", "billing-2"]);
    expect(byTestId(s.tree, "kontor-switch-count")?.props.children).toBe("2 of 2");
    expect(byTestId(s.tree, "kontor-switch-list")?.props.accessibilityLabel).toBe("Running sessions matching billing");
    expect(byTestId(s.tree, "kontor-switch-state-running")?.props.count).toMatchObject({ text: "2/23" });
    search(s, "nothing like it");
    expect(byTestId(s.tree, "kontor-switch-empty")?.props.children).toBe("No Running session matches “nothing like it”.");
  });

  it("opens Overview from Kontor even with an active filter and search", () => {
    const s = sheet({ directory: complete(RUNNING) });
    choose(s, "kontor-switch-state-running");
    search(s, "billing");
    press(byTestId(s.tree, "kontor-switch-kontor"));
    expect(s.props.onOverview).toHaveBeenCalledOnce();
    expect(s.onShowView).not.toHaveBeenCalled();
  });

  it("hands Kontor the chosen state and trimmed search in ordinary Sessions", () => {
    const s = sheet({ directory: complete(RUNNING) });
    choose(s, "kontor-switch-state-running");
    search(s, " billing ");
    choose(s, "kontor-switch-more");
    press(byTestId(s.tree, "kontor-switch-more-sessions"));
    expect(s.onShowView).toHaveBeenCalledExactlyOnceWith({ status: "running", query: "billing" });
    expect(s.onOpen).not.toHaveBeenCalled();
  });

  it("reads only the host totals when Filter opens, and claims no archived matches for a search before the read", async () => {
    model.list.mockImplementation(async ({ filter }) => ({ pageInfo: { totalCount: filter.includeArchived ? 7877 : 723, hasMore: true } }));
    const s = sheet();
    expect(model.list).not.toHaveBeenCalled();
    choose(s, "kontor-switch-more");
    const count = () => byTestId(s.tree, "kontor-switch-more-archived")?.props.count;
    expect(count()).toBe("…");
    await settle(); s.render();
    expect(count()).toBe("7154");
    search(s, "route");
    expect(count()).toBe("—/7154");
    expect(model.list).toHaveBeenCalledTimes(2);
    for (const [request] of model.list.mock.calls) {
      expect(request.page).toEqual({ limit: 1 });
      expect(request.subscribe).toBeUndefined();
    }
    // Nothing asked for the archive itself.
    expect(model.directoryArgs.some((args) => (args as { includeArchived?: boolean }).includeArchived)).toBe(false);
  });

  it.each([[0, 0, "0"], [9, 10, "—"], [undefined, 3, "—"], [3, null, "—"]])("handles archive totals %s and %s", async (all, active, expected) => {
    model.list.mockImplementation(async ({ filter }) => ({ pageInfo: { totalCount: filter.includeArchived ? all : active } }));
    const s = sheet();
    choose(s, "kontor-switch-more");
    await settle(); s.render();
    expect(byTestId(s.tree, "kontor-switch-more-archived")?.props.count).toBe(expected);
  });

  it("offers Archived offline without asking for totals, and says it was not read", () => {
    const s = sheet({ hostStatus: "offline" });
    choose(s, "kontor-switch-more");
    expect(model.list).not.toHaveBeenCalled();
    expect(byTestId(s.tree, "kontor-switch-more-archived")?.props.count).toBe("—");
    choose(s, "kontor-switch-more-archived");
    expect(byTestId(s.tree, "kontor-switch-empty")?.props.children).toBe("Archived sessions have not been read from this host yet.");
  });

  it("opens Filter with Archived last in the main group, after Favorites", () => {
    const s = sheet();
    expect(byTestId(s.tree, "kontor-switch-more-panel")).toBeUndefined();
    // ASMA-8851-D2: the tile that opens every state is Filter, by sight and by name; Kontor's top-bar More stays an overflow menu.
    expect(byTestId(s.tree, "kontor-switch-more")?.props).toMatchObject({ label: "Filter", caption: "Filter", icon: "ListFilter" });
    choose(s, "kontor-switch-more");
    expect(byTestId(s.tree, "kontor-switch-more")?.props.expanded).toBe(true);
    expect(within(s.tree, "kontor-switch-more-panel").filter((node) => node.props.onPress).map((node) => node.props.label)).toEqual(["Last visited", "Last activity", "Running", "Questions",
      "Errors", "All", "Idle", "Attention", "Favorites", "Archived", "Current", "Background tasks", "Starting", "Closed", "Earlier errors", "Provider blocked (observed)", "Open in Sessions", "Reorder groups"]);
    expect(within(s.tree, "kontor-switch-more-panel").filter((node) => node.props.role === "group").map((node) => node.props.accessibilityLabel)).toEqual(["Session groups"]);
    expect(byTestId(s.tree, "kontor-switch-more-recent")?.props).toMatchObject({ selected: true, icon: "Clock" });
    expect(byTestId(s.tree, "kontor-switch-more-archived")?.props).toMatchObject({ selected: false, icon: "Archive" });
  });

  const gone = (id: string, day: number, patch: Parameters<typeof sessionEntry>[1] = {}) => sessionEntry(id, { title: `Route ${id}`, archivedAt: `2026-10-${day}T11:00:00Z`, ...patch });
  const archiveRead = () => ({ ...complete([sessionEntry("open", { title: "Route open" }), gone("older", 11), gone("newest", 18), gone("billing", 15, { title: "Billing" })]), includeArchived: true });
  const lastAsk = () => model.directoryArgs.at(-1) as { includeArchived?: boolean; enabled?: boolean };

  it("filters Archived in place, newest archived first, and closes the popover as every state does", () => {
    const s = sheet({ directory: complete([sessionEntry("open", { title: "Route open" })]) });
    model.archive = archiveRead();
    // Archived rows show no working subagents, so their list asks for none.
    const counts = () => s.tree.find((node) => node.type === SubagentScope)?.props.enabled;
    expect(lastAsk()).toMatchObject({ includeArchived: false, enabled: false });
    expect(counts()).toBe(true);
    choose(s, "kontor-switch-more"); choose(s, "kontor-switch-more-archived");
    expect(counts()).toBe(false);
    expect(s.onShowView).not.toHaveBeenCalled();
    expect(byTestId(s.tree, "kontor-switch-filters")).toBeUndefined();
    expect(lastAsk()).toMatchObject({ hostId: "host-a", includeArchived: true, enabled: true, claimOwner: false });
    expect(rowIds(s.tree)).toEqual(["newest", "billing", "older"]);
    expect(s.tree.filter((node) => node.type === DenseSessionRow).map((node) => node.props.originTime)).toEqual(["archived", "archived", "archived"]);
    expect(byTestId(s.tree, "kontor-switch-list")?.props.accessibilityLabel).toBe("Archived sessions");
    expect(byTestId(s.tree, "kontor-switch-count")?.props.children).toBe("3 of 3");
    search(s, "route");
    expect(rowIds(s.tree)).toEqual(["newest", "older"]);
    choose(s, "kontor-switch-more");
    expect(byTestId(s.tree, "kontor-switch-more-archived")?.props).toMatchObject({ selected: true, count: "2/3" });
    expect(byTestId(s.tree, "kontor-switch-more-all")?.props).toMatchObject({ selected: false, count: "1/1" });
    // The list's own read answers the count: no totals request.
    expect(model.list.mock.calls.length).toBeLessThanOrEqual(2);
    // Another state leaves Archived, its read included.
    choose(s, "kontor-switch-more-all");
    expect(rowIds(s.tree)).toEqual(["open"]);
    expect(lastAsk()).toMatchObject({ includeArchived: false, enabled: false });
  });

  it("opens Sessions with Archived chosen and the search kept", () => {
    const s = sheet();
    model.archive = archiveRead();
    choose(s, "kontor-switch-more"); choose(s, "kontor-switch-more-archived");
    search(s, " route ");
    choose(s, "kontor-switch-more");
    press(byTestId(s.tree, "kontor-switch-more-sessions"));
    expect(s.onShowView).toHaveBeenCalledExactlyOnceWith({ status: "archived", query: "route" });
  });

  it("shows Reading until the archive is read, and an error with Retry when it fails; never No archived sessions", () => {
    const s = sheet({ directory: complete([sessionEntry("open")]) });
    const empty = () => byTestId(s.tree, "kontor-switch-empty")?.props.children;
    // The shared read is still the ordinary one, then the wider one is on its way.
    choose(s, "kontor-switch-more"); choose(s, "kontor-switch-more-archived");
    expect(empty()).toBe("Reading archived sessions…");
    expect(byTestId(s.tree, "kontor-switch-count")?.props.children).toBe("Total unavailable");
    model.archive = { ...directory([sessionEntry("open")], false), status: "loading", includeArchived: true, inventoryComplete: false };
    s.render();
    expect(empty()).toBe("Reading archived sessions…");
    expect(action(s.tree, "Retry")).toBeUndefined();
    model.archive = { ...model.archive, status: "error", error: "The host did not answer." };
    s.render();
    expect(empty()).toBe("Archived sessions could not be read.");
    press(action(s.tree, "Retry"));
    expect(model.retry).toHaveBeenCalledOnce();
    model.archive = { ...complete([sessionEntry("open")]), includeArchived: true };
    s.render();
    expect(empty()).toBe("No archived sessions.");
    expect(action(s.tree, "Retry")).toBeUndefined();
  });

  it("opens every filter in a popover over the list, and its first dismissal closes only that popover", async () => {
    const s = sheet();
    choose(s, "kontor-switch-more");
    const menu = byTestId(s.tree, "kontor-switch-filters")!;
    expect(menu.type).toBe(AnchoredMenu);
    expect(menu.props).toMatchObject({ dialog: true, label: "All filters", root: s.props.root, placement: { align: "end", width: 360 } });
    expect(menu.props.anchor).toBe(byTestId(s.tree, "kontor-switch-more")!.props.ref);
    // The chosen state takes focus as it opens.
    expect(byTestId(s.tree, "kontor-switch-more-recent")!.props.ref).toBeDefined();
    // The list under it stays where it was.
    expect(within(s.tree, "kontor-switch-sheet").some((node) => node.props.testID === "kontor-switch-more-panel")).toBe(false);
    expect(rowIds(s.tree)).toEqual(["agent-a"]);
    // The sheet hears Escape first; that closes the popover and leaves the sheet open.
    const node = {}; (byTestId(s.tree, "kontor-switch-more")!.props.ref as { current: unknown }).current = node;
    (byTestId(s.tree, "kontor-switch-sheet")!.props.onClose as () => void)(); s.render();
    expect(byTestId(s.tree, "kontor-switch-filters")).toBeUndefined();
    expect(s.onClose).not.toHaveBeenCalled();
    await settle(); expect(model.focusControl).toHaveBeenLastCalledWith(node);
    choose(s, "kontor-switch-more");
    (byTestId(s.tree, "kontor-switch-filters")!.props.onClose as () => void)(); s.render();
    expect(byTestId(s.tree, "kontor-switch-filters")).toBeUndefined();
    (byTestId(s.tree, "kontor-switch-sheet")!.props.onClose as () => void)();
    expect(s.onClose).toHaveBeenCalledOnce();
  });

  it("filters a More state in place and names it to screen readers on Filter, but sends Provider blocked to Kontor's exact reads", () => {
    const s = sheet({ directory: complete([...RUNNING, sessionEntry("done", { status: "closed", title: "Route review done" })]) });
    choose(s, "kontor-switch-more"); choose(s, "kontor-switch-more-closed");
    expect(byTestId(s.tree, "kontor-switch-more-panel")).toBeUndefined();
    expect(byTestId(s.tree, "kontor-switch-more")?.props).toMatchObject({ label: "Filter: Closed" });
    expect(byTestId(s.tree, "kontor-switch-more")!.props).not.toHaveProperty("selected");
    expect(rowIds(s.tree)).toEqual(["done"]);
    choose(s, "kontor-switch-more"); choose(s, "kontor-switch-more-provider_blocked");
    expect(s.onShowView).toHaveBeenCalledExactlyOnceWith({ status: "provider_blocked", query: "" });
    expect(byTestId(s.tree, "kontor-switch-more")?.props.label).toBe("Filter: Closed");
    expect(rowIds(s.tree)).toEqual(["done"]);
  });

  it("orders Last activity by the last prompt, never by a running turn or metadata updates, and keeps a turn-only session listed", () => {
    const at = (minutes: number) => new Date(NOW - minutes * 60_000).toISOString();
    const s = sheet({ directory: directory([
      prompted("prompted-3h", NOW - 180 * 60_000, { updatedAt: at(0) }),
      sessionEntry("turn-1h", { status: "running", activeTurnStartedAt: at(60), updatedAt: at(300) }),
      prompted("prompted-2h", NOW - 120 * 60_000, { updatedAt: at(240) }),
      sessionEntry("renamed-only", { updatedAt: at(0) }),
    ]) });
    choose(s, "kontor-switch-state-activity");
    expect(rowIds(s.tree)).toEqual(["prompted-2h", "prompted-3h", "turn-1h"]);
    expect(byTestId(s.tree, "kontor-switch-count")?.props.children).toBe("3 of 3");
  });

  describe("ASMA-9237 stable Last activity", () => {
    const at = (ms: number) => new Date(ms).toISOString();
    // The origin line names the place; the age is a separate text in the row's right column, empty without one.
    const origin = (s: ReturnType<typeof sheet>, id: string) => {
      const line = within(within(s.tree, `session-row-${id}`), "session-row-origin");
      const age = byTestId(line, "session-row-origin-age");
      return { lead: text(line.filter((node) => node !== age)).replaceAll("\n", ""), age: age ? text([age]) : "" };
    };
    // A minute-aligned start, so the shared clock's first tick lands just after a minute.
    const start = () => { vi.useFakeTimers(); vi.setSystemTime(NOW); };
    const seats = (patch: Record<string, Partial<DirectoryEntry>> = {}) => [
      prompted("a", NOW - 60_000, patch.a), prompted("b", NOW - 120_000, patch.b), prompted("c", NOW - 180_000, { status: "running", ...patch.c }),
    ].map((entry) => ({ ...entry, ...patch[entry.id] }));

    it("a running turn starting now leaves the row where it is", () => {
      start();
      try {
        const s = sheet({ sidebar: true, directory: directory(seats()) });
        expect(rowIds(s.tree)).toEqual(["a", "b", "c"]);
        s.props.directory = directory(seats({ c: { activeTurnStartedAt: at(NOW) } })); s.render();
        expect(rowIds(s.tree)).toEqual(["a", "b", "c"]);
        vi.advanceTimersByTime(5 * 60_000); s.render();
        expect(rowIds(s.tree)).toEqual(["a", "b", "c"]);
      } finally { vi.useRealTimers(); }
    });

    it("a new prompt moves a shown row only after the hold, while the count and arrivals stay live", () => {
      start();
      try {
        const s = sheet({ sidebar: true, directory: complete(seats()) });
        s.props.directory = complete([...seats({ c: { lastUserMessageAt: at(NOW) } }), prompted("new", NOW - 1000)]); s.render();
        // The asked row holds its place; the new session is listed at once, on top, and counted.
        expect(rowIds(s.tree)).toEqual(["new", "a", "b", "c"]);
        expect(byTestId(s.tree, "kontor-switch-count")?.props.children).toBe("4 of 4");
        vi.advanceTimersByTime(30_000); s.render();
        expect(rowIds(s.tree)).toEqual(["new", "a", "b", "c"]);
        vi.advanceTimersByTime(31_000); s.render();
        expect(rowIds(s.tree)).toEqual(["c", "new", "a", "b"]);
      } finally { vi.useRealTimers(); }
    });

    it("a state, search or Show more change re-sorts at once", () => {
      start();
      try {
        const s = sheet({ sidebar: true, directory: directory(seats()) });
        s.props.directory = directory(seats({ c: { lastUserMessageAt: at(NOW) } })); s.render();
        expect(rowIds(s.tree)).toEqual(["a", "b", "c"]);
        choose(s, "kontor-switch-state-running"); choose(s, "kontor-switch-state-activity");
        expect(rowIds(s.tree)).toEqual(["c", "a", "b"]);
        s.props.directory = directory(seats({ c: { lastUserMessageAt: at(NOW) }, b: { lastUserMessageAt: at(NOW + 1) } })); s.render();
        expect(rowIds(s.tree)).toEqual(["c", "a", "b"]);
        search(s, "session");
        expect(rowIds(s.tree)).toEqual(["b", "c", "a"]);
        // Show more: the 20th shown row is asked again, holds, and moves when the list is revealed.
        const many = (asked?: string) => Array.from({ length: 22 }, (_, index) => prompted(`s${index}`, `s${index}` === asked ? NOW : NOW - (index + 1) * 60_000));
        search(s, ""); s.props.directory = directory(many()); s.render();
        s.props.directory = directory(many("s19")); s.render();
        expect(rowIds(s.tree).indexOf("s19")).toBe(19);
        press(action(s.tree, "Show 2 more")); s.render();
        expect(rowIds(s.tree).slice(0, 2)).toEqual(["s19", "s0"]);
      } finally { vi.useRealTimers(); }
    });

    it("only Last activity holds: under Recent an opened session moves to the top at once, inside the hold window", () => {
      start();
      try {
        const entries = seats();
        recordVisit("host-a", "b", NOW - 3 * 60_000); recordVisit("host-a", "a", NOW - 2 * 60_000);
        const s = sheet({ directory: directory(entries), onOpen: (entry: DirectoryEntry) => recordVisit("host-a", entry.id) });
        expect(rowIds(s.tree)).toEqual(["a", "b"]);
        press(byTestId(within(s.tree, "session-row-b"), "session-row-body")); s.render();
        expect(rowIds(s.tree)).toEqual(["b", "a"]);
        // The same draw window under Last activity: an existing row asked again holds its place.
        choose(s, "kontor-switch-state-activity");
        expect(rowIds(s.tree)).toEqual(["a", "b", "c"]);
        s.props.directory = directory(seats({ c: { lastUserMessageAt: at(NOW) } })); s.render();
        expect(rowIds(s.tree)).toEqual(["a", "b", "c"]);
      } finally { vi.useRealTimers(); }
    });

    it("rows say when they were last asked only in Last activity", () => {
      start();
      try {
        const s = sheet({ sidebar: true, directory: directory([prompted("a", NOW - 5 * 60_000, { title: "LSA • ADHOC • topic", updatedAt: at(NOW - 2 * 60_000) }), sessionEntry("turn", { status: "running", title: "LSA • ADHOC • turn", activeTurnStartedAt: at(NOW), updatedAt: at(NOW - 60_000) })]) });
        expect(origin(s, "a")).toEqual({ lead: "LSA · ADHOC · Workspace", age: "asked 5m" });
        expect(origin(s, "turn")).toEqual({ lead: "LSA · ADHOC · Workspace", age: "" });
        choose(s, "kontor-switch-state-running");
        expect(origin(s, "turn")).toEqual({ lead: "LSA · ADHOC · Workspace", age: "upd 1m" });
        choose(s, "kontor-switch-more"); choose(s, "kontor-switch-more-all");
        expect(origin(s, "a")).toEqual({ lead: "LSA · ADHOC · Workspace", age: "upd 2m" });
      } finally { vi.useRealTimers(); }
    });
  });

  describe("ASMA-9126 opening state", () => {
    const at = (minutes: number) => new Date(NOW - minutes * 60_000).toISOString();
    const entries = [prompted("prompted-3h", NOW - 180 * 60_000), sessionEntry("turn-1h", { status: "running", activeTurnStartedAt: at(60) }), prompted("prompted-2h", NOW - 120 * 60_000), sessionEntry("never-prompted")];
    const selected = (s: ReturnType<typeof sheet>) => { measure(s, 600); return tiles(s).filter((node) => node.props.selected).map((node) => node.props.testID); };
    it("the sidebar opens on Last activity, newest prompt first", () => {
      const s = sheet({ sidebar: true, directory: directory(entries) });
      expect(selected(s)).toEqual(["kontor-switch-state-activity"]);
      expect(byTestId(s.tree, "kontor-switch-list")?.props.accessibilityLabel).toBe("Last activity sessions");
      expect(rowIds(s.tree)).toEqual(["prompted-2h", "prompted-3h", "turn-1h"]);
    });
    it("the switcher still opens on Last visited", () => {
      expect(selected(sheet({ directory: directory(entries) }))).toEqual(["kontor-switch-state-recent"]);
    });
    it("a state chosen in the sidebar holds through later draws and directory updates", () => {
      const s = sheet({ sidebar: true, directory: directory(entries) });
      choose(s, "kontor-switch-state-running");
      s.props.directory = directory([...entries, sessionEntry("turn-now", { status: "running", activeTurnStartedAt: at(0) })]); s.render(); s.render();
      expect(selected(s)).toEqual(["kontor-switch-state-running"]);
      expect(rowIds(s.tree).sort()).toEqual(["turn-1h", "turn-now"]);
    });
  });

  it("lists every state plainly until Grouped view is turned on, and saves each press", () => {
    const s = sheet({ directory: complete(RUNNING) });
    choose(s, "kontor-switch-state-running");
    const control = () => s.tree.find((node) => node.type === SessionLayoutControl)!.props as unknown as Parameters<typeof SessionLayoutControl>[0];
    expect(s.tree.some((node) => node.type === OrganizationRowView)).toBe(false);
    expect([control().value, control().disabled]).toEqual(["flat", undefined]);
    control().onChange("grouped");
    expect(model.settings.save).toHaveBeenLastCalledWith(expect.objectContaining({ layout: "grouped" }), "rev-1");
    model.settings.values = { ...DEFAULT_ORGANIZATION_SETTINGS, layout: "grouped" }; s.render();
    expect(control().value).toBe("grouped");
    expect(s.tree.some((node) => node.type === OrganizationRowView)).toBe(true);
    control().onChange("flat");
    expect(model.settings.save).toHaveBeenLastCalledWith(expect.objectContaining({ layout: "flat" }), "rev-1");
  });

  it("groups Last visited and Last activity too, each group in that state's own order, held in Last activity", () => {
    vi.useFakeTimers(); vi.setSystemTime(NOW);
    try {
      model.settings.values = { ...DEFAULT_ORGANIZATION_SETTINGS, layout: "grouped" };
      const place = (desk: string) => ({ projectKey: `prj_${desk}`, projectName: `DESK • ${desk}`, workspaceId: `wks_${desk}` });
      const seats = (asked: number) => [prompted("a-old", asked, place("ADAM")), prompted("q-new", NOW - 60_000, place("QA")), prompted("a-new", NOW - 120_000, place("ADAM")), prompted("q-old", NOW - 240_000, place("QA"))];
      recordVisit("host-a", "a-new", NOW - 3000); recordVisit("host-a", "q-old", NOW - 2000); recordVisit("host-a", "a-old", NOW - 1000);
      const s = sheet({ directory: complete(seats(NOW - 180_000)) });
      const control = () => s.tree.find((node) => node.type === SessionLayoutControl)!.props;
      const inDesk = (desk: string) => rowIds(s.tree).filter((id) => id.startsWith(desk));
      expect([control().value, control().disabled]).toEqual(["grouped", undefined]);
      expect(topGroups(s.tree)).toHaveLength(2);
      expect([inDesk("a"), inDesk("q")]).toEqual([["a-old", "a-new"], ["q-old"]]);
      choose(s, "kontor-switch-state-activity");
      expect([control().value, control().disabled]).toEqual(["grouped", undefined]);
      expect([inDesk("a"), inDesk("q")]).toEqual([["a-new", "a-old"], ["q-new", "q-old"]]);
      s.props.directory = complete(seats(NOW)); s.render();
      expect(inDesk("a")).toEqual(["a-new", "a-old"]);
      vi.advanceTimersByTime(61_000); s.render();
      expect(inDesk("a")).toEqual(["a-old", "a-new"]);
    } finally { vi.useRealTimers(); }
  });

  it("draws one line between sessions: none under the last, nor over a top-level group's own line", () => {
    const place = (desk: string) => ({ status: "idle" as const, projectKey: `prj_${desk}`, projectName: `DESK • ${desk}`, workspaceId: `wks_${desk}` });
    const s = sheet({ directory: complete([sessionEntry("a1", place("ADAM")), sessionEntry("a2", place("ADAM")), sessionEntry("q1", place("QA")), sessionEntry("q2", place("QA"))]) });
    choose(s, "kontor-switch-more"); choose(s, "kontor-switch-more-all");
    const lines = () => s.tree.filter((node) => node.type === DenseSessionRow).map((node) => node.props.separated);
    expect(lines()).toEqual([true, true, true, false]);
    model.settings.values = { ...DEFAULT_ORGANIZATION_SETTINGS, layout: "grouped" }; s.render();
    expect(rowIds(s.tree)).toHaveLength(4);
    expect(lines()).toEqual([true, false, true, false]);
  });

  it("opens every group of a short grouped state until it is collapsed here, with no favorite stars", () => {
    model.settings.values = { ...DEFAULT_ORGANIZATION_SETTINGS, layout: "grouped" };
    const s = sheet({ directory: complete(RUNNING.slice(0, 10)) });
    choose(s, "kontor-switch-state-running");
    const headers = () => s.tree.filter((node) => node.type === OrganizationRowView && (node.props.row as { kind: string }).kind === "group")
      .map((node) => elements(node).find((child) => child.props["aria-expanded"] !== undefined)!);
    expect(headers().length).toBeGreaterThan(0);
    expect(headers().every((node) => node.props["aria-expanded"] === true)).toBe(true);
    expect(s.tree.some((node) => /^(Unfavorite|Favorite) /.test(String(node.props.accessibilityLabel)))).toBe(false);
    press(headers()[0]); s.render();
    expect(headers()[0]!.props["aria-expanded"]).toBe(false);
    expect(rowIds(s.tree)).toEqual([]);
  });

  it("closes top-level desks on a long grouped list, caps each opened desk separately, and keeps the chosen state", () => {
    model.settings.values = { ...DEFAULT_ORGANIZATION_SETTINGS, layout: "grouped" };
    const adam = Array.from({ length: 25 }, (_, index) => sessionEntry(`adam-${index}`, { status: "idle", projectKey: "prj_adam", projectName: "DESK • ADAM", workspaceId: "wks_adam", title: `Adam review ${index}` }));
    const review = Array.from({ length: 25 }, (_, index) => sessionEntry(`review-${index}`, { status: "idle", projectKey: "prj_review", projectName: "DESK • PR REVIEW", workspaceId: "wks_review", title: `Review ${index}` }));
    const s = sheet({ sidebar: true, directory: complete([...adam, ...review]) });
    measure(s, 600);
    choose(s, "kontor-switch-state-all");
    expect(topGroups(s.tree).map((group) => group.label).sort()).toEqual(["DESK • ADAM", "DESK • PR REVIEW"]);
    for (const group of topGroups(s.tree)) expect(group.aggregate.total).toBe(25);
    expect(rowIds(s.tree)).toEqual([]);
    expect(groupHeader(s.tree, "DESK • ADAM").props["aria-expanded"]).toBe(false);
    expect(groupHeader(s.tree, "DESK • PR REVIEW").props["aria-expanded"]).toBe(false);
    choose(s, "kontor-switch-state-recent"); choose(s, "kontor-switch-state-all");
    press(groupHeader(s.tree, "DESK • PR REVIEW")); s.render();
    expect(groupHeader(s.tree, "DESK • PR REVIEW").props["aria-expanded"]).toBe(true);
    expect(groupHeader(s.tree, "DESK • ADAM").props["aria-expanded"]).toBe(false);
    const reviewShown = rowIds(s.tree);
    expect(reviewShown).toHaveLength(19);
    expect(reviewShown.every((id) => id.startsWith("review-"))).toBe(true);
    press(groupHeader(s.tree, "DESK • PR REVIEW")); s.render();
    expect(rowIds(s.tree)).toEqual([]);
    press(groupHeader(s.tree, "DESK • ADAM")); s.render();
    const adamShown = rowIds(s.tree);
    expect(adamShown).toHaveLength(19);
    expect(adamShown.every((id) => id.startsWith("adam-"))).toBe(true);
    press(groupHeader(s.tree, "DESK • PR REVIEW")); s.render();
    expect(rowIds(s.tree).filter((id) => id.startsWith("review-"))).toEqual(reviewShown);
    expect(rowIds(s.tree).filter((id) => id.startsWith("adam-"))).toEqual(adamShown);
    press(groupHeader(s.tree, "DESK • ADAM")); s.render();
    expect(groupHeader(s.tree, "DESK • ADAM").props["aria-expanded"]).toBe(false);
    expect(rowIds(s.tree).filter((id) => id.startsWith("review-"))).toEqual(reviewShown);
  });

  it("starts a short grouped list open with every matching row shown", () => {
    model.settings.values = { ...DEFAULT_ORGANIZATION_SETTINGS, layout: "grouped" };
    const entries = [
      ...Array.from({ length: 3 }, (_, index) => sessionEntry(`adam-${index}`, { status: "idle", projectKey: "prj_adam", projectName: "DESK • ADAM", workspaceId: "wks_adam" })),
      ...Array.from({ length: 3 }, (_, index) => sessionEntry(`review-${index}`, { status: "idle", projectKey: "prj_review", projectName: "DESK • PR REVIEW", workspaceId: "wks_review" })),
    ];
    const s = sheet({ sidebar: true, directory: complete(entries) });
    measure(s, 600);
    choose(s, "kontor-switch-state-all");
    expect(rowIds(s.tree)).toHaveLength(6);
    expect(groupHeader(s.tree, "DESK • ADAM").props["aria-expanded"]).toBe(true);
    expect(groupHeader(s.tree, "DESK • PR REVIEW").props["aria-expanded"]).toBe(true);
    const headers = s.tree.filter((node) => node.type === OrganizationRowView && (node.props.row as { kind: string }).kind === "group")
      .map((node) => elements(node).find((child) => child.props["aria-expanded"] !== undefined)!);
    expect(headers.every((header) => header.props["aria-expanded"] === true)).toBe(true);
    expect(byTestId(s.tree, "kontor-switch-count")?.props.children).toBe("6 sessions");
    expect(action(s.tree, "Show more")).toBeUndefined();
  });

  it("shows matching sessions and an unnumbered Show more under a grouped list", () => {
    model.settings.values = { ...DEFAULT_ORGANIZATION_SETTINGS, layout: "grouped" };
    const entries = [
      ...Array.from({ length: 25 }, (_, index) => sessionEntry(`adam-${index}`, { status: "idle", projectKey: "prj_adam", projectName: "DESK • ADAM", workspaceId: "wks_adam" })),
      ...Array.from({ length: 25 }, (_, index) => sessionEntry(`review-${index}`, { status: "idle", projectKey: "prj_review", projectName: "DESK • PR REVIEW", workspaceId: "wks_review" })),
    ];
    const s = sheet({ sidebar: true, directory: complete(entries) });
    measure(s, 600);
    choose(s, "kontor-switch-state-all");
    expect(byTestId(s.tree, "kontor-switch-count")?.props.children).toBe("50 sessions");
    expect(action(s.tree, "Show more")).toBeUndefined();
    press(groupHeader(s.tree, "DESK • ADAM")); s.render();
    press(groupHeader(s.tree, "DESK • PR REVIEW")); s.render();
    expect(rowIds(s.tree)).toHaveLength(38);
    const more = action(s.tree, "Show more");
    expect(more).toBeDefined();
    expect(more!.props.label).toBe("Show more");
    expect(more!.props.accessibilityLabel).toBe("Show all hidden rows in the open groups");
    expect(byTestId(s.tree, "kontor-switch-count")?.props.children).toBe("50 sessions");
    press(more); s.render();
    expect(rowIds(s.tree)).toHaveLength(50);
    expect(action(s.tree, "Show more")).toBeUndefined();
    expect(byTestId(s.tree, "kontor-switch-count")?.props.children).toBe("50 sessions");
  });

  it("caps a long grouped sidebar to its top-level desks and a short row window", () => {
    model.settings.values = { ...DEFAULT_ORGANIZATION_SETTINGS, layout: "grouped" };
    const desks = [["prj_review", "DESK • PR REVIEW", "wks_review", "review"], ["prj_adam", "DESK • ADAM", "wks_adam", "adam"], ["prj_tickets", "DESK • TICKETS", "wks_tickets", "tickets"]] as const;
    const entries = desks.flatMap(([projectKey, projectName, workspaceId, prefix]) =>
      Array.from({ length: 400 }, (_, index) => sessionEntry(`${prefix}-${index}`, { status: "idle", projectKey, projectName, workspaceId, title: `${prefix} ${index}` })));
    const s = sheet({ sidebar: true, directory: complete(entries) });
    measure(s, 600);
    choose(s, "kontor-switch-state-all");
    expect(byTestId(s.tree, "kontor-switch-list")?.type).toBe("ScrollView");
    expect(rowIds(s.tree)).toEqual([]);
    expect(topGroups(s.tree).map((group) => group.label).sort()).toEqual(["DESK • ADAM", "DESK • PR REVIEW", "DESK • TICKETS"]);
    for (const group of topGroups(s.tree)) expect(group.aggregate.total).toBe(400);
    expect(byTestId(s.tree, "kontor-switch-count")?.props.children).toBe("1200 sessions");
    press(groupHeader(s.tree, "DESK • PR REVIEW")); s.render();
    expect(rowIds(s.tree)).toHaveLength(19);
    expect(action(s.tree, "Show more")).toBeDefined();
  });

  it("offers Clear recent only on Last visited", () => {
    const s = sheet();
    expect(action(s.tree, "Clear recent")).toBeDefined();
    choose(s, "kontor-switch-state-running");
    expect(action(s.tree, "Clear recent")).toBeUndefined();
    choose(s, "kontor-switch-state-recent");
    expect(action(s.tree, "Clear recent")).toBeDefined();
  });

  it("marks the session it was opened from", () => {
    recordVisit("host-a", "agent-b", Date.now() - 600_000);
    const s = sheet({ currentId: "agent-a", directory: directory([prompted("agent-a", Date.now() - 60_000), sessionEntry("agent-b")]) });
    expect(text(within(s.tree, "session-row-agent-a"))).toContain("open now");
    expect(text(within(s.tree, "session-row-agent-b"))).toMatch(/open \d+m/);
    expect(within(s.tree, "session-row-agent-a").filter((node) => node.props.testID === "session-row-marker")).toHaveLength(1);
    expect(within(s.tree, "session-row-agent-b").filter((node) => node.props.testID === "session-row-marker")).toHaveLength(0);
  });

  it("covers the screen on a phone and does not steal focus there", () => {
    const s = sheet({ compact: true, rootSize: { width: 320, height: 640 } });
    expect(s.tree[0]!.props.placement).toEqual({ align: "stretch", width: 0, cover: true });
    expect(byTestId(s.tree, "kontor-switch-search")?.props.autoFocus).toBe(false);
  });

  it("restores trigger focus through the shared native helper on Close and panel dismissal", async () => {
    const s = sheet();
    press(action(s.tree, "Close"));
    expect(s.onClose).toHaveBeenCalledTimes(1);
    await settle();
    expect(model.focusControl).toHaveBeenCalledTimes(1);
    (s.tree[0]!.props.onClose as () => void)();
    await settle();
    expect(model.focusControl).toHaveBeenCalledTimes(2);
  });

  it.each([[false, 1], [true, 0]])("choosing another server from the projects of a sidebar=%s list opens its own Kontor page %i times", async (sidebar, opened) => {
    model.settings.values = { ...model.settings.values, projectLibrary: { hostId: "host-a", roots: [], ignored: [], projects: [{ id: "folder:" + "1".repeat(64), path: "/fixtures/adam", name: "Work", icon: "Folder", color: "#336699" }] } };
    const other = { show: vi.fn(), hide: vi.fn(), open: vi.fn() }, leave = joinInstallations("host-b", other);
    try {
      const s = sheet({ sidebar });
      await settle(); s.render();
      (s.tree.find(node => node.type === ProjectChip)!.props.onPress as () => void)(); s.render();
      (s.tree.find(node => node.type === ProjectPanel)!.props.onSelectServer as (id: string) => void)("host-b");
      expect([sessionServer(), other.open.mock.calls.length]).toEqual(["host-b", opened]);
    } finally { leave(); selectSessionServer(undefined); }
  });

  it("requires a verified installation when reopening a pinned server as the only remaining host", async () => {
    model.hosts = [{ serverId: "host-b", status: "online", label: "B" }];
    model.rpc["projects.host"] = vi.fn(async () => "host-a");
    selectSessionServer("host-b");
    try {
      const s = sheet({ sidebar: true, hostId: "host-b", isListed: () => true });
      await settle(); s.render();
      expect(text(s.tree)).toContain(OPEN_ONLY);
      expect(model.rpc["sessions.create-options"]).not.toHaveBeenCalled();
    } finally { selectSessionServer(undefined); }
  });

  it("shows a disabled New chat while the multi-host sidebar checks the installation", async () => {
    model.hosts.push({ serverId: "host-b", status: "online", label: "B" });
    let finish!: (value: string) => void;
    model.rpc["projects.host"] = vi.fn(() => new Promise<string>(resolve => { finish = resolve; }));
    const s = sheet({ sidebar: true });
    await settle(); s.render();
    expect(byTestId(s.tree, "kontor-switch-new-chat")?.props).toMatchObject({ disabled: true, onPress: undefined, accessibilityState: { busy: true } });
    expect(model.rpc["sessions.create-options"]).not.toHaveBeenCalled();
    expect(rowIds(s.tree)).toEqual([]);
    finish("host-a"); await settle(); s.render(); await settle(); s.render();
    expect(byTestId(s.tree, "kontor-switch-new-chat")?.props.disabled).toBe(false);
    expect(model.rpc["sessions.create"]).not.toHaveBeenCalled();
  });

  it("blocks a sidebar tied to another installation before reading the new lead catalog", async () => {
    model.hosts.push({ serverId: "host-b", status: "online", label: "B" });
    model.rpc["projects.host"] = vi.fn(async () => "host-b");
    const s = sheet({ sidebar: true });
    await settle(); s.render();
    expect(text(s.tree)).toContain(OPEN_ONLY);
    expect(byTestId(s.tree, "kontor-switch-new-chat")).toBeUndefined();
    expect(model.rpc["sessions.create-options"]).not.toHaveBeenCalled();
    expect(model.rpc["sessions.create"]).not.toHaveBeenCalled();
  });

  describe("ASMA-9736 another server's sessions", () => {
    const project = { id: "folder:" + "c".repeat(64), name: "Garden", path: "/garden", icon: "House", color: "#75bb8b" };
    async function other(entries: DirectoryEntry[], patch: Parameters<typeof sheet>[0] = {}) {
      model.hosts.push({ serverId: "host-b", status: "online", label: "Other" });
      model.rpc["projects.host"] = vi.fn(async () => "host-a");
      const s = sheet({ sidebar: true, hostId: "host-b", isListed: () => true, directory: directory(entries), ...patch });
      await settle(); s.render(); await settle(); s.render();
      return s;
    }
    const menu = (s: ReturnType<typeof sheet>) => (s.tree.find((node) => node.type === SessionActionsMenu)!.props.actions as SessionAction[]).map((item) => item.key);

    it("uses the usual list: states, search, newest prompt first and the same rows", async () => {
      const s = await other([prompted("older", NOW - 3 * 3_600_000), prompted("newer", NOW - 60_000), sessionEntry("busy", { status: "running" }),
        prompted("archived", NOW, { archivedAt: "2026-10-22" })]);
      expect(byTestId(s.tree, "kontor-switch-list")?.props.accessibilityLabel).toBe("Last activity sessions");
      expect(rowIds(s.tree)).toEqual(["newer", "older"]);
      measure(s, 600);
      choose(s, "kontor-switch-state-running");
      expect(rowIds(s.tree)).toEqual(["busy"]);
      choose(s, "kontor-switch-state-all");
      expect(rowIds(s.tree).sort()).toEqual(["busy", "newer", "older"]);
      search(s, "older");
      expect(rowIds(s.tree)).toEqual(["older"]);
    });

    it("opens a session on its own server and offers nothing that changes one", async () => {
      const remote = prompted("shared", NOW, { title: "Remote report" });
      // The original server can total tokens, so silence below means the other server's IDs were never sent to it.
      model.rpc["sessions.navigator-capabilities"] = vi.fn(async () => ({ ...UNSUPPORTED, usageTotals: { supported: true } }));
      const s = await other([remote], { compact: true });
      await new Promise((resolve) => setTimeout(resolve, 350)); s.render();
      expect(model.rpc["sessions.navigator-capabilities"]).toHaveBeenCalled();
      expect(s.tree.filter((node) => node.type === SwipeToArchive).map((node) => node.props.enabled)).toEqual([false]);
      expect(text(s.tree)).toContain("Remote report");
      expect(text(s.tree)).toContain(OPEN_ONLY);
      expect(menu(s)).toEqual(["copy-id", "details"]);
      const row = s.tree.find((node) => node.type === DenseSessionRow)!;
      expect(row.props.onSelectStart).toBeUndefined();
      expect(s.tree.some((node) => node.type === ProjectChip)).toBe(false);
      expect(byTestId(s.tree, "kontor-switch-new-chat")).toBeUndefined();
      press(row);
      expect(s.onOpen).toHaveBeenCalledExactlyOnceWith(remote);
      const details = (s.tree.find((node) => node.type === SessionActionsMenu)!.props.actions as SessionAction[]).find((item) => item.key === "details")!;
      void details.perform(); s.render();
      expect(s.tree.find((node) => (node.type as { name?: string }).name === "SwitchDetails")!.props.capacity).toBeNull();
      expect(model.settings.save).not.toHaveBeenCalled();
      for (const method of ["sessions.create-options", "sessions.usage-totals"]) expect(model.rpc[method]).not.toHaveBeenCalled();
    });

    it("never applies the original server's project, favorites or labels", async () => {
      model.settings.values = { ...DEFAULT_ORGANIZATION_SETTINGS, favorites: ["shared"],
        projectLibrary: { hostId: "host-a", selected: project.id, projects: [project], roots: [], ignored: [] } };
      const s = await other([prompted("shared", NOW, { cwd: "/elsewhere" })]);
      expect(rowIds(s.tree)).toEqual(["shared"]);
      expect(text(s.tree)).not.toContain("Garden");
      measure(s, 1200);
      expect(byTestId(s.tree, "kontor-switch-state-attention")).toBeDefined();
      expect(byTestId(s.tree, "kontor-switch-state-favorites")).toBeUndefined();
      choose(s, "kontor-switch-more");
      for (const key of ["favorites", "provider_blocked", "sessions", "archived"]) expect(byTestId(s.tree, "kontor-switch-more-" + key)).toBeUndefined();
      expect(byTestId(s.tree, "kontor-switch-more-idle")).toBeDefined();
      expect(model.list).not.toHaveBeenCalled();
    });

    it("groups by the server's own names, never this installation's labels for the same id", async () => {
      model.settings.values = { ...DEFAULT_ORGANIZATION_SETTINGS, layout: "grouped", displayMappings: { "session:busy": { workstream: "Local label", epic: "ASMA-1" } } };
      const busy = sessionEntry("busy", { status: "running" });
      const groups = (s: ReturnType<typeof sheet>) => { measure(s, 600); choose(s, "kontor-switch-state-running");
        return s.tree.filter((node) => node.type === OrganizationRowView).map((node) => node.props.row as { kind: string; group?: { label: string } }).flatMap((row) => row.group?.label ?? []).join(" / "); };
      expect(groups(sheet({ directory: complete([busy]) }))).toMatch(/Local label|ASMA-1/i);
      const remote = groups(await other([busy]));
      expect(remote).not.toBe("");
      expect(remote).not.toMatch(/Local label|ASMA-1/i);
    });

    it("opens on All when the server reports no prompt times, and keeps a state chosen after that", async () => {
      const s = await other([sessionEntry("quiet"), sessionEntry("archived", { archivedAt: "2026-10-22" })]);
      expect(byTestId(s.tree, "kontor-switch-list")?.props.accessibilityLabel).toBe("All sessions");
      expect(rowIds(s.tree)).toEqual(["quiet"]);
      measure(s, 600);
      choose(s, "kontor-switch-state-activity");
      expect(rowIds(s.tree)).toEqual([]);
    });

    it("keeps the original server's layout setting read-only", async () => {
      const s = await other(RUNNING);
      choose(s, "kontor-switch-state-running");
      expect(s.tree.find((node) => node.type === SessionLayoutControl)?.props.disabled).toBe("Grouped view can only be changed on the original server.");
    });

    it("says why a session cannot open when it is unlisted or its server is offline", async () => {
      const s = await other([prompted("shared", NOW), prompted("gone", NOW - 1000)], { isListed: (id: string) => id === "shared" });
      const row = (id: string) => s.tree.find((node) => node.type === DenseSessionRow && (node.props.entry as DirectoryEntry).id === id)!;
      expect(row("shared").props.note).toBeNull();
      expect(row("gone").props.note).toBe("Unavailable");
      press(row("gone"));
      s.props.hostStatus = "offline"; s.render();
      expect(text(s.tree)).toContain("Sessions open again when this server reconnects.");
      press(row("shared"));
      expect(s.onOpen).not.toHaveBeenCalled();
      expect(model.toast.error).toHaveBeenCalledTimes(2);
    });

    it("never calls an unread server empty, and says so once it was read", async () => {
      const s = await other([], { directory: { ...directory([], false), status: "loading", lastUpdatedAt: null } });
      const said = () => [byTestId(s.tree, "kontor-switch-empty"), byTestId(s.tree, "kontor-switch-count")].map((node) => node?.props.children);
      expect(said()).toEqual(["No sessions have been read from this host yet.", "Total unavailable"]);
      s.props.hostStatus = "offline"; s.render();
      expect(said()).toEqual(["No sessions have been read from this host yet.", "Total unavailable"]);
      s.props.hostStatus = "online"; s.props.directory = complete([]); s.render(); await settle(); s.render();
      expect(said()).toEqual(["No Last activity sessions on this host.", "0 of 0"]);
      s.props.hostStatus = "offline"; s.render();
      expect(said()).toEqual(["No Last activity sessions on this host.", "0 of 0"]);
    });

    it("stays on All when a server without prompt times reports its first prompt", async () => {
      const s = await other([sessionEntry("quiet"), sessionEntry("other")]);
      s.props.directory = directory([prompted("quiet", NOW), sessionEntry("other")]); s.render(); await settle(); s.render();
      expect(byTestId(s.tree, "kontor-switch-list")?.props.accessibilityLabel).toBe("All sessions");
      expect(rowIds(s.tree).sort()).toEqual(["other", "quiet"]);
    });

    it("keeps the list when Favorites was chosen before the original server went away", async () => {
      model.hosts.push({ serverId: "host-b", status: "online", label: "Other" });
      model.rpc["projects.host"] = vi.fn(async () => "host-a");
      model.settings.values = { ...DEFAULT_ORGANIZATION_SETTINGS, favorites: ["agent-a"] };
      const s = sheet({ sidebar: true, isListed: () => true, directory: directory([prompted("agent-a", NOW)]) });
      await settle(); s.render(); await settle(); s.render();
      measure(s, 1200);
      choose(s, "kontor-switch-state-favorites");
      expect(byTestId(s.tree, "kontor-switch-list")?.props.accessibilityLabel).toBe("Favorites sessions");
      s.props.hostStatus = "offline"; s.render();
      expect(byTestId(s.tree, "kontor-switch-list")?.props.accessibilityLabel).toBe("Last activity sessions");
      expect(rowIds(s.tree)).toEqual(["agent-a"]);
    });

    it("says where the Kontor tile leads", async () => {
      const label = (s: ReturnType<typeof sheet>) => byTestId(s.tree, "kontor-switch-kontor")?.props.label;
      const s = await other([prompted("shared", NOW)]);
      // Also shown while the original server is away, when it opens Overview: the help must be true for both.
      expect(byTestId(s.tree, "kontor-switch-kontor")?.props).toMatchObject({ label: "Open Kontor", help: "Open the full Kontor screen." });
      expect(label(sheet({ sidebar: true, otherServer: true, hostId: "host-b" }))).toBe("Kontor on the original server");
    });

    it("treats the full screen's page for another server the same way without asking this installation who it is", async () => {
      model.rpc["projects.host"] = vi.fn(async () => "host-b");
      const s = sheet({ sidebar: true, otherServer: true, hostId: "host-b", isListed: () => true, directory: directory([prompted("shared", NOW)]) });
      await settle(); s.render();
      expect(rowIds(s.tree)).toEqual(["shared"]);
      expect(menu(s)).toEqual(["copy-id", "details"]);
      expect(model.rpc["projects.host"]).not.toHaveBeenCalled();
      expect(model.rpc["sessions.create-options"]).not.toHaveBeenCalled();
    });

    it("drops a selection's checkboxes while the original server is away, and restores them after", async () => {
      model.hosts.push({ serverId: "host-b", status: "online", label: "Other" });
      model.rpc["projects.host"] = vi.fn(async () => "host-a");
      const s = sheet({ sidebar: true, isListed: () => true, directory: directory([prompted("agent-a", NOW)]) });
      await settle(); s.render(); await settle(); s.render();
      const row = () => s.tree.find((node) => node.type === DenseSessionRow)!;
      (row().props.onSelectStart as () => void)(); s.render();
      expect((row().props.mode as { kind: string }).kind).toBe("select");
      s.props.hostStatus = "offline"; s.render();
      expect((row().props.mode as { kind: string }).kind).toBe("open");
      expect(s.tree.some((node) => node.type === SelectionBar)).toBe(false);
      s.props.hostStatus = "online"; s.render(); await settle(); s.render();
      expect((row().props.mode as { kind: string }).kind).toBe("select");
    });
  });

  it("keeps the sidebar read-only when the installation disappears or its identity check fails", async () => {
    model.hosts.push({ serverId: "host-b", status: "online", label: "Other" });
    model.rpc["projects.host"] = vi.fn(async () => { throw new Error("Offline"); });
    const s = sheet({ sidebar: true, hostId: "host-b", isListed: () => true });
    await settle(); s.render();
    expect(action(s.tree, "Retry Kontor connection")).toBeDefined();
    model.hosts = model.hosts.filter(host => host.serverId === "host-b");
    s.render(); await settle(); s.render();
    expect(byTestId(s.tree, "kontor-switch-new-chat")).toBeUndefined();
    expect(model.rpc["sessions.create-options"]).not.toHaveBeenCalled();
    choose(s, "kontor-switch-more"); choose(s, "kontor-switch-more-all");
    press(s.tree.find((node) => node.type === DenseSessionRow));
    expect(s.onOpen).toHaveBeenCalledTimes(1);
    expect(model.settings.save).not.toHaveBeenCalled();
  });

  it.each(["activity", "archived", "provider_blocked"] as const)("retains the saved folder ID as Sessions opens from %s", async status => {
    const project = { id: "folder:" + "b".repeat(64), name: "Garden", path: "/garden", icon: "House", color: "#75bb8b" };
    model.settings.values = { ...DEFAULT_ORGANIZATION_SETTINGS,
      projectLibrary: { hostId: "host-a", selected: project.id, projects: [project], roots: [], ignored: [] } };
    const s = sheet({ sidebar: true });
    await settle(); s.render();
    search(s, "  rose  ");
    choose(s, "kontor-switch-more");
    // Provider blocked is evidence that only Sessions reads, so it opens there at once.
    if (status === "archived") { choose(s, "kontor-switch-more-archived"); choose(s, "kontor-switch-more"); }
    press(byTestId(s.tree, "kontor-switch-more-" + (status === "provider_blocked" ? status : "sessions")));
    expect(s.onShowView).toHaveBeenCalledExactlyOnceWith({ folderId: project.id, query: "rose", status });
  });

  it.each([true, false])("revokes an open folder archive review on workspace departure (sidebar %s)", async sidebar => {
    const linked = linkedFolder();
    const rpc = archiveFixture();
    const s = sheet({ sidebar, directory: complete([prompted("agent-a", NOW, { cwd: "/external", workspaceId: linked.id })]) });
    await settle(); s.render();
    const row = s.tree.find(node => node.type === DenseSessionRow)!;
    (row.props.onSelectStart as () => void)(); s.render();
    const bar = () => s.tree.find(node => node.type === SelectionBar)!.props as Parameters<typeof SelectionBar>[0];
    expect(bar().count).toBe(1); bar().archive.onPress(); await settle(); s.render();
    const dialog = () => s.tree.find(node => node.type === BulkArchiveDialog);
    const old = dialog()!.props as Parameters<typeof BulkArchiveDialog>[0];
    expect(old.lifecycle.review?.rows.map(row => row.id)).toEqual(["agent-a"]);
    model.workspaces = []; s.render();
    expect(dialog()).toBeUndefined();
    model.workspaces = [linked]; s.render(); await settle(); s.render();
    expect(dialog()).toBeUndefined(); expect(bar().count).toBe(0);
    await old.lifecycle.run();
    expect(rpc.execute).not.toHaveBeenCalled();
  });

  it.each([true, false])("includes native project workspaces outside the folder (sidebar %s)", async sidebar => {
    const root = { id: "folder:" + "a".repeat(64), name: "Garden", path: "/work/garden", icon: "House", color: "#75bb8b" };
    const nested = { ...root, id: "folder:" + "b".repeat(64), path: "/work/garden/tools" };
    const library = { hostId: "host-a", selected: root.id as string | null, projects: [root, nested], roots: [], ignored: [] };
    model.settings.values = { ...DEFAULT_ORGANIZATION_SETTINGS, projectLibrary: library };
    const workspace = (id: string, projectRootPath: string, hostId = "host-a") => ({ id, projectRootPath, hostId });
    model.workspaces = [workspace("linked", root.path), workspace("foreign", root.path, "host-b"),
      workspace("sibling", root.path + "-other"), workspace("tools", nested.path)];
    const row = (id: string, workspaceId: string | null, cwd = "/external/" + id) =>
      sessionEntry(id, { workspaceId, cwd, projectName: root.name });
    const entries = [row("local", null, root.path), row("worker", "linked"), row("second", "linked"),
      row("elsewhere", "foreign"), row("adjacent", "sibling"), row("tool", "tools"), row("unknown", null),
      row("explicit", "linked", nested.path + "/other")];
    const s = sheet({ sidebar, directory: complete(entries) });
    await settle(); s.render();
    measure(s, 600); choose(s, "kontor-switch-state-all");
    expect(rowIds(s.tree).sort()).toEqual(["local", "second", "worker"]);
    expect(byTestId(s.tree, "kontor-switch-count")?.props.children).toBe("3 of 3");
    search(s, "worker");
    expect(rowIds(s.tree)).toEqual(["worker"]);
    search(s, "");
    model.workspaces = model.workspaces.filter(w => w.id !== "linked");
    s.render();
    expect(rowIds(s.tree)).toEqual(["local"]);
    library.selected = nested.id;
    s.render(); s.render();
    expect(rowIds(s.tree).sort()).toEqual(["explicit", "tool"]);
    library.selected = null;
    s.render(); s.render();
    expect(rowIds(s.tree)).toHaveLength(entries.length);
    expect(model.rpc["sessions.create"]).not.toHaveBeenCalled();
  });

  it.each([true, false])("includes native desk-room sessions in a chosen project unless another saved project owns their folder, and keeps counts, groups, selection and archive on that same set (sidebar %s)", async sidebar => {
    const root = { id: "folder:" + "a".repeat(64), name: "ASMA", path: "/work/catalog", icon: "Building2", color: "#75bb8b" };
    const other = { id: "folder:" + "b".repeat(64), name: "Garden", path: "/work/garden", icon: "House", color: "#75bb8b" };
    model.settings.values = { ...DEFAULT_ORGANIZATION_SETTINGS, layout: "grouped",
      projectLibrary: { hostId: "host-a", selected: root.id, projects: [root, other], roots: [], ignored: [] } };
    const entries = [
      sessionEntry("desk-running", { status: "running", cwd: "/desk/PR-REVIEW/fix", workspaceId: "desk-ws", projectKey: "prj_review", projectName: "DESK • PR REVIEW" }),
      sessionEntry("desk-attention", { status: "idle", requiresAttention: true, attentionReason: "finished", cwd: "/desk/ADAM/fix", workspaceId: "desk-ws-adam", projectKey: "prj_adam", projectName: "DESK • ADAM" }),
      sessionEntry("selected-idle", { status: "idle", cwd: "/work/catalog/subdir", workspaceId: "wks-selected", projectKey: "prj_selected", projectName: "Project" }),
      sessionEntry("desk-elsewhere", { status: "running", cwd: "/work/garden/desk", workspaceId: "desk-ws-other", projectKey: "prj_other", projectName: "DESK • TICKETS" }),
      sessionEntry("outside", { status: "running", cwd: "/external/other", workspaceId: "wks-other", projectKey: "prj_outside", projectName: "Project" }),
    ];
    const archive = archiveFixture();
    const s = sheet({ sidebar, directory: complete(entries) });
    await settle(); s.render();
    measure(s, 600);
    const cases = [["all", ["desk-attention", "desk-running", "selected-idle"]], ["running", ["desk-running"]], ["attention", ["desk-attention"]]] as const;
    for (const [state, expected] of cases) {
      choose(s, `kontor-switch-state-${state}`);
      expect(rowIds(s.tree).sort()).toEqual([...expected]);
      expect(byTestId(s.tree, `kontor-switch-state-${state}`)?.props.count).toMatchObject({ text: String(expected.length) });
      const top = s.tree.filter((node) => node.type === OrganizationRowView && (node.props.row as { kind: string }).kind === "group"
        && (node.props.row as { readonly group: OrganizationGroup }).group.depth === 0)
        .map((node) => (node.props.row as { readonly group: OrganizationGroup }).group);
      expect(top.reduce((total, group) => total + group.aggregate.total, 0)).toBe(expected.length);
    }
    choose(s, "kontor-switch-state-all");
    const row = s.tree.find((node) => node.type === DenseSessionRow && (node.props.entry as DirectoryEntry).id === "desk-running")!;
    (row.props.onSelectStart as () => void)(); s.render();
    const bar = s.tree.find((node) => node.type === SelectionBar)!.props as Parameters<typeof SelectionBar>[0];
    expect(bar.count).toBe(1);
    bar.archive.onPress(); await settle(); s.render();
    expect(archive.preview).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ agentIds: ["desk-running"] }));
  });

  it.each([true, false])("shows a desk's unowned rooms only in saved projects owning a session of that desk, and an unowned desk in both (sidebar %s)", async sidebar => {
    const alpha = { id: "folder:" + "a".repeat(64), name: "Alpha", path: "/work/alpha", icon: "Building2", color: "#75bb8b" };
    const beta = { id: "folder:" + "b".repeat(64), name: "Beta", path: "/work/beta", icon: "House", color: "#75bb8b" };
    const library = { hostId: "host-a", selected: alpha.id as string | null, projects: [alpha, beta], roots: [], ignored: [] };
    model.settings.values = { ...DEFAULT_ORGANIZATION_SETTINGS, projectLibrary: library };
    const entries = [
      sessionEntry("owned-a", { status: "idle", cwd: "/work/alpha/desk", workspaceId: "w-owned-a", projectKey: "prj_a", projectName: "DESK • PR REVIEW" }),
      sessionEntry("room-pr", { status: "running", cwd: "/desk/pr/fix", workspaceId: "w-room-pr", projectKey: "prj_pr", projectName: "DESK • PR REVIEW" }),
      sessionEntry("loose-ticket", { status: "idle", cwd: "/desk/tickets/one", workspaceId: "w-ticket", projectKey: "prj_tickets", projectName: "DESK • TICKETS" }),
      sessionEntry("owned-b", { status: "idle", cwd: "/work/beta/thing", workspaceId: "w-owned-b", projectKey: "prj_b", projectName: "Project" }),
    ];
    const s = sheet({ sidebar, directory: complete(entries) });
    await settle(); s.render(); measure(s, 600); choose(s, "kontor-switch-state-all");
    expect(rowIds(s.tree).sort()).toEqual(["loose-ticket", "owned-a", "room-pr"]);
    expect(byTestId(s.tree, "kontor-switch-state-all")?.props.count).toMatchObject({ text: "3" });
    library.selected = beta.id;
    s.render(); s.render();
    expect(rowIds(s.tree).sort()).toEqual(["loose-ticket", "owned-b"]);
    expect(byTestId(s.tree, "kontor-switch-state-all")?.props.count).toMatchObject({ text: "2" });
  });

  it("holds an unowned desk room back on the first page and shows it after the full read", async () => {
    const alpha = { id: "folder:" + "a".repeat(64), name: "Alpha", path: "/work/alpha", icon: "Building2", color: "#75bb8b" };
    model.settings.values = { ...DEFAULT_ORGANIZATION_SETTINGS, projectLibrary: { hostId: "host-a", selected: alpha.id, projects: [alpha], roots: [], ignored: [] } };
    const entries = [sessionEntry("room-pr", { status: "idle", cwd: "/desk/pr/fix", workspaceId: "w-room", projectKey: "prj_pr", projectName: "DESK • PR REVIEW" })];
    const s = sheet({ sidebar: true, directory: firstPage(entries) });
    await settle(); s.render(); measure(s, 600); choose(s, "kontor-switch-state-all");
    expect(rowIds(s.tree)).toEqual([]);
    expect(byTestId(s.tree, "kontor-switch-empty")?.props.children).toBe("No match yet. The session list is not complete.");
    s.props.directory = complete(entries); s.render();
    expect(rowIds(s.tree)).toEqual(["room-pr"]);
    s.props.directory = complete([sessionEntry("outside", { status: "idle", cwd: "/elsewhere", workspaceId: "w-outside", projectName: "Project" })]); s.render();
    expect(rowIds(s.tree)).toEqual([]);
    expect(byTestId(s.tree, "kontor-switch-empty")?.props.children).toBe("No sessions in this view for Alpha.");
  });

  it("shows a desk's rooms on the first page when that desk's owner is already in the page", async () => {
    const alpha = { id: "folder:" + "a".repeat(64), name: "Alpha", path: "/work/alpha", icon: "Building2", color: "#75bb8b" };
    model.settings.values = { ...DEFAULT_ORGANIZATION_SETTINGS, projectLibrary: { hostId: "host-a", selected: alpha.id, projects: [alpha], roots: [], ignored: [] } };
    const entries = [
      sessionEntry("owned-a", { status: "idle", cwd: "/work/alpha/desk", workspaceId: "w-owned", projectKey: "prj_a", projectName: "DESK • PR REVIEW" }),
      sessionEntry("room-pr", { status: "idle", cwd: "/desk/pr/fix", workspaceId: "w-room", projectKey: "prj_pr", projectName: "DESK • PR REVIEW" }),
      sessionEntry("room-other", { status: "idle", cwd: "/desk/other/fix", workspaceId: "w-other", projectKey: "prj_t", projectName: "DESK • TICKETS" }),
    ];
    const s = sheet({ sidebar: true, directory: firstPage(entries) });
    await settle(); s.render(); measure(s, 600); choose(s, "kontor-switch-state-all");
    expect(rowIds(s.tree).sort()).toEqual(["owned-a", "room-pr"]);
  });

  it("keeps unowned desk rooms visible on reconnect when the direct full read is kept", async () => {
    const alpha = { id: "folder:" + "a".repeat(64), name: "Alpha", path: "/work/alpha", icon: "Building2", color: "#75bb8b" };
    model.settings.values = { ...DEFAULT_ORGANIZATION_SETTINGS, layout: "grouped", projectLibrary: { hostId: "host-a", selected: alpha.id, projects: [alpha], roots: [], ignored: [] } };
    const entries = [sessionEntry("room-pr", { status: "idle", cwd: "/desk/pr/fix", workspaceId: "w-room", projectKey: "prj_pr", projectName: "DESK • PR REVIEW" })];
    const s = sheet({ sidebar: true, directory: firstPage(entries) });
    await settle(); s.render(); measure(s, 600); choose(s, "kontor-switch-state-all");
    expect(rowIds(s.tree)).toEqual([]);
    s.props.directory = complete(entries); s.render();
    expect(rowIds(s.tree)).toEqual(["room-pr"]);
    s.props.directory = reconnected(entries); s.render();
    expect(rowIds(s.tree)).toEqual(["room-pr"]);
    expect(byTestId(s.tree, "kontor-switch-count")?.props.children).toBe("1 session");
  });

  it.each(["catalog", "catalog-snapshot"] as const)("holds unowned desk rooms back for a partial %s inventory", async source => {
    const alpha = { id: "folder:" + "a".repeat(64), name: "Alpha", path: "/work/alpha", icon: "Building2", color: "#75bb8b" };
    model.settings.values = { ...DEFAULT_ORGANIZATION_SETTINGS, layout: "grouped", projectLibrary: { hostId: "host-a", selected: alpha.id, projects: [alpha], roots: [], ignored: [] } };
    const entries = [sessionEntry("room-pr", { status: "idle", cwd: "/desk/pr/fix", workspaceId: "w-room", projectKey: "prj_pr", projectName: "DESK • PR REVIEW" })];
    const s = sheet({ sidebar: true, directory: { ...complete(entries), status: "stale", live: false, inventoryComplete: false, source } });
    await settle(); s.render(); measure(s, 600); choose(s, "kontor-switch-state-all");
    expect(rowIds(s.tree)).toEqual([]);
    expect(byTestId(s.tree, "kontor-switch-empty")?.props.children).toBe("No match yet. The session list is not complete.");
    expect(byTestId(s.tree, "kontor-switch-count")?.props.children).toBe("0 sessions so far");
  });

  it("says how many sessions so far until the grouped list has completed a read", () => {
    model.settings.values = { ...DEFAULT_ORGANIZATION_SETTINGS, layout: "grouped" };
    const entries = [sessionEntry("one"), sessionEntry("two")];
    const s = sheet({ sidebar: true, directory: firstPage(entries) });
    measure(s, 600); choose(s, "kontor-switch-state-all");
    expect(byTestId(s.tree, "kontor-switch-count")?.props.children).toBe("2 sessions so far");
    s.props.directory = reconnected(entries); s.render();
    expect(byTestId(s.tree, "kontor-switch-count")?.props.children).toBe("2 sessions");
    s.props.directory = complete(entries); s.render();
    expect(byTestId(s.tree, "kontor-switch-count")?.props.children).toBe("2 sessions");
  });

  it("orders Last activity afresh when leaving a project with a linked workspace", async () => {
    const root = { id: "folder:" + "a".repeat(64), name: "Garden", path: "/work/garden", icon: "House", color: "#75bb8b" };
    const library = { hostId: "host-a", selected: root.id as string | null, projects: [root], roots: [], ignored: [] };
    model.settings.values = { ...DEFAULT_ORGANIZATION_SETTINGS, projectLibrary: library };
    model.workspaces = [{ id: "linked", projectRootPath: root.path, hostId: "host-a" }];
    const s = sheet({ sidebar: true, directory: complete([
      prompted("older", NOW - 120_000, { cwd: "/work/other" }),
      prompted("newer", NOW - 60_000, { cwd: "/external/worktree", workspaceId: "linked" }),
    ]) });
    await settle(); s.render();
    measure(s, 600); choose(s, "kontor-switch-state-activity");
    expect(rowIds(s.tree)).toEqual(["newer"]);
    library.selected = null;
    s.render(); s.render();
    expect(rowIds(s.tree)).toEqual(["newer", "older"]);
  });

  it("never substitutes the first desk for an explicit project and refuses stale host preferences", async () => {
    const folder = { id: "folder:" + "b".repeat(64), name: "Build", path: "/work/build", icon: "House", color: "#75bb8b" };
    const library = { hostId: "host-a", selected: folder.id, projects: [folder], roots: [], ignored: [] };
    model.settings.values = { ...DEFAULT_ORGANIZATION_SETTINGS, projectLibrary: library };
    const read = model.rpc["sessions.create-options"]!;
    read.mockResolvedValue({ ...OPTIONS, catalogProjectId: null, providers: [] });
    const s = sheet({ sidebar: true, initialScope: { workspaceId: "unrelated" } });
    await settle(); s.render();
    expect(read.mock.calls).toEqual([[{ projectId: folder.id }]]);
    expect(byTestId(s.tree, "kontor-switch-new-chat")?.props).toMatchObject({ disabled: true, onPress: undefined });
    library.hostId = "host-b";
    s.render(); await settle(); s.render();
    expect(text(s.tree)).toContain("different host");
    expect(read).toHaveBeenCalledTimes(1);
  });

  it.each([{ workspaceId: "regular-workspace" }, { projectId: "regular-project" }])("loads the displayed desk's models when the initial context has no desk (%o)", async (initialScope) => {
    const read = model.rpc["sessions.create-options"]!;
    read.mockResolvedValueOnce({ ...OPTIONS, catalogProjectId: null, providers: [] });
    const s = sheet({ initialScope });
    await settle(); s.render();
    expect(read.mock.calls).toEqual([[initialScope], [{ projectId: "prj-adam" }]]);
    choose(s, "kontor-switch-new-lead");
    const form = s.tree.find((node) => node.type === NewLsaForm)!;
    expect(form.props.options).toMatchObject({ status: "ready", options: OPTIONS });
    // An explicit desk disappearing during a refresh must never switch the lead to another desk.
    read.mockResolvedValueOnce({ ...OPTIONS, catalogProjectId: null, providers: [] });
    (form.props.onRefresh as (scope: object) => void)({ projectId: "missing" });
    s.render(); await settle(); s.render();
    expect(read).toHaveBeenCalledTimes(3);
    expect(read).toHaveBeenLastCalledWith({ projectId: "missing" });
    expect(model.rpc["sessions.create"]).not.toHaveBeenCalled();
  });

  describe("options recovery", () => {
    const lost = new Error("No response to plugin.rpc.invoke.request after 60000ms");

    it("retries the mobile sidebar read on the selected folder and opens only the requested form", async () => {
      model.platform = "ios";
      const folder = { id: "folder:" + "a".repeat(64), name: "Garden", path: "/work/garden", icon: "House", color: "#75bb8b" };
      const projectId = folder.id + ":" + "c".repeat(64);
      model.settings.values = { ...DEFAULT_ORGANIZATION_SETTINGS, projectLibrary: {
        hostId: "host-a", selected: folder.id, projects: [folder], roots: [], ignored: [] } };
      const read = model.rpc["sessions.create-options"]!;
      read.mockRejectedValueOnce(lost).mockResolvedValueOnce({ ...OPTIONS, catalogProjectId: projectId,
        desks: [{ ...OPTIONS.desks[0], kind: "other", projectId, cwd: folder.path }] });
      const s = sheet({ sidebar: true, compact: true });
      await settle(); s.render();
      expect(read.mock.calls).toEqual([[{ projectId: folder.id }], [{ projectId: folder.id }]]);
      expect(byTestId(s.tree, "kontor-switch-new-chat")?.props.disabled).toBe(false);
      choose(s, "kontor-switch-new-lead");
      expect(s.tree.find(n => n.type === NewLsaForm)?.props).toMatchObject({ quickChat: false, options: { status: "ready" } });
      expect(model.rpc["sessions.create"]).not.toHaveBeenCalled();
    });

    it("bounds a hung read, ignores its late reply and keeps a pending creation authoritative", async () => {
      vi.useFakeTimers();
      try {
        let late!: (options: CreateOptions) => void;
        const read = model.rpc["sessions.create-options"]!;
        read.mockReturnValueOnce(new Promise<CreateOptions>(resolve => { late = resolve; }))
          .mockResolvedValueOnce({ ...OPTIONS, pending: outcome("unknown") });
        const s = sheet({ sidebar: true });
        await vi.advanceTimersByTimeAsync(19_999); s.render();
        expect(read).toHaveBeenCalledTimes(1);
        expect(byTestId(s.tree, "kontor-switch-new-lead")?.props.disabled).toBe(true);
        await vi.advanceTimersByTimeAsync(1); s.render();
        expect(read).toHaveBeenCalledTimes(2);
        late(OPTIONS);
        await vi.advanceTimersByTimeAsync(60_000); s.render();
        expect(byTestId(s.tree, "kontor-switch-new-lead")?.props.accessibilityLabel).toBe("Check pending session creation");
        expect(byTestId(s.tree, "kontor-switch-new-chat")).toBeUndefined();
        expect(model.rpc["sessions.create"]).not.toHaveBeenCalled();
      } finally { model.unmount(); vi.useRealTimers(); }
    });

    it("stops after two unanswered reads and allows an explicit refresh without a folder", async () => {
      vi.useFakeTimers();
      try {
        const read = model.rpc["sessions.create-options"]!;
        read.mockReturnValueOnce(new Promise(() => {})).mockReturnValueOnce(new Promise(() => {}));
        const s = sheet({ sidebar: true });
        await vi.advanceTimersByTimeAsync(75_000); s.render();
        expect(read).toHaveBeenCalledTimes(2);
        expect(byTestId(s.tree, "kontor-switch-new-lead")?.props.disabled).toBe(true);
        expect(text(s.tree)).toContain("did not answer");
        press(action(s.tree, "Refresh options")); s.render();
        await vi.advanceTimersByTimeAsync(0); s.render();
        expect(read).toHaveBeenCalledTimes(3);
        expect(byTestId(s.tree, "kontor-switch-new-lead")?.props.disabled).toBe(false);
        expect(model.rpc["sessions.create"]).not.toHaveBeenCalled();
      } finally { model.unmount(); vi.useRealTimers(); }
    });

    it("retries only the fallback desk and never changes an explicit selection on recovery", async () => {
      const read = model.rpc["sessions.create-options"]!;
      read.mockResolvedValueOnce({ ...OPTIONS, catalogProjectId: null }).mockRejectedValueOnce(lost);
      const s = sheet({ initialScope: { workspaceId: "wks-opening" } });
      await settle(); s.render();
      expect(read.mock.calls).toEqual([[{ workspaceId: "wks-opening" }], [{ projectId: "prj-adam" }], [{ projectId: "prj-adam" }]]);
      expect(byTestId(s.tree, "kontor-switch-new-lead")?.props.disabled).toBe(false);
      expect(model.rpc["sessions.create"]).not.toHaveBeenCalled();
    });

    it("keeps creation disabled when the retry returns another folder", async () => {
      const folder = { id: "folder:" + "a".repeat(64), name: "Garden", path: "/work/garden", icon: "House", color: "#75bb8b" };
      model.settings.values = { ...DEFAULT_ORGANIZATION_SETTINGS, projectLibrary: {
        hostId: "host-a", selected: folder.id, projects: [folder], roots: [], ignored: [] } };
      const read = model.rpc["sessions.create-options"]!;
      read.mockRejectedValueOnce(lost);
      const s = sheet({ sidebar: true });
      await settle(); s.render();
      expect(read).toHaveBeenCalledTimes(2);
      expect(text(s.tree)).toContain("selected folder did not match");
      expect(byTestId(s.tree, "kontor-switch-new-lead")?.props.disabled).toBe(true);
      expect(action(s.tree, "Refresh project")).toBeDefined();
      expect(model.rpc["sessions.create"]).not.toHaveBeenCalled();
    });

    it("cancels a stalled read on disconnect and reads afresh when the host returns", async () => {
      vi.useFakeTimers();
      try {
        const read = model.rpc["sessions.create-options"]!;
        read.mockReturnValueOnce(new Promise(() => {}));
        const s = sheet({ sidebar: true });
        s.props.hostStatus = "offline"; s.render();
        await vi.advanceTimersByTimeAsync(45_000); s.render();
        expect(read).toHaveBeenCalledTimes(1);
        expect(byTestId(s.tree, "kontor-switch-new-lead")?.props.disabled).toBe(true);
        s.props.hostStatus = "online"; s.render();
        await vi.advanceTimersByTimeAsync(0); s.render();
        expect(read).toHaveBeenCalledTimes(2);
        expect(byTestId(s.tree, "kontor-switch-new-lead")?.props.disabled).toBe(false);
      } finally { model.unmount(); vi.useRealTimers(); }
    });

    it("does not retry a timeout after the sidebar unmounts", async () => {
      let reject!: (error: Error) => void;
      const read = model.rpc["sessions.create-options"]!;
      read.mockReturnValueOnce(new Promise((_, fail) => { reject = fail; }));
      sheet({ sidebar: true });
      model.unmount();
      reject(lost);
      await settle();
      expect(read).toHaveBeenCalledTimes(1);
    });
  });

  it("shows New chat immediately without letting a slow options read start a session", async () => {
    let finish!: (value: CreateOptions) => void;
    model.rpc["sessions.create-options"] = vi.fn(() => new Promise<CreateOptions>(resolve => { finish = resolve; }));
    const s = sheet({ sidebar: true });
    for (const id of ["kontor-switch-new-chat", "kontor-switch-new-lead"]) {
      expect(byTestId(s.tree, id)?.props).toMatchObject({ disabled: true, onPress: undefined, accessibilityState: { busy: true, disabled: true } });
    }
    expect(text(within(s.tree, "kontor-switch-new-chat"))).toBe("New chat");
    await settle(); s.render();
    expect(model.rpc["sessions.create"]).not.toHaveBeenCalled();
    finish(OPTIONS); await settle(); s.render();
    expect(byTestId(s.tree, "kontor-switch-new-chat")?.props.disabled).toBe(false);
    choose(s, "kontor-switch-new-chat");
    expect(s.tree.find(n => n.type === NewLsaForm)?.props.quickChat).toBe(true);
  });

  it.each([true, false])("handles navigation loss (%s) during a New chat project pick", async loseNavigation => {
    const project = { id: "folder:" + "d".repeat(64), name: "Garden", path: "/work/garden", icon: "House", color: "#75bb8b" };
    const projectId = project.id + ":" + "e".repeat(64);
    const library = { hostId: "host-a", selected: null as string | null, projects: [project], roots: [], ignored: [] };
    model.settings.values = { ...DEFAULT_ORGANIZATION_SETTINGS, projectLibrary: library };
    const s = sheet({ sidebar: true });
    await settle(); s.render();
    choose(s, "kontor-switch-new-chat");
    const panel = s.tree.find(n => n.type === ProjectPanel)!;
    expect(panel.props.initial).toBe("chat");
    let finish!: (options: CreateOptions) => void;
    model.rpc["sessions.create-options"]!.mockReturnValue(new Promise<CreateOptions>(resolve => { finish = resolve; }));
    library.selected = project.id;
    (panel.props.onClose as (id: string) => void)(project.id);
    s.render(); s.render();
    s.props.canOpen = !loseNavigation; s.render();
    s.props.canOpen = true; s.render();
    finish({ ...OPTIONS, catalogProjectId: projectId, desks: [{ ...OPTIONS.desks[0]!, projectId, kind: "other" }] });
    await settle(); s.render(); s.render();
    const form = s.tree.find(n => n.type === NewLsaForm);
    if (loseNavigation) expect(form).toBeUndefined();
    else expect(form?.props).toMatchObject({ quickChat: true, quickTarget: { projectId, workspaceId: "wks-adhoc" } });
  });

  it("pins New chat to the selected folder and leaves the arrow on New lead", async () => {
    const project = { id: "folder:" + "b".repeat(64), name: "Garden", path: "/work/garden", icon: "House", color: "#75bb8b" };
    const projectId = project.id + ":" + "c".repeat(64);
    model.settings.values = { ...DEFAULT_ORGANIZATION_SETTINGS, projectLibrary: {
      hostId: "host-a", selected: project.id, projects: [project], roots: [], ignored: [] } };
    model.rpc["sessions.create-options"]!.mockResolvedValue({ ...OPTIONS, catalogProjectId: projectId,
      desks: [{ ...OPTIONS.desks[0], kind: "other", projectId, cwd: project.path }] });
    const s = sheet({ sidebar: true });
    await settle(); s.render();
    choose(s, "kontor-switch-new-chat");
    const chat = s.tree.find(n => n.type === NewLsaForm)!;
    expect(chat.props).toMatchObject({ quickChat: true, quickTarget: { projectId, workspaceId: "wks-adhoc" } });
    expect(s.tree[0]!.props.label).toBe("New chat");
    (chat.props.onCancel as () => void)(); s.render();
    choose(s, "kontor-switch-new-lead");
    expect(s.tree.find(n => n.type === NewLsaForm)?.props).toMatchObject({ quickChat: false, quickTarget: undefined });
    expect(s.tree[0]!.props.label).toBe("New lead");
  });

  it("enables New lead only after the host's options say it is on, and opens the form in place", async () => {
    const s = sheet();
    expect(byTestId(s.tree, "kontor-switch-new-lead")?.props.disabled).toBe(true);
    await settle(); s.render();
    expect(model.rpc["sessions.create-options"]).toHaveBeenCalledTimes(1);
    expect(text(within(s.tree, "kontor-switch-new-chat"))).toBe("New chat");
    choose(s, "kontor-switch-new-chat");
    const quick = s.tree.find((node) => node.type === NewLsaForm)!;
    expect(quick.props).toMatchObject({ quickChat: true, quickTarget: { projectId: "prj-adam", workspaceId: "wks-adhoc" } });
    expect(s.tree[0]!.props.label).toBe("New chat");
    (quick.props.onCancel as () => void)(); s.render();
    choose(s, "kontor-switch-new-lead");
    expect(s.tree[0]!.props.label).toBe("New lead");
    const form = s.tree.find((node) => node.type === NewLsaForm)!;
    expect(form.props.quickChat).toBe(false);
    expect(form.props).toMatchObject({ options: { status: "ready", options: OPTIONS }, canOpen: true, hostId: "host-a", hostScrolls: false, pickerHeight: undefined });
    expect(form.props.onOpenCreated).toBeDefined();
    (form.props.onCancel as () => void)(); s.render();
    expect(byTestId(s.tree, "kontor-switch-list")).toBeDefined();
  });

  it("names the choices refresh through a quick LSA→TPM→LSA switch, blocks Create until the latest read answers, and never applies a stale read", async () => {
    const reads: { scope: { role?: string }; answer: (options: CreateOptions) => void }[] = [];
    model.rpc["sessions.create-options"] = vi.fn((scope: { role?: string }) => new Promise<CreateOptions>((answer) => { reads.push({ scope, answer }); }));
    model.rpc["sessions.create-features"] = vi.fn(async () => ({ features: [], problem: null }));
    const s = sheet();
    reads.shift()!.answer(OPTIONS); await settle(); s.render();
    choose(s, "kontor-switch-new-lead");
    // Every frame the form draws: its visible hint, and whether Create is blocked and why.
    const frames: { hint: unknown; blocked: unknown; why: unknown }[] = [];
    let form: Element[] = [];
    const draw = () => {
      s.render();
      form = elements(model.scoped("form", () => NewLsaForm(s.tree.find((node) => node.type === NewLsaForm)!.props as Parameters<typeof NewLsaForm>[0])));
      const create = byTestId(form, "kontor-new-lsa-create")!;
      frames.push({ hint: byTestId(form, "kontor-new-lsa-problem")?.props.children ?? null, blocked: create.props.disabled, why: create.props.accessibilityHint ?? null });
    };
    // A choice re-renders, then its read's effect renders again, as React commits before an effect runs.
    const role = (next: string) => { (form.find((node) => node.props.label === "Role" && node.props.onSelect)!.props.onSelect as (id: string) => void)(next); draw(); draw(); };
    draw();
    (byTestId(form, "kontor-new-lsa-topic")!.props.onChangeText as (topic: string) => void)("Route review"); draw();
    expect(frames.at(-1)).toEqual({ hint: null, blocked: false, why: null });
    const before = frames.length;
    role("TPM"); role("LSA");
    expect(reads.map((read) => read.scope.role)).toEqual(["TPM", "LSA"]);
    const waiting = "Refreshing this desk's choices…";
    expect(frames.slice(before + 1).every((frame) => frame.blocked === true && frame.hint === waiting && frame.why === waiting)).toBe(true);
    // The latest read answers first; the earlier one arrives late and is never applied.
    const [stale, latest] = reads;
    latest!.answer(OPTIONS); await settle(); draw();
    stale!.answer({ ...OPTIONS, enabled: false, disabledReason: "Stale TPM read." }); await settle(); draw();
    expect(frames.at(-1)).toEqual({ hint: "Choose a Jira issue.", blocked: true, why: "Choose a Jira issue." });
    // The visible and assistive reasons name the read, then settle on the actual blocker; a stale read never appears.
    const shown = frames.map((frame) => frame.hint).filter((hint, index, all) => index === 0 || hint !== all[index - 1]);
    expect(shown).toEqual([null, "Choose a Jira issue.", waiting, "Choose a Jira issue."]);
  });

  it.each(["dismissal", "Back", "Cancel"])("invalidates the creation continuation immediately on %s", async (leave) => {
    const s = sheet();
    await settle(); s.render();
    choose(s, "kontor-switch-new-lead");
    const form = s.tree.find((node) => node.type === NewLsaForm)!;
    const active = form.props.isActive as () => boolean;
    expect(active()).toBe(true);
    // The form carries no Close of its own; Escape or the backdrop dismisses the sheet.
    expect(action(s.tree, "Close")).toBeUndefined();
    if (leave === "Cancel") (form.props.onCancel as () => void)();
    else if (leave === "dismissal") (s.tree[0]!.props.onClose as () => void)();
    else press(s.tree.find((node) => node.props.label === "Back to sessions"));
    expect(active()).toBe(false);
  });

  it.each([
    ["the switch is off", async () => ({ ...OPTIONS, enabled: false, disabledReason: "New lead is off on this host. The operator turns it on at the host computer." }), "New lead is off on this host. The operator turns it on at the host computer."],
    ["the options read failed", async () => { throw new Error("handler crashed"); }, "New lead unavailable: Kontor could not read this host's options (handler crashed)."],
  ])("states why New chat is disabled when %s", async (_label, read, message) => {
    model.rpc["sessions.create-options"] = vi.fn(read);
    const s = sheet();
    await settle(); s.render();
    expect(byTestId(s.tree, "kontor-switch-new-lead")?.props).toMatchObject({ disabled: true, onPress: undefined });
    expect(byTestId(s.tree, "kontor-switch-new-chat")?.props).toMatchObject({ disabled: true, onPress: undefined });
    expect(byTestId(s.tree, "kontor-switch-create-status")?.props.children).toBe(message);
  });

  it("keeps catalog freshness in the switch sheet", async () => {
    const s = sheet({
      directory: {
        ...directory([prompted("agent-a", Date.now() - 60_000)]),
        source: "catalog",
        status: "stale",
        live: false,
        inventoryComplete: true,
      },
    });
    await settle();
    s.render();
    expect(byTestId(s.tree, "kontor-switch-freshness")).toBeDefined();
    expect(text(s.tree)).toContain("Last known · Catalog");
    expect(text(s.tree)).not.toContain("Last known · Stale");
  });

  it("asks nothing of an offline host and shows the last known list", () => {
    const s = sheet({ hostStatus: "offline", directory: directory([prompted("agent-a", Date.now() - 60_000)], false) });
    expect(byTestId(s.tree, "kontor-switch-new-chat")?.props).toMatchObject({ disabled: true, onPress: undefined });
    expect(model.rpc["sessions.create-options"]).not.toHaveBeenCalled();
    expect(byTestId(s.tree, "kontor-switch-create-status")?.props.children).toBe("New lead: host offline. Nothing can be created until it reconnects.");
    expect(byTestId(s.tree, "kontor-switch-freshness")).toBeDefined();
    expect(rowIds(s.tree)).toEqual(["agent-a"]);
  });

  it("keeps Check reachable for a pending creation after the operator turns creation off", async () => {
    model.rpc["sessions.create-options"]!.mockResolvedValue({ ...OPTIONS, enabled: false, disabledReason: "New lead is off on this host.", pending: outcome("unknown") });
    const s = sheet();
    await settle(); s.render();
    expect(byTestId(s.tree, "kontor-switch-new-lead")?.props.accessibilityLabel).toBe("Check pending session creation");
    expect(text(within(s.tree, "kontor-switch-new-lead"))).toBe("Check creation");
    choose(s, "kontor-switch-new-lead");
    expect(s.tree.find((node) => node.type === NewLsaForm)?.props.options).toMatchObject({ status: "ready", options: { enabled: false, pending: { state: "unknown" } } });
  });

  it("searches Last visited only, at most 20 of its matches with the full count, and says when nothing matches", () => {
    const visited = Array.from({ length: 22 }, (_, index) => sessionEntry(`agent-${index}`, { title: `Route review ${index}` }));
    for (const entry of visited) recordVisit("host-a", entry.id, Date.now() - 120_000);
    const s = sheet({ directory: directory([...visited, sessionEntry("unvisited", { title: "Route review elsewhere" })]) });
    search(s, " route ");
    expect(byTestId(s.tree, "kontor-switch-list")?.props.accessibilityLabel).toBe("Last visited sessions matching route");
    expect(rowIds(s.tree)).toHaveLength(20);
    expect(rowIds(s.tree)).not.toContain("unvisited");
    expect(byTestId(s.tree, "kontor-switch-count")?.props.children).toBe("20 of 22");
    search(s, "nothing like it");
    expect(byTestId(s.tree, "kontor-switch-empty")?.props.children).toBe("No session matches “nothing like it”.");
  });

  it("counts, lists and hands Kontor one Last visited set for a search", () => {
    const entries = visitedRoutes();
    const s = sheet({ directory: complete(entries) });
    search(s, " route ");
    const record = readRecent("host-a").record, recentIds = recentRows(entries, record).map((row) => row.entry.id);
    const listed = switchList(entries, "recent", " route ", Date.now(), record, []);
    expect(listed.total).toBe(3);
    expect(rowIds(s.tree)).toEqual(listed.rows.map((entry) => entry.id));
    expect(startSwitchCounts(complete(entries), "Live", { query: " route ", recent: recentIds }).recent.numerator).toBe(String(listed.total));
    expect(byTestId(s.tree, "kontor-switch-state-recent")?.props.count).toMatchObject({ numerator: String(listed.total) });
    choose(s, "kontor-switch-more");
    press(byTestId(s.tree, "kontor-switch-more-sessions"));
    expect(s.onShowView).toHaveBeenCalledExactlyOnceWith({ status: "recent", query: "route" });
    const view = s.onShowView.mock.calls[0]![0] as SwitchView;
    const kontor = entries.filter((entry) => matchesStatus(entry, view.status, [], recentIds) && matchesQuery(entry, view.query));
    expect(kontor.map((entry) => entry.id).sort()).toEqual(listed.rows.map((entry) => entry.id).sort());
  });

  it("clears Recent on this device and says so", () => {
    recordVisit("host-a", "agent-a", Date.now());
    const s = sheet({ directory: directory([sessionEntry("agent-a")]) });
    expect(rowIds(s.tree)).toEqual(["agent-a"]);
    expect(action(s.tree, "Clear recent")?.props.accessibilityLabel).toBe("Clear recent on this device");
    press(action(s.tree, "Clear recent")); s.render();
    expect(rowIds(s.tree)).toEqual([]);
    expect(String(byTestId(s.tree, "kontor-switch-empty")?.props.children)).toMatch(/^Cleared on this device at /);
    expect(text(s.tree)).toContain("Remembered until Paseo restarts on this device.");
  });

  it("says Last visited also holds the session shown while Kontor's sidebar is visible, not only Kontor's opens", () => {
    const label = byTestId(sheet().tree, "kontor-switch-device")?.props.accessibilityLabel;
    expect(label).toBe("This device. Opened from Kontor or shown in the focused pane while Kontor's sidebar is visible · this host and app profile only. Other devices are not included.");
    expect(label).not.toContain("Native sidebar opens");
    // The Last visited tile's help says the same.
    expect(QUICK_FILTER_MEANINGS.recent).toContain("Sessions opened from Kontor or shown in the focused pane while Kontor's sidebar is visible");
    expect(QUICK_FILTER_MEANINGS.recent).not.toContain("Native sidebar opens");
  });

  it("lists without opening when this Paseo app gives plugins no navigation", () => {
    expect(text(sheet({ canOpen: false }).tree)).toContain("does not let plugins open sessions");
  });

  it("discloses native coverage and keeps legacy IDs separate without inferred times", () => {
    const raw = JSON.stringify({ clearedAt: null, visits: [{ id: "legacy-id", at: NOW }] });
    const values = new Map([["kontor.recent@1", raw]]);
    configureRecentStorage({ read: (key) => values.get(key), write: (key, value) => { if (value !== null) values.set(key, value); } });
    const s = sheet({ directory: directory([sessionEntry("legacy-id"), sessionEntry("agent-a")]) });
    expect(rowIds(s.tree)).not.toContain("legacy-id");
    expect(byTestId(s.tree, "kontor-switch-device")?.props.accessibilityLabel).toContain("Other devices are not included.");
    expect(text(s.tree)).not.toContain("Prompted");
    expect(text(s.tree)).toContain("Saved entries from an earlier version (1), visit time and host unknown, are listed under Last visited in Sessions.");
    press(action(s.tree, "Clear recent")); s.render();
    expect(values.get("kontor.recent@1")).toBe(raw);
    expect(text(s.tree)).toContain("Saved entries from an earlier version (1)");
  });

  it.each([320, 390])("covers the screen at %ipx with rows whose actions keep the 40pt control height", (width) => {
    const s = sheet({ compact: true, rootSize: { width, height: 844 } });
    expect(s.tree[0]!.props.placement).toEqual({ align: "stretch", width: 0, cover: true });
    expect(byTestId(within(s.tree, "session-row-agent-a"), "session-row-body")?.props.role).toBe("button");
    expect((byTestId(s.tree, "session-actions-agent-a")!.props.style as (state: { pressed: boolean }) => object)({ pressed: false })).toMatchObject({ width: 40, minHeight: 40 });
  });

  it("draws the same bounded selection bar in the sheet: the disclosure clamped to two lines with Limits, never the inline wall (R38 D1)", async () => {
    // A host whose takeover states production-length limits, as the installed server answers.
    const hostLimit = `${TAKEOVER_EFFECTS} A wall of host limits long enough to wrap past two lines on a phone, `.repeat(4);
    model.rpc["sessions.navigator-capabilities"] = vi.fn(async () => ({ usageTotals: { supported: false, reason: "not read here" }, summaries: { supported: true }, draftAttach: { supported: true },
      takeover: { supported: true, limits: [hostLimit] }, takeoverBulk: { supported: true }, takeoverRoute: { supported: true }, rename: { supported: true }, providerSwitch: { supported: true } }));
    recordVisit("host-a", "agent-a", Date.now() - 60_000);
    const all = { anchor: { current: null }, root: { current: null }, rootSize: { width: 1440, height: 900 }, frameHeight: 330, compact: false, colors: COLORS, hostId: "host-a", hostStatus: "online" as const,
      directory: directory([prompted("agent-a", Date.now() - 60_000, { title: "LSA • ASMA-1 • Route" })]), canOpen: true, onOpen: vi.fn(), onOpenCreated: vi.fn(() => ({ ok: true } as const)), onOverview: vi.fn(), onShowView: vi.fn(), onClose: vi.fn() };
    const render = () => { model.cursor = 0; model.effect = 0; return useStartSwitch(all); };
    let out = render();
    // Start selecting the way a row does.
    const row = scoped([out.header, out.body], { live: true, visible: true }).map((entry) => entry.node)
      .find((node) => (node.type as { name?: string }).name === "DenseSessionRow")!;
    (row.props.onSelectStart as () => void)();
    out = render();
    expect(out.label).toBe("Select sessions");
    // R38 F-SHEET: the sheet sets yields={false} — the bar does NOT shrink in the sheet (its list
    // absorbs the squeeze), so the bar keeps its buttons at rest in both forms.
    const listNode = scoped([out.body], { live: true, visible: true }).map((entry) => entry.node)
      .find((node) => node.props.testID === "kontor-switch-list")!;
    expect(listNode).toBeDefined();
    expect((out.footer as { props: Parameters<typeof SelectionBar>[0] }).props.yields).toBe(false);
    // The capabilities read is async: flush its microtasks, then draw with the disclosure in hand.
    for (let flush = 0; flush < 6; flush++) { await Promise.resolve(); out = render(); }
    expect(out.footer).toBeDefined();
    // The sheet's own raw tree never carries the limits inline: the full text only rides the shared bar's props.
    const rawTexts = scoped([out.header, out.body, out.footer], { live: true, visible: true }).map((entry) => entry.node)
      .filter((node) => node.type === "Text").map((node) => String(node.props.children as string[] | string));
    expect(rawTexts.join("\n")).not.toContain("A wall of host limits");
    // The footer IS the shared bounded bar: capped at 60% with an inner scroller, the disclosure on two
    // lines and a collapsed Limits control beside it.
    expect((out.footer as { type: unknown }).type).toBe(SelectionBar);
    const barTree = elements(SelectionBar((out.footer as { props: Parameters<typeof SelectionBar>[0] }).props));
    const barRoot = byTestId(barTree, "selection-bar")!;
    // In the sheet the bar does not yield (F-SHEET) and carries a DEFINITE pixel bound (F-SHEET-SHORT,
    // R6-F1: the MEASURED root height − 12, × 0.45 — the cover frame's own formula; StartSwitchSheet
    // passes rootSize.height as frameHeight, because the keyboard shrinks the root while the window
    // height stays). This mock's frame is 330 pt (window 844) → round(318 × 0.45) = 143.
    expect(barRoot.props.style).toMatchObject({ maxHeight: 143, flexShrink: 0 });
    expect((barRoot.props.children as { type: unknown }).type).toBe("ScrollView");
    const line = byTestId(barTree, "selection-takeover-disclosure")!;
    const inline = line.props.children as string[] | string;
    // R38 V2: the line is EXACTLY "Take over: " + the effects sentence — no host limit rides inline;
    // the full disclosure (effects + limits) stays only in the Limits popover's hook text.
    expect(String(Array.isArray(inline) ? inline.flat(Infinity).join("") : inline)).toBe(`Take over: ${TAKEOVER_EFFECTS}`);
    expect(line.props.numberOfLines).toBe(2);
    // The sheet passes the host's limits state through, so the Limits control renders here.
    expect((out.footer as { props: Parameters<typeof SelectionBar>[0] }).props.hasLimits).toBe(true);
    expect(byTestId(barTree, "selection-limits")!.props.accessibilityState).toMatchObject({ expanded: false });
    expect(byTestId(barTree, "selection-limits")!.props.accessibilityRole).toBe("button");
    // R8 (QA SHOULD-FIX): the fallback must keep the bound DEFINITE without a measured root —
    // frameHeight omitted (the composer popover's path: StartSwitchPopover never passes it) and the
    // unmeasured {0,0} root (0) both fall back to the window height. Mock window 390×844 →
    // round(832 × 0.45) = 374.
    for (const fallback of ["omitted", 0] as const) {
      if (fallback === "omitted") delete (all as { frameHeight?: number }).frameHeight;
      else all.frameHeight = fallback;
      out = render();
      const fallbackTree = elements(SelectionBar((out.footer as { props: Parameters<typeof SelectionBar>[0] }).props));
      expect(byTestId(fallbackTree, "selection-bar")!.props.style).toMatchObject({ maxHeight: 374, flexShrink: 0 });
    }
  });

  it("gives a host that states no takeover limits neither a Limits control nor a clamp, through the caller (R12 T2)", async () => {
    // D1 / R38-D1-r1: "No limits: no control and no clamp". The operations factory derives hasLimits
    // from the disclosure ("limits: disclosed.length > 0"), not from a constant.
    model.rpc["sessions.navigator-capabilities"] = vi.fn(async () => ({ usageTotals: { supported: false, reason: "not read here" }, summaries: { supported: true }, draftAttach: { supported: true },
      takeover: { supported: true }, takeoverBulk: { supported: true }, takeoverRoute: { supported: true }, rename: { supported: true }, providerSwitch: { supported: true } }));
    recordVisit("host-a", "agent-a", Date.now() - 60_000);
    const all = { anchor: { current: null }, root: { current: null }, rootSize: { width: 1440, height: 900 }, frameHeight: 330, compact: false, colors: COLORS, hostId: "host-a", hostStatus: "online" as const,
      directory: directory([prompted("agent-a", Date.now() - 60_000, { title: "LSA • ASMA-1 • Route" })]), canOpen: true, onOpen: vi.fn(), onOpenCreated: vi.fn(() => ({ ok: true } as const)), onOverview: vi.fn(), onShowView: vi.fn(), onClose: vi.fn() };
    const render = () => { model.cursor = 0; model.effect = 0; return useStartSwitch(all); };
    let out = render();
    const row = scoped([out.header, out.body], { live: true, visible: true }).map((entry) => entry.node)
      .find((node) => (node.type as { name?: string }).name === "DenseSessionRow")!;
    (row.props.onSelectStart as () => void)();
    out = render();
    expect(out.label).toBe("Select sessions");
    // Flush the async capabilities read, then assert the caller's no-limits pass-through.
    for (let flush = 0; flush < 6; flush++) { await Promise.resolve(); out = render(); }
    expect(out.footer).toBeDefined();
    expect((out.footer as { type: unknown }).type).toBe(SelectionBar);
    expect((out.footer as { props: Parameters<typeof SelectionBar>[0] }).props.hasLimits).toBe(false);
    const barTree = elements(SelectionBar((out.footer as { props: Parameters<typeof SelectionBar>[0] }).props));
    // No Limits control beside the disclosure, and the disclosure line keeps no clamp.
    expect(byTestId(barTree, "selection-limits")).toBeUndefined();
    const line = byTestId(barTree, "selection-takeover-disclosure")!;
    expect(line.props.numberOfLines).toBeUndefined();
    expect(String(Array.isArray(line.props.children) ? (line.props.children as unknown[]).flat(Infinity).join("") : line.props.children)).toBe(`Take over: ${TAKEOVER_EFFECTS}`);
  });

  describe("ASMA-10001 sortable session groups", () => {
    function memory(initial?: string | null, failWrite = false) {
      const values = new Map<string, unknown>();
      if (initial !== undefined && initial !== null) values.set(GROUP_ORDER_STORAGE_KEY, initial);
      const storage = { read: (key: string) => values.get(key), write: (key: string, value: string | null) => {
        if (failWrite) throw new Error("quota");
        values.set(key, value);
      } };
      return { values, storage };
    }
    const cells = (s: ReturnType<typeof sheet>) => within(s.tree, "kontor-switch-more-grid")
      .filter((node) => typeof node.props.testID === "string" && node.props.testID.startsWith("kontor-switch-more-cell-"))
      .map((node) => String(node.props.testID).slice("kontor-switch-more-cell-".length));
    const clickGroup = (s: ReturnType<typeof sheet>, filter: string) => { press(byTestId(s.tree, `kontor-switch-more-${filter}`)); s.render(); };
    const openSort = (s: ReturnType<typeof sheet>) => {
      if (!byTestId(s.tree, "kontor-switch-more-panel")) choose(s, "kontor-switch-more");
      choose(s, "kontor-switch-reorder-groups");
    };
    const groupLabel = (s: ReturnType<typeof sheet>, filter: string) => byTestId(s.tree, `kontor-switch-more-${filter}`)!;
    const announcement = (s: ReturnType<typeof sheet>) => byTestId(s.tree, "kontor-switch-sort-announcement")!.props.children;

    it("shows the reorder control beside Open in Sessions and starts sort mode with position labels and grip icons", () => {
      const { storage } = memory(); configureSessionGroupOrderStorage(storage);
      const s = sheet();
      choose(s, "kontor-switch-more");
      expect(byTestId(s.tree, "kontor-switch-more-sessions")?.props.label).toBe("Open in Sessions");
      expect(byTestId(s.tree, "kontor-switch-reorder-groups")?.props).toMatchObject({ label: "Reorder groups", icon: "GripVertical" });
      expect(byTestId(s.tree, "kontor-switch-more-sort-actions")).toBeUndefined();
      expect(cells(s)).toEqual(STANDARD_GROUP_ORDER);
      expect(groupLabel(s, "favorites").props).toMatchObject({ sorting: false, selected: false });
      choose(s, "kontor-switch-reorder-groups");
      expect(byTestId(s.tree, "kontor-switch-more-actions")).toBeUndefined();
      const footer = within(s.tree, "kontor-switch-more-sort-actions");
      expect(footer.filter((node) => String(node.props.testID).startsWith("kontor-switch-sort-")).map((node) => [node.props.testID, node.props.accessibilityLabel])).toEqual([
        ["kontor-switch-sort-reset", "Reset"], ["kontor-switch-sort-cancel", "Cancel"], ["kontor-switch-sort-save", "Save"]]);
      expect(groupLabel(s, "favorites").props).toMatchObject({ label: "Favorites", sorting: true, position: 8, total: 16, selectedForMove: false });
      expect(groupLabel(s, "provider_blocked").props).toMatchObject({ label: "Provider blocked (observed)", sorting: true, position: 15, total: 16 });
      expect(byTestId(s.tree, "kontor-switch-sort-announcement")?.props).toMatchObject({ role: "status", "aria-live": "polite", accessibilityLiveRegion: "polite" });
    });

    it("gives only the group tiles a percentage height, because on a phone it would let Open in Sessions take the whole panel", () => {
      const s = sheet();
      choose(s, "kontor-switch-more");
      const style = (testID: string) => {
        const item = byTestId(s.tree, testID)!, button = (item.type as (props: object) => { props: { style(state: { pressed: boolean }): object } })(item.props);
        return button.props.style({ pressed: false });
      };
      expect(style("kontor-switch-more-favorites")).toMatchObject({ height: "100%", minHeight: 40 });
      expect(style("kontor-switch-more-sessions")).toMatchObject({ width: "100%", minHeight: 40 });
      expect(style("kontor-switch-more-sessions")).not.toHaveProperty("height");
    });

    it("selects and moves by tap in insertion order, announces the move, and saves to the device so the icon row changes at once", async () => {
      const { values, storage } = memory(); configureSessionGroupOrderStorage(storage);
      const s = sheet(); measure(s, 600);
      expect(ids(s)).toEqual(STATES);
      openSort(s);
      clickGroup(s, "favorites");
      expect(s.onShowView).not.toHaveBeenCalled();
      expect(groupLabel(s, "favorites").props.selectedForMove).toBe(true);
      expect(announcement(s)).toBe("Favorites selected. Choose another position to move it.");
      clickGroup(s, "recent");
      expect(s.onShowView).not.toHaveBeenCalled();
      expect(cells(s).slice(0, 4)).toEqual(["favorites", "recent", "activity", "running"]);
      expect(groupLabel(s, "favorites").props).toMatchObject({ position: 0, selectedForMove: true });
      expect(announcement(s)).toBe("Favorites moved to position 1 of 16.");
      clickGroup(s, "favorites");
      expect(groupLabel(s, "favorites").props.selectedForMove).toBe(false);
      expect(announcement(s)).toBe("Favorites deselected.");
      choose(s, "kontor-switch-sort-save");
      expect(byTestId(s.tree, "kontor-switch-more-sort-actions")).toBeUndefined();
      expect(byTestId(s.tree, "kontor-switch-more-sessions")).toBeDefined();
      expect(JSON.parse(String(values.get(GROUP_ORDER_STORAGE_KEY)))).toEqual(moveGroup(STANDARD_GROUP_ORDER, 8, 0));
      expect(readSessionGroupOrder()).toEqual({ order: moveGroup(STANDARD_GROUP_ORDER, 8, 0), persistence: "device" });
      expect(ids(s).slice(0, 4)).toEqual(["favorites", "recent", "activity", "running"]);
      expect(model.toast.show).not.toHaveBeenCalled();
      // A chosen group now outside the ten takes Filter's label and focus, while the icon row keeps the first ten.
      choose(s, "kontor-switch-more-current");
      expect(byTestId(s.tree, "kontor-switch-more")?.props).toMatchObject({ label: "Filter: Current", caption: "Filter" });
      const node = {};
      (byTestId(s.tree, "kontor-switch-more")!.props.ref as { current: unknown }).current = node;
      await settle();
      expect(model.focusControl).toHaveBeenLastCalledWith(node);
      expect(ids(s)).toEqual(moveGroup(STANDARD_GROUP_ORDER, 8, 0).slice(0, 10));
    });

    it("resets only the shown draft, cancels back to the order before, and treats Escape and closing as Cancel", async () => {
      const saved = moveGroup(STANDARD_GROUP_ORDER, 8, 0);
      const { values, storage } = memory(JSON.stringify(saved)); configureSessionGroupOrderStorage(storage);
      const s = sheet(); measure(s, 600);
      expect(ids(s)[0]).toBe("favorites");
      openSort(s);
      clickGroup(s, "archived"); clickGroup(s, "recent");
      expect(cells(s)[1]).toBe("archived");
      // Reset shows standard order in the still-open sort mode without saving.
      choose(s, "kontor-switch-sort-reset");
      expect(cells(s)).toEqual(STANDARD_GROUP_ORDER);
      expect(JSON.parse(String(values.get(GROUP_ORDER_STORAGE_KEY)))).toEqual(saved);
      expect(readSessionGroupOrder().order).toEqual(saved);
      expect(announcement(s)).toBe("Standard order shown. Save to keep it.");
      // Save after Reset writes the standard order and updates the icon row.
      choose(s, "kontor-switch-sort-save");
      expect(JSON.parse(String(values.get(GROUP_ORDER_STORAGE_KEY)))).toEqual(STANDARD_GROUP_ORDER);
      expect(ids(s)).toEqual(STATES);

      // Reload the saved custom order for Cancel, Escape and closing the panel.
      configureSessionGroupOrderStorage(storage);
      values.set(GROUP_ORDER_STORAGE_KEY, JSON.stringify(saved));
      configureSessionGroupOrderStorage(storage);
      const second = sheet(); measure(second, 600);
      expect(ids(second)[0]).toBe("favorites");
      openSort(second);
      clickGroup(second, "activity"); clickGroup(second, "favorites");
      expect(cells(second).slice(0, 2)).toEqual(["activity", "favorites"]);
      choose(second, "kontor-switch-sort-cancel");
      expect(byTestId(second.tree, "kontor-switch-more-sort-actions")).toBeUndefined();
      expect(cells(second)).toEqual(saved);
      expect(readSessionGroupOrder().order).toEqual(saved);

      // The first Escape only leaves sort mode; the next is not intercepted, so the panel can close.
      openSort(second);
      clickGroup(second, "activity"); clickGroup(second, "favorites");
      const overlay = () => byTestId(second.tree, "kontor-switch-filters")!;
      const beforeDismiss = overlay().props.beforeDismiss as () => boolean;
      expect(beforeDismiss()).toBe(true);
      second.render();
      expect(byTestId(second.tree, "kontor-switch-filters")).toBeDefined();
      expect(byTestId(second.tree, "kontor-switch-more-sort-actions")).toBeUndefined();
      expect(cells(second)).toEqual(saved);
      expect((overlay().props.beforeDismiss as () => boolean)()).toBe(false);
      // Closing the panel while sorting also discards the draft.
      openSort(second);
      clickGroup(second, "activity"); clickGroup(second, "favorites");
      expect(cells(second)[0]).toBe("activity");
      (overlay().props.onClose as () => void)();
      second.render();
      expect(byTestId(second.tree, "kontor-switch-more-panel")).toBeUndefined();
      expect(readSessionGroupOrder().order).toEqual(saved);
      // The harness keeps scoped hook stores past a conditional unmount; a reopened panel starts from React's fresh state.
      for (const key of Object.keys(model.stores)) if (key.startsWith("MorePanel:")) delete model.stores[key];
      choose(second, "kontor-switch-more");
      expect(cells(second)).toEqual(saved);
      expect(model.toast.show).not.toHaveBeenCalled();
    });

    it("keeps the order for this app session and shows one short toast when the device store is missing or fails", async () => {
      const moved = moveGroup(STANDARD_GROUP_ORDER, 15, 0);
      // Missing store.
      const missing = sheet(); measure(missing, 600);
      openSort(missing);
      clickGroup(missing, "provider_blocked"); clickGroup(missing, "recent");
      choose(missing, "kontor-switch-sort-save");
      expect(model.toast.show).toHaveBeenCalledExactlyOnceWith("Group order is kept for this app session only.");
      expect(readSessionGroupOrder()).toEqual({ order: moved, persistence: "session" });
      expect(ids(missing)[0]).toBe("provider_blocked");

      // Failing write.
      model.toast.show.mockClear();
      const { storage } = memory(undefined, true); configureSessionGroupOrderStorage(storage);
      const failing = sheet(); measure(failing, 600);
      openSort(failing);
      clickGroup(failing, "closed"); clickGroup(failing, "recent");
      choose(failing, "kontor-switch-sort-save");
      expect(model.toast.show).toHaveBeenCalledExactlyOnceWith("Group order could not be saved on this device; it lasts until Paseo restarts.");
      const expected = moveGroup(STANDARD_GROUP_ORDER, 13, 0);
      expect(readSessionGroupOrder()).toEqual({ order: expected, persistence: "failed" });
      expect(ids(failing)[0]).toBe("closed");
      // Another mounted sheet in the same app session still sees the kept order.
      const after = sheet(); measure(after, 600);
      expect(ids(after)[0]).toBe("closed");
    });

    it("leaves another server's groups out before cutting at ten and keeps them when that server saves", () => {
      const { values, storage } = memory(); configureSessionGroupOrderStorage(storage);
      const s = sheet({ sidebar: true, otherServer: true }); measure(s, 600);
      const visible = STANDARD_GROUP_ORDER.filter((group) => !["favorites", "archived", "provider_blocked"].includes(group));
      expect(ids(s)).toEqual(visible.slice(0, 10));
      expect(ids(s)).not.toContain("favorites");
      choose(s, "kontor-switch-more");
      expect(within(s.tree, "kontor-switch-more-panel").filter((node) => node.props.onPress).map((node) => node.props.label))
        .toEqual([...STANDARD_GROUP_ORDER.filter((group) => !["favorites", "archived", "provider_blocked"].includes(group)).map(quickFilterLabel), "Reorder groups"]);
      expect(byTestId(s.tree, "kontor-switch-more-sessions")).toBeUndefined();
      choose(s, "kontor-switch-reorder-groups");
      expect(cells(s)).toEqual(visible);
      expect(groupLabel(s, "favorites")).toBeUndefined();
      expect(groupLabel(s, "background").props).toMatchObject({ position: 9, total: 13 });
      clickGroup(s, "current"); clickGroup(s, "recent");
      choose(s, "kontor-switch-sort-save");
      const full = readSessionGroupOrder().order;
      expect(full).toHaveLength(16);
      for (const hidden of ["favorites", "archived", "provider_blocked"] as const) expect(full.indexOf(hidden)).toBe(STANDARD_GROUP_ORDER.indexOf(hidden));
      expect(full.filter((group) => !["favorites", "archived", "provider_blocked"].includes(group))).toEqual([
        "current", "recent", "activity", "running", "needs_input", "error", "all", "idle", "attention", "background", "initializing", "closed", "earlier_error"]);
      expect(JSON.parse(String(values.get(GROUP_ORDER_STORAGE_KEY)))).toEqual(full);
      expect(ids(s)).toEqual(full.filter((group) => !["favorites", "archived", "provider_blocked"].includes(group)).slice(0, 10));
    });

    it("uses a saved device order for the icon row and keeps the full Sessions row's fixed order", () => {
      const saved = moveGroup(STANDARD_GROUP_ORDER, 7, 0);
      const { storage } = memory(JSON.stringify(saved)); configureSessionGroupOrderStorage(storage);
      const s = sheet(); measure(s, 600);
      expect(ids(s)).toEqual(saved.slice(0, 10));
      // The page's own toolbar passes no device order, so its fixed quick list is unchanged.
      expect(ids(s).slice(0, 10)).not.toEqual(STATES);
      choose(s, "kontor-switch-more");
      expect(groupLabel(s, "attention").props).toMatchObject({ selected: false });
      choose(s, "kontor-switch-more-recent");
      expect(byTestId(s.tree, "kontor-switch-view-name")?.props.children).toBe("Last visited");
      // Choosing a group that is no longer in the ten names it on Filter.
      choose(s, "kontor-switch-more");
      choose(s, "kontor-switch-more-current");
      expect(byTestId(s.tree, "kontor-switch-more")?.props).toMatchObject({ label: "Filter: Current" });
    });

    it("shows that a damaged stored order falls back to the standard order in the grid and icon row", () => {
      const { storage } = memory("{damaged"); configureSessionGroupOrderStorage(storage);
      const s = sheet(); measure(s, 600);
      expect(ids(s)).toEqual(STATES);
      choose(s, "kontor-switch-more");
      expect(cells(s)).toEqual(STANDARD_GROUP_ORDER);
      expect(byTestId(s.tree, "kontor-switch-more-recent")?.props).toMatchObject({ selected: true });
    });

    it("measures tile heights into uneven row heights, places cells by those rows, and keeps the measured count width for the grip", () => {
      const { storage } = memory(); configureSessionGroupOrderStorage(storage);
      const s = sheet(); measure(s, 600);
      choose(s, "kontor-switch-more");
      const pane = () => byTestId(s.tree, "kontor-switch-more-panel")!;
      const grid = () => within(s.tree, "kontor-switch-more-grid").find((node) => node.props.testID === "kontor-switch-more-grid")!;
      (grid().props.onLayout as (event: object) => void)({ nativeEvent: { layout: { width: 264 } } });
      s.render();
      const heights: Record<string, number> = { recent: 52, activity: 52, running: 40, needs_input: 40, error: 40, all: 40, idle: 40, attention: 40,
        favorites: 40, archived: 40, current: 40, background: 50, initializing: 40, closed: 40, earlier_error: 74, provider_blocked: 74 };
      for (const [filter, height] of Object.entries(heights)) {
        (byTestId(s.tree, `kontor-switch-measure-${filter}`)!.props.onLayout as (event: object) => void)({ nativeEvent: { layout: { height } } });
      }
      (byTestId(s.tree, "kontor-switch-measure-count-provider_blocked")!.props.onLayout as (event: object) => void)({ nativeEvent: { layout: { width: 30 } } });
      s.render();
      const cellStyle = (filter: string) => byTestId(s.tree, `kontor-switch-more-cell-${filter}`)!.props.style as { height: number; transform: Array<{ translateY?: { value: number } }> };
      expect([cellStyle("recent").height, cellStyle("current").height, cellStyle("provider_blocked").height]).toEqual([52, 50, 74]);
      // Row tops: 0, 56, 100, 144, 188, 232, 286, 330. All eight rows total 404 points.
      expect([cellStyle("recent").transform[1]!.translateY!.value, cellStyle("current").transform[1]!.translateY!.value,
        cellStyle("initializing").transform[1]!.translateY!.value, cellStyle("provider_blocked").transform[1]!.translateY!.value]).toEqual([0, 232, 286, 330]);
      expect((byTestId(s.tree, "kontor-switch-more-grid")!.props.style as { height: { value: number } }).height.value).toBe(404);
      // Moving the tall label to the first row changes the rows' own heights with the new order.
      openSort(s);
      expect(groupLabel(s, "provider_blocked").props.trailingWidth).toBe(30);
      clickGroup(s, "provider_blocked"); clickGroup(s, "recent");
      // New rows: 74, 52, 40, 40, 40, 40, 50, 74 -> grid height 438; activity starts at 78, background at 310.
      expect([cellStyle("provider_blocked").height, cellStyle("activity").height, cellStyle("background").height]).toEqual([74, 52, 50]);
      expect([cellStyle("activity").transform[1]!.translateY!.value, cellStyle("background").transform[1]!.translateY!.value]).toEqual([78, 310]);
      expect((byTestId(s.tree, "kontor-switch-more-grid")!.props.style as { height: { value: number } }).height.value).toBe(438);
      expect(pane()).toBeDefined();
    });

    it("turns native panel scrolling off while sorting and back on after cancel or save", () => {
      const { storage } = memory(); configureSessionGroupOrderStorage(storage);
      const scrollView = (tree: Element[]) => within(tree, "kontor-switch-more-panel").find((node) => node.type === "ScrollView")!;
      model.platform = "ios";
      const native = sheet(); measure(native, 600);
      choose(native, "kontor-switch-more");
      expect(scrollView(native.tree).props.scrollEnabled).toBe(true);
      choose(native, "kontor-switch-reorder-groups");
      expect(scrollView(native.tree).props.scrollEnabled).toBe(false);
      choose(native, "kontor-switch-sort-cancel");
      expect(scrollView(native.tree).props.scrollEnabled).toBe(true);
      choose(native, "kontor-switch-reorder-groups");
      expect(scrollView(native.tree).props.scrollEnabled).toBe(false);
      choose(native, "kontor-switch-sort-save");
      expect(scrollView(native.tree).props.scrollEnabled).toBe(true);
    });

    it("keeps web panel scrolling enabled while sorting so the mouse wheel still scrolls it", () => {
      const { storage } = memory(); configureSessionGroupOrderStorage(storage);
      const scrollView = (tree: Element[]) => within(tree, "kontor-switch-more-panel").find((node) => node.type === "ScrollView")!;
      model.platform = "web";
      const web = sheet(); measure(web, 600);
      choose(web, "kontor-switch-more");
      expect(scrollView(web.tree).props.scrollEnabled).toBe(true);
      choose(web, "kontor-switch-reorder-groups");
      expect(scrollView(web.tree).props.scrollEnabled).toBe(true);
    });

    it("follows the first finger during a drag, ignores a second finger, and ends the drag when the first finger lifts", () => {
      const { storage } = memory(); configureSessionGroupOrderStorage(storage);
      const s = sheet(); measure(s, 600);
      choose(s, "kontor-switch-more");
      const grid = () => within(s.tree, "kontor-switch-more-grid").find((node) => node.props.testID === "kontor-switch-more-grid")!;
      (grid().props.onLayout as (event: object) => void)({ nativeEvent: { layout: { width: 288 } } });
      s.render();
      openSort(s);
      const cellWidth = (288 - 4) / 2;
      const center = (index: number) => ({ x: (index % 2) * (cellWidth + 4) + cellWidth / 2, y: 20 });
      const start = center(0);
      const touchEvent = (active: Array<[number, number, number]>, changed: Array<[number, number, number]>) => ({
        nativeEvent: {
          touches: active.map(([identifier, pageX, pageY]) => ({ identifier, pageX, pageY })),
          changedTouches: changed.map(([identifier, pageX, pageY]) => ({ identifier, pageX, pageY })),
        },
      });
      const tile = byTestId(s.tree, "kontor-switch-more-recent")!;
      (tile.props.onPressIn as (event: object) => void)(touchEvent([[1, start.x, start.y]], [[1, start.x, start.y]]));
      // The first finger moves enough to lift and claim the drag.
      const handler = (name: string) => grid().props[name] as (...args: unknown[]) => unknown;
      expect(handler("onMoveShouldSetResponderCapture")(touchEvent([[1, start.x + 9, start.y]], [[1, start.x + 9, start.y]]), { dx: 9, dy: 0 })).toBe(true);
      handler("onResponderGrant")(touchEvent([[1, start.x + 9, start.y]], [[1, start.x + 9, start.y]]), { moveX: start.x + 9, moveY: start.y });
      s.render();
      const liftedX = () => ((byTestId(s.tree, "kontor-switch-more-lifted")!.props.style as { transform: Array<{ translateX?: { value: number } }> }).transform[0]!.translateX!.value);
      const liftedY = () => ((byTestId(s.tree, "kontor-switch-more-lifted")!.props.style as { transform: Array<{ translateY?: { value: number } }> }).transform[1]!.translateY!.value);
      const afterLift = { x: liftedX(), y: liftedY() };
      expect(afterLift.x).toBeGreaterThan(3);
      // The second finger moves far toward another cell; the lifted tile and the order do not move.
      const target = center(4);
      handler("onResponderMove")(touchEvent([[1, start.x + 9, start.y], [2, target.x, target.y]], [[2, target.x, target.y]]), { moveX: target.x, moveY: target.y });
      s.render();
      expect([liftedX(), liftedY()]).toEqual([afterLift.x, afterLift.y]);
      expect(cells(s)).toEqual(STANDARD_GROUP_ORDER);
      // When the first finger ends while the second stays down, the drag ends and drops where it was.
      handler("onResponderEnd")(touchEvent([[2, target.x, target.y]], [[1, start.x + 9, start.y]]));
      s.render();
      expect(byTestId(s.tree, "kontor-switch-more-lifted")).toBeUndefined();
      expect(cells(s)).toEqual(STANDARD_GROUP_ORDER);
      // A later move by the remaining second finger cannot restart or move a drag.
      handler("onResponderMove")(touchEvent([[2, target.x + 30, target.y + 30]], [[2, target.x + 30, target.y + 30]]), { moveX: target.x + 30, moveY: target.y + 30 });
      s.render();
      expect(byTestId(s.tree, "kontor-switch-more-lifted")).toBeUndefined();
      expect(cells(s)).toEqual(STANDARD_GROUP_ORDER);
    });

    const touchEvent = (active: Array<[number, number, number]>, changed: Array<[number, number, number]>) => ({
      nativeEvent: {
        touches: active.map(([identifier, pageX, pageY]) => ({ identifier, pageX, pageY })),
        changedTouches: changed.map(([identifier, pageX, pageY]) => ({ identifier, pageX, pageY })),
      },
    });
    const fireTouch = (s: ReturnType<typeof sheet>, group: string, prop: "onPressIn" | "onTouchEnd" | "onTouchCancel", active: Array<[number, number, number]>, changed: Array<[number, number, number]>) => {
      const handler = groupLabel(s, group).props[prop] as ((event: object) => void) | undefined;
      handler?.(touchEvent(active, changed));
      s.render();
    };
    const gridNode = (s: ReturnType<typeof sheet>) => within(s.tree, "kontor-switch-more-grid").find((node) => node.props.testID === "kontor-switch-more-grid")!;
    const liftedText = (s: ReturnType<typeof sheet>) => text(within(s.tree, "kontor-switch-more-lifted"));

    it("clears the press and hold when the first finger lifts first, and the next hold lifts the right group", () => {
      vi.useFakeTimers();
      try {
        const { storage } = memory(); configureSessionGroupOrderStorage(storage);
        const s = sheet(); measure(s, 600); choose(s, "kontor-switch-more");
        fireTouch(s, "recent", "onPressIn", [[1, 10, 20]], [[1, 10, 20]]);
        fireTouch(s, "recent", "onPressIn", [[1, 10, 20], [2, 60, 20]], [[2, 60, 20]]);
        fireTouch(s, "recent", "onTouchEnd", [[2, 60, 20]], [[1, 10, 20]]);
        vi.advanceTimersByTime(450); s.render();
        expect(byTestId(s.tree, "kontor-switch-more-sort-actions")).toBeUndefined();
        expect(byTestId(s.tree, "kontor-switch-more-lifted")).toBeUndefined();
        fireTouch(s, "recent", "onTouchEnd", [], [[2, 60, 20]]);
        fireTouch(s, "error", "onPressIn", [[3, 100, 100]], [[3, 100, 100]]);
        vi.advanceTimersByTime(450); s.render();
        expect(byTestId(s.tree, "kontor-switch-more-sort-actions")).toBeDefined();
        expect(byTestId(s.tree, "kontor-switch-more-placeholder-error")).toBeDefined();
        expect(liftedText(s)).toContain("Errors");
      } finally { model.unmount(); vi.useRealTimers(); }
    });

    it("keeps the first finger's hold when the second finger lifts first, and clears it when the first lifts", () => {
      vi.useFakeTimers();
      try {
        const { storage } = memory(); configureSessionGroupOrderStorage(storage);
        const s = sheet(); measure(s, 600); choose(s, "kontor-switch-more");
        fireTouch(s, "recent", "onPressIn", [[1, 10, 20]], [[1, 10, 20]]);
        fireTouch(s, "recent", "onPressIn", [[1, 10, 20], [2, 60, 20]], [[2, 60, 20]]);
        fireTouch(s, "recent", "onTouchEnd", [[1, 10, 20]], [[2, 60, 20]]);
        vi.advanceTimersByTime(450); s.render();
        expect(byTestId(s.tree, "kontor-switch-more-sort-actions")).toBeDefined();
        expect(liftedText(s)).toContain("Last visited");
        fireTouch(s, "recent", "onTouchEnd", [], [[1, 10, 20]]);
        expect(byTestId(s.tree, "kontor-switch-more-lifted")).toBeUndefined();
        expect(byTestId(s.tree, "kontor-switch-more-sort-actions")).toBeDefined();
        fireTouch(s, "error", "onPressIn", [[3, 100, 100]], [[3, 100, 100]]);
        const grid = gridNode(s);
        expect((grid.props.onMoveShouldSetResponderCapture as (event: object, gesture: object) => boolean)(touchEvent([[3, 108, 100]], [[3, 108, 100]]), { dx: 8, dy: 0 })).toBe(true);
        s.render();
        expect(byTestId(s.tree, "kontor-switch-more-placeholder-error")).toBeDefined();
        expect(liftedText(s)).toContain("Errors");
      } finally { model.unmount(); vi.useRealTimers(); }
    });

    it("cancels only when the tracked finger is cancelled and clears a stale press after any cancel", () => {
      vi.useFakeTimers();
      try {
        const { storage } = memory(); configureSessionGroupOrderStorage(storage);
        const s = sheet(); measure(s, 600); choose(s, "kontor-switch-more");
        fireTouch(s, "recent", "onPressIn", [[1, 10, 20]], [[1, 10, 20]]);
        fireTouch(s, "recent", "onTouchCancel", [], [[1, 10, 20]]);
        vi.advanceTimersByTime(450); s.render();
        expect(byTestId(s.tree, "kontor-switch-more-sort-actions")).toBeUndefined();
        fireTouch(s, "error", "onPressIn", [[2, 100, 100]], [[2, 100, 100]]);
        vi.advanceTimersByTime(450); s.render();
        expect(liftedText(s)).toContain("Errors");
        fireTouch(s, "error", "onTouchCancel", [], [[2, 100, 100]]);
        expect(byTestId(s.tree, "kontor-switch-more-lifted")).toBeUndefined();

        // A second finger's cancel leaves the first finger's hold alone; lifting the first finger then clears it.
        fireTouch(s, "error", "onPressIn", [[3, 100, 100]], [[3, 100, 100]]);
        fireTouch(s, "error", "onPressIn", [[3, 100, 100], [4, 140, 100]], [[4, 140, 100]]);
        fireTouch(s, "error", "onTouchCancel", [[3, 100, 100]], [[4, 140, 100]]);
        fireTouch(s, "error", "onTouchEnd", [[4, 140, 100]], [[3, 100, 100]]);
        fireTouch(s, "error", "onTouchEnd", [], [[4, 140, 100]]);
        fireTouch(s, "activity", "onPressIn", [[5, 180, 140]], [[5, 180, 140]]);
        const grid = gridNode(s);
        expect((grid.props.onMoveShouldSetResponderCapture as (event: object, gesture: object) => boolean)(touchEvent([[5, 188, 140]], [[5, 188, 140]]), { dx: 8, dy: 0 })).toBe(true);
        s.render();
        expect(byTestId(s.tree, "kontor-switch-more-placeholder-activity")).toBeDefined();
        expect(liftedText(s)).toContain("Last activity");
      } finally { model.unmount(); vi.useRealTimers(); }
    });

    it("drops a pending hold when the panel closes during it, and the reopened panel holds cleanly", () => {
      vi.useFakeTimers();
      try {
        const { storage } = memory(); configureSessionGroupOrderStorage(storage);
        const s = sheet(); measure(s, 600); choose(s, "kontor-switch-more");
        fireTouch(s, "recent", "onPressIn", [[1, 10, 20]], [[1, 10, 20]]);
        const pending = vi.getTimerCount();
        expect(pending).toBeGreaterThan(0);
        (byTestId(s.tree, "kontor-switch-filters")!.props.onClose as () => void)();
        s.render();
        expect(byTestId(s.tree, "kontor-switch-more-panel")).toBeUndefined();
        // The panel's own cleanup runs on unmount and cancels its hold timer and refs.
        const store = Object.entries(model.stores).find(([key]) => key.startsWith("MorePanel:"))?.[1];
        for (const cleanup of store?.cleanups ?? []) cleanup?.();
        store!.cleanups = [];
        expect(vi.getTimerCount()).toBeLessThan(pending);
        vi.advanceTimersByTime(500);
        for (const key of Object.keys(model.stores)) if (key.startsWith("MorePanel:")) delete model.stores[key];
        choose(s, "kontor-switch-more");
        fireTouch(s, "error", "onPressIn", [[2, 100, 100]], [[2, 100, 100]]);
        vi.advanceTimersByTime(450); s.render();
        expect(liftedText(s)).toContain("Errors");
      } finally { model.unmount(); vi.useRealTimers(); }
    });

    it("lets the Open in Sessions row take the height its wrapped label needs", () => {
      const { storage } = memory(); configureSessionGroupOrderStorage(storage);
      const s = sheet(); measure(s, 600); choose(s, "kontor-switch-more");
      const actionNodes = within(s.tree, "kontor-switch-more-actions");
      // No fixed-height wrapper around the label: the control keeps the 40pt minimum but grows for wrapped text.
      expect(actionNodes.some((node) => node.type === "View" && (node.props.style as { height?: unknown } | undefined)?.height === CONTROL_HEIGHT)).toBe(false);
      expect(actionNodes.find((node) => node.props.testID === "kontor-switch-more-sessions")).toBeDefined();
    });
  });
});

describe("Start or switch popover from the composer pill", () => {
  function pop(patch: { compact?: boolean; entries?: DirectoryEntry[]; live?: boolean; complete?: boolean } = {}) {
    recordVisit("host-a", "agent-a", Date.now() - 60_000);
    model.directory = directory(patch.entries ?? [prompted("agent-a", Date.now() - 60_000, { title: "LSA • ASMA-1 • Route" }), sessionEntry("agent-b", { title: "QA • ASMA-1 • Review" })], patch.live ?? true);
    if (patch.complete !== undefined) model.directory = { ...model.directory, inventoryComplete: patch.complete };
    const openScreen = vi.fn(), close = vi.fn();
    const all = { host: { id: "host-a", label: "Host A" }, theme: { colors: COLORS }, layout: { compact: patch.compact ?? false, platform: "web" as const },
      context: "agent" as const, workspaceId: "wks-adam", agentId: "agent-current", close, openScreen, screenId: "sessions" } as unknown as Parameters<typeof StartSwitchPopover>[0];
    let tree: Element[] = [];
    const render = () => { model.cursor = 0; model.effect = 0; tree = elements(StartSwitchPopover(all)); return tree; };
    render();
    const search = (value: string) => { (byTestId(tree, "kontor-switch-search")!.props.onChangeText as (value: string) => void)(value); render(); };
    return { render, search, openScreen, close, props: all, get tree() { return tree; } };
  }
  const navigation = () => ({ openAgent: vi.fn(), openWorkspace: vi.fn() }) as unknown as SessionNavigation & { openAgent: ReturnType<typeof vi.fn> };
  const handedKey = (p: ReturnType<typeof pop>, call = 0) => (p.openScreen.mock.calls[call]![0] as { params: { target: string } }).params.target;

  it("waits for verified native takeover opening before closing, and holds a failed or host-changed handoff", () => {
    const p = pop(), outcome: import("../shared/session-lifecycle").TakeoverOutcome = { reviewId: "00000000-0000-4000-8000-000000000001", revision: 1, agentId: "source", state: "succeeded", phase: "done", message: "Continues", successor: { requestId: "00000000-0000-4000-8000-000000000002", agentId: "exact-successor", title: "Original title" }, next: "none", checkedAt: "2026-10-29" };
    const opening = model.operationCallbacks.at(-1)!.onOpenTakeover!;
    expect(opening(outcome)).toEqual({ ok: true, handoff: true }); expect(p.close).not.toHaveBeenCalled();
    const nav = navigation(); nav.openAgent.mockImplementation(() => { throw new Error("Native open failed"); });
    expect(openHandOff({ hostId: "host-a", key: handedKey(p), entries: [], navigation: nav })).toMatchObject({ ok: false }); expect(p.close).not.toHaveBeenCalled();
    expect(opening(outcome)).toEqual({ ok: true, handoff: true }); nav.openAgent.mockImplementation(() => {});
    expect(openHandOff({ hostId: "host-a", key: handedKey(p, 1), entries: [], navigation: nav })).toEqual({ ok: true }); expect(p.close).toHaveBeenCalledTimes(1);
    expect(nav.openAgent).toHaveBeenLastCalledWith({ agentId: "exact-successor", serverId: "host-a" });
    Object.assign(p.props, { host: { id: "host-b", label: "Other host" } }); p.render();
    expect(opening(outcome)).toMatchObject({ ok: false, reason: "navigation" }); expect(p.openScreen).toHaveBeenCalledTimes(2);
  });

  it("draws the shared body in the host's surface: no nested sheet, Close or second scroller", async () => {
    const p = pop();
    await settle(); p.render();
    expect(model.rpc["sessions.create-options"]).toHaveBeenCalledWith({ workspaceId: "wks-adam" });
    expect(p.tree.some((node) => node.type === AnchoredMenu)).toBe(false);
    expect(action(p.tree, "Close")).toBeUndefined();
    expect(text(p.tree)).toContain("Untitled session\nThis host");
    // The compact host sheet shows the title itself, so the body keeps only its scope there.
    const sheet = text(pop({ compact: true }).tree);
    expect(sheet).not.toContain("Start or switch session"); expect(sheet).toContain("This host");
    expect(byTestId(p.tree, "kontor-switch-new-lead")).toBeDefined();
    expect(byTestId(p.tree, "kontor-switch-kontor")).toBeDefined();
    expect(byTestId(p.tree, "kontor-switch-list")).toMatchObject({ type: "View", props: { role: "list", accessibilityLabel: "Last visited sessions" } });
    // The host's surface scrolls the body; nothing inside it scrolls, and the state toolbar shows whole tiles instead.
    expect(p.tree.filter((node) => node.type === "ScrollView")).toEqual([]);
    expect(byTestId(p.tree, "kontor-switch-search")?.props.autoFocus).toBe(true);
    expect(byTestId(pop({ compact: true }).tree, "kontor-switch-search")?.props.autoFocus).toBe(false);
  });

  it("keeps every top-level desk closed and draws few rows when a grouped popover opens with more than 1000 sessions", () => {
    model.settings.values = { ...DEFAULT_ORGANIZATION_SETTINGS, layout: "grouped" };
    const desks = [["prj_review", "DESK • PR REVIEW", "wks_review", "review"], ["prj_adam", "DESK • ADAM", "wks_adam", "adam"], ["prj_tickets", "DESK • TICKETS", "wks_tickets", "tickets"]] as const;
    const entries = desks.flatMap(([projectKey, projectName, workspaceId, prefix]) =>
      Array.from({ length: 400 }, (_, index) => sessionEntry(`${prefix}-${index}`, { status: "idle", projectKey, projectName, workspaceId, title: `${prefix} ${index}` })));
    const p = pop({ entries });
    measure(p, 600);
    press(byTestId(p.tree, "kontor-switch-state-all")); p.render();
    expect(rowIds(p.tree)).toEqual([]);
    expect(topGroups(p.tree).map((group) => group.label).sort()).toEqual(["DESK • ADAM", "DESK • PR REVIEW", "DESK • TICKETS"]);
    for (const group of topGroups(p.tree)) expect(group.aggregate.total).toBe(400);
    expect(byTestId(p.tree, "kontor-switch-count")?.props.children).toBe("1200 sessions");
    expect(action(p.tree, "Show more")).toBeUndefined();
    press(groupHeader(p.tree, "DESK • PR REVIEW")); p.render();
    expect(rowIds(p.tree)).toHaveLength(19);
    expect(action(p.tree, "Show more")?.props.label).toBe("Show more");
  });

  it("follows the composer agent when Paseo passes agentId without the button context", () => {
    const p = pop({ entries: [sessionEntry("agent-a", { title: "Current A", workspaceId: "wks-adam" }), sessionEntry("agent-b", { title: "Current B", workspaceId: "wks-adam" })] });
    // Paseo 0.22 hands composer popovers hostProps, workspaceId and agentId; `context` is absent at runtime.
    delete (p.props as { context?: unknown }).context;
    Object.assign(p.props, { agentId: "agent-a" }); p.render();
    expect(byTestId(p.tree, "kontor-switch-heading")!.props.children).toBe("Current A");
    expect(text(within(p.tree, "session-row-agent-a"))).toContain("open now");
  });

  it("follows the actual composer session and rename without using searched or previewed rows", () => {
    const p = pop({ entries: [sessionEntry("agent-a", { title: "Current A", workspaceId: "wks-adam" }), sessionEntry("agent-b", { title: "Current B", workspaceId: "wks-adam" })] });
    const heading = () => byTestId(p.tree, "kontor-switch-heading")!.props;
    Object.assign(p.props, { agentId: "agent-a" }); p.render();
    expect(heading().children).toBe("Current A");
    p.search("Current B");
    expect(heading().children).toBe("Current A");
    Object.assign(p.props, { agentId: "agent-b" }); p.render();
    expect(heading().children).toBe("Current B");
    model.directory = directory([sessionEntry("agent-a", { title: "Current A", workspaceId: "wks-adam" }), sessionEntry("agent-b", { title: "Renamed B", workspaceId: "wks-adam" })]); p.render();
    expect(heading().children).toBe("Renamed B");
    Object.assign(p.props, { agentId: "not-loaded" }); p.render();
    expect(heading().children).toBe("Untitled session");
    Object.assign(p.props, { context: "draft" }); p.render();
    expect(heading().children).toBe("Start or switch session");
    expect(p.openScreen).not.toHaveBeenCalled();
  });

  it("keeps the complete long title accessible while ellipsizing beside actions, and rejects another workspace", () => {
    const title = "Long current session title ".repeat(30).trim();
    const p = pop({ entries: [sessionEntry("agent-current", { title, workspaceId: "wks-adam" })] });
    const heading = byTestId(p.tree, "kontor-switch-heading")!;
    expect(heading.props).toMatchObject({ children: title, accessibilityLabel: title, accessibilityRole: "header", numberOfLines: 1, ellipsizeMode: "tail", style: expect.objectContaining({ flexShrink: 1 }) });
    Object.assign(p.props, { workspaceId: "another-workspace" }); p.render();
    expect(byTestId(p.tree, "kontor-switch-heading")!.props.children).toBe("Untitled session");
    Object.assign(p.props, { host: { id: "host-b", label: "Host B" } });
    model.directory = directory([sessionEntry("agent-current", { title: "Other host title", workspaceId: "another-workspace" })]); p.render();
    expect(model.directoryArgs.at(-1)).toMatchObject({ hostId: "host-b" });
    expect(byTestId(p.tree, "kontor-switch-heading")!.props.children).toBe("Other host title");
    model.directory = directory([]); p.render();
    expect(byTestId(p.tree, "kontor-switch-heading")!.props.children).toBe("Untitled session");
  });

  it("draws the same Last visited rows and coverage note as the Kontor screen's sheet", () => {
    const p = pop();
    const sheetTree = elements(StartSwitchSheet({ anchor: { current: null }, root: { current: null }, rootSize: { width: 1440, height: 900 }, compact: false, colors: COLORS, hostId: "host-a", hostStatus: "online",
      directory: model.directory, canOpen: true, onOpen: vi.fn(), onOpenCreated: vi.fn(), onOverview: vi.fn(), onShowView: vi.fn(), onClose: vi.fn() }));
    const rows = (tree: Element[]) => tree.filter((node) => node.props.testID === "session-row-body").map((node) => node.props.accessibilityLabel);
    expect(rows(p.tree)).toEqual(rows(sheetTree));
    expect(rows(p.tree)).toHaveLength(1);
    const coverage = (tree: Element[]) => byTestId(tree, "kontor-switch-device")?.props.accessibilityLabel;
    expect(coverage(p.tree)).toContain("Opened from Kontor or shown in the focused pane while Kontor's sidebar is visible · this host and app profile only");
    expect(coverage(sheetTree)).toBe(coverage(p.tree));
  });

  it("keeps the composer project picker on its own host even with two servers", () => {
    model.hosts.push({ serverId: "host-b", status: "online", label: "Other" });
    const project = { id: "folder:" + "d".repeat(64), name: "Garden", path: "/work/garden", icon: "House", color: "#75bb8b" };
    model.settings.values = { ...DEFAULT_ORGANIZATION_SETTINGS, projectLibrary: {
      hostId: "host-a", selected: null, projects: [project], roots: [], ignored: [],
    } };
    const p = pop();
    press(p.tree.find(node => node.type === ProjectChip));
    p.render();
    const panel = p.tree.find(node => node.type === ProjectPanel)!;
    expect(panel.props).toMatchObject({ hostId: "host-a", initial: "choose" });
    const rows = model.scoped("composer-project", () =>
      elements(ProjectPanel(panel.props as Parameters<typeof ProjectPanel>[0])));
    expect(rows.some(row => row.type === ServerChoices)).toBe(false);
    expect(model.settings.save).not.toHaveBeenCalled();
  });

  it("reads the shared directory without setting its Archived choice", () => {
    pop();
    expect(model.directoryArgs[0]).toEqual({ hostId: "host-a", hostStatus: "online" });
    expect(model.directoryArgs[0]).not.toHaveProperty("includeArchived");
    expect(model.directoryArgs.some((args) => (args as { includeArchived?: boolean }).includeArchived)).toBe(false);
  });

  it("hands Kontor the archived session itself, which its ordinary list does not hold", () => {
    const p = pop({ complete: true }), old = sessionEntry("old", { title: "Route old", archivedAt: "2026-10-18T11:00:00Z" });
    model.archive = { ...complete([old]), includeArchived: true };
    press(byTestId(p.tree, "kontor-switch-more")); p.render();
    press(byTestId(p.tree, "kontor-switch-more-archived")); p.render();
    expect(p.openScreen).not.toHaveBeenCalled();
    press(p.tree.find((node) => node.type === DenseSessionRow));
    const nav = navigation();
    expect(openHandOff({ hostId: "host-a", key: handedKey(p), entries: [], navigation: nav })).toEqual({ ok: true });
    expect(nav.openAgent).toHaveBeenCalledOnce();
  });

  it("filters a state in place, then hands its view to Kontor once per open despite repeated taps", () => {
    const p = pop({ complete: true, entries: [sessionEntry("run", { status: "running", title: "Route run" }), sessionEntry("question", { needsInput: true }), sessionEntry("error", { status: "error" })] });
    press(byTestId(p.tree, "kontor-switch-state-running")); p.render();
    expect(rowIds(p.tree)).toEqual(["run"]);
    expect(p.openScreen).not.toHaveBeenCalled();
    p.search(" route ");
    press(byTestId(p.tree, "kontor-switch-more")); p.render();
    const sessions = byTestId(p.tree, "kontor-switch-more-sessions")!.props.onPress as () => void;
    sessions(); sessions();
    expect(p.openScreen).toHaveBeenCalledTimes(1); expect(p.close).toHaveBeenCalledTimes(1);
    expect(takeHandOff("host-a", handedKey(p))).toEqual({ kind: "view", status: "running", query: "route" });
    expect(readRecent("host-a").record.visits).toHaveLength(1);
  });

  it("hands off Overview once when returning from a conversation via Kontor", () => {
    const p = pop();
    const open = byTestId(p.tree, "kontor-switch-kontor")!.props.onPress as () => void;
    open(); open();
    expect(p.openScreen).toHaveBeenCalledOnce();
    expect(p.close).toHaveBeenCalledOnce();
    expect(takeHandOff("host-a", handedKey(p))).toEqual({ kind: "overview" });
  });

  it("keeps a failed view hand-off visible and retryable, without closing or retaining its failed request", () => {
    const p = pop();
    p.openScreen.mockImplementationOnce(() => { throw new Error("Screen unavailable"); });
    const kontor = byTestId(p.tree, "kontor-switch-kontor")!.props.onPress as () => void;
    kontor();
    expect(p.close).not.toHaveBeenCalled(); expect(model.toast.error).toHaveBeenCalledWith("Screen unavailable");
    expect(takeHandOff("host-a", handedKey(p))).toBeNull();
    kontor();
    expect(p.openScreen).toHaveBeenCalledTimes(2); expect(p.close).toHaveBeenCalledOnce();
  });

  it("hands a row's exact ID to the Kontor screen and closes; only the screen's successful open records a visit", () => {
    const p = pop();
    measure(p, 600);
    press(byTestId(p.tree, "kontor-switch-state-all")); p.render();
    p.search("review qa");
    const before = readRecent("host-a").record.visits.map((visit) => visit.id);
    press(byTestId(within(p.tree, "session-row-agent-b"), "session-row-body"));
    expect(p.close).toHaveBeenCalledTimes(1);
    const input = p.openScreen.mock.calls[0]![0] as { screenId: string; params: { target: string } };
    expect(input).toEqual({ screenId: "sessions", params: { target: expect.any(String) } });
    expect(JSON.stringify(input)).not.toContain("agent-b");
    expect(readRecent("host-a").record.visits.map((visit) => visit.id)).toEqual(before);
    const nav = navigation();
    expect(openHandOff({ hostId: "host-a", key: input.params.target, entries: model.directory.entries, navigation: nav, onView: vi.fn() })).toEqual({ ok: true });
    expect(nav.openAgent).toHaveBeenCalledExactlyOnceWith({ agentId: "agent-b", serverId: "host-a" });
    expect(readRecent("host-a").record.visits.map((visit) => visit.id)).toEqual(["agent-b", ...before]);
  });

  it("keeps the popover open, withdraws the request and says why when Kontor cannot open", () => {
    const p = pop();
    p.openScreen.mockImplementation(() => { throw new Error("Plugin screen is unavailable: sessions"); });
    press(byTestId(within(p.tree, "session-row-agent-a"), "session-row-body"));
    expect(p.close).not.toHaveBeenCalled();
    expect(model.toast.error).toHaveBeenCalledExactlyOnceWith("Plugin screen is unavailable: sessions");
    expect(takeHandOff("host-a", handedKey(p))).toBeNull();
  });

  it("hands a created session to Kontor as a hand-off, not an open, and keeps the outcome when Kontor cannot open", async () => {
    const p = pop();
    await settle(); p.render();
    press(byTestId(p.tree, "kontor-switch-new-lead")); p.render();
    const form = p.tree.find((node) => node.type === NewLsaForm)!;
    // The host's popover or sheet scrolls, so Model & settings adds no scroller of its own.
    expect(form.props).toMatchObject({ hostId: "host-a", canOpen: true, options: { status: "ready" }, hostScrolls: true });
    expect(text(p.tree)).toContain("New lead");
    expect(action(p.tree, "Close")).toBeUndefined();
    const onOpenCreated = form.props.onOpenCreated as (outcome: CreateOutcome) => OpenSessionResult;
    expect(onOpenCreated(outcome("verified"))).toEqual({ ok: true, handoff: true });
    expect(p.close).toHaveBeenCalledTimes(1);
    expect(takeHandOff("host-a", handedKey(p))).toMatchObject({ kind: "created", outcome: { agentId: "agent-new" } });
    p.openScreen.mockImplementation(() => { throw new Error("router busy"); });
    expect(onOpenCreated(outcome("verified"))).toEqual({ ok: false, reason: "navigation", message: "router busy" });
    expect(p.close).toHaveBeenCalledTimes(1);
    expect(model.toast.error).not.toHaveBeenCalled();
  });

  it("sizes Choose source to the host surface's body, so the host never scrolls its actions away", async () => {
    // The window is 390 by 844: the wide surface shows at most 440 of it, the compact sheet 80% less its chrome and a
    // title row whose line is the picker's own title line as drawn.
    for (const [compact, height] of [[false, () => 416], [true, (line: number) => Math.floor(844 * 0.8 - 70 - line)]] as const) {
      model.unmount(); model.slots = []; model.deps = []; model.stores = {};
      const p = pop({ compact });
      await settle(); p.render();
      press(byTestId(p.tree, "kontor-switch-new-lead")); p.render();
      const given = p.tree.find((node) => node.type === NewLsaForm)?.props.pickerHeight as (line: number) => number;
      for (const line of [17, 34]) expect(given(line)).toBe(height(line));
    }
    expect([popoverBodyHeight(900, false, 34), popoverBodyHeight(400, false, 17), popoverBodyHeight(10, false, 17)]).toEqual([416, 360, 0]);
    expect([popoverBodyHeight(400, true, 17), popoverBodyHeight(400, true, 34), popoverBodyHeight(320, true, 17), popoverBodyHeight(60, true, 34)]).toEqual([233, 216, 169, 0]);
  });

  it("marks the session the composer pill belongs to", () => {
    recordVisit("host-a", "agent-current", Date.now() - 600_000);
    const p = pop({ entries: [prompted("agent-a", Date.now() - 60_000), sessionEntry("agent-current")] });
    expect(text(within(p.tree, "session-row-agent-current"))).toContain("open now");
    expect(within(p.tree, "session-row-agent-current").filter((node) => node.props.testID === "session-row-marker")).toHaveLength(1);
    expect(within(p.tree, "session-row-agent-a").filter((node) => node.props.testID === "session-row-marker")).toHaveLength(0);
  });

  it("asks nothing of an offline host and shows its last known rows", () => {
    model.hosts = [{ serverId: "host-a", label: "Host A", status: "offline" }];
    const p = pop({ live: false });
    expect(model.directoryArgs[0]).toMatchObject({ hostStatus: "offline" });
    expect(model.rpc["sessions.create-options"]).not.toHaveBeenCalled();
    expect(byTestId(p.tree, "kontor-switch-create-status")?.props.children).toContain("host offline");
    expect(byTestId(p.tree, "kontor-switch-freshness")).toBeDefined();
    expect(rowIds(p.tree)).toEqual(["agent-a"]);
  });

});

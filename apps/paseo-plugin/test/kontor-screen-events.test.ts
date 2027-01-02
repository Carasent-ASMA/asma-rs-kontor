import { readFileSync } from "node:fs";
import { URL } from "node:url";
import { isValidElement, type ReactElement, type ReactNode } from "react";
import type { PaseoProject } from "@getpaseo/client";
import { WorkspaceDescriptorPayloadSchema } from "@getpaseo/protocol/messages";
import type { PluginHostSummary, PluginScreenProps } from "@getpaseo/plugin/client";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { emptyDirectoryState, type DirectoryEntry, type DirectoryState } from "../client/session-directory";
import type { CreateOutcome } from "../shared/session-create";
import { readRecent } from "../client/recent-sessions";
import { confirmedEpic } from "../client/page-data";
import { canonicalGraphSchema, jiraHistorySchema, type ReadSourceSummary, type SourceRead } from "../shared/read-sources";
import { Linking } from "react-native";

const model = vi.hoisted(() => ({
  organizationSave: vi.fn(async () => true),
  projects: [] as PaseoProject[],
  workspaces: [] as import("@getpaseo/client").PaseoWorkspace[],
  workspaceRefs: [] as { hostId: string; id: string; projectRootPath: string }[],
  slots: [] as unknown[], cursor: 0, entries: [] as DirectoryEntry[], sources: [] as ReadSourceSummary[], reads: {} as Record<string, SourceRead>, values: {} as object,
  hosts: [] as PluginHostSummary[], toastError: vi.fn(), toastShow: vi.fn(), copyText: vi.fn(async (_text: string) => {}), updates: 0,
  directoryInputs: [] as Array<{ hostId: string; includeArchived: boolean }>, sourceCalls: 0,
  /** This render's effects; `commit()` runs the ones whose dependencies changed, as React does. */
  effects: [] as Array<{ effect: () => void | (() => void); deps?: readonly unknown[] }>,
  directory: null as import("../client/session-directory").DirectoryState | null,
  catalog: null as import("../shared/work-catalog").WorkCatalogRead | null,
  keyboardSave: vi.fn(async () => true),
  hostMonitorSave: vi.fn(async () => true),
  nativeRetry: vi.fn(),
  kontorStatus: null as import("../shared/kontor-status").KontorStatus | null,
  keyboard: { status: "loading" } as { status: "loading" } | { status: "ready"; values: { backShortcut: "off" | "cmd-backquote" } },
  hostMonitor: { status: "loading" } as { status: "loading" },
  shortcut: null as null | { shortcut: string; web: boolean; root: { readonly current: unknown }; canGoBack: () => boolean; back: () => void },
  useState<T>(initial: T | (() => T)): [T, (next: T | ((previous: T) => T)) => void] {
    const index = this.cursor++;
    if (!(index in this.slots)) this.slots[index] = typeof initial === "function" ? (initial as () => T)() : initial;
    return [this.slots[index] as T, (next) => { this.updates++; this.slots[index] = typeof next === "function" ? (next as (previous: T) => T)(this.slots[index] as T) : next; }];
  },
}));
vi.mock("react", async (original) => ({
  ...await original<typeof import("react")>(),
  useSyncExternalStore: (_subscribe: unknown, read: () => unknown) => read(),
  useState: <T,>(initial: T | (() => T)) => model.useState(initial),
  useRef: <T,>(initial: T) => model.useState(() => ({ current: initial }))[0],
  useMemo: (factory: () => unknown) => factory(), useCallback: (callback: unknown) => callback,
  useEffect: (effect: () => void | (() => void), deps?: readonly unknown[]) => { model.effects.push({ effect, deps }); },
}));
vi.mock("react-native", () => ({ Easing: { linear: (t: number) => t },
  Linking: { openURL: vi.fn(async () => {}) },
  SafeAreaView: "SafeAreaView", KeyboardAvoidingView: "KeyboardAvoidingView", ScrollView: "ScrollView", View: "View", Text: "Text", Pressable: "Pressable",
}));
vi.mock("@getpaseo/plugin/client", () => ({ useHosts: () => model.hosts, useRpc: () => async () => null,
  useWorkspaces: ({ hosts, where }: { hosts: string[]; where: (w: typeof model.workspaceRefs[number]) => boolean }) =>
    model.workspaceRefs.filter(w => hosts.includes(w.hostId) && where(w)).map(({ id, hostId }) => ({ id, hostId })) }));
vi.mock("@getpaseo/plugin/client/react-native", () => ({
  Modal: Object.assign(() => null, { Content: () => null }), ScrollView: "ScrollView", FlatList: "FlatList", TextInput: "TextInput", Icon: "Icon", useToast: () => ({ error: model.toastError, show: model.toastShow }),
  copyText: (text: string) => model.copyText(text),
}));
vi.mock("../client/use-session-directory", () => ({ useSessionDirectory: (input: { hostId: string; includeArchived: boolean }) => { model.directoryInputs.push(input); return { state: model.directory ?? { entries: model.entries, status: "ready", live: false, lastUpdatedAt: 1, error: null, staleReason: null, pages: 1, includeArchived: input.includeArchived, labelsComplete: true }, refresh: () => {}, retry: model.nativeRetry }; } }));
vi.mock("../client/use-organization-settings", () => ({ useOrganizationSettings: () => ({ state: { status: "ready", values: model.values, saving: false, saveError: null }, save: model.organizationSave }) }));
vi.mock("../client/use-responsibility", () => ({ useResponsibility: () => null }));
vi.mock("../client/use-kontor-status", () => ({ useKontorStatus: () => model.kontorStatus }));
vi.mock("../client/use-work-catalog", () => ({ useWorkCatalog: () => ({ read: model.catalog, refresh: () => {} }) }));
vi.mock("../client/use-read-sources", () => ({ useReadSources: () => { model.sourceCalls++; return { sources: model.sources, reads: model.reads, teamsSnapshots: {}, error: null, loading: false, available: true, demand: () => {} }; } }));
vi.mock("../client/use-workspace-directory", () => ({ useWorkspaceDirectory: () => ({ entries: model.workspaces, error: null, readAt: null, projects: model.projects, projectError: null, projectsReadAt: null }) }));
vi.mock("../client/use-keyboard-settings", () => ({ useKeyboardSettings: () => ({ state: model.keyboard, save: model.keyboardSave }) }));
vi.mock("../client/use-host-monitor-settings", () => ({ useHostMonitorSettings: () => ({ state: model.hostMonitor, save: model.hostMonitorSave }) }));
vi.mock("../client/keyboard-shortcuts", async (original) => ({
  ...await original<typeof import("../client/keyboard-shortcuts")>(),
  useBackShortcut: (shortcut: string, web: boolean, root: { readonly current: unknown }, canGoBack: () => boolean, back: () => void) => { model.shortcut = { shortcut, web, root, canGoBack, back }; },
}));

import { KontorScreen } from "../client/kontor-screen";
import { DESTINATIONS, hostNavigation, navigate, NO_SCOPE, readPageView, readRouteView, sessionScopeKey, type KontorRoute } from "../client/navigation-state";
import { patchSessionView, readSessionView } from "../client/session-view-store";
import type { SwitchView } from "../client/session-state-shortcuts";
import { filterDirectoryEntries } from "../client/session-view";
import type { BoardSessions } from "../client/board-sessions";
import { DEFAULT_ORGANIZATION_SETTINGS } from "../shared/organization";
import { sessionEntry } from "./session-fixtures";
import { GraphPage } from "../client/graph-page";
import { historicalPlanProgress } from "../client/page-data";
import { AnchoredMenu, MenuItem } from "../client/anchored-menu";
import { DisclosureChevron } from "../client/page-controls";
import { lastHeaderWidths } from "../client/view-fit";
import { SessionsScreen } from "../client/sessions-screen";
import { joinInstallations } from "../client/installations";
import { selectSessionServer, serverName, ServerChoices, sessionServer } from "../client/session-server";
import { NativeFreshnessPill } from "../client/native-freshness";
import { KontordBanner } from "../client/kontord-banner";
import { DEFAULT_PLAN_VIEW, type PlanView } from "../client/plan-reader";
import { ReadOnlyPage } from "../client/read-only-pages";
import { TeamsSourcePage } from "../client/teams-source-page";
import { OrganizationSettingsPage } from "../client/organization-settings-page";
import { KeyboardSettingsCard } from "../client/keyboard-settings-card";
import { LimitSwitchSettingsCard } from "../client/limit-switch";
import { TopicOfferSettingsCard } from "../client/topic-offer-settings";
import { ShowGoalCard } from "../client/goal-chip";
import { ShowKontorCard } from "../client/kontor-chip";
import { ShowTeamsCard } from "../client/show-teams";
import { HideSubagentsCard } from "../client/hide-subagents";
import { HideChatTabsCard } from "../client/hide-chat-tabs";
import { StartSwitchSheet, switchList } from "../client/start-switch-sheet";
import { handOffOpen, takeHandOff, withdrawHandOff } from "../client/session-actions";

const actualGraph = canonicalGraphSchema.parse(JSON.parse(readFileSync(new URL("./fixtures/plan-graph-asma-8371.json", import.meta.url), "utf8")));
const capturedHistory = jiraHistorySchema.parse(JSON.parse(readFileSync(new URL("./fixtures/jira-history.json", import.meta.url), "utf8")));
function elements(value: ReactNode): ReactElement<Record<string, unknown>>[] {
  if (Array.isArray(value)) return value.flatMap(elements);
  if (!isValidElement<Record<string, unknown>>(value)) return [];
  return [value, ...elements(value.props.children as ReactNode)];
}
let sequence = 0;
beforeEach(() => { lastHeaderWidths.current = {}; model.nativeRetry = vi.fn(); model.projects = []; model.workspaces = []; model.workspaceRefs = []; vi.clearAllMocks(); model.slots = []; model.cursor = 0; model.updates = 0; model.values = DEFAULT_ORGANIZATION_SETTINGS; model.entries = [sessionEntry("native", { labels: { epic: "ASMA-1" } })]; model.sources = []; model.reads = {}; model.hosts = []; model.keyboard = { status: "loading" }; model.shortcut = null; model.kontorStatus = null; model.directory = null; model.catalog = null; model.directoryInputs = []; model.sourceCalls = 0; model.effects = []; });
/** Renders the header selector as the screen would, so its own semantics and style are visible. */
function pickerField(picker: ReactElement<Record<string, unknown>>): ReactElement<Record<string, unknown>> {
  return (picker.type as (props: Record<string, unknown>) => ReactElement<Record<string, unknown>>)(picker.props);
}
/** The open More menu's views, which must sit in a shrinkable scroll view so a short screen scrolls them instead of cutting them off. */
function moreViews(menu: ReactElement<Record<string, unknown>> | undefined): string[] {
  const children = [menu?.props.children].flat() as ReactElement<Record<string, unknown>>[];
  expect(children.map((child) => child.type)).toEqual(["ScrollView"]);
  expect(children[0]!.props).toMatchObject({ testID: "kontor-more-choices", keyboardShouldPersistTaps: "handled", style: { flexGrow: 0, flexShrink: 1 } });
  const items = [children[0]!.props.children].flat(Infinity) as ReactElement<Record<string, unknown>>[];
  expect(items.every((item) => item.type === MenuItem)).toBe(true);
  return items.map((item) => String(item.props.label));
}
function mount(compact: boolean, initial?: Partial<KontorRoute>, at: { hostId?: string; params?: Record<string, string> } = {}) {
  const props: PluginScreenProps = { host: { id: at.hostId ?? `shell-${++sequence}`, label: "Host" }, layout: { compact, platform: "ios" }, params: at.params ?? {}, navigation: { openAgent: vi.fn(), openWorkspace: vi.fn(), openBrowser: vi.fn() },
    theme: { colors: { surface0: "#fff", surface1: "#eee", surface2: "#ddd", foreground: "#111", foregroundMuted: "#555", border: "#aaa", accent: "#00f", accentForeground: "#fff", statusSuccess: "#080", statusWarning: "#850", statusDanger: "#b00" } } };
  if (initial) navigate(props.host.id, initial);
  const entry = KontorScreen(props);
  const component = entry.type as (props: PluginScreenProps) => ReactNode;
  let tree: ReactNode, drawn = 0;
  const committed: (readonly unknown[] | undefined)[] = [];
  const render = () => { model.cursor = 0; model.effects = []; drawn = model.updates; tree = component(props); };
  render();
  return {
    props, render,
    /** Like React, draws again only when a state update was scheduled since the last render. */
    flush() { if (model.updates !== drawn) render(); },
    /** Runs this render's effects whose dependencies changed since the last commit, then draws any update. */
    commit() {
      model.effects.forEach(({ effect, deps }, index) => {
        const last = committed[index];
        if (deps && last && deps.length === last.length && deps.every((dep, at) => Object.is(dep, last[at]))) return;
        committed[index] = deps;
        effect();
      });
      this.flush();
    },
    action(label: string) { const action = elements(tree).find((element) => element.props.label === label); if (!action) throw new Error(`Missing action ${label}`); return action; },
    visitTab(tab: string) {
      const label = tab === "Overview" ? "Mission Control" : tab;
      if (elements(tree).some(node => node.props.tab === true && node.props.label === label)) this.click(label);
      else { this.click("More"); this.choose(label); }
    },
    click(label: string) { const action = this.action(label); const press = action.props.onPress; expect(typeof press).toBe("function"); if (typeof press === "function") press(); render(); },
    elements() { return elements(tree); },
    picker() { return elements(tree).find((node) => typeof node.type === "function" && node.type.name === "ContextPicker"); },
    /** Opens the header selector, optionally checking the title it shows first. */
    openPicker(title?: string) { const picker = this.picker(); if (!picker) throw new Error("Missing context picker"); if (title !== undefined) expect(picker.props.label).toBe(title); (picker.props.onPress as () => void)(); render(); },
    menu() { return elements(tree).find((node) => node.type === AnchoredMenu); },
    menuItems() { return elements(tree).filter((node) => node.type === MenuItem); },
    choose(name: string) {
      const item = this.menuItems().find((node) => node.props.label === name || node.props.accessibilityLabel === name || String(node.props.accessibilityLabel).startsWith(`${name}, `));
      if (!item) throw new Error(`Missing menu item ${name}`);
      (item.props.onPress as () => void)(); render();
    },
    closeMenu() { const menu = this.menu(); if (!menu) throw new Error("No open menu"); (menu.props.onClose as () => void)(); render(); },
    /** Plan choices in the open picker, without their Jira key. */
    choices() { return this.menuItems().map((node) => String(node.props.accessibilityLabel)).filter((label) => label.startsWith("Plan: ")).map((label) => label.split(", ")[0]); },
  };
}
it("passes the native Retry action through the HostScreen directory facade", () => {
  const screen = mount(false, { tab: "Sessions" });
  const sessions = screen.elements().find((node) => node.type === SessionsScreen)!;
  const directory = sessions.props.directory as { retry: () => void };
  expect(directory.retry).toBe(model.nativeRetry);
  directory.retry();
  expect(model.nativeRetry).toHaveBeenCalledOnce();
});

describe("Kontor shell native actions", () => {
  it("offers a native desk with no workspaces or sessions and supplies it to Sessions", () => {
    model.projects = [{ projectId: "prj_empty", projectKey: "fixture:empty", projectDisplayName: "Desk", projectCustomName: "DESK • RESEARCH", projectRootPath: "/fixture/empty", projectKind: "non_git", projectCustomIconRevision: null, projectIconRevision: "automatic:none:v1" }];
    const screen = mount(true, { tab: "Overview" });
    screen.openPicker();
    expect(screen.menuItems().map((node) => node.props.label)).toContain("DESK • RESEARCH");
    screen.choose("DESK • RESEARCH");
    expect(hostNavigation(screen.props.host.id).route.projectId).toBe("prj_empty");
    screen.click("Sessions");
    const sessions = screen.elements().find((node) => node.type === SessionsScreen)!;
    expect(sessions.props.projects).toEqual([{ id: "prj_empty", name: "DESK • RESEARCH", root: "/fixture/empty" }, { id: "prj_1", name: "Project" }]);
    expect(sessions.props.workspaces).toEqual([]);
  });

  it("does not state an epic session count when catalog labels are unavailable", () => {
    const asOf = "2026-10-25T06:14:01Z";
    const source = (kind: "plan" | "jira" | "native") => ({ source: kind, state: "complete" as const, generation: 4, attemptedGeneration: 4, asOf, error: null, retryAt: null, coverage: [], conflicts: [], pendingVerification: 0 });
    model.sources = [{ id: "history", title: "Historical Jira", kind: "jira", path: "/configured/history.json", projectId: null, epic: "ASMA-2", workstream: null, revisionKind: "working copy" }];
    model.directory = { ...emptyDirectoryState(), entries: [], status: "error", live: false, lastUpdatedAt: null, inventoryComplete: false, error: "Paseo unavailable" };
    model.catalog = {
      mode: "catalog", checkedAt: asOf, sourceAsOf: asOf, error: null, snapshot: null,
      view: { schemaVersion: 1, sources: [source("plan"), source("jira"), source("native")], entries: [], entriesTruncated: false },
      native: { mode: "catalog", hostId: "host-a", runtimeInstance: "paseo:ws://127.0.0.1:6767/ws", checkedAt: asOf, error: null, snapshotSavedAt: null,
        view: { runtimeInstance: "paseo:ws://127.0.0.1:6767/ws", generation: 4, asOf, source: "database", archiveScope: true, truncated: false,
          projects: [], workspaces: [], sessions: [{ sessionId: "catalog", workspaceId: null, projectId: null, projectName: null, workspaceName: null, title: "Catalog session", provider: "codex", model: null, status: "idle", archivedAt: null, attentionReason: null, cwd: "/catalog", createdAt: null, updatedAt: asOf, lastUserMessageAt: null, parentSessionId: null, checkout: null }] } },
    };
    const screen = mount(false, { tab: "Sessions" });
    screen.openPicker();
    const epic = screen.menuItems().find((node) => node.props.label === "ASMA-2")!;
    expect(String(epic.props.detail)).toContain("session count unknown");
    expect(String(epic.props.detail)).not.toContain("0 sessions");
  });

  it("renders the shared catalog's exact native sessions when direct enumeration fails", () => {
    const asOf = "2026-10-25T06:14:01Z";
    const catalogSource = (source: "plan" | "jira" | "native") => ({ source, state: "complete" as const, generation: 4, attemptedGeneration: 4, asOf, error: null, retryAt: null, coverage: [], conflicts: [], pendingVerification: 0 });
    model.directory = { ...emptyDirectoryState(), status: "error", live: false, lastUpdatedAt: null, error: "direct enumeration failed", staleReason: null, pages: 0, includeArchived: false, inventoryComplete: false };
    model.catalog = {
      mode: "catalog", checkedAt: "2026-10-25T09:00:00Z", sourceAsOf: asOf, view: { schemaVersion: 1, sources: [catalogSource("plan"), catalogSource("jira"), catalogSource("native")], entries: [], entriesTruncated: false }, error: null, snapshot: null,
      native: {
        mode: "catalog", hostId: "host-a", runtimeInstance: "paseo:ws://127.0.0.1:6767/ws", checkedAt: "2026-10-25T09:00:00Z", error: null, snapshotSavedAt: null,
        view: {
          runtimeInstance: "paseo:ws://127.0.0.1:6767/ws", generation: 4, asOf, source: "database", archiveScope: true, truncated: false, projects: [], workspaces: [],
          sessions: [{ sessionId: "sess_catalog", workspaceId: null, projectId: null, projectName: "Catalog project", workspaceName: null, title: "Catalog session", provider: "codex", model: null, status: "idle", archivedAt: null, attentionReason: null, cwd: "/catalog", createdAt: null, updatedAt: null, lastUserMessageAt: null, parentSessionId: null, checkout: null }],
        },
      },
    };
    const screen = mount(true, { tab: "Sessions" });
    const sessions = screen.elements().find((node) => node.type === SessionsScreen)!;
    expect((sessions.props.directory as { state: DirectoryState }).state).toMatchObject({ source: "catalog", inventoryComplete: true, catalogGeneration: 4 });
    expect((sessions.props.directory as { state: DirectoryState }).state.entries.map((entry) => [entry.id, entry.title])).toEqual([["sess_catalog", "Catalog session"]]);
  });

  it.each([true, false])("keeps the title bounded and the native project distinct from the epic in the accessible label (compact=%s)", (compact) => {
    const title = "A long configured source title that must remain available to assistive technology";
    model.sources = [{ id: "long-plan", title, kind: "plan", path: "/configured/long.md", projectId: null, epic: "ASMA-8539", workstream: null, revisionKind: "working copy" }];
    const screen = mount(compact, { tab: "Plan", sourceId: "long-plan", epicKey: "ASMA-8539" });
    const row = screen.elements().find((node) => node.props.testID === "kontor-context-row")!;
    if (compact) expect(row.props.style).toMatchObject({ minHeight: 47 });
    expect(elements(row).some((node) => node.props.accessibilityRole === "header")).toBe(false);
    expect(elements(row).some((node) => node.props.children === screen.props.host.label)).toBe(false);
    expect(screen.picker()!.props).toMatchObject({ label: title, epicKey: "ASMA-8539", expanded: false });
    const field = pickerField(screen.picker()!);
    expect(field.props).toMatchObject({ testID: "kontor-context-picker", accessibilityRole: "button", accessibilityLabel: `Plan: ${title}. ASMA-8539 · All projects`, accessibilityState: { expanded: false } });
    // React Native Web drops accessibilityState; the web trigger states open or closed through ARIA.
    expect(field.props["aria-expanded"]).toBe(false);
    expect(field.props.style).toMatchObject({ minHeight: 40, maxWidth: 420 });
    expect(elements(field).find((node) => node.props.numberOfLines === 1)?.props.ellipsizeMode).toBe("tail");
    const key = elements(field).find((node) => node.props.testID === "kontor-context-epic")!;
    expect(key.props.children).toBe("ASMA-8539 · All projects"); expect(key.props.style).toMatchObject({ fontSize: 12, lineHeight: 16 });
    expect(key.props.accessible).toBe(false); expect(key.props.pointerEvents).toBe("none");
    screen.openPicker(title);
    expect(screen.picker()!.props.expanded).toBe(true);
    expect(pickerField(screen.picker()!).props["aria-expanded"]).toBe(true);
    expect(screen.menu()!.props).toMatchObject({ testID: "kontor-context-menu", dialog: true, label: "Choose plan or project" });
    expect(screen.menuItems().find((node) => node.props.label === title)?.props).toMatchObject({ accessibilityLabel: `Plan: ${title}, ASMA-8539`, detail: "ASMA-8539", selected: true });
    screen.choose("All projects");
    expect(screen.menu()).toBeUndefined();
    expect(screen.picker()!.props).toMatchObject({ label: "All projects", epicKey: null, expanded: false });
    expect(pickerField(screen.picker()!).props["aria-expanded"]).toBe(false);
    expect(pickerField(screen.picker()!).props.accessibilityLabel).toBe("All projects");
    // Dismissing without a choice (Escape, a tap outside, Android back) closes through onClose.
    screen.openPicker("All projects");
    expect(pickerField(screen.picker()!).props["aria-expanded"]).toBe(true);
    screen.closeMenu();
    expect(screen.menu()).toBeUndefined();
    expect(pickerField(screen.picker()!).props["aria-expanded"]).toBe(false);
    expect(elements(pickerField(screen.picker()!)).some((node) => node.props.testID === "kontor-context-epic")).toBe(false);
    if (compact) expect(screen.elements().find((node) => node.props.testID === "kontor-context-row")?.props.style).toMatchObject({ minHeight: 47 });
  });
  it.each([true, false])("does not display an unconfirmed source epic as a Jira key (compact=%s)", (compact) => {
    model.sources = [{ id: "source", title: "Source", kind: "plan", path: "/configured/source.md", projectId: null, epic: "unconfirmed", workstream: null, revisionKind: "working copy" }];
    const screen = mount(compact, { tab: "Plan", sourceId: "source" });
    expect(screen.picker()!.props).toMatchObject({ label: "Source", epicKey: null });
    expect(pickerField(screen.picker()!).props.accessibilityLabel).toBe("Plan: Source. All projects");
    expect(elements(pickerField(screen.picker()!)).find((node) => node.props.testID === "kontor-context-epic")?.props.children).toBe("All projects");
    screen.openPicker("Source");
    expect(screen.menuItems().find((node) => node.props.label === "Source")?.props).toMatchObject({ accessibilityLabel: "Plan: Source, unconfirmed", detail: null });
  });
  it("requests the full native archive scope while Sessions is active and reuses the one host directory", () => {
    const screen = mount(true, { tab: "Overview" });
    expect(model.directoryInputs.length).toBeGreaterThan(0);
    expect(model.directoryInputs.every((input) => input.hostId === screen.props.host.id && input.includeArchived === false)).toBe(true);
    const sources = model.sourceCalls;
    screen.click("Sessions");
    expect(model.directoryInputs.at(-1)).toMatchObject({ hostId: screen.props.host.id, includeArchived: true });
    expect(model.directoryInputs.every((input) => input.hostId === screen.props.host.id)).toBe(true);
    const sessions = screen.elements().find((node) => node.type === SessionsScreen)!;
    expect(sessions.props.retirement).toMatchObject({ projections: expect.any(Map), receipts: { state: "idle" } });
    expect((sessions.props.retirement as { projections: Map<string, unknown> }).projections.size).toBe(1);
    expect(model.sourceCalls).toBe(sources + 1);
    screen.click("Mission Control");
    expect(model.directoryInputs.at(-1)).toMatchObject({ hostId: screen.props.host.id, includeArchived: false });
  });
  it("draws a normal Overview entry as Overview instead of a remembered Sessions route", () => {
    const screen = mount(true, { tab: "Sessions", ...NO_SCOPE }, { params: { tab: "Overview", at: "1" } });
    expect(screen.elements().some((node) => node.type === SessionsScreen)).toBe(false);
    expect(model.directoryInputs.every((input) => input.hostId === screen.props.host.id && input.includeArchived === false)).toBe(true);
    screen.commit();
    expect(hostNavigation(screen.props.host.id).route).toMatchObject({ tab: "Overview", ...NO_SCOPE });
    expect(model.directoryInputs.every((input) => input.includeArchived === false)).toBe(true);
  });
  it("forwards actual SDK host status to the shared native freshness pill", () => {
    const screen = mount(true);
    for (const status of ["idle", "connecting", "online", "offline", "error"] as const) {
      model.hosts = [{ serverId: screen.props.host.id, label: "Host", status }]; screen.render();
      expect(screen.elements().find((node) => node.type === NativeFreshnessPill)?.props.hostStatus).toBe(status);
    }
  });
  it("shows the kontord banner off Sessions and gives the pages its sentence, apart from the native host status", () => {
    const line = (screen: ReturnType<typeof mount>) => screen.elements().find((node) => node.type === KontordBanner)?.props.status;
    // Each screen gets its own hook state.
    const fresh = (compact: boolean, route: Partial<KontorRoute>) => { model.slots = []; return mount(compact, route); };
    const unknown = fresh(false, { tab: "Overview" });
    expect(line(unknown)).toBeNull();
    model.kontorStatus = { observation: "ready", composition: "composed", checkedAt: new Date(0).toISOString() };
    const ready = fresh(false, { tab: "Overview" });
    model.hosts = [{ serverId: ready.props.host.id, label: "Host", status: "online" }]; ready.render();
    expect(line(ready)).toEqual(model.kontorStatus);
    expect(ready.elements().find((node) => node.type === ReadOnlyPage)?.props.kontord).toBe("kontord on this host: answering.");
    expect(ready.elements().find((node) => node.type === NativeFreshnessPill)?.props.hostStatus).toBe("online");
    expect(fresh(true, { tab: "Settings" }).elements().find((node) => node.type === OrganizationSettingsPage)?.props.kontord).toBe("kontord on this host: answering.");
    const sessions = fresh(false, { tab: "Sessions" });
    expect(line(sessions)).toBeUndefined();
    expect(sessions.elements().find((node) => node.type === SessionsScreen)?.props).not.toHaveProperty("kontord");
  });
  it("keeps desktop Back available in place and enables it only when navigation has history", () => {
    const screen = mount(false);
    expect(screen.action("Back").props.disabled).toBe(true);
    const route = { ...hostNavigation(screen.props.host.id).route };
    expect(route.tab).toBe("Overview");
    screen.click("Sessions");
    expect(screen.action("Back").props.disabled).toBe(false);
    screen.click("Back");
    expect(hostNavigation(screen.props.host.id).route).toEqual(route);
    expect(screen.action("Back").props.disabled).toBe(true);
    expect(screen.elements().filter((node) => node.props.accessibilityRole === "tablist")).toHaveLength(1);
  });
  it("keeps host attribution available after removing the duplicate visible host label", () => {
    const screen = mount(false);
    expect(screen.elements().find((node) => node.type === NativeFreshnessPill)?.props.hostLabel).toBe("Host");
  });
  it("opens standalone decision evidence through a guarded callback without a selected plan and reports opener failures", async () => {
    model.sources = [{ id: "decisions", title: "Decisions", kind: "decisions", path: "/configured/decisions.json", projectId: null, epic: null, workstream: null, revisionKind: "working copy" }];
    const screen = mount(true, { tab: "Decisions" });
    const page = screen.elements().find((node) => typeof node.props.onExternalLink === "function")!;
    const open = page.props.onExternalLink as (target: string) => void;
    expect(page.props.sourceId).toBeNull();
    open("https://example.com/decision"); expect(Linking.openURL).toHaveBeenCalledWith("https://example.com/decision");
    for (const url of ["http://example.com", "javascript:alert(1)", "https://user:secret@example.com", "https://example..com", "https://example.com:99999", "https:/malformed"]) open(url);
    expect(Linking.openURL).toHaveBeenCalledTimes(1); expect(model.toastError).toHaveBeenCalledTimes(6);
    vi.mocked(Linking.openURL).mockRejectedValueOnce(new Error("No opener"));
    open("https://example.com/evidence"); await Promise.resolve();
    expect(model.toastError).toHaveBeenLastCalledWith("This device could not open the source link.");
  });
  it.each(["Plan", "Graph"] as const)("copies %s exports to the clipboard and says when this device refuses", async (tab) => {
    const screen = mount(true, { tab });
    const page = screen.elements().find((node) => typeof node.props.onCopy === "function")!;
    const copy = page.props.onCopy as (text: string, what: string) => void;
    copy("exact text", `${tab} export`); await Promise.resolve(); await Promise.resolve();
    expect(model.copyText).toHaveBeenCalledExactlyOnceWith("exact text");
    expect(model.toastShow).toHaveBeenCalledExactlyOnceWith(`${tab} export copied`); expect(model.toastError).not.toHaveBeenCalled();
    model.copyText.mockRejectedValueOnce(new Error("denied"));
    copy("exact text", `${tab} export`); await Promise.resolve(); await Promise.resolve();
    expect(model.toastError).toHaveBeenCalledExactlyOnceWith(`${tab} export not copied: the clipboard is unavailable or denied on this device.`);
    expect(model.toastShow).toHaveBeenCalledTimes(1);
  });
  it("reserves the compact context/freshness row while keeping conversation return accessible", () => {
    const compact = mount(true, { tab: "Plan", originAgentId: "native" });
    const row = compact.elements().find((node) => node.props.testID === "kontor-context-row")!;
    expect(elements(row).some((node) => node.props.label === "Return to conversation")).toBe(false);
    expect(compact.action("Return to conversation").props.disabled).toBe(false);
    expect(compact.elements().some((node) => node.props.testID === "kontor-conversation-return-row")).toBe(true);
    const desktop = mount(false, { tab: "Plan", originAgentId: "native" });
    const wideRow = desktop.elements().find((node) => node.props.testID === "kontor-context-row")!;
    expect(elements(wideRow).some((node) => node.props.label === "Return to conversation")).toBe(true);
  });
  it("resolves epic → Graph/Plan only for an exact unique catalog plan, and preserves Back", () => {
    model.sources = [{ id: "explicit", title: "Chosen source", kind: "plan", path: "/plans/explicit.md", projectId: null, epic: "ASMA-1", workstream: null, revisionKind: "working copy" }];
    const screen = mount(true, { tab: "Sessions" });
    expect(screen.picker()!.props.label).toBe("All projects");
    const sessions = screen.elements().find((node) => node.type === SessionsScreen)!;
    expect(sessions.props.planSources).toEqual({ "ASMA-1": ["explicit"] });
    (sessions.props.onEpicTab as (tab: string, epicKey: string, sourceId: string | null) => void)("Graph", "ASMA-1", null); screen.render();
    expect(hostNavigation(screen.props.host.id).route).toMatchObject({ tab: "Graph", epicKey: "ASMA-1", sourceId: "explicit", originAgentId: null });
    expect(screen.picker()!.props).toMatchObject({ label: "Chosen source", epicKey: "ASMA-1" });
    screen.visitTab("Plan"); expect(hostNavigation(screen.props.host.id).route).toMatchObject({ tab: "Plan", epicKey: "ASMA-1", sourceId: "explicit" });
    screen.click("Back"); expect(hostNavigation(screen.props.host.id).route).toMatchObject({ tab: "Graph", epicKey: "ASMA-1", sourceId: "explicit" });
    screen.click("Back"); expect(hostNavigation(screen.props.host.id).route).toMatchObject({ tab: "Sessions", epicKey: null, sourceId: null });
    // Back also restores the earlier work context, so Plan opens unscoped again.
    screen.visitTab("Plan"); expect(hostNavigation(screen.props.host.id).route).toMatchObject({ tab: "Plan", epicKey: null, sourceId: null });
  });
  it("keeps multiple linked sources as accessible choices and reserves the context row before desktop tabs", () => {
    model.sources = ["one", "two"].map((id) => ({ id, title: id, kind: "plan", path: `/plans/${id}.md`, projectId: null, epic: "ASMA-1", workstream: null, revisionKind: "working copy" }));
    const screen = mount(false, { tab: "Graph", epicKey: "ASMA-1" });
    expect(hostNavigation(screen.props.host.id).route.sourceId).toBeNull();
    expect(screen.picker()!.props).toMatchObject({ label: "Choose plan · 2 linked", epicKey: "ASMA-1" });
    const graph = screen.elements().find((node) => node.type === GraphPage)!;
    (graph.props.onChooseSource as () => void)(); screen.render();
    expect(screen.menu()?.props.testID).toBe("kontor-context-menu");
    expect(screen.choices()).toEqual(["Plan: one", "Plan: two"]);
    expect(screen.elements().findIndex((node) => node.props.testID === "kontor-context-row")).toBeLessThan(screen.elements().findIndex((node) => node.props.accessibilityRole === "tablist"));
    screen.choose("Plan: two"); expect(hostNavigation(screen.props.host.id).route.sourceId).toBe("two");
  });
  it("routes Plan document links through configured sources and exact native IDs", () => {
    model.sources = ["a", "b"].map((id) => ({ id, title: id, kind: "plan", path: `/plans/${id}.md`, projectId: null, epic: "ASMA-1", workstream: null, revisionKind: "working copy" }));
    const screen = mount(true, { tab: "Plan", sourceId: "a" });
    const page = () => screen.elements().find((node) => typeof node.props.onDocumentLink === "function")!;
    (page().props.onDocumentLink as (target: string) => void)("paseo://agents/native");
    expect(screen.props.navigation?.openAgent).toHaveBeenCalledWith({ agentId: "native", serverId: screen.props.host.id });
    (page().props.onDocumentLink as (target: string) => void)("paseo://agents/missing"); expect(screen.props.navigation?.openAgent).toHaveBeenCalledTimes(1);
    (page().props.onDocumentLink as (target: string) => void)("https://carasent.atlassian.net/browse/ASMA-8541");
    expect(Linking.openURL).toHaveBeenCalledWith("https://carasent.atlassian.net/browse/ASMA-8541");
    (page().props.onDocumentLink as (target: string) => void)("./b.md"); screen.render();
    expect(hostNavigation(screen.props.host.id).route.sourceId).toBe("b"); screen.click("Back");
    expect(hostNavigation(screen.props.host.id).route.sourceId).toBe("a");
  });
  it("wires Board scroll state into history before opening Plan and restores it on Back", () => {
    const screen = mount(true, { tab: "Board", sourceId: "plan-a", sourceRevision: "sha-a" });
    const board = () => screen.elements().find((element) => element.type === GraphPage)!;
    (board().props.onScroll as (offset: number) => void)(800);
    (board().props.onPlan as (sourceId: string) => void)("plan-a"); screen.render();
    expect(hostNavigation(screen.props.host.id).route.tab).toBe("Plan"); screen.click("Back");
    expect(board().props.initialOffset).toBe(800);
  });
  it("opens Sessions unscoped with a Board task's exact label join and the workspace through host navigation", () => {
    const screen = mount(true, { tab: "Board", sourceId: "plan-a", sourceRevision: "sha-a" });
    const sessions = screen.elements().find((element) => element.type === GraphPage)!.props.sessions as BoardSessions;
    sessions.onOpenWorkspace!("wks_a");
    expect(screen.props.navigation?.openWorkspace).toHaveBeenCalledWith({ workspaceId: "wks_a", serverId: screen.props.host.id });
    const task = { jira: "ASMA-7", kontorId: null, label: "ASMA-7" };
    sessions.onShowInSessions(task); screen.render();
    const route = hostNavigation(screen.props.host.id).route;
    expect(route).toMatchObject({ tab: "Sessions", projectId: null, epicKey: null });
    expect(readSessionView(sessionScopeKey(screen.props.host.id, route))).toMatchObject({ task, query: "", status: "all", scrollOffset: 0 });
    screen.click("Back");
    expect(hostNavigation(screen.props.host.id).route.tab).toBe("Board");
  });
  it("keeps the native conversation and its association boundary while choosing a linked plan", () => {
    model.values = { ...DEFAULT_ORGANIZATION_SETTINGS, planAssociations: { native: ["linked-a", "linked-b"] } };
    model.sources = ["linked-a", "linked-b", "unrelated"].map((id, index) => ({ id, title: id, kind: "plan", workstream: null, epic: `ASMA-${index + 1}`, projectId: `project-${index + 1}`, path: `/configured/${id}.md`, revisionKind: "working copy" }));
    const screen = mount(true, { tab: "Plan", originAgentId: "native" });
    const page = () => screen.elements().find((element) => typeof element.props.onSource === "function")!;
    expect((page().props.sources as ReadSourceSummary[]).map((source) => source.id)).toEqual(["linked-a", "linked-b"]);
    (page().props.onSource as (id: string) => void)("linked-b"); screen.render();
    expect(hostNavigation(screen.props.host.id).route).toMatchObject({ sourceId: "linked-b", originAgentId: "native" });
    expect(screen.action("Return to conversation").props.disabled).toBe(false);
    expect((page().props.sources as ReadSourceSummary[]).map((source) => source.id)).toEqual(["linked-b"]);
    screen.openPicker("linked-b");
    expect(screen.choices()).toEqual(["Plan: linked-a", "Plan: linked-b"]);
    expect(screen.menuItems().map((node) => node.props.label)).toEqual(["All projects", "linked-a", "linked-b"]);
    screen.closeMenu(); screen.click("More"); screen.choose("Graph");
    const linkedGraph = screen.elements().find((node) => node.type === GraphPage)!;
    (linkedGraph.props.onPlan as (sourceId: string) => void)("linked-b"); screen.render();
    expect(hostNavigation(screen.props.host.id).route.originAgentId).toBe("native");
    screen.click("Return to conversation");
    expect(screen.props.navigation?.openAgent).toHaveBeenCalled();
  });
  it.each(["Graph", "Board"] as const)("keeps the originating conversation and linked choices after selecting another plan from %s", (tab) => {
    model.values = { ...DEFAULT_ORGANIZATION_SETTINGS, planAssociations: { native: ["linked-a", "linked-b"] } };
    model.sources = ["linked-a", "linked-b", "unrelated"].map((id, index) => ({ id, title: id, kind: "plan", path: `/configured/${id}.md`, projectId: index === 0 ? "project-a" : "project-b", epic: index === 0 ? "ASMA-1" : "ASMA-2", workstream: null, revisionKind: "working copy" }));
    const screen = mount(true, { tab: "Plan", originAgentId: "native" });
    const page = screen.elements().find((node) => typeof node.props.onSource === "function")!;
    (page.props.onSource as (id: string) => void)("linked-a"); screen.render();
    screen.visitTab(tab);
    screen.openPicker("linked-a"); screen.choose("Plan: linked-b");
    expect(hostNavigation(screen.props.host.id).route).toMatchObject({ tab, sourceId: "linked-b", originAgentId: "native" });
    expect(screen.action("Return to conversation").props.disabled).toBe(false);
    screen.click("Return to conversation");
    expect(screen.props.navigation?.openAgent).toHaveBeenCalledWith({ agentId: "native", serverId: screen.props.host.id });
    screen.openPicker("linked-b");
    const choices = () => screen.choices();
    expect(choices()).toEqual(["Plan: linked-a", "Plan: linked-b"]);
    screen.closeMenu(); screen.visitTab("Plan");
    expect(hostNavigation(screen.props.host.id).route).toMatchObject({ tab: "Plan", sourceId: "linked-b", originAgentId: "native" });
    const selectedPlan = screen.elements().find((node) => typeof node.props.onSource === "function")!;
    expect((selectedPlan.props.sources as ReadSourceSummary[]).map((source) => source.id)).toEqual(["linked-b"]);
    screen.click("Back");
    expect(hostNavigation(screen.props.host.id).route).toMatchObject({ tab, sourceId: "linked-b", originAgentId: "native" });
    screen.openPicker("linked-b"); expect(choices()).toEqual(["Plan: linked-a", "Plan: linked-b"]);
    screen.choose("All projects");
    expect(hostNavigation(screen.props.host.id).route).toMatchObject({ originAgentId: null, sourceId: null, projectId: null, epicKey: null });
    screen.openPicker("All projects"); expect(choices()).toContain("Plan: unrelated"); screen.closeMenu();
    screen.click("Back");
    expect(hostNavigation(screen.props.host.id).route).toMatchObject({ tab, sourceId: "linked-b", originAgentId: "native" });
    screen.openPicker("linked-b"); expect(choices()).toEqual(["Plan: linked-a", "Plan: linked-b"]);
  });
  it.each([
    { tab: "Graph", projectId: null }, { tab: "Graph", projectId: "linked-project" },
    { tab: "Board", projectId: null }, { tab: "Board", projectId: "linked-project" },
  ] as const)("retains exact-key historical evidence on linked $tab with history project $projectId", ({ tab, projectId }) => {
    const plan: SourceRead = { source: { id: "linked-plan", title: "Linked plan", kind: "plan", path: actualGraph.source, projectId: "linked-project", epic: actualGraph.epic.jira, workstream: null, revisionKind: "working copy" }, status: "ready", revision: actualGraph.source_sha256, readAt: "2026-10-19T10:00:00Z", modifiedAt: null, content: "# Configured plan", graph: actualGraph, records: null, diagnostics: [] };
    const jira: SourceRead = { ...plan, source: { ...plan.source, id: "jira-history", title: "Historical Jira", kind: "jira", epic: null, projectId, path: "/configured/history.json" }, revision: capturedHistory.provenance.sha256, content: null, graph: null, jiraHistory: capturedHistory };
    const unrelated: SourceRead = { ...plan, source: { ...plan.source, id: "unrelated-plan" } };
    const otherProject: SourceRead = { ...jira, source: { ...jira.source, id: "other-project-history", projectId: "other-project" } };
    model.values = { ...DEFAULT_ORGANIZATION_SETTINGS, planAssociations: { native: [plan.source.id] } };
    model.sources = [plan.source, jira.source, unrelated.source, otherProject.source];
    model.reads = Object.fromEntries([plan, jira, unrelated, otherProject].map((read) => [read.source.id, read]));
    const screen = mount(true, { tab: "Plan", originAgentId: "native", sourceId: plan.source.id, sourceRevision: plan.revision, projectId: plan.source.projectId, epicKey: plan.source.epic });
    screen.visitTab(tab);
    const component = screen.elements().find((node) => node.type === GraphPage)!;
    const forwarded = component.props.reads as Record<string, SourceRead>;
    expect((component.props.sources as ReadSourceSummary[]).map((source) => source.id)).toEqual(["linked-plan", "jira-history"]);
    expect(Object.keys(forwarded)).toEqual(["linked-plan", "jira-history"]);
    expect(forwarded["jira-history"]).toBe(jira);
    expect(forwarded["jira-history"]?.jiraHistory?.provenance).toEqual(capturedHistory.provenance);
    const progress = historicalPlanProgress(actualGraph, Object.values(forwarded));
    expect(progress).toEqual(historicalPlanProgress(actualGraph, [jira]));
    expect(progress.known).toBe(19); expect(progress.unknown).toBe(0);
    expect(progress.states[0]?.evidence?.observations).toMatchObject([{ issue: { key: actualGraph.nodes[0]!.jira, status: "Closed", cat: "done" }, sourceId: "jira-history", sourceTitle: "Historical Jira", observedAt: "2026-10-18T17:00+00:00" }]);
    expect(hostNavigation(screen.props.host.id).route.originAgentId).toBe("native");
    screen.visitTab("Plan");
    const planPage = screen.elements().find((node) => typeof node.props.onSource === "function")!;
    expect(planPage.props.reads).toEqual(forwarded);
    screen.click("Back");
    expect(hostNavigation(screen.props.host.id).route).toMatchObject({ tab, sourceId: "linked-plan", originAgentId: "native" });
    const returned = screen.elements().find((node) => node.type === GraphPage)!;
    expect(returned.props.reads).toEqual(forwarded);
  });
  it.each(["unrelated", "linked-next"] as const)("leaves conversation filtering when Overview selects %s, and Back restores the linked Plan", (targetId) => {
    const linked: SourceRead = { source: { id: "linked-plan", title: "linked-plan", kind: "plan", path: actualGraph.source, projectId: null, epic: actualGraph.epic.jira, workstream: null, revisionKind: "working copy" }, status: "ready", revision: actualGraph.source_sha256, readAt: "2026-10-19T10:00:00Z", modifiedAt: null, content: "# Linked plan", graph: actualGraph, records: null, diagnostics: [] };
    const otherPlans: SourceRead[] = ["linked-next", "unrelated"].map((id) => ({ ...linked, source: { ...linked.source, id, title: id, path: `/configured/${id}.md` }, revision: "b".repeat(64), graph: null, content: `# Configured ${id}` }));
    const jira: SourceRead = { ...linked, source: { ...linked.source, id: "jira-history", title: "Historical Jira", kind: "jira", path: "/configured/history.json", epic: null }, revision: capturedHistory.provenance.sha256, graph: null, content: null, jiraHistory: capturedHistory };
    const configured = [linked, ...otherPlans, jira];
    model.sources = configured.map((read) => read.source); model.reads = Object.fromEntries(configured.map((read) => [read.source.id, read]));
    model.values = { ...DEFAULT_ORGANIZATION_SETTINGS, planAssociations: { native: ["linked-plan", "linked-next"] } };
    const screen = mount(true, { tab: "Plan", sourceId: linked.source.id, sourceRevision: linked.revision, epicKey: linked.source.epic, originAgentId: "native" });
    const page = () => screen.elements().find((node) => typeof node.props.onPlanView === "function")!;
    const linkedRoute = { ...hostNavigation(screen.props.host.id).route };
    (page().props.onPlanView as (view: PlanView) => void)({ mode: "source", target: null, revealed: false });
    (page().props.onScroll as (offset: number) => void)(120);
    screen.click("Mission Control");
    expect(hostNavigation(screen.props.host.id).route).toEqual({ ...linkedRoute, tab: "Overview" });
    (page().props.onScroll as (offset: number) => void)(800);
    screen.openPicker("linked-plan"); expect(screen.choices()).toEqual(["Plan: linked-plan", "Plan: linked-next", "Plan: unrelated"]);
    screen.choose(`Plan: ${targetId}`);
    expect(hostNavigation(screen.props.host.id).route).toMatchObject({ tab: "Overview", sourceId: targetId, originAgentId: null });
    screen.visitTab("Plan");
    expect(hostNavigation(screen.props.host.id).route).toMatchObject({ tab: "Plan", sourceId: targetId, originAgentId: null });
    expect((page().props.sources as ReadSourceSummary[]).map((source) => source.id)).toEqual(configured.map((read) => read.source.id));
    expect(page().props.reads).toEqual(model.reads);
    expect(page().props.planView).toEqual(DEFAULT_PLAN_VIEW); expect(page().props.initialOffset).toBe(0);
    expect(historicalPlanProgress(actualGraph, Object.values(page().props.reads as Record<string, SourceRead>))).toMatchObject({ known: 19, unknown: 0 });
    expect((page().props.reads as Record<string, SourceRead>)["jira-history"]).toBe(jira);
    expect(page().props.sourceId).toBe(targetId);
    expect((page().props.reads as Record<string, SourceRead>)[targetId]?.content).toBe(`# Configured ${targetId}`);
    expect(screen.elements().some((node) => node.props.label === "Return to conversation")).toBe(false);
    screen.click("Back");
    expect(hostNavigation(screen.props.host.id).route).toMatchObject({ tab: "Overview", sourceId: targetId, originAgentId: null });
    screen.click("Back");
    expect(hostNavigation(screen.props.host.id).route).toEqual({ ...linkedRoute, tab: "Overview" });
    expect(page().props.initialOffset).toBe(800);
    screen.click("Back");
    expect(hostNavigation(screen.props.host.id).route).toEqual(linkedRoute);
    expect(page().props.planView).toMatchObject({ mode: "source" }); expect(page().props.initialOffset).toBe(120);
    expect(screen.action("Return to conversation").props.disabled).toBe(false);
    expect(readRouteView(`other-${screen.props.host.id}`, linkedRoute)).toEqual({ query: "", offset: 0 });
  });
  it("clears shared selection only through All projects; Back restores the previous context", () => {
    model.sources = ["linked-plan", "linked-next"].map((id) => ({ id, title: id, kind: "plan", path: `/configured/${id}.md`, projectId: null, epic: "ASMA-1", workstream: null, revisionKind: "working copy" }));
    model.values = { ...DEFAULT_ORGANIZATION_SETTINGS, planAssociations: { native: ["linked-plan", "linked-next"] } };
    const screen = mount(true, { tab: "Plan", sourceId: "linked-plan", epicKey: "ASMA-1", originAgentId: "native" });
    const linkedRoute = { ...hostNavigation(screen.props.host.id).route };
    screen.click("Mission Control"); screen.openPicker("linked-plan"); screen.choose("All projects");
    expect(hostNavigation(screen.props.host.id).route).toMatchObject({ tab: "Overview", sourceId: null, epicKey: null, originAgentId: null });
    screen.visitTab("Plan"); screen.click("Sessions");
    expect(hostNavigation(screen.props.host.id).route).toMatchObject({ tab: "Sessions", sourceId: null, epicKey: null, projectId: null, originAgentId: null });
    expect(screen.picker()!.props.label).toBe("All projects");
    screen.click("Back"); screen.click("Back"); screen.click("Back");
    expect(hostNavigation(screen.props.host.id).route).toEqual({ ...linkedRoute, tab: "Overview" });
    expect(screen.action("Return to conversation").props.disabled).toBe(false);
  });
  it.each([true, false])("keeps native project and exact plan through every main view (compact=%s)", (compact) => {
    model.entries = [sessionEntry("one", { projectKey: "native-project", projectName: "Long native project name", labels: { epic: "ASMA-8539" } })];
    model.sources = [{ id: "plan", title: "Chosen plan", kind: "plan", path: "/configured/plan.md", projectId: "native-project", epic: "ASMA-8539", workstream: null, revisionKind: "working copy" }];
    const screen = mount(compact, { tab: "Sessions" });
    screen.openPicker("All projects"); screen.choose("Plan: Chosen plan");
    const chosen = { ...hostNavigation(screen.props.host.id).route };
    expect(pickerField(screen.picker()!).props.accessibilityLabel).toBe("Plan: Chosen plan. Epic sessions · ASMA-8539 · Project: Long native project name");
    for (const tab of ["Overview", "Plan", "Board", "Graph", "Delivery", "Sessions"] as const) {
      screen.visitTab(tab);
      expect(hostNavigation(screen.props.host.id).route).toEqual({ ...chosen, tab });
      expect(screen.picker()!.props).toMatchObject({ label: "Chosen plan", epicKey: "ASMA-8539", projectLabel: "Project: Long native project name" });
    }
    screen.click("Back"); expect(hostNavigation(screen.props.host.id).route).toEqual({ ...chosen, tab: "Delivery" });
    screen.openPicker(); screen.choose("All projects"); screen.openPicker(); screen.choose("Long native project name");
    expect(hostNavigation(screen.props.host.id).route).toMatchObject({ projectId: "native-project", sourceId: null, epicKey: null });
    expect(pickerField(screen.picker()!).props.accessibilityLabel).toBe("Project: Long native project name");
    screen.click("Sessions"); expect(screen.elements().find((node) => node.type === SessionsScreen)?.props.projectId).toBe("native-project");
  });
  it("hands the Back shortcut the saved choice once read, on web only, and the same Back as the button", () => {
    const screen = mount(false);
    // Unread, the shortcut stays off; outside the web, there are no page keys to listen to.
    expect(model.shortcut).toMatchObject({ shortcut: "off", web: false });
    model.keyboard = { status: "ready", values: { backShortcut: "cmd-backquote" } };
    screen.props.layout = { compact: false, platform: "web" }; screen.render();
    expect(model.shortcut).toMatchObject({ shortcut: "cmd-backquote", web: true });
    expect(model.shortcut!.canGoBack()).toBe(false);
    screen.visitTab("Board");
    expect(hostNavigation(screen.props.host.id).route.tab).toBe("Board");
    expect(model.shortcut!.canGoBack()).toBe(true);
    model.shortcut!.back(); screen.flush();
    expect(hostNavigation(screen.props.host.id).route.tab).toBe("Overview");
    expect(model.shortcut!.canGoBack()).toBe(false);
    // It closes an open menu like the Back button does.
    screen.visitTab("Board"); screen.click("More");
    expect(screen.menu()).toBeDefined();
    model.shortcut!.back(); screen.flush();
    expect(screen.menu()).toBeUndefined();
    expect(hostNavigation(screen.props.host.id).route.tab).toBe("Overview");
    model.keyboard = { status: "ready", values: { backShortcut: "off" } }; screen.render();
    expect(model.shortcut).toMatchObject({ shortcut: "off", web: true });
  });
  it.each(["web", "ios"] as const)("gives Settings the Keyboard card with the keyboard document, the platform, the screen root and the clipboard (%s)", async (platform) => {
    model.keyboard = { status: "ready", values: { backShortcut: "cmd-backquote" } };
    const screen = mount(false, { tab: "Settings" });
    screen.props.layout = { compact: false, platform }; screen.render();
    const settings = screen.elements().find((node) => node.type === OrganizationSettingsPage)!;
    const card = settings.props.keyboard as ReactElement<Record<string, unknown>>;
    expect(card.type).toBe(KeyboardSettingsCard);
    expect(card.props.state).toBe(model.keyboard);
    expect(card.props.save).toBe(model.keyboardSave);
    expect(card.props.web).toBe(platform === "web");
    // The test watches the same screen root as the Back shortcut, and copies through the shell's clipboard action.
    expect(card.props.root).toBe(model.shortcut!.root);
    (card.props.copy as (text: string, what: string) => void)("Kontor received Cmd+`.", "Test result"); await Promise.resolve(); await Promise.resolve();
    expect(model.copyText).toHaveBeenCalledExactlyOnceWith("Kontor received Cmd+`.");
    expect(model.toastShow).toHaveBeenCalledExactlyOnceWith("Test result copied");
  });
  it("gives Settings the Hide chat tabs card, kept per device", () => {
    const screen = mount(false, { tab: "Settings" });
    const settings = screen.elements().find((node) => node.type === OrganizationSettingsPage)!;
    expect((settings.props.showGoal as ReactElement).type).toBe(ShowGoalCard);
    expect((settings.props.showKontor as ReactElement).type).toBe(ShowKontorCard);
    expect((settings.props.showTeams as ReactElement).type).toBe(ShowTeamsCard);
    expect((settings.props.hideSubagents as ReactElement).type).toBe(HideSubagentsCard);
    expect((settings.props.hideChatTabs as ReactElement<Record<string, unknown>>).type).toBe(HideChatTabsCard);
  });
  it("gives Settings the Separate-work time card beside the vendor limit card", () => {
    const screen = mount(false, { tab: "Settings" });
    const settings = screen.elements().find((node) => node.type === OrganizationSettingsPage)!;
    expect((settings.props.limitSwitch as ReactElement<Record<string, unknown>>).type).toBe(LimitSwitchSettingsCard);
    expect((settings.props.topicOffer as ReactElement<Record<string, unknown>>).type).toBe(TopicOfferSettingsCard);
  });
  it("restores the Plan reader view through Back and keeps it per plan", () => {
    model.sources = ["plan-a", "plan-b"].map((id) => ({ id, title: id, kind: "plan", path: `/configured/${id}.md`, workstream: null, epic: null, projectId: null, revisionKind: "working copy" }));
    const screen = mount(true, { tab: "Plan", sourceId: "plan-a", sourceRevision: "sha-a" });
    const page = () => screen.elements().find((element) => typeof element.props.onPlanView === "function")!;
    (page().props.onPlanView as (view: PlanView) => void)({ mode: "source", target: null, revealed: false });
    (page().props.onScroll as (offset: number) => void)(120);
    screen.click("Mission Control"); screen.click("Back");
    expect(page().props.planView).toEqual({ mode: "source", target: null, revealed: false });
    expect(page().props.initialOffset).toBe(120);
    (page().props.onSource as (id: string) => void)("plan-b"); screen.render();
    expect(page().props.planView).toEqual(DEFAULT_PLAN_VIEW);
    expect(page().props.initialOffset).toBe(0);
    screen.click("Back"); expect(page().props.planView).toMatchObject({ mode: "source" });
  });
  it("opens a graph task at its exact declaration instead of a search query, and offers the graph from Plan", () => {
    const read: SourceRead = { source: { id: "plan-a", title: "plan-a", kind: "plan", path: "/configured/plan-a.md", projectId: null, epic: null, workstream: null, revisionKind: "working copy" }, status: "ready", revision: "sha-a", readAt: "2026-10-19T10:00:00Z", modifiedAt: null, content: "# Plan", graph: null, records: null, diagnostics: [] };
    model.sources = [read.source]; model.reads = { "plan-a": read };
    const screen = mount(true, { tab: "Graph", sourceId: "plan-a", sourceRevision: "sha-a" });
    const graph = () => screen.elements().find((element) => element.type === GraphPage)!;
    (graph().props.onPlan as (sourceId: string, taskId?: string) => void)("plan-a", "T3"); screen.render();
    const route = hostNavigation(screen.props.host.id).route;
    expect(route).toMatchObject({ tab: "Plan", sourceId: "plan-a", sourceRevision: "sha-a" });
    expect(readRouteView(screen.props.host.id, route).query).toBe("");
    const page = () => screen.elements().find((element) => typeof element.props.onPlanView === "function")!;
    expect(page().props.planView).toEqual({ mode: "formatted", target: { taskId: "T3", revision: "sha-a" }, revealed: false });
    expect(page().props.query).toBe("");
    (page().props.onGraph as () => void)(); screen.render();
    expect(hostNavigation(screen.props.host.id).route).toMatchObject({ tab: "Graph", sourceId: "plan-a" });
    (graph().props.onPlan as (sourceId: string, taskId?: string) => void)("plan-a"); screen.render();
    expect(page().props.planView).toMatchObject({ target: { taskId: "T3" } });
  });
  it("restricts Settings plan navigation to this project and restores its lookup on Back", () => {
    model.sources = ["a", "b"].map(id => ({ id, title: id, kind: "plan", path: id + ".md", projectId: id,
      epic: "ASMA-1", workstream: null, revisionKind: "working copy" }));
    model.reads = Object.fromEntries(model.sources.map(source => [source.id, { source, status: "ready", readAt: "", revision: "a".repeat(64),
      modifiedAt: null, content: null, graph: null, records: null, diagnostics: [] }]));
    const screen = mount(true, { tab: "Settings", projectId: "a" });
    const lookup = () => (screen.elements().find(e => e.type === OrganizationSettingsPage)!.props as Parameters<typeof OrganizationSettingsPage>[0]).lookup!;
    expect(lookup().planIds).toEqual(["a"]);
    lookup().openPlan!("b"); screen.render();
    expect(hostNavigation(screen.props.host.id).route.tab).toBe("Settings");
    lookup().onLookup!({ ...lookup().initialLookup!, query: "ASMA-1", selected: "a" });
    lookup().openPlan!("a"); screen.render();
    expect(hostNavigation(screen.props.host.id).route).toMatchObject({ tab: "Plan", projectId: "a", sourceId: "a", sourceRevision: "a".repeat(64) });
    screen.click("Back");
    expect(lookup().initialLookup).toMatchObject({ query: "ASMA-1", selected: "a" });
  });
  it("opens configured teams from Settings with the configuration section expanded, and Back returns", () => {
    const screen = mount(true); screen.click("More"); screen.choose("Settings");
    const settings = screen.elements().find((element) => typeof element.props.onOpenTeams === "function")!;
    (settings.props.onOpenTeams as () => void)(); screen.render();
    const route = hostNavigation(screen.props.host.id).route;
    expect(route.tab).toBe("AI teams & sessions");
    const page = screen.elements().find((element) => typeof element.props.onTeamsView === "function")!;
    expect(page.props.teamsView).toMatchObject({ configured: true });
    screen.click("Back"); expect(hostNavigation(screen.props.host.id).route.tab).toBe("Settings");
  });
  it.each([true, false])("redraws the mounted Teams page as soon as its view changes, without leaving it (compact=%s)", (compact) => {
    model.sources = [{ id: "authoring", title: "Authoring fleet", kind: "teams", path: "/configured/authoring.yml", projectId: null, epic: null, workstream: null, revisionKind: "working copy" }];
    const screen = mount(compact); screen.click("More"); screen.choose("Settings");
    const settings = screen.elements().find((element) => typeof element.props.onOpenTeams === "function")!;
    (settings.props.onOpenTeams as () => void)(); screen.render();
    const draw = (element: ReactElement<Record<string, unknown>>) => (element.type as (props: Record<string, unknown>) => ReactNode)(element.props);
    // Disclosures as the mounted page draws them now, through ReadOnlyPage and TeamsSourcePage.
    const disclosure = (label: string) => {
      const teams = elements(draw(screen.elements().find((element) => element.type === ReadOnlyPage)!)).find((element) => element.type === TeamsSourcePage)!;
      return elements(draw(teams)).find((element) => String(element.props.label).startsWith(label))!;
    };
    const toggle = (label: string, open: boolean) => { (disclosure(label).props.onToggle as (open: boolean) => void)(open); screen.flush(); };
    expect(disclosure("Configured teams & templates").props.open).toBe(true);
    toggle("Configured teams & templates", false);
    expect(disclosure("Configured teams & templates").props.open).toBe(false);
    toggle("Configured teams & templates", true);
    expect(disclosure("Configured teams & templates").props.open).toBe(true);
    // A per-source drill-down takes the same path as the role and template cards.
    expect(disclosure("Source details").props.open).toBe(false);
    toggle("Source details", true);
    expect(disclosure("Source details").props.open).toBe(true);
  });
  it("selects an exact plan in the compact Overview context picker and isolates hosts", () => {
    model.entries = [sessionEntry("one", { projectKey: "p-one", labels: { epic: "ASMA-1" } }), sessionEntry("two", { projectKey: "p-two", labels: { epic: "ASMA-2" } })];
    model.sources = [{ id: "source-one", title: "First plan", kind: "plan", path: "/configured/one.md", projectId: "p-one", epic: "ASMA-1", workstream: null, revisionKind: "working copy" }, { id: "source-two", title: "Second plan", kind: "plan", path: "/configured/two.md", projectId: "p-two", epic: "ASMA-2", workstream: null, revisionKind: "working copy" }];
    model.sources.push({ id: "decisions-one", title: "Recorded decisions", kind: "decisions", path: "/configured/decisions.json", projectId: "p-one", epic: "ASMA-1", workstream: null, revisionKind: "working copy" });
    const screen = mount(true); screen.click("Mission Control"); screen.openPicker("All projects"); screen.choose("Plan: First plan");
    const page = () => screen.elements().find((element) => typeof element.props.onPlanView === "function")!;
    expect(hostNavigation(screen.props.host.id).route).toMatchObject({ tab: "Overview", sourceId: "source-one", projectId: "p-one", epicKey: "ASMA-1" });
    expect((page().props.entries as DirectoryEntry[]).map((entry) => entry.id)).toEqual(["one"]);
    expect((page().props.sources as ReadSourceSummary[]).map((source) => source.id)).toEqual(["source-one", "decisions-one"]);
    expect(screen.picker()!.props).toMatchObject({ label: "First plan", epicKey: "ASMA-1" });
    expect(hostNavigation("independent-overview-host").route.sourceId).toBeNull();
    screen.openPicker("First plan"); screen.choose("All projects");
    expect((page().props.entries as DirectoryEntry[]).map((entry) => entry.id)).toEqual(["one", "two"]);
  });
  it("opens the existing role report for the chosen epic and restores Portfolio on Back", () => {
    const screen = mount(true, { tab: "Portfolio", epicKey: "ASMA-42" });
    const page = screen.elements().find(node => node.type === ReadOnlyPage)!;
    (page.props.onTab as (tab: string) => void)("Tokenomics");
    screen.flush();
    const host = screen.props.host.id;
    const current = hostNavigation(host).route;
    expect(current.tab).toBe("Tokenomics");
    expect(readPageView(host, current, null)).toMatchObject({ page: "ledger", usage: {
      period: "30", by: "role", measure: "tok", path: [{ by: "epic", value: "ASMA-42" }],
    } });
    screen.click("Back");
    expect(hostNavigation(host).route).toMatchObject({ tab: "Portfolio", epicKey: "ASMA-42" });
  });
  it("reaches every destination on compact layouts through three tabs and an anchored More menu", () => {
    const screen = mount(true);
    const tabs = screen.elements().filter((element) => element.props.tab === true);
    expect(tabs.map((element) => element.props.label)).toEqual(["Mission Control", "Portfolio", "Sessions"]);
    expect(tabs.map((element) => element.props.icon)).toEqual(["Compass", "LayoutDashboard", "List"]);
    expect(tabs.every((element) => element.props.stacked === true)).toBe(true);
    expect(screen.action("More").props).toMatchObject({ stacked: true, expanded: false, selected: false, accessibilityLabel: "More Kontor views" });
    expect(screen.action("More").props.tab).toBeUndefined();
    for (const tab of DESTINATIONS) {
      if (["Overview", "Portfolio", "Sessions"].includes(tab)) { screen.click(tab === "Overview" ? "Mission Control" : tab); expect(screen.action("More").props.selected).toBe(false); }
      else {
        screen.click("More");
        expect(screen.action("More").props.expanded).toBe(true);
        expect(screen.menu()!.props).toMatchObject({ testID: "kontor-more-menu", label: "More Kontor views", placement: { align: "stretch" } });
        expect(screen.menu()!.props.dialog).toBeUndefined();
        expect(screen.menuItems().every((item) => item.props.tall === true)).toBe(true);
        const views = moreViews(screen.menu()), current = hostNavigation(screen.props.host.id).route.tab;
        expect(views).toEqual(["Plan", "Board", "Graph", "Delivery", "Tokenomics", "Decisions", "AI teams & sessions", "Fleet", "Activity", "Inbox", "Search", "Settings"]);
        // The page that is open stays marked inside the scrolling list.
        expect(screen.menuItems().filter((item) => item.props.selected === true).map((item) => item.props.label)).toEqual(views.includes(current) ? [current] : []);
        screen.choose(tab);
        expect(screen.menu()).toBeUndefined();
        expect(screen.action("More").props).toMatchObject({ selected: true, expanded: false, accessibilityLabel: `More Kontor views, current: ${tab}` });
      }
      expect(hostNavigation(screen.props.host.id).route.tab).toBe(tab);
    }
  });
  it("keeps Mission Control, Portfolio and Graph directly accessible on desktop with the remaining pages in an end-aligned More dropdown", () => {
    const screen = mount(false);
    expect(screen.elements().filter((element) => element.props.tab === true).map((element) => element.props.label)).toEqual(["Mission Control", "Portfolio", "Sessions", "Plan", "Board", "Graph"]);
    expect(screen.action("More").props).toMatchObject({ trailing: { type: DisclosureChevron, props: { open: false } }, expanded: false });
    screen.click("Graph"); expect(hostNavigation(screen.props.host.id).route.tab).toBe("Graph");
    screen.click("More");
    expect(screen.action("More").props).toMatchObject({ trailing: { type: DisclosureChevron, props: { open: true } }, expanded: true });
    expect(screen.menu()!.props.placement).toEqual({ align: "end", width: 190 });
    expect(moreViews(screen.menu())).toEqual(["Delivery", "Tokenomics", "Decisions", "AI teams & sessions", "Fleet", "Activity", "Inbox", "Search", "Settings"]);
    screen.choose("Inbox"); expect(screen.action("More").props.selected).toBe(true);
    screen.click("More"); expect(screen.menuItems().find((item) => item.props.label === "Inbox")?.props.selected).toBe(true);
    screen.closeMenu();
    expect(screen.action("More").props.expanded).toBe(false);
    expect(hostNavigation(screen.props.host.id).route.tab).toBe("Inbox");
    screen.click("More"); screen.click("More"); expect(screen.menu()).toBeUndefined();
  });

  describe("measured desktop header", () => {
    const labels = ["Mission Control", ...DESTINATIONS.slice(1)];
    type Screen = ReturnType<typeof mount>;
    const layout = (width: number) => ({ nativeEvent: { layout: { width } } });
    const row = (screen: Screen) => screen.elements().find((node) => node.props.testID === "kontor-context-row")!;
    const resize = (screen: Screen, width: number) => { (row(screen).props.onLayout as (event: unknown) => void)(layout(width)); screen.commit(); };
    /** Reports what the layout would: 50 px views and a 60 px More. */
    const measure = (screen: Screen, width: number) => {
      const hidden = screen.elements().find((node) => typeof node.type === "function" && node.type.name === "HeaderMeasure")!;
      const drawn = elements((hidden.type as (props: Record<string, unknown>) => ReactNode)(hidden.props));
      // The unseen copy adds no tab and nothing a keyboard or a screen reader reaches.
      expect(drawn[0]!.props).toMatchObject({ "aria-hidden": true, importantForAccessibility: "no-hide-descendants", pointerEvents: "none", style: { position: "absolute", height: 0 } });
      expect(drawn.some((node) => node.props.accessibilityRole || node.props.role || node.props.onPress)).toBe(false);
      const onMeasure = hidden.props.onMeasure as (name: string) => (event: unknown) => void;
      for (const tab of DESTINATIONS) onMeasure(`view:${tab}`)(layout(50));
      onMeasure("more")(layout(60));
      resize(screen, width);
    };
    const tabs = (screen: Screen) => screen.elements().filter((node) => node.props.tab === true).map((node) => node.props.label);
    const more = (screen: Screen) => screen.elements().find((node) => node.props.label === "More");

    it("shows the views that fit in their order and only the rest in More", () => {
      const screen = mount(false);
      expect(tabs(screen)).toEqual(labels.slice(0, 6));
      measure(screen, 620);
      expect(tabs(screen)).toEqual(labels.slice(0, 10));
      screen.click("More");
      expect(moreViews(screen.menu())).toEqual(labels.slice(10));
      screen.choose("Settings");
      expect(more(screen)!.props).toMatchObject({ selected: true, accessibilityLabel: "More Kontor views, current: Settings" });
      expect(screen.elements().filter((node) => node.props.tab === true && node.props.selected === true)).toEqual([]);
      resize(screen, 460);
      expect(tabs(screen)).toEqual(labels.slice(0, 7));
    });
    it("drops More and closes its open menu for good once every view fits", () => {
      const screen = mount(false);
      measure(screen, 620);
      screen.click("More"); screen.choose("Settings"); screen.click("More");
      expect(screen.menu()).toBeDefined();
      resize(screen, 2000);
      expect(tabs(screen)).toEqual(labels);
      expect(more(screen)).toBeUndefined();
      expect(screen.menu()).toBeUndefined();
      expect(screen.elements().find((node) => node.props.tab === true && node.props.selected === true)?.props.label).toBe("Settings");
      resize(screen, 620);
      expect(more(screen)!.props).toMatchObject({ expanded: false, selected: true });
      expect(screen.menu()).toBeUndefined();
    });
    it("opens again with the last widths, and ignores the zero width of a hidden page", () => {
      measure(mount(false), 2000);
      model.slots = [];
      const again = mount(false);
      expect(tabs(again)).toEqual(labels);
      resize(again, 0);
      expect(tabs(again)).toEqual(labels);
    });
    it("draws the project controls first and nothing but the tabs under them, at any width", () => {
      const screen = mount(false, undefined, { params: { tab: "Plan", agentId: "native" } });
      for (const width of [300, 620, 2000]) {
        measure(screen, width);
        const within = (testID: string) => elements(row(screen)).find((node) => node.props.testID === testID)!;
        const controls = elements(within("kontor-context-group").props.children as ReactNode);
        const order = [(node: ReactElement<Record<string, unknown>>) => node.props.label === "Back", (node: ReactElement<Record<string, unknown>>) => typeof node.type === "function" && node.type.name === "ContextPicker",
          (node: ReactElement<Record<string, unknown>>) => node.props.label === "Start or switch", (node: ReactElement<Record<string, unknown>>) => node.type === NativeFreshnessPill, (node: ReactElement<Record<string, unknown>>) => node.props.accessibilityLabel === "Return to conversation"].map((is) => controls.findIndex(is));
        expect(order).not.toContain(-1);
        expect(order).toEqual([...order].sort((a, b) => a - b));
        expect(controls.some((node) => node.props.tab === true || node.props.label === "More")).toBe(false);
        const labels = elements(within("kontor-views-group").props.children as ReactNode).map((node) => node.props.label).filter(Boolean);
        expect(labels).toEqual([...tabs(screen), ...(more(screen) ? ["More"] : [])]);
        const blocks = elements(row(screen)).map((node) => node.props.testID);
        expect(blocks.indexOf("kontor-context-group")).toBeLessThan(blocks.indexOf("kontor-views-group"));
      }
    });
    it("starts the tabs 16 px in, under a divider as wide as the header", () => {
      const screen = mount(false);
      const strip = elements(row(screen)).find((node) => node.props.horizontal === true)!;
      expect(strip.props.contentContainerStyle).toMatchObject({ paddingLeft: 16 });
      expect(row(screen).props.style).toMatchObject({ paddingTop: 8, borderBottomWidth: 1 });
      expect(row(screen).props.style).not.toHaveProperty("paddingHorizontal");
      // Ten views and More, each half a pixel wider than reported, need 595.5 px after the 16.
      measure(screen, 612);
      expect(tabs(screen)).toEqual(labels.slice(0, 10));
      resize(screen, 611);
      expect(tabs(screen)).toEqual(labels.slice(0, 9));
    });
    it("reserves the measured bold width for every tab and More", () => {
      const screen = mount(false);
      measure(screen, 620);
      expect(screen.elements().filter((node) => node.props.tab === true).map((node) => node.props.width)).toEqual(Array(10).fill(50.5));
      expect(more(screen)!.props.width).toBe(60.5);
    });
    it("shortens Return only on a narrow desktop row, and always speaks it in full", () => {
      const from = { params: { tab: "Plan", agentId: "native" } }, screen = mount(false, undefined, from);
      const label = () => screen.elements().find((node) => node.props.accessibilityLabel === "Return to conversation")!.props.label;
      measure(screen, 559); expect(label()).toBe("Return");
      resize(screen, 560); expect(label()).toBe("Return to conversation");
      resize(screen, 559); model.slots = [];
      const phone = mount(true, undefined, from); phone.commit();
      expect(phone.action("Return to conversation").props.label).toBe("Return to conversation");
    });
    it("gives the desktop row an element of its own, so a window that grows from phone width is measured", () => {
      const phone = row(mount(true)).key;
      model.slots = [];
      expect(row(mount(false)).key).not.toBe(phone);
    });
    it("keeps the three primary phone views and More regardless of desktop measurements", () => {
      lastHeaderWidths.current = Object.fromEntries([["row", 3000], ["more", 60], ...DESTINATIONS.map((tab) => [`view:${tab}`, 50])]);
      const screen = mount(true);
      expect(tabs(screen)).toEqual(["Mission Control", "Portfolio", "Sessions"]);
      expect(more(screen)).toBeDefined();
      expect(screen.elements().some((node) => typeof node.type === "function" && node.type.name === "HeaderMeasure")).toBe(false);
    });
  });

  it("opens More and the context picker as their own panels whichever one the shared slot held before", () => {
    const screen = mount(false, { tab: "Overview" });
    const opening = () => { const menu = screen.menu(); return menu && AnchoredMenu(menu.props as Parameters<typeof AnchoredMenu>[0]); };
    // Each from closed.
    screen.click("More");
    const more = opening()!;
    expect([more.props.testID, more.props.dialog]).toEqual(["kontor-more-menu", undefined]);
    screen.closeMenu();
    screen.openPicker();
    const picker = opening()!;
    expect([picker.props.testID, picker.props.dialog]).toEqual(["kontor-context-menu", true]);
    expect(picker.key).not.toBe(more.key);
    screen.closeMenu();
    expect(opening()).toBeUndefined();
    // More open, then the picker, which Tab reaches behind the menu: it takes the slot without a close and opens as from closed.
    screen.click("More");
    screen.openPicker();
    expect([opening()!.props.testID, opening()!.key]).toEqual(["kontor-context-menu", picker.key]);
    // And back: a press on More with the picker open swaps More in as from closed.
    screen.click("More");
    expect([opening()!.props.testID, opening()!.key]).toEqual(["kontor-more-menu", more.key]);
    // Closed, then each reopened as before.
    screen.closeMenu();
    expect(opening()).toBeUndefined();
    screen.openPicker();
    expect(opening()!.key).toBe(picker.key);
    screen.click("More");
    expect(opening()!.key).toBe(more.key);
    screen.click("More");
    expect(opening()).toBeUndefined();
  });
  it("scopes Overview by a confirmed epic without a plan, returns with Back, and clears to All projects", () => {
    const screen = mount(true);
    expect(screen.picker()!.props.label).toBe("All projects");
    screen.click("Mission Control"); screen.openPicker("All projects"); screen.choose("ASMA-1");
    expect(hostNavigation(screen.props.host.id).route).toMatchObject({ tab: "Overview", projectId: null, epicKey: "ASMA-1" });
    expect(screen.picker()!.props).toMatchObject({ label: "No plan linked", epicKey: "ASMA-1" });
    screen.click("Back"); expect(hostNavigation(screen.props.host.id).route).toMatchObject({ tab: "Overview", epicKey: null });
    screen.openPicker(); screen.choose("ASMA-1"); screen.click("Sessions");
    expect(hostNavigation(screen.props.host.id).route).toMatchObject({ tab: "Sessions", epicKey: "ASMA-1" });
    screen.click("Mission Control"); expect(hostNavigation(screen.props.host.id).route).toMatchObject({ tab: "Overview", epicKey: "ASMA-1" });
    screen.openPicker("No plan linked"); screen.choose("All projects");
    expect(hostNavigation(screen.props.host.id).route).toMatchObject({ projectId: null, epicKey: null, sourceId: null, tab: "Overview" });
  });
  it("files a task-labelled session under its captured epic in the picker, Overview and Sessions, and never writes it to native", () => {
    const source: ReadSourceSummary = { id: "jira-history", title: "Historical Jira", kind: "jira", path: "/configured/history.json", projectId: null, epic: null, workstream: null, revisionKind: "working copy" };
    model.entries = [sessionEntry("task", { labels: { "asma.task": "ASMA-8541" } })];
    model.sources = [source];
    model.reads = { [source.id]: { source, status: "ready", revision: capturedHistory.provenance.sha256, readAt: "2026-10-21T09:00:00Z", modifiedAt: null, content: null, graph: null, records: null, diagnostics: [], jiraHistory: capturedHistory } };
    const screen = mount(false); screen.click("Mission Control");
    const overview = screen.elements().find((node) => node.type === ReadOnlyPage)!;
    expect((overview.props.entries as DirectoryEntry[]).map(confirmedEpic)).toEqual(["ASMA-8539"]);
    screen.openPicker("All projects"); screen.choose("ASMA-8539");
    expect(hostNavigation(screen.props.host.id).route).toMatchObject({ epicKey: "ASMA-8539" });
    expect((screen.elements().find((node) => node.type === ReadOnlyPage)!.props.entries as DirectoryEntry[]).map(({ id }) => id)).toEqual(["task"]);
    screen.click("Sessions");
    const sessions = screen.elements().find((node) => node.type === SessionsScreen)!;
    expect((sessions.props.directory as { state: { entries: DirectoryEntry[] } }).state.entries[0]!.jira?.epics.get("ASMA-8541")).toBe("ASMA-8539");
    expect(model.entries[0]!.jira).toBeUndefined();
  });
  it("keeps captured, uncaptured and conflicting task attribution distinct through the header and Board", () => {
    const history: ReadSourceSummary = { id: "history", title: "Historical Jira", kind: "jira", path: "/configured/history.json", projectId: null, epic: null, workstream: null, revisionKind: "working copy" };
    const plan: ReadSourceSummary = { id: "captured-plan", title: "Captured epic plan", kind: "plan", path: "/configured/plan.md", projectId: null, epic: "ASMA-8539", workstream: null, revisionKind: "working copy" };
    model.sources = [history];
    model.reads = { history: { source: history, status: "ready", revision: capturedHistory.provenance.sha256, readAt: "2026-10-21T09:00:00Z", modifiedAt: null, content: null, graph: null, records: null, diagnostics: [], jiraHistory: capturedHistory } };
    model.entries = [sessionEntry("captured", { labels: { "asma.task": "ASMA-8541" } }), sessionEntry("uncaptured", { labels: { task: "ASMA-99999" } }), sessionEntry("conflict", { labels: { epic: "ASMA-1", task: "ASMA-8541" } })];
    const screen = mount(false, { tab: "Sessions" });
    const directory = screen.elements().find(node => node.type === SessionsScreen)!.props.directory as { state: { entries: DirectoryEntry[] } };
    expect(directory.state.entries.map(confirmedEpic)).toEqual(["ASMA-8539", null, null]);
    screen.openPicker();
    expect(screen.menuItems().find(node => node.props.label === "ASMA-8539")!.props.detail).toBe("1 session");
    expect(screen.menuItems().some(node => node.props.label === "ASMA-1")).toBe(false);
    screen.closeMenu(); model.sources = [history, plan]; screen.render(); screen.openPicker();
    screen.choose("Plan: Captured epic plan"); screen.click("Mission Control");
    expect((screen.elements().find(node => node.type === ReadOnlyPage)!.props.entries as DirectoryEntry[]).map(entry => entry.id)).toEqual(["captured"]);
    screen.visitTab("Board");
    const board = screen.elements().find(node => node.type === GraphPage)!;
    const sessions = board.props.sessions as { state: { entries: DirectoryEntry[] } };
    expect(sessions.state.entries.map(confirmedEpic)).toEqual(["ASMA-8539", null, null]);
    expect(model.entries.every(entry => entry.jira === undefined)).toBe(true);
  });
  it("groups and searches picker choices, reports no match, and starts each opening unfiltered", () => {
    model.entries = [sessionEntry("one", { projectKey: "p-one", projectName: "Kontor", labels: { epic: "ASMA-1" } }), sessionEntry("two", { projectKey: "p-two", projectName: "Billing", labels: { epic: "ASMA-2" } })];
    model.sources = [{ id: "source-one", title: "First plan", kind: "plan", path: "/configured/one.md", projectId: "p-one", epic: "ASMA-1", workstream: null, revisionKind: "working copy" }];
    const screen = mount(false); screen.click("Mission Control"); screen.openPicker("All projects");
    const groups = () => screen.elements().filter((node) => String(node.key).startsWith("group:")).map((node) => node.props.children);
    const labels = () => screen.menuItems().map((node) => node.props.label);
    expect(screen.menu()!.props.placement).toEqual({ align: "start", width: 380, maxHeight: 460 });
    expect(groups()).toEqual(["CONFIGURED PLANS", "EPICS WITHOUT A CONFIGURED PLAN", "NATIVE PROJECTS"]);
    expect(labels()).toEqual(["All projects", "First plan", "ASMA-2", "Kontor", "Billing"]);
    expect(screen.menuItems().find((node) => node.props.label === "ASMA-2")?.props.detail).toBe("1 session");
    const search = () => screen.menu()!.props.header as ReactElement<Record<string, unknown>>;
    expect(search().props).toMatchObject({ accessibilityLabel: "Search plans, epics and projects", autoFocus: true, value: "" });
    (search().props.onChangeText as (value: string) => void)("bill"); screen.render();
    expect(groups()).toEqual(["NATIVE PROJECTS"]); expect(labels()).toEqual(["All projects", "Billing"]);
    (search().props.onChangeText as (value: string) => void)("asma-1"); screen.render();
    expect(labels()).toEqual(["All projects", "First plan"]);
    (search().props.onChangeText as (value: string) => void)("zzz"); screen.render();
    expect(labels()).toEqual(["All projects"]);
    expect(JSON.stringify(screen.menu()!.props.children)).toContain("zzz");
    screen.closeMenu(); screen.openPicker();
    expect(search().props.value).toBe(""); expect(labels()).toHaveLength(5);
    screen.choose("Billing");
    expect(hostNavigation(screen.props.host.id).route).toMatchObject({ tab: "Overview", projectId: "p-two", epicKey: null, sourceId: null });
    expect(screen.picker()!.props).toMatchObject({ label: "Billing", epicKey: null });
  });
});

it.each([true, false])("retains a header-only epic when selecting a graphless plan (compact=%s)", async (compact) => {
  const fixture = await import("./plan-workstream-fixtures");
  const source = { ...fixture.source, epic: null };
  model.sources = [source]; model.reads = { [source.id]: { ...fixture.read, source } };
  model.entries = [sessionEntry("unrelated", { labels: { epic: "ASMA-2" } })];
  const screen = mount(compact, { tab: "Plan" }); screen.openPicker();
  expect(screen.menuItems().find((node) => node.props.label === source.title)?.props.detail).toBe("ASMA-7575 · adopus-graphql");
  screen.choose(source.title);
  expect(hostNavigation(screen.props.host.id).route).toMatchObject({ sourceId: source.id, sourceRevision: fixture.read.revision, epicKey: "ASMA-7575", projectId: null });
  expect(screen.picker()?.props).toMatchObject({ label: source.title, epicKey: "ASMA-7575" });
  expect(screen.elements().find((node) => node.type === ReadOnlyPage)!.props.entries).toEqual([]);
});

it.each([true, false])("projects a project-bound plan onto its existing empty workspace through HostScreen (compact=%s)", async (compact) => {
  const fixture = await import("./plan-workstream-fixtures");
  const source = { ...fixture.source, projectId: "native-project" };
  model.sources = [source]; model.reads = { [source.id]: { ...fixture.read, source } };
  model.entries = [];
  model.workspaces = [WorkspaceDescriptorPayloadSchema.parse({ id: "empty", projectId: "native-project", projectDisplayName: "Existing project", projectRootPath: "/fixture/project", projectKind: "non_git", workspaceKind: "directory", name: "Existing empty workspace", status: "done", activityAt: null })];
  model.values = { ...DEFAULT_ORGANIZATION_SETTINGS, displayMappings: { "workspace:empty": { epic: "ASMA-7575" } } };
  const screen = mount(compact, { tab: "Sessions" });
  const sessions = screen.elements().find((node) => node.type === SessionsScreen)!;
  expect(sessions.props.workspaces).toEqual([{ id: "empty", name: "Existing empty workspace", projectKey: "native-project", projectName: "Existing project" }]);
  expect(sessions.props.planMappings).toMatchObject({ "workspace:empty": { epic: "ASMA-7575", workstream: "adopus-graphql" } });
  expect((sessions.props.directory as { state: { entries: DirectoryEntry[] } }).state.entries).toEqual([]);
});

it("finds a graphless plan by its explicit workstream and shows exact Plan context without linking unrelated sessions", async () => {
  const { source, read } = await import("./plan-workstream-fixtures");
  model.sources = [source]; model.reads = { [source.id]: read };
  model.entries = [sessionEntry("unrelated", { labels: { epic: "ASMA-2" } })];
  const screen = mount(true, { tab: "Plan" }); screen.openPicker();
  const input = elements(screen.menu()!.props.header as ReactNode).find((node) => node.type === "TextInput")!;
  (input.props.onChangeText as (value: string) => void)("adopus-graphql"); screen.render();
  expect(screen.choices()).toEqual(["Plan: Declared plan"]);
  expect(screen.menuItems().find((node) => node.props.label === source.title)?.props.detail).toBe("ASMA-7575 · adopus-graphql");
  screen.choose(source.title);
  expect(screen.picker()?.props).toMatchObject({ label: source.title, epicKey: "ASMA-7575" });
  const page = screen.elements().find((node) => node.type === ReadOnlyPage)!;
  expect(page.props.entries).toEqual([]);
  for (const tab of ["Sessions", "Overview", "Board", "Graph", "Delivery", "Plan"]) {
    screen.visitTab(tab);
    expect(hostNavigation(screen.props.host.id).route).toMatchObject({ tab, sourceId: source.id, sourceRevision: read.revision, epicKey: "ASMA-7575" });
    expect(screen.picker()?.props).toMatchObject({ label: source.title, epicKey: "ASMA-7575" });
  }
});

describe("Kontor re-entry", () => {
  it.each([false, true])("opens Overview again without pinning the tab after entry (compact=%s)", (compact) => {
    const params = { tab: "Overview", at: "1" };
    const screen = mount(compact, { tab: "Sessions", projectId: "project" }, { params });
    const state = hostNavigation(screen.props.host.id);
    screen.commit();
    expect(state.route).toMatchObject({ tab: "Overview", ...NO_SCOPE });
    screen.click("Sessions");
    screen.commit();
    expect(state.route.tab).toBe("Sessions");
    params.at = "2";
    screen.render();
    screen.commit();
    expect(state.route.tab).toBe("Overview");
    expect(screen.elements().some((node) => node.type === SessionsScreen)).toBe(false);
  });

  it("opens a bare screen on Overview after leaving Sessions", () => {
    const screen = mount(false, { tab: "Sessions" });
    screen.commit();
    expect(hostNavigation(screen.props.host.id).route.tab).toBe("Overview");
    screen.click("Sessions");
    screen.commit();
    expect(hostNavigation(screen.props.host.id).route.tab).toBe("Sessions");
  });

  it("opens Overview from a switcher hand-off once, keeping the session list intact", () => {
    const hostId = "reopen-overview";
    const scope = sessionScopeKey(hostId, hostNavigation(hostId).route);
    patchSessionView(scope, { query: "billing", status: "running" });
    const target = handOffOpen(hostId, { kind: "overview" });
    const screen = mount(false, { tab: "Sessions" }, { hostId, params: { target } });
    screen.commit();
    expect(hostNavigation(hostId).route.tab).toBe("Overview");
    expect(takeHandOff(hostId, target)).toBeNull();
    expect(screen.props.navigation!.openAgent).not.toHaveBeenCalled();
    screen.click("Sessions");
    screen.commit();
    expect(readSessionView(scope)).toMatchObject({ query: "billing", status: "running" });
    expect(hostNavigation(hostId).route.tab).toBe("Sessions");
  });
});

describe("Start or switch entry", () => {
  /** The open sheet's Open in Sessions action: Sessions with the switcher's view. */
  const showView = (screen: ReturnType<typeof mount>, view: SwitchView) => {
    (screen.elements().find((node) => node.type === StartSwitchSheet)!.props.onShowView as (view: SwitchView) => void)(view); screen.render();
  };
  const created: CreateOutcome = { requestId: "00000000-0000-4000-8000-000000000001", state: "verified", title: "LSA • ADHOC • Fixture", agentId: "new-exact-id", workspaceId: "wks-adam",
    message: "Created and verified.", differences: [], persona: "supported", checkedAt: "2026-10-23" };

  it("opens a created exact ID absent from the directory, records the accepted visit and closes the sheet", () => {
    const screen = mount(false, { tab: "Overview" });
    screen.click("Start or switch");
    const sheet = screen.elements().find((node) => node.type === StartSwitchSheet)!;
    const result = (sheet.props.onOpenCreated as (outcome: CreateOutcome) => { ok: boolean })(created); screen.render();
    expect(result).toEqual({ ok: true });
    expect(screen.props.navigation!.openAgent).toHaveBeenCalledExactlyOnceWith({ agentId: "new-exact-id", serverId: screen.props.host.id });
    expect(readRecent(screen.props.host.id).record.visits.map((visit) => visit.id)).toEqual(["new-exact-id"]);
    expect(screen.elements().some((node) => node.type === StartSwitchSheet)).toBe(false);
  });

  it("keeps the creation sheet open and records no visit when navigation fails", () => {
    const screen = mount(false, { tab: "Overview" });
    vi.mocked(screen.props.navigation!.openAgent).mockImplementation(() => { throw new Error("navigation failed"); });
    screen.click("Start or switch");
    const sheet = screen.elements().find((node) => node.type === StartSwitchSheet)!;
    expect((sheet.props.onOpenCreated as (outcome: CreateOutcome) => { ok: boolean })(created)).toMatchObject({ ok: false }); screen.render();
    expect(readRecent(screen.props.host.id).record.visits).toEqual([]);
    expect(screen.elements().some((node) => node.type === StartSwitchSheet)).toBe(true);
    expect(model.toastError).not.toHaveBeenCalled();
  });

  it.each([[true, "Start or switch session"], [false, "Start or switch"]])("opens one sheet from the context row and closes it (compact=%s)", (compact, label) => {
    const screen = mount(compact, { tab: "Overview" });
    expect(screen.action(label).props).toMatchObject({ icon: "History", expanded: false });
    screen.click(label);
    expect(screen.action(label).props.expanded).toBe(true);
    const sheet = screen.elements().find((node) => node.type === StartSwitchSheet)!;
    expect(sheet.props).toMatchObject({ compact, canOpen: true, hostStatus: "offline", directory: { entries: model.entries } });
    (sheet.props.onClose as () => void)(); screen.render();
    expect(screen.elements().some((node) => node.type === StartSwitchSheet)).toBe(false);
  });

  it("opens a row through the shared open path and closes the sheet", () => {
    const screen = mount(false, { tab: "Overview" });
    screen.click("Start or switch");
    const sheet = screen.elements().find((node) => node.type === StartSwitchSheet)!;
    (sheet.props.onOpen as (entry: DirectoryEntry) => void)(model.entries[0]!); screen.render();
    expect(screen.props.navigation!.openAgent).toHaveBeenCalledWith({ agentId: "native", serverId: screen.props.host.id });
    expect(screen.elements().some((node) => node.type === StartSwitchSheet)).toBe(false);
  });

  it.each([true, false])("opens the exact native project from Overview independent of an old view (compact=%s)", compact => {
    const projectId = "native-garden";
    model.entries = ["native-garden", "another"].map(id => sessionEntry(id, { projectKey: id, projectName: "Garden" }));
    const screen = mount(compact, { tab: "Overview" });
    const host = screen.props.host.id;
    const target = { ...hostNavigation(host).route, ...NO_SCOPE, tab: "Sessions" as const, projectId };
    const scope = sessionScopeKey(host, target);
    patchSessionView(scope, { query: "old", status: "archived",
      task: { jira: "ASMA-2", kontorId: null, label: "Other" }, layout: "flat" });
    const page = screen.elements().find(node => node.type === ReadOnlyPage)!;
    (page.props.onProjectSessions as (id: string) => void)(projectId);
    screen.render();
    expect(hostNavigation(host).route).toEqual(target);
    expect(screen.elements().find(node => node.type === SessionsScreen)!.props.viewScope).toBe(scope);
    expect(readSessionView(scope)).toMatchObject({ query: "", status: "all", task: null, layout: "flat" });
    expect(screen.props.navigation!.openAgent).not.toHaveBeenCalled();
  });

  it.each([true, false])("replaces seeded destination predicates with the sheet's exact state and non-archived matches (compact=%s)", (compact) => {
    model.entries = Array.from({ length: 23 }, (_, index) => sessionEntry(`match-${index}`, { title: `Route review ${index}`, status: index % 2 ? "closed" : "error" }));
    model.entries.push(sessionEntry("archived-match", { title: "Route review archived", archivedAt: "2026-10-22" }), sessionEntry("other", { title: "Unrelated" }));
    const screen = mount(compact, { tab: "Board", projectId: "prj-unrelated", epicKey: "ASMA-1", sourceId: "unrelated-plan", sourceRevision: "old", originAgentId: "unrelated-origin" });
    const scope = sessionScopeKey(screen.props.host.id, { ...hostNavigation(screen.props.host.id).route, ...NO_SCOPE, tab: "Sessions" });
    patchSessionView(scope, { query: "old query", status: "archived", task: { jira: "ASMA-2", kontorId: null, label: "Unrelated task" },
      shortcut: "desk-unrelated", streams: ["unrelated-workstream"], epic: { kind: "known", key: "ASMA-2" }, work: "mine", assignment: "me",
      layout: "flat", grouping: "role", sort: "title", sortDirection: "desc", advancedOpen: true, toolbarOpen: true, legendOpen: true, scrollOffset: 123, peek: { sessionId: "other", resultsOffset: 10 } });
    const promised = switchList(model.entries, "error", "route review", Date.now(), { clearedAt: null, visits: [] }, []);
    expect(promised.total).toBe(12);
    screen.click(compact ? "Start or switch session" : "Start or switch");
    showView(screen, { status: "error", query: "route review" });
    const route = hostNavigation(screen.props.host.id).route;
    expect(route).toMatchObject({ tab: "Sessions", ...NO_SCOPE });
    const view = readSessionView(sessionScopeKey(screen.props.host.id, route));
    expect(view).toMatchObject({ query: "route review", task: null, status: "error", shortcut: null, streams: null, epic: null, work: "mine", assignment: "any", scrollOffset: 0, peek: null });
    expect(view).toMatchObject({ layout: "flat", grouping: "role", sort: "title", sortDirection: "desc", advancedOpen: true, toolbarOpen: true, legendOpen: true });
    const matches = filterDirectoryEntries(model.entries, view);
    expect(matches.map((entry) => entry.id)).toEqual(promised.rows.map((entry) => entry.id));
    expect(matches.every((entry) => entry.archivedAt === null)).toBe(true);
    expect(screen.elements().some((node) => node.type === StartSwitchSheet)).toBe(false);
  });

  it.each([true, false])("resets inventory history even when the destination has no narrowing filters (compact=%s)", (compact) => {
    const screen = mount(compact, { tab: "Overview" });
    const scope = sessionScopeKey(screen.props.host.id, { ...hostNavigation(screen.props.host.id).route, ...NO_SCOPE, tab: "Sessions" });
    patchSessionView(scope, { query: "", status: "all", work: "all", assignment: "any" });
    screen.click(compact ? "Start or switch session" : "Start or switch");
    showView(screen, { status: "all", query: "route review" });
    expect(readSessionView(scope)).toMatchObject({ query: "route review", status: "all" });
  });

  it.each([true, false])("remounts an already-open unscoped Sessions page to read the replacement view (compact=%s)", (compact) => {
    const screen = mount(compact, { tab: "Sessions", ...NO_SCOPE });
    const previous = screen.elements().find((node) => node.type === SessionsScreen)!;
    screen.click(compact ? "Start or switch session" : "Start or switch");
    showView(screen, { status: "running", query: "route review" });
    const next = screen.elements().find((node) => node.type === SessionsScreen)!;
    expect(next.key).not.toBe(previous.key);
    expect(next.props.viewScope).toBe(previous.props.viewScope);
    expect(readSessionView(String(next.props.viewScope)).query).toBe("route review");
  });

  it("tells the sheet when this Paseo app cannot open sessions", () => {
    const screen = mount(true, { tab: "Overview" });
    (screen.props as { navigation?: unknown }).navigation = undefined; screen.render();
    screen.click("Start or switch session");
    expect(screen.elements().find((node) => node.type === StartSwitchSheet)!.props.canOpen).toBe(false);
  });
});

describe("composer popover hand-off", () => {
  const created: CreateOutcome = { requestId: "00000000-0000-4000-8000-000000000002", state: "verified", title: "LSA • ADHOC • Popover", agentId: "popover-exact-id", workspaceId: "wks-adam",
    message: "Created and verified.", differences: [], persona: "supported", checkedAt: "2026-10-25" };
  /** The Kontor screen as `openScreen` draws it for a popover request: the key alone rides in the URL. */
  const arrive = (hostId: string, target: string, initial: Partial<KontorRoute> = { tab: "Overview" }) => {
    const screen = mount(false, initial, { hostId, params: { target } });
    screen.commit();
    return screen;
  };
  let host = "";
  beforeEach(() => { withdrawHandOff(); host = `pop-${++sequence}`; });

  it.each<SwitchView>([
    { status: "running", query: "" },
    { status: "activity", query: "route review" },
    { status: "archived", query: "route" },
  ])("opens $status once in this host's all-project Sessions, clearing stale refinements only", ({ status, query }) => {
    navigate(host, { tab: "Sessions", ...NO_SCOPE });
    const scope = sessionScopeKey(host, hostNavigation(host).route);
    patchSessionView(scope, { status: "recent", query: "old search", streams: ["old"], assignment: "me",
      layout: "flat", grouping: "role", sort: "title", sortDirection: "asc" });
    const key = handOffOpen(host, { kind: "view", status, query });
    const screen = arrive(host, key, { tab: "Board", projectId: "other-project", epicKey: "ASMA-1" });
    expect(hostNavigation(host).route).toMatchObject({ tab: "Sessions", ...NO_SCOPE });
    expect(readSessionView(scope)).toMatchObject({ status, query, streams: null, assignment: "any", work: "mine",
      layout: "flat", grouping: "role", sort: "title", sortDirection: "asc" });
    expect(screen.elements().find(node => node.type === SessionsScreen)?.props.viewScope).toBe(scope);
    expect(screen.props.navigation!.openAgent).not.toHaveBeenCalled();
    screen.render(); screen.commit();
    expect(readSessionView(scope).status).toBe(status);
    expect(readRecent(host).record.visits).toEqual([]);
  });

  it("pins a saved folder independently of the native project, updates links and preserves the host inventory", () => {
    const folder = { id: "folder:" + "b".repeat(64), name: "Garden", path: "/garden" };
    const nested = { id: "folder:" + "c".repeat(64), name: "Nested", path: "/garden/tools" };
    const library = { hostId: host, projects: [folder, nested], selected: folder.id };
    model.values = { ...DEFAULT_ORGANIZATION_SETTINGS, projectLibrary: library };
    const row = (id: string, workspaceId: string | null, cwd = "/elsewhere") =>
      sessionEntry(id, { workspaceId, cwd, projectName: folder.name, projectKey: "unrelated-id" });
    model.entries = [row("direct", null, folder.path), row("external", "linked"), row("other", "unrelated"),
      row("outside", "foreign"), row("child", "linked", nested.path), row("unknown", null)];
    model.workspaceRefs = [
      { hostId: host, id: "linked", projectRootPath: folder.path },
      { hostId: host, id: "empty", projectRootPath: folder.path },
      { hostId: host, id: "unrelated", projectRootPath: folder.path + "-old" },
      { hostId: "another", id: "foreign", projectRootPath: folder.path },
    ];
    const all = sessionScopeKey(host, navigate(host, { tab: "Sessions", ...NO_SCOPE }));
    patchSessionView(all, { query: "untouched" });
    const key = handOffOpen(host, { kind: "view", status: "idle", query: "Garden", folderId: folder.id });
    const screen = arrive(host, key, { tab: "Sessions", ...NO_SCOPE });
    const sessions = () => screen.elements().find(node => node.type === SessionsScreen);
    const displayed = () => {
      const props = sessions()!.props;
      const entries = (props.directory as { state: DirectoryState }).state.entries;
      expect(entries.map(e => e.id)).toEqual(model.entries.map(e => e.id));
      return entries.filter((props.folder as { includes(e: DirectoryEntry): boolean }).includes).map(e => e.id);
    };
    const route = hostNavigation(host).route, scope = sessionScopeKey(host, route);
    expect(route).toMatchObject({ tab: "Sessions", projectId: null, folderId: folder.id });
    expect(scope).not.toBe(all);
    expect(scope).not.toBe(sessionScopeKey(host, { ...route, folderId: nested.id }));
    expect(readSessionView(all).query).toBe("untouched");
    expect(readSessionView(scope)).toMatchObject({ status: "idle", query: "Garden" });
    expect(sessions()!.props).toMatchObject({ viewScope: scope, scopeLabel: "Garden" });
    expect(screen.picker()?.props.label).toBe("Garden");
    expect(displayed()).toEqual(["direct", "external"]);
    expect(Array.from((sessions()!.props.folder as { workspaces: Set<string> }).workspaces)).toEqual(["linked", "empty"]);
    model.workspaceRefs = []; screen.render();
    expect(displayed()).toEqual(["direct"]);
    library.selected = nested.id;
    folder.name = "Renamed"; screen.render();
    expect(sessions()!.props.scopeLabel).toBe("Renamed");
    expect(displayed()).toEqual(["direct"]);
    library.projects = [nested]; screen.render();
    expect(sessions()).toBeUndefined();
    expect(screen.elements().some(node => node.props.testID === "sessions-folder-unavailable")).toBe(true);
    library.projects = [folder, nested]; library.hostId = "other"; screen.render();
    expect(sessions()).toBeUndefined();
    model.values = DEFAULT_ORGANIZATION_SETTINGS; screen.render();
    expect(sessions()).toBeUndefined();
    screen.click("All sessions");
    expect(sessions()!.props.viewScope).toBe(all);
    expect(readSessionView(all).query).toBe("untouched");
    expect(screen.props.navigation!.openAgent).not.toHaveBeenCalled();
  });

  it("opens the exact host and session ID once; a re-render, a remount, Back or a StrictMode rerun replays nothing", () => {
    const key = handOffOpen(host, { kind: "session", agentId: "native" });
    const screen = arrive(host, key);
    expect(screen.props.navigation!.openAgent).toHaveBeenCalledExactlyOnceWith({ agentId: "native", serverId: host });
    expect(readRecent(host).record.visits.map((visit) => visit.id)).toEqual(["native"]);
    screen.render(); screen.commit();
    // The same URL drawn again: a remount after Back, or StrictMode's second mount.
    model.slots = [];
    const again = arrive(host, key);
    expect(screen.props.navigation!.openAgent).toHaveBeenCalledTimes(1);
    expect(again.props.navigation!.openAgent).not.toHaveBeenCalled();
    expect(readRecent(host).record.visits.map((visit) => visit.id)).toEqual(["native"]);
    expect(model.toastError).not.toHaveBeenCalled();
  });

  it("opens a newer request while the screen stays mounted", () => {
    const screen = arrive(host, handOffOpen(host, { kind: "session", agentId: "native" }));
    model.entries = [...model.entries, sessionEntry("second")];
    screen.props.params = { target: handOffOpen(host, { kind: "session", agentId: "second" }) };
    screen.render(); screen.commit();
    expect(vi.mocked(screen.props.navigation!.openAgent).mock.calls).toEqual([[{ agentId: "native", serverId: host }], [{ agentId: "second", serverId: host }]]);
  });

  it("says nothing and opens nothing for a used, replaced, unknown or foreign key, and never consumes another host's request", () => {
    const foreign = handOffOpen(`${host}-other`, { kind: "session", agentId: "native" });
    const screen = arrive(host, "unknown-key");
    expect(takeHandOff(`${host}-other`, foreign)).toEqual({ kind: "session", agentId: "native" });
    model.slots = [];
    const wrongHost = arrive(host, handOffOpen(`${host}-other`, { kind: "session", agentId: "native" }));
    for (const drawn of [screen, wrongHost]) expect(drawn.props.navigation!.openAgent).not.toHaveBeenCalled();
    expect(model.toastError).not.toHaveBeenCalled();
    expect(readRecent(host).record.visits).toEqual([]);
  });

  it("browses the shown host when a sidebar tile for another host reaches this screen, and consumes the request", () => {
    model.hosts = [{ serverId: "main", label: "MAIN", status: "online" }, { serverId: "test", label: "TEST", status: "online" }];
    const fabricated = mount(false, { tab: "Overview" }, { hostId: "main", params: { target: "not-a-request", handoffHost: "test" } });
    fabricated.commit();
    expect(model.toastError).not.toHaveBeenCalled();
    const key = handOffOpen("test", { kind: "view", status: "running", query: "" });
    model.slots = [];
    const screen = mount(false, { tab: "Overview" }, { hostId: "main", params: { target: key, handoffHost: "test" } });
    try {
      screen.commit();
      expect(model.toastError).not.toHaveBeenCalled();
      screen.render();
      expect(screen.elements().some((node) => node.props.serverId === "test")).toBe(true);
      expect(screen.props.navigation!.openAgent).not.toHaveBeenCalled();
      expect(takeHandOff("test", key)).toBeNull();
      expect(readRecent("main").record.visits).toEqual([]);
    } finally { selectSessionServer(undefined); }
  });

  it("does nothing without a request and leaves a pending one for its own screen", () => {
    const key = handOffOpen(host, { kind: "session", agentId: "native" });
    const screen = mount(false, { tab: "Overview" }, { hostId: host });
    screen.commit();
    expect(screen.props.navigation!.openAgent).not.toHaveBeenCalled();
    expect(takeHandOff(host, key)).toEqual({ kind: "session", agentId: "native" });
  });

  it("toasts a refusal, records no visit and consumes the request so it cannot retry itself", () => {
    const key = handOffOpen(host, { kind: "session", agentId: "gone" });
    const screen = arrive(host, key);
    expect(screen.props.navigation!.openAgent).not.toHaveBeenCalled();
    expect(model.toastError).toHaveBeenCalledExactlyOnceWith("That session is no longer in the directory. Refresh the list and try again.");
    expect(readRecent(host).record.visits).toEqual([]);
    expect(takeHandOff(host, key)).toBeNull();
  });

  it("opens a created session by its readback ID, and a failed open keeps the created identity in the toast", () => {
    const screen = arrive(host, handOffOpen(host, { kind: "created", outcome: created }));
    expect(screen.props.navigation!.openAgent).toHaveBeenCalledExactlyOnceWith({ agentId: "popover-exact-id", serverId: host });
    expect(readRecent(host).record.visits.map((visit) => visit.id)).toEqual(["popover-exact-id"]);
    model.slots = [];
    const failing = mount(false, { tab: "Overview" }, { hostId: `${host}-fail`, params: { target: handOffOpen(`${host}-fail`, { kind: "created", outcome: created }) } });
    vi.mocked(failing.props.navigation!.openAgent).mockImplementation(() => { throw new Error("navigation failed"); });
    failing.commit();
    expect(model.toastError).toHaveBeenCalledExactlyOnceWith("Created “LSA • ADHOC • Popover” (session ID popover-exact-id). navigation failed");
    expect(readRecent(`${host}-fail`).record.visits).toEqual([]);
  });

  it("leaves the screen's saved Sessions view and its Archived choice as they were when it opens a session", () => {
    const initial = { tab: "Sessions" as const, ...NO_SCOPE };
    navigate(host, initial);
    const scope = sessionScopeKey(host, hostNavigation(host).route);
    patchSessionView(scope, { query: "kept", status: "archived", scrollOffset: 80 });
    const before = readSessionView(scope);
    const screen = arrive(host, handOffOpen(host, { kind: "session", agentId: "native" }), initial);
    expect(screen.props.navigation!.openAgent).toHaveBeenCalledOnce();
    expect(readSessionView(scope)).toEqual(before);
    expect(hostNavigation(host).route).toMatchObject(initial);
    expect(model.directoryInputs.every((input) => input.includeArchived)).toBe(true);
  });
});

it("supplies capacity reads and session navigation only for the live host directory", () => {
  const screen = mount(true, { tab: "Overview" });
  const capacity = () => (screen.elements().find(node => node.type === ReadOnlyPage)!.props.capacity as ReactElement<Record<string, unknown>>).props;
  expect(capacity()).toMatchObject({ hostId: screen.props.host.id, initialOpen: false, directory: [], onOpen: undefined });
  screen.visitTab("Portfolio");
  expect(capacity().initialOpen).toBe(true);
  model.directory = { ...emptyDirectoryState(false), live: true, entries: model.entries };
  screen.render();
  expect(capacity().directory).toMatchObject([{ id: "native" }]);
  expect(typeof capacity().onOpen).toBe("function");
});

describe("Kontor project picker server selection", () => {
  it("preserves the sidebar choice when the normal Kontor entry opens Overview", () => {
    selectSessionServer("other");
    try {
      const screen = mount(false, undefined, { hostId: "main", params: { tab: "Overview", at: "1" } });
      screen.commit(); screen.render();
      expect(screen.elements().some(node => node.props.serverId === "other")).toBe(true);
    } finally { selectSessionServer(undefined); }
  });

  it.each(["overview", "view", "switch", "Plan"])("honors a local %s request during remote browsing", kind => {
    const hostId = "local-" + kind;
    const screen = mount(true, { tab: "Sessions" }, { hostId });
    try {
      screen.commit();
      selectSessionServer("other");
      screen.render();
      expect(screen.elements().some(node => node.props.serverId === "other")).toBe(true);
      screen.props.params = kind === "Plan" ? { tab: "Plan", sourceId: "example" }
        : kind === "switch" ? { sheet: "switch", at: "1" }
        : { target: handOffOpen(hostId, kind === "overview" ? { kind } : { kind: "view", status: "running", query: "" }) };
      screen.render(); screen.commit(); screen.render();
      expect(screen.elements().some(node => node.props.serverId === "other")).toBe(false);
    } finally { selectSessionServer(undefined); }
  });

  it("uses the keyboard shortcut root on the remote page too", () => {
    model.keyboard = { status: "ready", values: { backShortcut: "cmd-backquote" } };
    const screen = mount(false);
    try {
      screen.props.layout = { compact: false, platform: "web" };
      selectSessionServer("other"); screen.render();
      const remote = screen.elements().find(node => node.props.serverId === "other");
      expect(remote?.props.root).toBe(model.shortcut!.root);
      expect(model.shortcut!.canGoBack()).toBe(true);
      model.shortcut!.back(); screen.render();
      expect(screen.elements().some(node => node.props.serverId === "other")).toBe(false);
    } finally { selectSessionServer(undefined); }
  });


  it("lists servers separately and returns to the same project without navigation or settings writes", () => {
    model.hosts = [{ serverId: "main", label: "Host", status: "online" }, { serverId: "other", label: "Other", status: "online" }];
    const screen = mount(true, { tab: "Sessions", projectId: "saved" }, { hostId: "main" });
    const before = { ...hostNavigation("main").route };
    model.organizationSave.mockClear();
    try {
      screen.openPicker();
      const choices = screen.elements().find(node => node.type === ServerChoices);
      expect(choices?.props.selected).toBe("main");
      (choices!.props.onSelect as (id: string) => void)("other");
      screen.render();
      const remote = screen.elements().find(node => node.props.serverId === "other");
      expect(remote?.props.navigation).toBe(screen.props.navigation);
      expect(screen.elements().some(node => node.type === SessionsScreen)).toBe(false);
      (remote!.props.onBack as () => void)();
      screen.render();
      expect(screen.picker()?.props.server).toBe("Host");
      expect(hostNavigation("main").route).toEqual(before);
      expect(model.organizationSave).not.toHaveBeenCalled();
      expect(screen.props.navigation!.openAgent).not.toHaveBeenCalled();
    } finally { selectSessionServer(undefined); }
  });

  it("opens a server's own Kontor when it has one in this app, and offers nothing of this server while it is chosen", () => {
    model.hosts = [{ serverId: "main", label: "Host", status: "online" }, { serverId: "other", label: "Other", status: "online" }];
    const kontor = () => ({ show: vi.fn(), hide: vi.fn(), open: vi.fn() });
    const main = kontor(), other = kontor(), leave = [joinInstallations("main", main), joinInstallations("other", other)];
    const screen = mount(true, { tab: "Sessions" }, { hostId: "main" });
    const choose = (id: string) => { screen.openPicker(); (screen.elements().find(node => node.type === ServerChoices)!.props.onSelect as (id: string) => void)(id); screen.render(); };
    try {
      choose("other");
      expect(sessionServer()).toBe("other");
      expect(other.open).toHaveBeenCalledOnce();
      // Paseo may keep this page, or show it again on the way back: neither the other server's list nor this one's controls.
      const notice = () => screen.elements().find(node => node.props.here === "Host" && node.props.name === "Other");
      const drawn = () => [notice(), screen.elements().find(node => node.props.serverId === "other"), screen.elements().find(node => node.type === SessionsScreen), screen.picker()].map(Boolean);
      expect(drawn()).toEqual([true, false, false, false]);
      (notice()!.props.onOpen as () => void)();
      expect([sessionServer(), other.open.mock.calls.length]).toEqual(["other", 2]);
      (notice()!.props.onBack as () => void)(); screen.render();
      expect([sessionServer(), main.open.mock.calls.length, ...drawn()]).toEqual(["main", 0, false, false, true, true]);
      // The same when the choice comes from the sidebar, or that server's Kontor loads while its list is shown here.
      leave.pop()!(); selectSessionServer("other"); screen.render();
      expect(drawn()).toEqual([false, true, false, false]);
      leave.push(joinInstallations("other", other)); screen.render();
      expect([other.open.mock.calls.length, ...drawn()]).toEqual([2, true, false, false, false]);
      // An accepted request for this server still moves the choice back, as it does from another server's list.
      screen.props.params = { target: handOffOpen("main", { kind: "overview" }) };
      screen.render(); screen.commit(); screen.render();
      expect(sessionServer()).toBe("main");
      // This page is already the chosen server's own; choosing it opens nothing again.
      choose("main");
      expect([main.open.mock.calls.length, other.open.mock.calls.length]).toEqual([0, 2]);
    } finally { leave.forEach(stop => stop()); selectSessionServer(undefined); }
  });

  it("distinguishes servers with equal names by their stable id", () => {
    const hosts = ["one", "two"].map(serverId => ({ serverId, label: "Desk", status: "online" as const }));
    expect(serverName(hosts, "one", "Desk")).toBe("Desk · one");
    expect(serverName(hosts, "two", "Desk")).toBe("Desk · two");
  });
});

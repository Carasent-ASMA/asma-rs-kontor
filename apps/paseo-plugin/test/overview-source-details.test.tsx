import { readFileSync } from "node:fs";
import { URL } from "node:url";
import { isValidElement, type ReactElement, type ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { jiraHistorySchema, type CanonicalGraph, type SourceRead } from "../shared/read-sources";
const model = vi.hoisted(() => ({ open: false }));
vi.mock("react", async (original) => ({ ...await original<typeof import("react")>(), useContext: () => null, useEffect: () => {}, useState: (initial: unknown) => [typeof initial === "number" || typeof initial === "object" ? initial : model.open, (value: boolean) => { model.open = value; }], useRef: (current: unknown) => ({ current }), useMemo: (factory: () => unknown) => factory() }));
vi.mock("../client/effectiveness", () => ({ Effectiveness: ({ epics }: { epics: string[] }) => "Pilot scope " + epics.join(",") }));
vi.mock("react-native", () => ({ ActivityIndicator: "ActivityIndicator", ScrollView: "ScrollView", Text: "Text", View: "View", Pressable: "Pressable" }));
vi.mock("@getpaseo/plugin/client/react-native", () => ({ TextInput: "TextInput", Icon: "Icon" }));
import { SourceDetails } from "../client/source-details";
import type { WorkCatalogRead } from "../shared/work-catalog";
import { ReadOnlyPage } from "../client/read-only-pages";
import { sessionEntry } from "./session-fixtures";
type Props = Parameters<typeof ReadOnlyPage>[0];
const history = jiraHistorySchema.parse(JSON.parse(readFileSync(new URL("./fixtures/jira-history.json", import.meta.url), "utf8")));
const read: SourceRead = { source: { id: "jira", title: "Historical Jira", kind: "jira", path: "/configured/projection.json", projectId: null, epic: null, workstream: null, revisionKind: "working copy" }, status: "ready", revision: "a".repeat(64), readAt: "2026-10-19T10:00:00Z", modifiedAt: null, content: null, graph: null, records: null, diagnostics: [], jiraHistory: history };
const graph: CanonicalGraph = { schema_version: 1, source: "/plan.md", source_sha256: "b".repeat(64), graph_sha256: "c".repeat(64), epic: { jira: "ASMA-8539", kontor_id: null }, nodes: [8540, 8541, 8551, 8542, 8545, 8546, 8547, 8548, 8549, 8550].map((key) => ({ id: `task-${key}`, title: "Task", jira: `ASMA-${key}`, kontor_id: null, phase: "Phase", wave: 0, depends_on: [] })), edges: [], waves: [], external_fences: [] };
const plan: SourceRead = { ...read, source: { ...read.source, id: "plan", title: "Selected plan", path: graph.source, kind: "plan", epic: "ASMA-8539" }, revision: graph.source_sha256, jiraHistory: null, graph };
function elements(node: ReactNode): ReactElement<Record<string, unknown>>[] {
  if (Array.isArray(node)) return node.flatMap(elements);
  if (!isValidElement<Record<string, unknown>>(node)) return [];
  if (typeof node.type === "function" && node.type !== ReadOnlyPage) return [node, ...elements((node.type as (props: any) => ReactNode)(node.props))];
  return [node, ...elements(node.props.children as ReactNode)];
}
function text(node: ReactNode): string {
  if (typeof node === "string" || typeof node === "number") return String(node);
  if (Array.isArray(node)) return node.map(text).join("");
  if (!isValidElement<Record<string, unknown>>(node)) return "";
  if (typeof node.type === "function") return text((node.type as (props: any) => ReactNode)(node.props));
  return text(node.props.children as ReactNode);
}
function overview(reads: Record<string, SourceRead>, extra: Partial<Props> = {}) {
  const props: Props = { tab: "Overview", contextLabel: "Selected plan", colors: {} as Props["colors"], entries: [sessionEntry("idle", { status: "idle", labels: { epic: "ASMA-8539" } })], directory: { entries: [], status: "ready", live: false, lastUpdatedAt: 1, error: null, staleReason: null, pages: 1, includeArchived: false, labelsComplete: true }, sources: Object.values(reads).map((value) => value.source), reads, sourceId: "plan", sourceError: null, query: "", setQuery: vi.fn(), onSource: vi.fn(), onOpen: vi.fn(), onTab: vi.fn(), onEpicTab: vi.fn(), initialOffset: 0, onScroll: vi.fn() };
  Object.assign(props, extra);
  const outer = ReadOnlyPage(props);
  const child = elements(outer).find((element) => element.props.tab === props.tab)!;
  return (child.type as (props: Props) => ReactNode)(child.props as Props);
}
const catalogRead = (nativeTruncated: boolean, entriesTruncated = false, options: { sourceAsOf?: string | null; nativeMode?: "catalog" | "snapshot" | "unavailable"; viewSource?: "database" | "snapshot" } = {}) => ({
  mode: "catalog",
  checkedAt: "2026-10-25T09:00:00Z",
  sourceAsOf: options.sourceAsOf === undefined ? "2026-10-25T08:15:00Z" : options.sourceAsOf,
  view: { schemaVersion: 1, sources: [], entries: [], entriesTruncated },
  error: null,
  snapshot: null,
  native: {
    mode: options.nativeMode ?? "catalog",
    hostId: "srv_host_a",
    runtimeInstance: options.nativeMode === "unavailable" ? null : "paseo:ws://127.0.0.1:6767/ws",
    checkedAt: "2026-10-25T09:00:00Z",
    view: options.nativeMode === "unavailable" ? null : {
      runtimeInstance: "paseo:ws://127.0.0.1:6767/ws",
      generation: 12,
      asOf: "2026-10-25T08:55:00Z",
      source: options.viewSource ?? (options.nativeMode === "snapshot" ? "snapshot" : "database"),
      archiveScope: true,
      truncated: nativeTruncated,
      projects: [],
      workspaces: [],
      sessions: [],
    },
    error: options.nativeMode === "unavailable" ? "native unavailable" : null,
    snapshotSavedAt: options.nativeMode === "snapshot" ? "2026-10-20T00:00:00Z" : null,
  },
}) as unknown as WorkCatalogRead;
const meta = (tree: ReactNode) => String(elements(tree).find((node) => node.props.testID === "overview-meta")!.props.accessibilityLabel);
const tile = (tree: ReactNode, label: string) => elements(tree).find((node) => node.props.accessibilityRole === "button" && String(node.props.accessibilityLabel).startsWith(`${label}: `))!;
beforeEach(() => { model.open = false; });
describe("native projects on Overview", () => {
  const snapshot = { entries: [sessionEntry("outside", { projectName: "Outside" })], status: "stale" as const, live: false,
    lastUpdatedAt: 1, error: null, staleReason: "Last known", pages: 1, includeArchived: true, source: "catalog-snapshot" as const,
    labelsComplete: false, inventoryComplete: false };
  it.each([true, false])("keeps the exact session scope and opens each same-name project independently (compact=%s)", compact => {
    const onProjectSessions = vi.fn();
    const tree = overview({}, { tab: "Portfolio", compact, scoped: true, onProjectSessions, directory: snapshot, entries: [
      sessionEntry("first", { projectKey: "native-a", projectName: "One", workspaceId: null, status: "closed" }),
      sessionEntry("second", { projectKey: "native-b", projectName: "One", status: "initializing" }),
      { ...sessionEntry("no-id"), projectKey: null },
      sessionEntry("old", { projectName: "Former", archivedAt: "2026-11-09T11:00Z" }),
    ] });
    const section = elements(tree).find(node => node.props.testID === "overview-projects")!;
    const shown = text(section);
    for (const label of ["One · native-a", "One · native-b", "1 closed", "1 initializing", "1 without workspace ID", "1 without project ID", "1 archived", "snapshot", "partial", "labels unavailable"]) expect(shown).toContain(label);
    expect(shown).not.toMatch(/Outside|Former|unlinked|delivered|completed|https:/i);
    const actions = elements(section).filter(node => node.props.accessibilityRole === "button");
    expect(actions).toHaveLength(2);
    for (const button of actions) (button.props.onPress as () => void)();
    expect(onProjectSessions.mock.calls).toEqual([["native-a"], ["native-b"]]);
  });
  it("keeps missing and unavailable reads distinct from an empty project list", () => {
    for (const directory of [snapshot, { ...snapshot, status: "error" as const, source: "unavailable" as const, lastUpdatedAt: null }]) {
      const tree = overview({}, { tab: "Portfolio", directory, entries: [], scoped: true, epicScoped: true });
      const section = elements(tree).find(node => node.props.testID === "overview-projects")!;
      expect(text(section)).toContain("Project count unknown");
      expect(text(section)).not.toMatch(/No projects|0 projects|Outside/);
    }
    const directory = { ...snapshot, source: "direct" as const, status: "ready" as const, live: true, staleReason: null, inventoryComplete: true };
    expect(text(overview({}, { tab: "Portfolio", directory, entries: [] }))).toContain("No project sessions in this read");
    expect(text(overview({}, { tab: "Portfolio", directory, entries: [{ ...sessionEntry("hidden"), projectKey: null }] }))).toContain("Project count unknown");
    expect(text(overview({}, { tab: "Portfolio", directory, entries: [], epicScoped: true }))).toContain("partial scope · labels unavailable");
  });
  it("keeps a compact preview with access to remaining projects regardless of the portfolio filter", () => {
    const entries = [1, 2, 3, 4].map(id => sessionEntry(String(id), { projectName: `Project ${id}`, projectKey: String(id) }));
    const onProjectLimit = vi.fn();
    const tree = overview({}, { tab: "Portfolio", entries, query: "completed", compact: true, onProjectLimit });
    const shown = text(elements(tree).find(node => node.props.testID === "overview-projects")!);
    expect(shown).toContain("4 projects observed");
    expect(shown).toContain("Project 3");
    expect(shown).not.toContain("Project 4");
    expect(shown).toContain("Show more projects · 1 remaining");
    const more = elements(tree).find(node => String(node.props.accessibilityLabel).startsWith("Show more projects") && node.props.accessibilityRole === "button")!;
    (more.props.onPress as () => void)();
    expect(onProjectLimit).toHaveBeenCalledWith(15);
    const restored = overview({}, { tab: "Portfolio", entries, initialProjectLimit: onProjectLimit.mock.calls[0]![0] });
    expect(text(restored)).toContain("Project 4");
    expect(text(restored)).not.toContain("Show more projects");
  });
  it("shows tracker-free sessions without creating epic records or requiring a click handler", () => {
    const tree = overview({}, { tab: "Portfolio", entries: [sessionEntry("first", { projectName: "Atlas", requiresAttention: true, attentionReason: "finished", labels: { epic: "EXT-2" } })] });
    const section = elements(tree).find(node => node.props.testID === "overview-projects")!;
    expect(text(section)).toContain("Atlas");
    expect(text(section)).toContain("1 idle");
    expect(text(section)).toContain("1 turn finished");
    expect(text(section)).not.toMatch(/attention|Jira|epic/i);
    expect(elements(section).some(node => node.props.accessibilityRole === "button")).toBe(false);
    expect(text(overview({}, { tab: "Portfolio", entries: [], directory: { entries: [], status: "ready", live: true, lastUpdatedAt: 1, error: null, staleReason: null, pages: 1, includeArchived: false, labelsComplete: true } }))).toContain("0 epics");
  });
});
describe("compact Overview source evidence", () => {
  it("reads pilot results only for open, filtered epics within the selected portfolio", () => {
    const qualityHost = { id: "host-1", online: true };
    const entries = [sessionEntry("running", { status: "running", labels: { epic: "ASMA-8538" } })];
    const show = (query: string, scoped: boolean) => text(overview({ plan, jira: read }, { tab: scoped ? "Portfolio" : "Overview", query, scoped, qualityHost, entries }));
    expect(show("", false)).not.toContain("Pilot scope");
    expect(show("completed", true)).not.toContain("Pilot scope");
    expect(show("", true)).toContain("Pilot scope ASMA-8538,ASMA-8539");
    expect(show("active", true)).toContain("Pilot scope ASMA-8538");
    expect(show("active", true)).not.toContain("Pilot scope ASMA-8538,");
  });
  it("presents the six prototype filters, keeps unsupported ones Unknown and stores the choice in the route query", () => {
    const setQuery = vi.fn(); const tree = overview({ plan, jira: read }, { tab: "Portfolio", setQuery, scoped: true });
    expect(["Epics", "In progress", "Needs attention", "Needs your decision", "Completed epics", "Delivered"].map((label) => String(tile(tree, label).props.accessibilityLabel)))
      .toEqual(["Epics: 1. All work", "In progress: 0. Epics with running sessions", "Needs attention: 0. Native attention, input or error", "Needs your decision: Not captured. Decision records unavailable", "Completed epics: 0. Recorded epic lifecycle", "Delivered: Unknown. Delivery confirmation not captured"]);
    (tile(tree, "Needs your decision").props.onPress as () => void)(); expect(setQuery).toHaveBeenCalledWith("decisions");
    (tile(tree, "Epics").props.onPress as () => void)(); expect(setQuery).toHaveBeenLastCalledWith("");
    // Tile meanings stay in their labels; an unfiltered list does not repeat the Epics count.
    for (const help of ["All work", "Epics with running sessions", "Recorded epic lifecycle", "Delivery confirmation not captured"]) expect(text(tree)).not.toContain(help);
    expect(text(tree)).not.toMatch(/\d+ of \d+ shown/);
    const review = overview({ plan, jira: read }, { tab: "Portfolio", query: "review", scoped: true });
    expect(text(review)).toContain("0 of 1 shown"); expect(text(review)).toContain("No epics in this group.");
    expect(tile(review, "Needs attention").props.accessibilityState).toEqual({ selected: true });
    expect([tile(review, "Needs attention").props["aria-pressed"], tile(tree, "Needs attention").props["aria-pressed"]]).toEqual([true, false]);
    const delivered = text(overview({ plan, jira: read }, { tab: "Portfolio", query: "delivered", scoped: true }));
    expect(delivered).not.toMatch(/\d+ of \d+ shown/); expect(delivered).toContain("Recorded pull requests and checks do not establish delivery");
  });
  it("opens the epic's exact plan and views from a compact row with prototype identity, signals and coverage", () => {
    const onEpicTab = vi.fn(); const onSource = vi.fn();
    const tree = overview({ plan, jira: read }, { tab: "Portfolio", onEpicTab, onSource, scoped: true });
    const visible = text(tree);
    expect(visible).toContain("ASMA-8539 · Selected plan"); expect(visible).toContain("Epic · Groomed"); expect(visible).toContain("0 / 3 captured tasks done");
    // Visible lines keep non-zero, captured facts and a short capture day; the full statements move into labels.
    expect(visible).toContain("1 session"); expect(visible).not.toContain("0 running"); expect(visible).not.toContain("Captured plan available");
    expect(visible).not.toContain("Not captured · Delivery"); expect(visible).not.toContain("2026-10-18");
    expect(visible).toContain("Jira, captured 18 Oct"); expect(visible).toContain("3 Jira records · full backlog coverage not established");
    const row = elements(tree).find((node) => String(node.props.accessibilityLabel).startsWith("ASMA-8539 · Selected plan. Captured plan available"))!;
    expect(row.props.accessibilityLabel).toContain("1 session · 0 running · 0 native attention · 0 needs input · 0 errors");
    expect(row.props.accessibilityLabel).toContain("Decisions: Not captured · Delivery: Not captured");
    expect(row.props.accessibilityLabel).toContain("3 Jira records · observed 2026-10-18 · full backlog coverage not established");
    expect(elements(tree).some((node) => node.props.accessibilityLabel === "Jira, observed 2026-10-18")).toBe(true);
    (row.props.onPress as () => void)(); expect(onEpicTab).toHaveBeenLastCalledWith("Plan", "ASMA-8539", "plan");
    for (const [label, tab] of [["Tasks", "Board"], ["Graph", "Graph"], ["Plan", "Plan"]] as const) {
      (elements(tree).find((node) => node.props.accessibilityLabel === `${label}: ASMA-8539 · Selected plan`)!.props.onPress as () => void)();
      expect(onEpicTab).toHaveBeenLastCalledWith(tab, "ASMA-8539", "plan");
    }
    (elements(tree).find((node) => node.props.accessibilityLabel === "Sessions: ASMA-8539 · Selected plan")!.props.onPress as () => void)();
    expect(onEpicTab).toHaveBeenLastCalledWith("Sessions", "ASMA-8539", null);
    expect(onSource).not.toHaveBeenCalled();
    expect(visible).not.toMatch(/Current completion|Epic · (Completed|Done)|Delivered: [0-9]/);
  });
  it("keeps source state and original observation visible, expanding technical details only on request", () => {
    const render = () => SourceDetails({ read, colors: {} as Props["colors"] });
    const closed = render(); const visible = text(closed);
    expect(visible).toContain("ready"); expect(visible).toContain("Historical Jira snapshot");
    expect(visible).toContain("Observed 2026-10-18T17:00+00:00 · not live");
    for (const value of [read.source.path, read.revision!, history.provenance.path, history.provenance.sha256, read.readAt]) expect(visible).not.toContain(value);
    const action = elements(closed).find((element) => element.props.label === "Source details")!;
    expect(action.props.expanded).toBe(false);
    (action.props.onPress as () => void)();
    const opened = text(render());
    for (const value of [read.source.path, read.revision!, history.provenance.path, history.provenance.sha256, read.readAt]) expect(opened).toContain(value);
    expect(opened).toContain("Neither count establishes complete inventory");
    expect(elements(render()).find((element) => element.props.label === "Source details")!.props.expanded).toBe(true);
  });
  it("marks a missing historical source unavailable without substituting the read time for observation time", () => {
    const visible = text(SourceDetails({ read: { ...read, status: "unavailable", jiraHistory: null, diagnostics: ["/unavailable/source.json"] }, colors: {} as Props["colors"] }));
    expect(visible).toContain("unavailable"); expect(visible).toContain("Observed Unknown · not live");
    expect(visible).not.toContain(read.readAt); expect(visible).not.toContain("/unavailable/source.json");
  });
  it("puts sources, coverage and the kontord state in one disclosure with expanded semantics", () => {
    const closed = overview({ plan, jira: read }, { tab: "Portfolio", scoped: true });
    const toggle = elements(closed).find((node) => node.props.accessibilityRole === "button" && String(node.props.accessibilityLabel).startsWith("Sources and coverage"))!;
    expect(toggle.props.accessibilityLabel).toBe("Sources and coverage · Jira captured 18 Oct, not live");
    expect(text(closed)).toContain("Sources and coverage · Jira captured 18 Oct");
    expect(toggle.props.accessibilityState).toEqual({ expanded: false });
    expect(text(closed)).not.toContain("kontord");
    expect(text(closed)).not.toContain(read.source.path);
    model.open = true;
    const opened = text(overview({ plan, jira: read }, { tab: "Portfolio", scoped: true }));
    expect(opened).toContain("Project overview, available without kontord.");
    expect(opened).toContain("Sessions in this scope: 1 session · 0 running");
    expect(opened).toContain("Epic lifecycle, native activity, task status and delivery are separate observations.");
    expect(opened).toContain("Governed scheduler and gates: not shown here. kontord on this host: unknown.");
    expect(text(overview({ plan, jira: read }, { tab: "Portfolio", scoped: true, kontord: "kontord on this host: answering." }))).toContain("Governed scheduler and gates: not shown here. kontord on this host: answering.");
    expect(opened).toContain("full backlog coverage is not established");
    expect(opened).toContain("Historical Jira · ready · Historical Jira snapshot");
  });
  it("calls a bounded catalog partial instead of live", () => {
    const cue = (catalog: WorkCatalogRead) => elements(overview({ plan, jira: read }, { tab: "Portfolio", scoped: true, catalog }))
      .find((node) => node.props.accessibilityRole === "button" && String(node.props.accessibilityLabel).startsWith("Sources and coverage"))!;
    expect(String(cue(catalogRead(true)).props.accessibilityLabel)).toContain("catalog partial");
    expect(String(cue(catalogRead(false, true)).props.accessibilityLabel)).toContain("catalog partial");
    expect(String(cue(catalogRead(false)).props.accessibilityLabel)).toContain("catalog live");
  });

  it.each([false, undefined])("renders every label-derived Overview count unknown when labels are %s", (labelsComplete) => {
    const catalogRow = sessionEntry("catalog-running", { status: "running", labels: {} });
    const directory = {
      entries: [catalogRow], status: "ready" as const, live: false, lastUpdatedAt: 1, error: null,
      staleReason: null, pages: 1, includeArchived: false, source: "catalog" as const,
      labelsComplete, inventoryComplete: true,
    };
    const global = overview({ plan, jira: read }, { tab: "Portfolio", entries: [catalogRow], directory, scoped: false, query: "all" });
    expect(String(tile(global, "In progress").props.accessibilityLabel)).toContain("In progress: Unknown");
    expect(String(tile(global, "Needs attention").props.accessibilityLabel)).toContain("Needs attention: Unknown");
    expect(String(tile(global, "Epics").props.accessibilityLabel)).toContain("Epics: Unknown");
    expect(meta(global)).toContain("Host sessions: 1 session · 1 running");
    expect(text(global)).toContain("epic attribution unknown");
    // The epic row still has recorded Jira facts, but its session link count is unknown.
    expect(elements(global).some((node) => String(node.props.accessibilityLabel).includes("Sessions unknown · shared catalog rows carry no labels"))).toBe(true);

    const scoped = overview({ plan, jira: read }, { tab: "Portfolio", entries: [], directory, scoped: true, epicScoped: true });
    expect(meta(scoped)).toContain("Sessions in this scope: unknown");
    expect(meta(scoped)).not.toContain("0 sessions");
    expect(String(tile(scoped, "In progress").props.accessibilityLabel)).toContain("In progress: Unknown");
    const active = overview({ plan, jira: read }, { tab: "Portfolio", entries: [], directory, scoped: true, epicScoped: true, query: "active" });
    expect(text(active)).toContain("Session attribution is unknown");
    expect(text(active)).toContain("Session attribution unknown for this filter");
    expect(text(active)).not.toContain("No epics in this group.");
  });

  it.each(["active", "review"])("keeps the filtered %s count unavailable when session attribution is unknown", (query) => {
    const catalogRow = sessionEntry("catalog-running", { status: "running", labels: {} });
    const directory = {
      entries: [catalogRow], status: "ready" as const, live: false, lastUpdatedAt: 1, error: null,
      staleReason: null, pages: 1, includeArchived: false, source: "catalog" as const,
      labelsComplete: false, inventoryComplete: true,
    };
    const tree = overview({ plan, jira: read }, { tab: "Portfolio", entries: [catalogRow], directory, scoped: true, epicScoped: true, query });
    expect(text(tree)).toContain("Filtered count unavailable");
    expect(text(tree)).not.toMatch(/\d+ of \d+ shown/);
    expect(text(tree)).toContain("Session attribution unknown for this filter");
  });

  it("distinguishes live, partial, snapshot and unavailable catalog cues", () => {
    const cue = (catalog: WorkCatalogRead, directory = { entries: [], status: "ready" as const, live: false, lastUpdatedAt: 1, error: null,
      staleReason: null, pages: 1, includeArchived: false, source: "catalog" as const, inventoryComplete: true, labelsComplete: false }) =>
      elements(overview({ plan, jira: read }, { tab: "Portfolio", scoped: true, catalog, directory }))
        .find((node) => node.props.accessibilityRole === "button" && String(node.props.accessibilityLabel).startsWith("Sources and coverage"))!;
    expect(String(cue(catalogRead(false)).props.accessibilityLabel)).toContain("catalog live");
    expect(String(cue(catalogRead(false, false, { sourceAsOf: null })).props.accessibilityLabel)).toContain("catalog partial");
    expect(String(cue(catalogRead(false), { entries: [], status: "ready", live: false, lastUpdatedAt: 1, error: null, staleReason: null,
      pages: 1, includeArchived: false, source: "catalog", inventoryComplete: false, labelsComplete: false }).props.accessibilityLabel)).toContain("catalog partial");
    expect(String(cue(catalogRead(false, false, { nativeMode: "snapshot" })).props.accessibilityLabel)).toContain("catalog snapshot");
    expect(String(cue(catalogRead(false, false, { nativeMode: "catalog", viewSource: "snapshot" })).props.accessibilityLabel)).toContain("catalog snapshot");
    expect(String(cue(catalogRead(false, false, { nativeMode: "unavailable" })).props.accessibilityLabel)).toContain("catalog unavailable");
  });

  it("retains native content when Jira is unavailable and never treats idle as task completion", () => {
    const tree = overview({ plan }, { tab: "Portfolio", scoped: true }); const visible = text(tree);
    expect(visible).toContain("1 session"); expect(meta(tree)).toContain("Sessions in this scope: 1 session · 0 running");
    expect(visible).toContain("Epic status unknown"); expect(visible).toContain("Progress unavailable");
    expect(visible).toContain("Jira records not captured");
    expect(elements(overview({ plan }, { tab: "Portfolio", scoped: true })).some((node) => node.props.accessibilityLabel === "Sources and coverage · Jira not connected")).toBe(true);
  });
  it("opens a pending permission ahead of routine activity without answering it", () => {
    const onOpen = vi.fn();
    const question = sessionEntry("question", { needsInput: true, pendingPermissionCount: 0 });
    const permission = sessionEntry("permission", { needsInput: true, pendingPermissionCount: 1 });
    const tree = overview({}, { onOpen, entries: [question, permission], scoped: false });
    const target = elements(tree).find(e => String(e.props.accessibilityLabel).startsWith("Open session waiting for input"))!;
    expect(text(tree)).toContain("1 more waiting in Inbox");
    (target.props.onPress as () => void)();
    expect(onOpen).toHaveBeenCalledWith(permission);
  });
  it("starts Mission Control with supervision and keeps report links in Portfolio", () => {
    const onTab = vi.fn(), setQuery = vi.fn();
    const tree = overview({ plan, jira: read }, { onTab, setQuery, scoped: false });
    expect(tile(tree, "Epics")).toBeUndefined();
    expect(text(tree)).not.toContain("ASMA-8190");
    expect(text(tree)).toContain("Keeper · Unknown");
    const press = (node: ReactNode, name: string) => (elements(node).find(e => String(e.props.accessibilityLabel).startsWith(name))!.props.onPress as () => void)();
    const portfolio = overview({ plan, jira: read }, { tab: "Portfolio", onTab, setQuery, scoped: false });
    press(portfolio, "Open inbox"); expect(onTab).toHaveBeenLastCalledWith("Inbox");
    press(portfolio, "Open decisions"); expect(onTab).toHaveBeenLastCalledWith("Decisions");
    press(portfolio, "Open Tokenomics role usage"); expect(onTab).toHaveBeenLastCalledWith("Tokenomics");
    expect(text(portfolio)).toContain("Portfolio");
  });
  it("lists the historical selection's epics only in an unscoped portfolio and keeps ad-hoc sessions as inventory", () => {
    const entries = [sessionEntry("idle", { status: "idle", labels: { epic: "ASMA-8539" } }), sessionEntry("loose", { status: "running" })];
    const tree = overview({ plan, jira: read }, { tab: "Portfolio", entries, query: "all", contextLabel: undefined });
    const visible = text(tree);
    expect(visible).toContain("All projects"); expect(visible).not.toMatch(/\d+ of \d+ shown/);
    expect(visible).toContain("2 sessions · 1 running · 1 epic unknown");
    expect(meta(tree)).toContain("Host sessions: 2 sessions · 1 running"); expect(meta(tree)).toContain("1 with an unknown epic stay in Sessions.");
    expect(visible).not.toContain("Unassigned / ad-hoc");
    const phoneTree = overview({ plan, jira: read }, { tab: "Portfolio", entries, query: "all", contextLabel: undefined, compact: true }); const phone = text(phoneTree);
    // Scope and the exact read stay in the meta label and Sources and coverage; host status lives only in the top-bar Native pill.
    expect(phone).not.toContain("kontord"); expect(phone).not.toContain("Last inventory read ");
    expect(meta(phoneTree)).toContain("Global overview, available without kontord."); expect(meta(phoneTree)).toContain("Last inventory read ");
    expect(phone).not.toContain("Live"); expect(phone).not.toContain("Not live"); expect(visible).not.toContain("Live host subscription"); expect(visible).not.toContain("Not live");
    expect(phone).toContain("2 sessions · 1 running · 1 epic unknown · inventory completeness Unknown");
    expect(phone).not.toContain("Native sessions come from this host"); expect(phone).not.toContain("Host sessions:");
    expect(visible).toContain("ASMA-8190"); expect(visible).toContain("Plan not captured"); expect(visible).not.toContain("captured tasks remain available");
    expect(visible).toContain("13 / 17 captured tasks done");
    const inspect = elements(tree).find((node) => String(node.props.accessibilityLabel).startsWith("ASMA-8190. Plan not captured"))!;
    const onEpicTab = vi.fn(); const again = overview({ plan, jira: read }, { tab: "Portfolio", entries, onEpicTab, query: "all" });
    (elements(again).find((node) => node.props.accessibilityLabel === inspect.props.accessibilityLabel)!.props.onPress as () => void)();
    expect(onEpicTab).toHaveBeenCalledWith("Board", "ASMA-8190", null);
  });
});

describe("Mission Control evidence", () => {
  const records: SourceRead = { ...read, source: { ...read.source, kind: "decisions", id: "choices" },
    jiraHistory: null, records: { teams: [], delivery: [], decisions: [
      { id: "d1", title: "Choose a release", state: "open", owner: "Operator", detail: "Review both routes", url: "https://example.org/request" },
    ] } };
  it("distinguishes the role and task from the model, even on a plain title", () => {
    const tree = overview({}, { entries: [sessionEntry("plain", { title: "Plain", labels: { "kontor.role": "QA", "asma.task": "ASMA-9001" } })] });
    expect(text(tree)).toContain("ASMA-9001 · QA");
    expect(text(overview({}))).toContain("Role unknown");
    expect(text(tree)).not.toMatch(/\b0 recorded/);
  });
  it("keeps missing deadlines and Keeper evidence explicit, links to the exact decision", () => {
    const onExternalLink = vi.fn();
    const tree = overview({ choices: records }, { onExternalLink });
    const body = text(tree);
    for (const s of ["Operator", "Review both routes", "Deadline unknown", "Keeper · Unknown"]) expect(body).toContain(s);
    const action = elements(tree).find(x => x.props.accessibilityLabel === "Open decision source: Choose a release")!;
    (action.props.onPress as () => void)();
    expect(onExternalLink).toHaveBeenCalledWith("https://example.org/request");
  });
  it("keeps the epic filter on Portfolio and exposes the three qualified Portfolio sub-tabs", () => {
    const setQuery = vi.fn();
    const tree = overview({}, { tab: "Portfolio", query: "review", setQuery });
    expect(tile(tree, "Needs attention").props.accessibilityState).toEqual({ selected: true });
    expect(elements(tree).find(x => x.props.accessibilityLabel === "Delivery")).toBeDefined();
    expect(elements(tree).find(x => x.props.accessibilityLabel === "Capacity & cost")).toBeDefined();
    expect(elements(tree).find(x => x.props.accessibilityLabel === "Effort & effectiveness")).toBeDefined();
    expect(elements(tree).find(x => x.props.accessibilityLabel === "Portfolio views")).toBeDefined();
  });
});
it("shows only source-matched deadlines and actual Keeper measurements", () => {
  const choices: SourceRead = { ...read, source: { ...read.source, id: "choices", kind: "decisions" },
    jiraHistory: null, records: { teams: [], delivery: [], decisions: [
      { id: "a", title: "Undated", state: "open" }, { id: "b", title: "Time sensitive", state: "open" },
    ] } };
  const page = overview({ choices }, { missionEvidence: {
    deadlines: new Map([["choices", new Map([["b", "2026-12-30T10:00:00+01:00"]])]]),
    keeper: { pending: 4, refused: 1, asOf: "2026-12-30T08:31:00Z" },
  } });
  expect(text(page)).toContain("Time sensitive");
  expect(text(page)).toContain("Due " + new Date("2026-12-30T09:00Z").toLocaleString(undefined, { dateStyle: "short", timeStyle: "short" }) + " local");
  expect(text(page)).toContain("Keeper · 4 pending · 1 refused");
});

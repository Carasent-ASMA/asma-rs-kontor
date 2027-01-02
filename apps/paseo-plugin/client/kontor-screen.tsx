import { ComposerChipsCard } from "./composer-chips";
import { ProjectSettings } from "./project-panel";
import { Capacity } from "./ai-capacity";
import { useCallback, useEffect, useMemo, useRef, useState, type Ref } from "react";
import type { PluginScreenProps } from "@getpaseo/plugin/client";
import { useAgents, useHosts } from "@getpaseo/plugin/client";
import { copyText, Icon, TextInput, useToast } from "@getpaseo/plugin/client/react-native";
import { KeyboardAvoidingView, Linking, Platform, Pressable, SafeAreaView, ScrollView, Settings, Text, View, type LayoutChangeEvent } from "react-native";
import { DEFAULT_ORGANIZATION_SETTINGS } from "../shared/organization";
import type { ReadSourceSummary } from "../shared/read-sources";
import { ControlHelpProvider } from "./control-help";
import { declaredScope } from "./session-organization";
import { useSessionFolder } from "./use-session-folder";
import { SessionsScreen } from "./sessions-screen";
import { SubagentScope } from "./session-subagents";
import { useOrganizationSettings } from "./use-organization-settings";
import { useKeyboardSettings } from "./use-keyboard-settings";
import { useBackShortcut } from "./keyboard-shortcuts";
import { KeyboardSettingsCard } from "./keyboard-settings-card";
import { useHostMonitorSettings } from "./use-host-monitor-settings";
import { HostMonitorSettingsCard } from "./host-monitor-settings-card";
import { DeskSetupSettingsCard } from "./desk-setup-settings-card";
import { WorkstreamAssignmentCard } from "./workstream-assignment-card";
import { LimitSwitchSettingsCard } from "./limit-switch";
import { TopicOfferSettingsCard } from "./topic-offer-settings";
import { FleetPage } from "./fleet-page";
import { MobileHideCard, HideSubagentsCard } from "./hide-subagents";
import { HideChatTabsCard } from "./hide-chat-tabs";
import { useReadSources } from "./use-read-sources";
import { useResponsibility } from "./use-responsibility";
import { useKontorStatus } from "./use-kontor-status";
import { kontordSentence } from "./kontord-copy";
import { KontordBanner } from "./kontord-banner";
import { projectEpicKeys, sourceEpic, sourceInProject } from "./source-scope";
import { useSharedInventory } from "./shared-inventory";
import { useSessionRetirementProjection } from "./use-session-lifecycle";
import { emptyDirectoryState, type DirectoryEntry } from "./session-directory";
import { clearSessionFilterPatch, patchSessionView, readSessionView, sessionViewTransition } from "./session-view-store";
import { DeskPanel, initialDeskView } from "./pr-desk-panel";
import { initialMission } from "./mission-control";
import { DESTINATIONS, destinationLabel, primaryDestinations, INITIAL_ROUTE, contextHeading, goBack, hostNavigation, navigate, NO_SCOPE, readPageView, readRouteView, refreshSourceRevision, routeViewKey, sessionScopeKey, tabScope, writePageView, writeRouteView, type Destination, type KontorRoute } from "./navigation-state";
import { AnchoredMenu, MenuItem } from "./anchored-menu";
import { focusControl } from "./mobile-filters";
import { Action, CONTROL_HEIGHT, DisclosureChevron, IconButton, STRIP_FRAME, STRIP_TEXT, type Colors } from "./page-controls";
import { fitViews, lastHeaderWidths, VIEW_GAP, VIEWS_INSET } from "./view-fit";
import { outlineFrame } from "./session-status-ink";
import { ReadOnlyPage } from "./read-only-pages";
import { DEFAULT_PLAN_VIEW } from "./plan-reader";
import { DEFAULT_TEAMS_VIEW } from "./teams-source-page";
import { initialLookup } from "./source-lookup";
import { OrganizationSettingsPage } from "./organization-settings-page";
import { openCreatedSession, openTakeoverSuccessor, openHandOff, openSessionById, pendingHandOffHost, withdrawHandOff } from "./session-actions";
import { confirmedEpic, jiraCapture, jiraIssueUrl, withJiraCapture } from "./page-data";
import { linkedPlans } from "./navigation-state";
import { GraphPage } from "./graph-page";
import { contextPlanSources, resolveContextPlan, refreshContextSource } from "./navigation-state";
import { NativeFreshnessPill } from "./native-freshness";
import { useGoalRows } from "./goal-store";
import { useSessionDirectory } from "./use-session-directory";
import { useInstallations } from "./installations";
import { openSessionServer, selectSessionServer, serverName, ServerChoices, useSessionServer } from "./session-server";
import { StartSwitchSheet, SWITCH_SHEET, useStartSwitch } from "./start-switch-sheet";
import type { LeadSource } from "./new-lead-source";
import { switchViewPatch, type SwitchView } from "./session-state-shortcuts";
import { configureRecentStorage } from "./recent-sessions";
import { configureSessionGroupOrderStorage } from "./session-group-order";
import { deviceProfileStorage } from "./viewer-profile";
import { resolvePlanLink, safeHttpsUrl } from "./plan-links";
import { declaredPlanWorkstream, planWorkstreamMappings } from "./plan-workstreams";
import { taskTeamReader } from "./task-team-source";
import { TokenomicsPage } from "./tokenomics-page";
import { tokenomicsQuerySchema } from "../shared/tokenomics";
import { appearanceColors } from "./kontor-appearance";
import { DEFAULT_PORTFOLIO_VIEW, type PortfolioPageView } from "./overview-page";
import { useLiveDashboardEvidence } from "./use-live-dashboard";

// One device store; Recent uses a separate key for each host and the group order is shared by every server on the device.
configureRecentStorage(deviceProfileStorage(() => ({ platform: Platform.OS, settings: Settings })));
configureSessionGroupOrderStorage(deviceProfileStorage(() => ({ platform: Platform.OS, settings: Settings })));

/** The desktop views shown before the header is measured. */
const USUAL_DESKTOP = 6;
/** Below this row width Return shows one word, or the project control could not keep all controls on one line. */
const FULL_RETURN_ROW = 560;
const initialOverview = { desk: initialDeskView, projectLimit: 3, mission: initialMission, portfolio: DEFAULT_PORTFOLIO_VIEW };
const ICONS: Partial<Record<Destination, string>> = { Sessions: "List", Overview: "Compass", Portfolio: "LayoutDashboard", Plan: "BookOpen", Board: "Columns3", Graph: "GitBranch", Delivery: "GitPullRequest" };
/** Exact sources a page demands; Sessions reads none and never triggers Markdown, a graph or records. */
export function demandedSourceIdsFor(route: Pick<KontorRoute, "tab" | "sourceId">, sources: readonly ReadSourceSummary[], associationIds: readonly string[] | null): string[] {
  if (route.tab === "Plan" || route.tab === "Board" || route.tab === "Graph") return [...new Set([route.sourceId, ...(associationIds ?? [])].filter((id): id is string => id !== null))];
  if (route.tab === "Overview" || route.tab === "Portfolio" || route.tab === "Search" || route.tab === "Delivery" || route.tab === "Decisions" || route.tab === "AI teams & sessions") return sources.map((source) => source.id);
  return [];
}
type ScreenProps = PluginScreenProps & { teamPills?: boolean; webPills?: boolean; mobileClient?: import("@getpaseo/plugin/client").PluginClientContext };
export function KontorScreen(props: ScreenProps) {
  // Remount all host-local hooks on a host switch; routes remain host-scoped.
  return <HostScreen key={props.host.id} {...props} />;
}
/** Stable empty inputs: retirement is a Sessions read, so other pages must not recompute or read it. */
const NO_SESSION_ENTRIES: readonly DirectoryEntry[] = [];
const NO_SESSION_DIRECTORY = emptyDirectoryState();

function HostScreen(props: ScreenProps) {
  const { host, layout } = props;
  const hosts = useHosts();
  const selectedServer = useSessionServer();
  const remote = selectedServer && selectedServer !== host.id ? selectedServer : null;
  const remoteKontor = useInstallations().has(remote ?? "");
  const multiple = hosts.length > 1;
  const hostStatus = hosts.find((candidate) => candidate.serverId === host.id)?.status ?? "offline";
  const organization = useOrganizationSettings();
  const saved = organization.state.status === "ready" ? organization.state.values : DEFAULT_ORGANIZATION_SETTINGS;
  const colors = appearanceColors(props.theme.colors, saved.appearance);
  const keyboard = useKeyboardSettings();
  const hostMonitor = useHostMonitorSettings();
  // A normal entry asks for Overview: draw it at once instead of a remembered Sessions
  // route whose archive-inclusive scope would start a walk that Overview then narrows.
  const [route, setRoute] = useState(() => props.params.tab === "Overview" ? { ...INITIAL_ROUTE } : hostNavigation(host.id).route);
  const [sessionsRevision, setSessionsRevision] = useState(0);
  const [menu, setMenu] = useState<"more" | "context" | "switch" | null>(null);
  // Attach summary's New lead opens the switcher's New lead with that source pinned; any other open starts clean.
  const [leadSource, setLeadSource] = useState<LeadSource | null>(null);
  useEffect(() => { if (menu !== "switch") setLeadSource(null); }, [menu]);
  const [pickerQuery, setPickerQuery] = useState("");
  const [rootSize, setRootSize] = useState({ width: 0, height: 0 });
  const rootRef = useRef<View | null>(null), moreRef = useRef<View | null>(null), tabRef = useRef<View | null>(null), contextRef = useRef<View | null>(null), switchRef = useRef<View | null>(null);
  const [query, setQuery] = useState(() => readRouteView(host.id, route).query);
  // The Teams page is controlled by its view in the navigation store, which does not render by itself.
  const [, setTeamsViewRevision] = useState(0);
  // One shared inventory adapter feeds Sessions, Overview, Search, Activity, Board/Graph links,
  // project/workspace selectors and Start/Switch; no view enumerates native state on its own.
  // Sessions always requests the archive-inclusive inventory for its retention projection; the
  // Sessions view filters membership itself, and other pages read ordinary sessions only.
  const inventory = useSharedInventory({ hostId: host.id, hostStatus, includeArchived: route.tab === "Sessions" });
  const native = inventory.directory;
  const sourceState = useReadSources(host.id, hostStatus);
  const workCatalog = inventory.catalog;
  const responsibility = useResponsibility(host.id, hostStatus);
  // kontord is optional: its line never changes the native host status, and Sessions never waits for it.
  const kontorStatus = useKontorStatus(host.id, hostStatus);
  const kontord = kontordSentence(kontorStatus);
  // Every page reads one epic per session: the Jira capture rides on the entries, never written to native.
  // Reads refresh every 30 s with a new read time; rebuild only when a ready capture's content changes, so rows keep their identity.
  const captureRevisions = Object.values(sourceState.reads).flatMap((read) => read.source.kind === "jira" && read.status === "ready" ? [`${read.source.id}@${read.revision}`] : []).sort().join(" ");
  const jira = useMemo(() => jiraCapture(Object.values(sourceState.reads)), [captureRevisions]);
  const linked = useMemo(() => new WeakMap<DirectoryEntry, DirectoryEntry>(), [jira]);
  const directory = useMemo(() => ({ refresh: native.refresh, retry: native.retry, state: { ...native.state, entries: withJiraCapture(native.state.entries, jira, linked) } }),
    [native.refresh, native.retry, native.state, jira, linked]);
  const folder = useSessionFolder(host.id, saved.projectLibrary, route.folderId, directory.state);
  const projectEpics = useMemo(() => projectEpicKeys(route.projectId, directory.state.entries), [route.projectId, directory.state.entries]);
  const taskTeams = useMemo(() => taskTeamReader(sourceState.sources, sourceState.teamsSnapshots), [sourceState.sources, sourceState.teamsSnapshots]);
  const workspaces = inventory.workspaces;
  const planMappings = useMemo(() => planWorkstreamMappings(sourceState.sources, sourceState.reads, directory.state.entries,
    workspaces.entries.map((workspace) => ({ id: workspace.id, name: workspace.title ?? workspace.name, projectKey: workspace.projectId, projectName: workspace.projectCustomName ?? workspace.projectDisplayName })), saved.displayMappings, saved.planAssociations, sourceState.registry),
    [sourceState.sources, sourceState.reads, directory.state.entries, workspaces.entries, saved.displayMappings, saved.planAssociations, sourceState.registry]);
  // New session starts on the desk of the project or epic context the sheet was opened in.
  const switchScope = useMemo(() => {
    const epic = route.epicKey?.trim().toLocaleLowerCase();
    const projectId = route.projectId ?? (epic ? workspaces.entries.find((workspace) => saved.displayMappings[`workspace:${workspace.id}`]?.epic?.trim().toLocaleLowerCase() === epic)?.projectId : undefined);
    return projectId ? { projectId } : {};
  }, [route.projectId, route.epicKey, workspaces.entries, saved.displayMappings]);
  const presentation = sourceState.error && !sourceState.available
    ? { ...organization, state: { ...organization.state, status: "error" as const, error: "Plugin source service unavailable; organization preferences are not current." } }
    : organization;
  const toast = useToast();
  const visit = useCallback((patch: Partial<KontorRoute>, queryOverride?: string, prepare?: (next: KontorRoute) => void) => {
    const next = navigate(host.id, patch);
    if (queryOverride !== undefined) writeRouteView(host.id, next, { query: queryOverride, offset: 0 });
    prepare?.(next);
    setRoute({ ...next }); setQuery(readRouteView(host.id, next).query); setMenu(null);
  }, [host.id]);
  // Ordinary entry is a navigation event. Subsequent tab choices stay put until the next open.
  const showOverview = () => visit(INITIAL_ROUTE);
  const bareEntry = Object.keys(props.params).length === 0;
  useEffect(() => {
    if (bareEntry || props.params.tab === "Overview") showOverview();
  }, [host.id, bareEntry, props.params.tab, props.params.at]);
  // Paseo opens Kontor with tab=Overview. Keep the sidebar selection on that normal entry.
  // A plan, switch sheet or accepted handoff explicitly requests this installation.
  useEffect(() => {
    if (remote && (props.params.tab === "Plan" || props.params.sheet === SWITCH_SHEET)) {
      selectSessionServer(host.id);
    }
  }, [host.id, props.params.tab, props.params.sourceId, props.params.agentId, props.params.sheet, props.params.at]);
  // Only an explicit list request replaces the Sessions filters.
  const showView = (view: SwitchView, projectId: string | null = null) => visit({ tab: "Sessions", ...NO_SCOPE, projectId, folderId: view.folderId }, undefined, (next) => {
    const scope = sessionScopeKey(host.id, next);
    const current = readSessionView(scope);
    patchSessionView(scope, sessionViewTransition(current, switchViewPatch(current, view)));
    // Sessions keeps a local view snapshot, so the same route must read the replacement too.
    setSessionsRevision((revision) => revision + 1);
  });
  useEffect(() => {
    if (props.params.tab === "Plan") visit({ tab: "Plan", projectId: null, epicKey: null, sourceId: props.params.sourceId ?? null, originAgentId: props.params.agentId ?? null });
  }, [props.params.tab, props.params.sourceId, props.params.agentId, visit]);
  // `at` makes each Command Center request a new URL, so the sheet reopens while the screen stays mounted.
  useEffect(() => {
    if (props.params.sheet === SWITCH_SHEET) setMenu("switch");
  }, [props.params.sheet, props.params.at]);
  // A composer popover hands its open to this screen by a one-shot key. A used, replaced or foreign key opens
  // nothing and says nothing: this screen is already where to choose again. A sidebar tile also names the host it
  // showed, so a screen opened on another host browses that host's sessions instead of swallowing the tile as stale.
  useEffect(() => {
    const shownHostId = props.params.handoffHost;
    if (props.params.target && shownHostId && shownHostId !== host.id && pendingHandOffHost(props.params.target) === shownHostId) {
      withdrawHandOff(props.params.target);
      selectSessionServer(shownHostId);
      return;
    }
    const result = openHandOff({ hostId: host.id, key: props.params.target, entries: directory.state.entries, navigation: props.navigation, onOverview: showOverview, onView: showView });
    if (result?.ok && remote) selectSessionServer(host.id);
    if (result && !result.ok && result.reason !== "stale") toast.error(result.message);
  }, [props.params.target, props.params.handoffHost]);
  useEffect(() => {
    if (routeViewKey(hostNavigation(host.id).route) !== routeViewKey(route)) return;
    const resolved = resolveContextPlan(route, sourceState.sources, sourceState.reads, route.originAgentId ? saved.planAssociations[route.originAgentId] ?? [] : null, projectEpics);
    if (resolved.sourceId && resolved.sourceId !== route.sourceId) {
      const next = refreshContextSource(host.id, resolved.sourceId, resolved.sourceRevision);
      setRoute(next); setQuery(readRouteView(host.id, next).query); return;
    }
    const revision = route.sourceId ? sourceState.sources.find((source) => source.id === route.sourceId)?.expectedSha256 ?? sourceState.reads[route.sourceId]?.revision ?? null : null;
    if (revision !== route.sourceRevision) {
      const next = refreshSourceRevision(host.id, revision);
      setRoute(next); setQuery(readRouteView(host.id, next).query);
    }
  }, [host.id, route, sourceState.sources, sourceState.reads, saved.planAssociations, projectEpics]);
  const projects = useMemo(() => {
    const names = new Map(workspaces.projects.map((project) => [project.projectId, project.projectCustomName ?? project.projectDisplayName]));
    for (const entry of directory.state.entries) if (entry.projectKey && !names.has(entry.projectKey)) names.set(entry.projectKey, entry.projectName ?? entry.projectKey);
    for (const workspace of workspaces.entries) if (!names.has(workspace.projectId)) names.set(workspace.projectId, workspace.projectCustomName ?? workspace.projectDisplayName);
    return [...names];
  }, [directory.state.entries, workspaces.entries, workspaces.projects]);
  const projectRoots = useMemo(() => new Map([...workspaces.entries.map((workspace) => [workspace.projectId, workspace.projectRootPath] as const), ...workspaces.projects.map((project) => [project.projectId, project.projectRootPath] as const)]), [workspaces.entries, workspaces.projects]);
  const selectedPlan = route.sourceId ? sourceState.sources.find((source) => source.id === route.sourceId && source.kind === "plan") : undefined;
  const scopedEpic = selectedPlan ? sourceEpic(selectedPlan, sourceState.reads[selectedPlan.id]) : route.epicKey;
  const goalEntries = useGoalRows(directory.state.entries, hostStatus === "online", directory.state.live && directory.state.inventoryComplete === true);
  const entries = useMemo(() => goalEntries.filter((entry) => (route.projectId === null || entry.projectKey === route.projectId)
    && (selectedPlan ? saved.planAssociations[entry.id]?.includes(selectedPlan.id) || scopedEpic !== null && declaredScope(entry, saved.displayMappings).epic?.toUpperCase() === scopedEpic
      : scopedEpic === null || declaredScope(entry, saved.displayMappings).epic?.toUpperCase() === scopedEpic)),
    [goalEntries, route.projectId, scopedEpic, selectedPlan, saved.planAssociations, saved.displayMappings]);
  const sourcesInContext = sourceState.sources.filter((source) => sourceInProject(source, sourceState.reads[source.id], route.projectId, projectEpics)
    && (source.kind === "jira" || (scopedEpic === null || sourceEpic(source, sourceState.reads[source.id]) === scopedEpic)
      && ((route.tab !== "Overview" && route.tab !== "Portfolio") || route.sourceId === null || source.id === route.sourceId || (source.kind !== "plan" && scopedEpic !== null))));
  const associationIds = route.originAgentId ? linkedPlans(saved.planAssociations, route.originAgentId, new Set(sourceState.sources.filter((source) => source.kind === "plan").map((source) => source.id))) : null;
  const linkedContext = ["Plan", "Graph", "Board"].includes(route.tab) && associationIds !== null;
  const sources = linkedContext ? sourcesInContext.filter((source) => source.kind !== "plan" || associationIds!.includes(source.id)) : sourcesInContext;
  const reads = Object.fromEntries(Object.entries(sourceState.reads).filter(([id]) => sources.some((source) => source.id === id)));
  // Read-only retention is a Sessions projection over the shared archive-inclusive directory and the
  // already-read source/receipt evidence. Other pages neither read nor project it.
  const projecting = route.tab === "Sessions";
  const retirement = useSessionRetirementProjection(host.id, {
    entries: projecting ? directory.state.entries : NO_SESSION_ENTRIES,
    directory: projecting ? directory.state : NO_SESSION_DIRECTORY,
    sources: projecting ? sourcesInContext : undefined,
    reads: projecting ? sourceState.reads : undefined,
    associations: projecting ? saved.planAssociations : undefined,
    enabled: projecting,
  });
  // Pages demand exact reads for their own context: the selected plan and its linked associations on Plan,
  // Board and Graph; the context sources on the recorded and overview pages; none on Sessions.
  const demandedSourceIds = useMemo(() => demandedSourceIdsFor(route, sources, associationIds),
    [route.tab, route.sourceId, associationIds, sources]);
  const demandKey = demandedSourceIds.join("\u0000");
  useEffect(() => { sourceState.demand(demandedSourceIds); }, [demandKey]);
  const epics = [...new Set([...directory.state.entries.map(confirmedEpic), ...sourceState.sources.map((source) => sourceEpic(source, sourceState.reads[source.id]))].filter((key): key is string => key !== null))].sort();
  const projectName = folder ? folder.project?.name ?? null : route.projectId === null ? null : projects.find(([id]) => id === route.projectId)?.[1] ?? null;
  const projectLabel = route.epicKey ?? (!folder && route.projectId === null ? "All projects" : projectName ?? "Project unavailable");
  const heading = contextHeading(route, sourceState.sources, sourceState.reads, linkedContext ? associationIds : null, projectName, projectEpics, sourceState.error);
  const pickerPlans = contextPlanSources(linkedContext ? { ...route, epicKey: null, projectId: null } : route, sourceState.sources, sourceState.reads, linkedContext ? associationIds : null, projectEpics);
  const visitContext = (patch: Partial<KontorRoute>, queryOverride?: string) => {
    const candidate = { ...hostNavigation(host.id).route, ...patch };
    const resolved = resolveContextPlan(candidate, sourceState.sources, sourceState.reads, candidate.originAgentId ? saved.planAssociations[candidate.originAgentId] ?? [] : null, projectEpicKeys(candidate.projectId, directory.state.entries));
    visit({ ...patch, sourceId: resolved.sourceId, sourceRevision: resolved.sourceRevision }, queryOverride);
  };
  const selectSource = (sourceId: string, tab?: Destination) => {
    const source = sourceState.sources.find((candidate) => candidate.id === sourceId && candidate.kind === "plan");
    if (!source) return;
    // A global picker selection leaves the conversation's plan-association scope.
    visit({ ...(tab ? { tab } : {}), sourceId, sourceRevision: source.expectedSha256 ?? sourceState.reads[sourceId]?.revision ?? null,
      projectId: source.projectId, epicKey: sourceEpic(source, sourceState.reads[sourceId]),
      originAgentId: linkedContext && associationIds?.includes(sourceId) ? route.originAgentId : null });
  };
  const [widths, setWidths] = useState(lastHeaderWidths.current);
  // A hidden page measures zero; its last real width stays.
  const measured = (name: string, spare = 0) => (event: LayoutChangeEvent) => {
    const width = event.nativeEvent.layout.width && event.nativeEvent.layout.width + spare;
    if (!width) return;
    lastHeaderWidths.current = { ...lastHeaderWidths.current, [name]: width };
    setWidths((current) => current[name] === width ? current : { ...current, [name]: width });
  };
  const fitting = fitViews({ row: widths.row, tabs: DESTINATIONS.map((tab) => widths[`view:${tab}`]), more: widths.more, usual: USUAL_DESKTOP });
  const primary = layout.compact ? primaryDestinations(true, rootSize.width) : DESTINATIONS.slice(0, fitting);
  const overflow = primary.length < DESTINATIONS.length;
  // A window that grew until every view fits has no More button left to hold its menu.
  useEffect(() => { if (menu === "more" && !overflow) setMenu(null); }, [menu, overflow]);
  const tabPress = (tab: Destination) => {
    if (folder && tab === "Sessions") { setMenu(null); return; }
    visitContext({ tab, ...tabScope(host.id, tab) });
  };
  // Choosing in More takes away the item that had focus, so focus goes to where the chosen view now shows.
  const chosenInMore = useRef(false);
  useEffect(() => {
    if (!chosenInMore.current || menu) return;
    chosenInMore.current = false;
    focusControl(tabRef.current ?? moreRef.current);
  }, [menu, route.tab]);
  const toggle = (kind: "more" | "context" | "switch") => { setPickerQuery(""); setMenu(menu === kind ? null : kind); };
  const chooseServer = (id: string) => {
    setMenu(null);
    setPickerQuery("");
    openSessionServer(id, host.id);
  };
  const back = () => {
    if (remote) { chooseServer(host.id); return; }
    const next = goBack(host.id);
    setRoute({ ...next }); setQuery(readRouteView(host.id, next).query); setMenu(null);
  };
  useBackShortcut(keyboard.state.status === "ready" ? keyboard.state.values.backShortcut : "off", layout.platform === "web", rootRef, () => !!remote || hostNavigation(host.id).back.length > 0, back);
  const setSearch = (value: string) => { writeRouteView(host.id, route, { query: value, offset: 0 }); setQuery(value); };
  const open = (entry: (typeof entries)[number]) => {
    const result = openSessionById({ entries: entry.archivedAt === null ? directory.state.entries : [entry], id: entry.id, serverId: host.id, navigation: props.navigation });
    if (!result.ok) toast.error(result.message);
  };
  const openExternalLink = (target: string) => {
    const url = safeHttpsUrl(target);
    if (!url) { toast.error("This source link is not a valid HTTPS URL without credentials."); return; }
    void Linking.openURL(url).catch(() => toast.error("This device could not open the source link."));
  };
  // No file export exists in the plugin SDK; copying is the export, and a refusal says so.
  const copy = (text: string, what: string) => {
    void copyText(text).then(() => toast.show(`${what} copied`), () => toast.error(`${what} not copied: the clipboard is unavailable or denied on this device.`));
  };
  const openDocumentLink = (target: string) => {
    if (!selectedPlan) { toast.error("The selected plan source is unavailable."); return; }
    const linkedSources = associationIds ? sourceState.sources.filter((source) => associationIds.includes(source.id)) : sourceState.sources;
    const link = resolvePlanLink(target, selectedPlan, linkedSources, directory.state.entries);
    if (link.kind === "source") selectSource(link.id, "Plan");
    else if (link.kind === "session") { const entry = directory.state.entries.find((entry) => entry.id === link.id); if (entry) open(entry); }
    else if (link.kind === "url") openExternalLink(link.url);
    else toast.error(link.reason);
  };
  const conversationReturn = route.originAgentId && props.navigation ? <Action label={!layout.compact && widths.row !== undefined && widths.row < FULL_RETURN_ROW ? "Return" : "Return to conversation"} accessibilityLabel="Return to conversation" colors={colors} disabled={!directory.state.entries.some((entry) => entry.id === route.originAgentId)} onPress={() => { const entry = directory.state.entries.find((candidate) => candidate.id === route.originAgentId); if (entry) open(entry); }} /> : null;
  const canGoBack = hostNavigation(host.id).back.length > 0;
  // Desktop keeps Back in place, disabled when there is nowhere to go, so the project control beside it never moves.
  const backButton = <IconButton label="Back" icon="ChevronLeft" colors={colors} disabled={!canGoBack} onPress={back} />;
  let contextKind: "Project" | "Epic" | "Plan" | null = null;
  if (folder || route.projectId) contextKind = "Project";
  if (route.epicKey) contextKind = "Epic";
  if (route.sourceId || heading.plan) contextKind = "Plan";
  const sessionScopeLabel = route.tab === "Sessions" && contextKind === "Plan" ? route.epicKey ? "Epic sessions" : route.projectId ? "Project sessions" : "All sessions" : null;
  const contextPicker = <ContextPicker server={multiple ? serverName(hosts, host.id, host.label) : undefined} ref={contextRef} label={heading.title} epicKey={heading.key} projectLabel={!folder && route.projectId === null ? "All projects" : `Project: ${projectName ?? "unavailable"}`} kind={contextKind} sessionScopeLabel={sessionScopeLabel} compact={layout.compact} expanded={menu === "context"} colors={colors} onPress={() => toggle("context")} />;
  const switchTrigger = layout.compact
    ? <IconButton ref={switchRef} label="Start or switch session" icon="History" colors={colors} expanded={menu === "switch"} onPress={() => toggle("switch")} />
    : <Action ref={switchRef} small colors={colors} icon="History" label="Start or switch" accessibilityLabel="Start or switch session" expanded={menu === "switch"} onPress={() => toggle("switch")} />;
  const freshness = <NativeFreshnessPill state={directory.state} hostStatus={hostStatus} hostLabel={host.label} colors={colors} />;
  const moreActive = !primary.includes(route.tab);
  const navigationItems = <>
      {primary.map((tab) => <Action key={tab} tab stacked={layout.compact} colors={colors} icon={ICONS[tab]} label={destinationLabel(tab)} selected={route.tab === tab} ref={route.tab === tab ? tabRef : undefined} width={layout.compact ? undefined : widths[`view:${tab}`]} onPress={() => tabPress(tab)} />)}
      {overflow ? <Action ref={moreRef} width={layout.compact ? undefined : widths.more} stacked={layout.compact} colors={colors} icon="Ellipsis" label="More" trailing={layout.compact ? undefined : <DisclosureChevron open={menu === "more"} colors={colors} />} accessibilityLabel={`More Kontor views${moreActive ? `, current: ${destinationLabel(route.tab)}` : ""}`} expanded={menu === "more"} selected={moreActive} onPress={() => toggle("more")} /> : null}
    </>;
  // Desktop tabs on a line of their own, and a compact bottom bar.
  const navigation = layout.compact
    ? <View accessibilityRole="tablist" accessibilityLabel="Kontor views" style={{ flexDirection: "row", borderTopWidth: 1, borderColor: colors.border, backgroundColor: colors.surface0, gap: 2, paddingHorizontal: 6, paddingTop: 5, paddingBottom: 6 }}>{navigationItems}</View>
    : <View accessibilityRole="tablist" accessibilityLabel="Kontor views">
      <ScrollView horizontal showsHorizontalScrollIndicator={false} contentContainerStyle={{ flexDirection: "row", alignItems: "center", gap: VIEW_GAP, paddingLeft: VIEWS_INSET }}>{navigationItems}</ScrollView>
    </View>;
  const needle = pickerQuery.trim().toLocaleLowerCase();
  const matches = (...values: (string | null | undefined)[]) => !needle || values.some((value) => value?.toLocaleLowerCase().includes(needle));
  const boundEpics = new Set(sourceState.sources.filter((source) => source.kind === "plan").map((source) => sourceEpic(source, sourceState.reads[source.id])));
  const planSources: Record<string, string[]> = {};
  for (const source of sourceState.sources) {
    const key = source.kind === "plan" ? (sourceEpic(source, sourceState.reads[source.id]))?.toLocaleUpperCase() : undefined;
    if (key) (planSources[key] ??= []).push(source.id);
  }
  const planChoices = pickerPlans.filter((source) => matches(source.title, sourceEpic(source, sourceState.reads[source.id]), declaredPlanWorkstream(source, sourceState.reads[source.id])));
  const epicChoices = linkedContext ? [] : epics.filter((epicKey) => !boundEpics.has(epicKey) && matches(epicKey));
  const projectChoices = linkedContext ? [] : projects.filter(([id, name]) => matches(name, id));
  const group = (label: string) => <Text key={`group:${label}`} style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16, fontWeight: "600", letterSpacing: 0.4, paddingHorizontal: 10, paddingTop: 8, paddingBottom: 3 }}>{label.toLocaleUpperCase()}</Text>;
  const overview = () => readPageView(host.id, route, initialOverview);
  const updateOverview = (patch: Partial<typeof initialOverview>) => writePageView(host.id, route, { ...overview(), ...patch });
  const [, setPortfolioRevision] = useState(0);
  const portfolioView: PortfolioPageView = { ...DEFAULT_PORTFOLIO_VIEW, ...(overview().portfolio ?? {}) };
  const live = useLiveDashboardEvidence({
    hostId: host.id, online: hostStatus === "online", selection: portfolioView.selection,
    enabled: route.tab === "Portfolio" || route.tab === "Overview", includePrevious: route.tab === "Portfolio",
  });
  const liveKeeper = live.current?.keeper;
  const liveMissionEvidence = live.current && liveKeeper?.available ? {
    keeper: {
      pending: liveKeeper.prs.filter((pr) => pr.pending !== null || pr.ownerAsk !== null).length,
      refused: liveKeeper.prs.filter((pr) => pr.pending?.refused === true).length,
      asOf: liveKeeper.stateTime ?? live.current.sources.find((source) => source.id === "keeper")?.asOf ?? live.current.readAt,
    },
  } : undefined;
  const unscoped = !folder && route.projectId === null && route.epicKey === null && route.sourceId === null;
  let sourceChoiceNote = "No plan sources configured. Native project selection remains available.";
  if (sourceState.loading) sourceChoiceNote = "Reading plan sources…";
  else if (sourceState.error) sourceChoiceNote = "Plan sources unavailable. Native project selection remains available.";
  const menus = menu === "more" && overflow ? <AnchoredMenu testID="kontor-more-menu" anchor={moreRef} root={rootRef} rootSize={rootSize} colors={colors} label="More Kontor views" onClose={() => setMenu(null)}
    placement={layout.compact ? { align: "stretch", width: 0, gap: 6, maxHeight: Math.min(rootSize.height * 0.6, 430) } : { align: "end", width: 190 }}>
    {/* The frame is clamped to the screen, so a short screen scrolls the views instead of cutting off the last ones. */}
    <ScrollView testID="kontor-more-choices" keyboardShouldPersistTaps="handled" style={{ flexGrow: 0, flexShrink: 1 }}>
      {DESTINATIONS.filter((tab) => !primary.includes(tab)).map((tab) => <MenuItem key={tab} label={destinationLabel(tab)} tall={layout.compact} selected={route.tab === tab} colors={colors} onPress={() => { chosenInMore.current = !layout.compact; tabPress(tab); }} />)}
    </ScrollView>
  </AnchoredMenu> : menu === "context" ? <AnchoredMenu testID="kontor-context-menu" dialog anchor={contextRef} root={rootRef} rootSize={rootSize} colors={colors} label={multiple ? "Choose server, plan or project" : "Choose plan or project"} onClose={() => setMenu(null)}
    placement={layout.compact ? { align: "stretch", width: 0, maxHeight: Math.min(rootSize.height * 0.7, 480) } : { align: "start", width: 380, maxHeight: 460 }}
    header={<TextInput accessibilityLabel={multiple ? "Search servers, plans, epics and projects" : "Search plans, epics and projects"} placeholder={multiple ? "Search servers, plans, projects…" : "Search plans, epics, projects…"} autoFocus={!layout.compact} value={pickerQuery} onChangeText={setPickerQuery}
      placeholderTextColor={colors.foregroundMuted} style={{ color: colors.foreground, fontSize: 12, minHeight: CONTROL_HEIGHT, paddingHorizontal: 9, borderWidth: 1, borderColor: colors.border, borderRadius: 6, marginBottom: 4 }} />}>
    <ScrollView role="menu" accessibilityLabel="Plan and project choices" keyboardShouldPersistTaps="handled" style={{ flexGrow: 0, flexShrink: 1 }}>
      {multiple ? <ServerChoices hosts={hosts} colors={colors} selected={host.id} query={pickerQuery} onSelect={chooseServer} /> : null}
      {multiple ? group("Projects and plans") : null}
      <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16, paddingHorizontal: 10, paddingVertical: 6 }}>Native projects group workspaces and sessions. Epic / plan selects the work within a project or across projects.</Text>
      {route.tab === "Sessions" ? <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16, paddingHorizontal: 10, paddingVertical: 6 }}>Sessions use project and epic scope. Plans in the same epic share sessions, counts and filters; the selected plan stays available in the other views.</Text> : null}
      <MenuItem label="All projects" accessibilityLabel="All projects, clear selection" tall={layout.compact} selected={unscoped} colors={colors} onPress={() => visit({ ...NO_SCOPE })} />
      {planChoices.length ? group(linkedContext ? "Plans linked to this conversation" : "Configured plans") : null}
      {planChoices.map((source) => { const key = sourceEpic(source, sourceState.reads[source.id]); return <MenuItem key={`source:${source.id}`} label={source.title} detail={[key && jiraIssueUrl(key) ? key : null, declaredPlanWorkstream(source, sourceState.reads[source.id])].filter(Boolean).join(" · ") || null} accessibilityLabel={`Plan: ${source.title}${key ? `, ${key}` : ""}`} tall={layout.compact} selected={route.sourceId === source.id} colors={colors} onPress={() => selectSource(source.id)} />; })}
      {epicChoices.length ? group("Epics without a configured plan") : null}
      {epicChoices.map((epicKey) => { const count = directory.state.entries.filter((entry) => confirmedEpic(entry) === epicKey).length; const detail = directory.state.labelsComplete === true ? `${count} session${count === 1 ? "" : "s"}` : "session count unknown: shared catalog rows carry no labels"; return <MenuItem key={`epic:${epicKey}`} label={epicKey} detail={detail} tall={layout.compact} selected={route.sourceId === null && route.epicKey === epicKey} colors={colors} onPress={() => visitContext({ projectId: null, epicKey, sourceId: null, sourceRevision: null, originAgentId: null })} />; })}
      {projectChoices.length ? group("Native projects") : null}
      {projectChoices.map(([id, name]) => <MenuItem key={`project:${id}`} label={name} tall={layout.compact} selected={route.projectId === id && route.epicKey === null && route.sourceId === null} colors={colors} onPress={() => visit({ projectId: id, epicKey: null, sourceId: null, originAgentId: null })} />)}
      {!sourceState.sources.length ? <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16, padding: 10 }}>{sourceChoiceNote}</Text> : null}
      {!planChoices.length && !epicChoices.length && !projectChoices.length && needle && !(multiple && hosts.some(h => matches(serverName(hosts, h.serverId, h.label)))) ? <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16, padding: 10 }}>No plan, epic or project matches “{pickerQuery.trim()}”.</Text> : null}
    </ScrollView>
  </AnchoredMenu> : menu === "switch" ? <StartSwitchSheet anchor={switchRef} root={rootRef} rootSize={rootSize} compact={layout.compact} colors={colors} hostId={host.id} hostStatus={hostStatus} directory={directory.state} initialScope={switchScope} initialSource={leadSource}
    canOpen={!!props.navigation} onClose={() => setMenu(null)} onOpen={(entry) => { setMenu(null); open(entry); }}
    onOpenTakeover={(outcome) => { const result = openTakeoverSuccessor({ outcome, serverId: host.id, navigation: props.navigation }); if (result.ok) setMenu(null); else toast.error(result.message); return result; }}
    onOpenCreated={(outcome) => { const result = openCreatedSession({ outcome, serverId: host.id, navigation: props.navigation }); if (result.ok) setMenu(null); return result; }}
    onOverview={showOverview} onShowView={showView} /> : null;
  const capacity = <Capacity directory={directory.state.live ? directory.state.entries : []}
    onOpen={props.navigation && directory.state.live ? open : undefined} initialOpen={route.tab === "Portfolio"} hostId={host.id} online={hostStatus === "online"} colors={colors} />;
  let page;
  if (route.tab === "Tokenomics") page = <TokenomicsPage key={routeViewKey(route)} hostId={host.id} online={hostStatus === "online"} colors={colors} compact={layout.compact}
    initialQuery={readPageView(host.id, route, tokenomicsQuerySchema.parse({ page: "ledger" }))} onQuery={(value) => writePageView(host.id, route, value)} onCopy={copyText}
    initialOffset={readRouteView(host.id, route).offset} onScroll={(offset) => writeRouteView(host.id, route, { offset })} />;
  else if (folder && !folder.project) page = <View testID="sessions-folder-unavailable" style={{ gap: 8, padding: 12 }}>
    <Text style={{ color: colors.foreground }}>{organization.state.status === "loading" ? "Reading saved project…" : "Saved project unavailable on this host."}</Text>
    <Action colors={colors} label="All sessions" onPress={() => visit({ ...NO_SCOPE })} />
  </View>;
  else if (route.tab === "Sessions") page = <SubagentScope hostId={host.id} entries={directory.state.entries} live={directory.state.live}><SessionsScreen folder={folder} key={`${sessionScopeKey(host.id, route)}:${sessionsRevision}`} viewScope={sessionScopeKey(host.id, route)} {...props} theme={{ ...props.theme, colors }} directory={directory} retirement={retirement} organization={presentation} projectId={route.projectId} epicKey={route.epicKey}
    onNewLead={(source) => { setLeadSource(source); setMenu("switch"); }}
    scopeLabel={folder?.project?.name ?? route.epicKey ?? (route.projectId === null ? null : projectName ?? "Project unavailable")} onClearScope={() => visit({ ...NO_SCOPE })}
    planMappings={planMappings} workstreamRegistry={sourceState.registry} workstreamSources={sourcesInContext} workstreamReads={sourceState.reads} responsibility={responsibility}
    workstreamNote={sourceState.error ?? (sourceState.registry?.diagnostics.join(" ") || null)}
    planSources={planSources} onEpicTab={(tab, epicKey, sourceId) => visitContext({ tab, epicKey, sourceId, sourceRevision: sourceId ? sourceState.reads[sourceId]?.revision ?? null : null, originAgentId: null })}
    projects={projects.map(([id, name]) => ({ id, name, root: projectRoots.get(id) }))}
    workspaces={workspaces.entries.filter((workspace) => (route.projectId === null || workspace.projectId === route.projectId) && (route.epicKey === null || saved.displayMappings[`workspace:${workspace.id}`]?.epic?.trim().toLocaleLowerCase() === route.epicKey.trim().toLocaleLowerCase())).map((workspace) => ({ id: workspace.id, name: workspace.title ?? workspace.name, projectKey: workspace.projectId, projectName: workspace.projectCustomName ?? workspace.projectDisplayName }))}
    workspaceNote={[workspaces.error ?? (workspaces.readAt ? `${workspaces.source === "catalog" ? "Shared catalog" : workspaces.source === "catalog-snapshot" ? "Shared catalog snapshot" : "Workspace list"} read ${new Date(workspaces.readAt).toLocaleTimeString()}` : "Reading the workspace list…"), workspaces.projectError ?? (workspaces.projectsReadAt ? `Projects read ${new Date(workspaces.projectsReadAt).toLocaleTimeString()}` : "Reading the project list…")].join(" · ")} /></SubagentScope>;
  else if (route.tab === "Settings") page = <OrganizationSettingsPage colors={colors} state={presentation.state} entries={directory.state.entries} workspaces={workspaces.entries.map((workspace) => ({ id: workspace.id, name: workspace.title ?? workspace.name }))} sources={sourceState.sources} reads={sourceState.reads} teamsSnapshots={sourceState.teamsSnapshots} teamsErrors={sourceState.teamsErrors} sourcesAvailable={sourceState.available} sourceError={sourceState.error} kontord={kontord} refresh={() => { void sourceState.refresh(); }}
    capacity={capacity}
    initialOffset={readRouteView(host.id, route).offset} onScroll={offset => writeRouteView(host.id, route, { offset })}
    lookup={{ initialLookup: readPageView(host.id, route, initialLookup), onLookup: view => writePageView(host.id, route, view),
      planIds: sourcesInContext.filter(source => source.kind === "plan").map(source => source.id),
      openPlan: id => {
        const plan = sourcesInContext.find(s => s.kind === "plan" && s.id === id);
        const read = sourceState.reads[id];
        if (!plan || !sourceState.available || !read || read.status === "unavailable") return;
        visit({ tab: "Plan", sourceId: id, sourceRevision: plan.expectedSha256 ?? read.revision,
          projectId: plan.projectId ?? route.projectId, epicKey: sourceEpic(plan, read), originAgentId: null });
      } }}
    onOpenTeams={() => visit({ tab: "AI teams & sessions", ...tabScope(host.id, "AI teams & sessions") }, undefined, (next) => writePageView(host.id, next, { ...readPageView(host.id, next, DEFAULT_TEAMS_VIEW), configured: true }))}
    projects={<ProjectSettings hostId={host.id} hostLabel={host.label} online={hostStatus === "online"} colors={colors} state={presentation.state} />}
    keyboard={<KeyboardSettingsCard state={keyboard.state} save={keyboard.save} colors={colors} web={layout.platform === "web"} root={rootRef} copy={copy} />}
    composerChips={<ComposerChipsCard colors={colors} supported={!!props.teamPills} />}
    hideSubagents={props.mobileClient ? <MobileHideCard colors={colors} client={props.mobileClient} /> : <HideSubagentsCard colors={colors} supported={!!props.webPills} />}
    hideChatTabs={<HideChatTabsCard colors={colors} />}
    limitSwitch={<LimitSwitchSettingsCard colors={colors} compact={layout.compact} />}
    topicOffer={<TopicOfferSettingsCard colors={colors} />}
    hostMonitor={<HostMonitorSettingsCard state={hostMonitor.state} save={hostMonitor.save} colors={colors} />}
    deskSetup={<DeskSetupSettingsCard colors={colors} />}
    workstreamAssignment={<WorkstreamAssignmentCard colors={colors} />} />;
  else if (route.tab === "Fleet") page = <FleetPage key={host.id} colors={colors} compact={layout.compact} hostId={host.id} />;
  else if (route.tab === "Board" || route.tab === "Graph") page = <GraphPage key={routeViewKey(route)} mode={route.tab} hostId={host.id} theme={{ ...props.theme, colors }} compact={layout.compact} sources={sources} selectedId={route.sourceId} reads={reads} available={sourceState.available} error={sourceState.error} epicKey={scopedEpic} onBoard={() => visit({ tab: "Board" })}
    initialOffset={readRouteView(host.id, route).offset} onScroll={(offset) => writeRouteView(host.id, route, { offset })}
    onChooseSource={() => toggle("context")} onCopy={copy}
    onSelect={selectSource} onPlan={(sourceId, taskId) => {
      const revision = sourceState.reads[sourceId]?.revision ?? null;
      // A task link carries the exact declaration to reveal, never a search query.
      visit({ tab: "Plan", sourceId, sourceRevision: revision, originAgentId: route.originAgentId }, "", taskId ? (next) => writePageView(host.id, next, { ...readPageView(host.id, next, DEFAULT_PLAN_VIEW), target: { taskId, revision }, revealed: false }) : undefined);
    }}
    onIssue={(key) => { const url = jiraIssueUrl(key); if (url) void Linking.openURL(url).catch(() => toast.error("This device could not open the verified Jira link.")); }}
    sessions={{ state: directory.state, onOpen: open,
      onOpenWorkspace: props.navigation ? (workspaceId) => props.navigation?.openWorkspace({ workspaceId, serverId: host.id }) : undefined,
      // Sessions opens unscoped with the task's exact label join, never a text search; Back returns to Board.
      onShowInSessions: (task) => visit({ tab: "Sessions", ...NO_SCOPE }, undefined, (next) => {
        const scope = sessionScopeKey(host.id, next);
        patchSessionView(scope, sessionViewTransition(readSessionView(scope), { task, query: "", status: "all", scrollOffset: 0 }));
      }) }} taskTeams={taskTeams} />;
  else page = <ReadOnlyPage missionEvidence={liveMissionEvidence} liveEvidence={live.current} previousLiveEvidence={live.previous}
    liveLoading={live.loading} liveError={live.error} liveOffline={live.offline} portfolioNow={live.now} portfolioTimeZone={live.timeZone}
    initialPortfolioView={portfolioView} onPortfolioView={(view) => { updateOverview({ portfolio: view }); setPortfolioRevision((revision) => revision + 1); }}
    qualityHost={{ id: host.id, online: hostStatus === "online" }} capacity={capacity} desk={unscoped && route.tab === "Portfolio" ?
    <DeskPanel key={host.id} initial={overview().desk} onView={desk => updateOverview({ desk })} hostId={host.id} online={hostStatus === "online"} colors={colors} compact={layout.compact} onLink={openExternalLink} /> : null}
    key={routeViewKey(route)} compact={layout.compact} onChooseSource={() => toggle("context")} onDocumentLink={openDocumentLink} onCopy={copy} onExternalLink={openExternalLink} contextLabel={route.sourceId ? selectedPlan?.title ?? "Source unavailable" : projectLabel} tab={route.tab} colors={colors} entries={entries} directory={directory.state} sources={sources} reads={reads} sourceId={route.sourceId}
    teamsSources={sourceState.sources.filter((source) => source.kind === "teams")} teamsJsonReads={Object.fromEntries(Object.entries(sourceState.reads).filter(([, read]) => read.source.kind === "teams"))}
    teamsSnapshots={sourceState.teamsSnapshots} teamsErrors={sourceState.teamsErrors} teamsBindingDiagnostics={sourceState.teamsBindingDiagnostics} teamsAvailable={sourceState.available} catalog={workCatalog}
    sourceError={sourceState.error} kontord={kontord} query={query} setQuery={setSearch} onSource={(sourceId) => selectSource(sourceId, "Plan")} onOpen={open} onTab={(tab) => {
      if (route.tab === "Portfolio" && tab === "Tokenomics") {
        const path = scopedEpic ? [{ by: "epic", value: scopedEpic }] : [];
        visit({ tab, originAgentId: null }, "", next => writePageView(host.id, next,
          tokenomicsQuerySchema.parse({ page: "ledger", usage: { by: "role", measure: "tok", path } })));
      } else visit({ tab, originAgentId: null });
    }}
    onEpicTab={(tab, epicKey, sourceId) => visitContext({ tab, epicKey, sourceId, sourceRevision: sourceId ? sourceState.reads[sourceId]?.revision ?? null : null, originAgentId: null })}
    initialMissionView={overview().mission} onMissionView={mission => updateOverview({ mission })}
    initialProjectLimit={route.tab === "Portfolio" ? overview().projectLimit : undefined} onProjectLimit={projectLimit => updateOverview({ projectLimit })}
    onProjectSessions={(projectId) => showView({ status: "all", query: "" }, projectId)}
    scoped={!unscoped} epicScoped={scopedEpic !== null} onGraph={() => visit({ tab: "Graph" })}
    planView={readPageView(host.id, route, DEFAULT_PLAN_VIEW)} onPlanView={(view) => writePageView(host.id, route, view)}
    teamsView={readPageView(host.id, route, DEFAULT_TEAMS_VIEW)} onTeamsView={(view) => { writePageView(host.id, route, view); setTeamsViewRevision((revision) => revision + 1); }}
    initialOffset={readRouteView(host.id, route).offset} onScroll={(offset) => { writeRouteView(host.id, route, { offset }); }} />;
  // Paseo does not tell a page whether it is in front, so this one never opens the other by itself. It only stops
  // offering its own server's controls while another one is chosen.
  if (remoteKontor) return <ChosenServerPage root={rootRef} name={serverName(hosts, remote!, hosts.find(item => item.serverId === remote)?.label ?? remote!)} here={serverName(hosts, host.id, host.label)}
    colors={colors} onOpen={() => chooseServer(remote!)} onBack={back} />;
  if (remote) return <RemoteServerPage key={remote} root={rootRef} serverId={remote} colors={colors} layout={layout}
    navigation={props.navigation} onSelect={chooseServer} onBack={back} />;
  return <ControlHelpProvider colors={colors}><SafeAreaView style={{ flex: 1, backgroundColor: colors.surface0 }}><KeyboardAvoidingView behavior={layout.platform === "ios" ? "padding" : undefined} style={{ flex: 1 }}>
    <View ref={rootRef} style={{ flex: 1 }} onLayout={(event) => { const { width, height } = event.nativeEvent.layout; if (width !== rootSize.width || height !== rootSize.height) setRootSize({ width, height }); }}>
    {/* The project control also reaches app-connected servers without a plugin screen. */}
    {/* Separate keys: the web starts measuring an element only when it is created, so the desktop row must not reuse the phone one. */}
    {layout.compact ? <View key="compact" testID="kontor-context-row" style={{ flexDirection: "row", alignItems: "center", gap: 5, paddingHorizontal: 6, paddingVertical: 3, minHeight: CONTROL_HEIGHT + 7, borderBottomWidth: 1, borderColor: colors.border, backgroundColor: colors.surface0 }}>
      {canGoBack ? backButton : null}
      {contextPicker}
      {switchTrigger}
      {freshness}
    </View> : <View key="desktop" testID="kontor-context-row" onLayout={measured("row")} style={{ gap: 4, paddingTop: 8, borderBottomWidth: 1, borderColor: colors.border, backgroundColor: colors.surface0 }}>
      {/* The web rounds a width to a whole pixel, so a view may be half a pixel wider than reported. */}
      <HeaderMeasure colors={colors} onMeasure={(name) => measured(name, 0.5)} />
      {/* The project control gives way first; only very large text still wraps here instead of being cut off. */}
      <View testID="kontor-context-group" style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", justifyContent: "flex-end", columnGap: 8, rowGap: 4, paddingHorizontal: 10, minHeight: CONTROL_HEIGHT }}>
        {backButton}
        {contextPicker}
        <View style={{ marginLeft: "auto" }}>{switchTrigger}</View>
        {freshness}
        {conversationReturn}
      </View>
      {/* No space under the tabs: the selected one's line rests on the divider. */}
      <View testID="kontor-views-group">{navigation}</View>
    </View>}
    {layout.compact && conversationReturn ? <View testID="kontor-conversation-return-row" style={{ minHeight: CONTROL_HEIGHT, flexDirection: "row", justifyContent: "flex-end" }}>{conversationReturn}</View> : null}
    {route.tab === "Sessions" ? null : <KontordBanner status={kontorStatus} compact={layout.compact} colors={colors} />}
    <View style={{ flex: 1 }}>{page}</View>
    {layout.compact ? navigation : null}
    {menus}
    </View>
  </KeyboardAvoidingView></SafeAreaView></ControlHelpProvider>;
}
/** Another server is chosen and has its own Kontor in this app: that one shows it, with that server's controls. */
function ChosenServerPage({ root, name, here, colors, onOpen, onBack }: { root: React.RefObject<View | null>; name: string; here: string; colors: Colors; onOpen(): void; onBack(): void }) {
  return <SafeAreaView style={{ flex: 1, backgroundColor: colors.surface0 }}>
    <View ref={root} testID="kontor-chosen-server" style={{ flex: 1, alignItems: "center", justifyContent: "center", gap: 10, padding: 16 }}>
      <Text accessibilityRole="header" style={{ color: colors.foreground, fontSize: 15, fontWeight: "600", textAlign: "center" }}>You chose {name}</Text>
      <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16, textAlign: "center" }}>This page belongs to {here}. {name} has its own Kontor page.</Text>
      <Action small colors={colors} label={`Open ${name}`} onPress={onOpen} />
      <Action small colors={colors} label={`Back to ${here}`} onPress={onBack} />
    </View>
  </SafeAreaView>;
}

/** Only native Paseo navigation crosses servers. The original project's route and settings stay on its installation. */
function RemoteServerPage({ root, serverId, colors, layout, navigation, onSelect, onBack }: Pick<PluginScreenProps, "layout" | "navigation"> & {
  root: React.RefObject<View | null>; serverId: string; colors: Colors; onSelect(id: string): void; onBack(): void;
}) {
  const hosts = useHosts();
  const host = hosts.find(item => item.serverId === serverId);
  const hostStatus = host?.status ?? "offline";
  const directory = useSessionDirectory({ hostId: serverId, hostStatus, claimOwner: false });
  const agents = useAgents({ hosts: [serverId] });
  const listed = useMemo(() => new Set(agents.filter(ref => ref.hostId === serverId).map(ref => ref.id)), [agents, serverId]);
  const toast = useToast();
  const trigger = useRef<View | null>(null);
  const [size, setSize] = useState({ width: 0, height: 0 });
  const [expanded, setExpanded] = useState(false);
  const { header, body, overlay } = useStartSwitch({ sidebar: true, otherServer: true, root, rootSize: size, compact: layout.compact, colors, hostId: serverId, hostStatus,
    directory: directory.state, canOpen: !!navigation, isListed: id => listed.has(id), frameHeight: size.height, onOverview: onBack, onClose: onBack,
    onOpen: entry => {
      const result = openSessionById({ entries: directory.state.entries, id: entry.id, serverId, navigation });
      if (!result.ok) toast.error(result.message);
    },
    // Another server offers neither creation nor Kontor's own Sessions page.
    onOpenCreated: outcome => openCreatedSession({ outcome, serverId, navigation }), onShowView: () => undefined });
  return <ControlHelpProvider colors={colors}><SafeAreaView style={{ flex: 1, backgroundColor: colors.surface0 }}>
    <KeyboardAvoidingView behavior={layout.platform === "ios" ? "padding" : undefined} style={{ flex: 1 }}>
      <View ref={root} collapsable={false} style={{ flex: 1, paddingHorizontal: 8, paddingTop: 4, gap: 8 }}
        onLayout={({ nativeEvent: { layout: { width, height } } }) => setSize({ width, height })}>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
          <IconButton colors={colors} icon="ChevronLeft" label="Back to Kontor" onPress={onBack} />
          <ContextPicker ref={trigger} serversOnly label="Sessions" server={serverName(hosts, serverId, host?.label ?? serverId)}
            epicKey={null} projectLabel="" kind={null} sessionScopeLabel={null} compact={layout.compact}
            colors={colors} expanded={expanded} onPress={() => setExpanded(open => !open)} />
          <NativeFreshnessPill state={directory.state} hostStatus={hostStatus} hostLabel={host?.label ?? serverId} colors={colors} />
        </View>
        {header}{body}{overlay}
        {expanded ? <AnchoredMenu testID="kontor-context-menu" anchor={trigger} root={root} rootSize={size} colors={colors}
          label="Switch server" placement={{ align: layout.compact ? "stretch" : "start", width: 380, maxHeight: 380 }} onClose={() => setExpanded(false)}>
          <ScrollView keyboardShouldPersistTaps="handled">
            <ServerChoices hosts={hosts} colors={colors} selected={serverId} onSelect={id => { setExpanded(false); onSelect(id); }} />
          </ScrollView>
        </AnchoredMenu> : null}
      </View>
    </KeyboardAvoidingView>
  </SafeAreaView></ControlHelpProvider>;
}

/**
 * An unseen copy of every desktop view and More: the drawn tabs depend on these widths, so they cannot supply them.
 * Labels use the selected weight, so choosing a view never changes how many fit.
 */
function HeaderMeasure({ colors, onMeasure }: { colors: Colors; onMeasure(name: string): (event: LayoutChangeEvent) => void }) {
  return <View testID="kontor-header-measure" aria-hidden accessibilityElementsHidden importantForAccessibility="no-hide-descendants" pointerEvents="none"
    style={{ position: "absolute", top: 0, left: 0, right: 0, height: 0, overflow: "hidden", opacity: 0 }}>
    <View style={{ width: 10_000, flexDirection: "row", alignItems: "flex-start" }}>
      {DESTINATIONS.map((tab) => <View key={tab} onLayout={onMeasure(`view:${tab}`)} style={STRIP_FRAME}><Text numberOfLines={1} style={{ ...STRIP_TEXT, fontWeight: "600" }}>{destinationLabel(tab)}</Text></View>)}
      <View onLayout={onMeasure("more")} style={STRIP_FRAME}><Text numberOfLines={1} style={{ ...STRIP_TEXT, fontWeight: "600" }}>More</Text><DisclosureChevron open={false} colors={colors} /></View>
    </View>
  </View>;
}

/** A single toolbar control; the project boundary stays distinct from epic/plan identity. */
function ContextPicker({ label, server, serversOnly, epicKey, projectLabel, kind, sessionScopeLabel, compact, expanded, colors, onPress, ref }: { label: string; server?: string; serversOnly?: boolean; epicKey: string | null; projectLabel: string; kind: "Project" | "Epic" | "Plan" | null; sessionScopeLabel: string | null; compact: boolean; expanded: boolean; colors: Colors; onPress: () => void; ref?: Ref<View> }) {
  const scope = kind === "Plan" || kind === "Epic" ? [sessionScopeLabel, epicKey, projectLabel].filter(Boolean).join(" · ") : null;
  const detail = [server && `Server · ${server}`, scope].filter(Boolean).join(" · ");
  return <Pressable ref={ref} testID="kontor-context-picker" accessibilityRole="button" accessibilityLabel={`${kind ? `${kind}: ` : ""}${label}${detail ? `. ${detail}` : ""}`} accessibilityHint={serversOnly ? "Choose a server" : server ? "Choose a server or project" : "Choose a native project, epic or plan. Selection stays when changing views."} accessibilityState={{ expanded }} aria-expanded={expanded} onPress={onPress}
    style={{ flexGrow: 1, flexShrink: 1, flexBasis: compact ? 180 : CONTROL_HEIGHT, minWidth: CONTROL_HEIGHT, maxWidth: 420, minHeight: CONTROL_HEIGHT, flexDirection: "row", alignItems: "center", gap: 6, ...outlineFrame(colors, false, 9, 3), borderRadius: 6, backgroundColor: colors.surface1 }}>
    <View style={{ flex: 1, minWidth: 0 }}>
      <Text numberOfLines={1} ellipsizeMode="tail" style={{ color: colors.foreground, fontSize: 12, lineHeight: 16, fontWeight: "600" }}>{kind ? `${kind}: ` : ""}{label}</Text>
      {detail ? <Text testID="kontor-context-epic" accessible={false} pointerEvents="none" numberOfLines={1} style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{detail}</Text> : null}
    </View>
    <View pointerEvents="none"><Icon name="ChevronDown" size={14} color={colors.foregroundMuted} /></View>
  </Pressable>;
}

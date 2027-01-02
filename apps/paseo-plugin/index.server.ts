import { contributeTeamRuns } from "./server/team-runs";
import { readProjectFolder, readProjectHost } from "./shared/project-folders";
import { inspectFolder } from "./server/project-folders";
import { contributeProceduralTakeover } from "./server/procedural-takeover";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { contributeVendorUsage } from "./server/vendor-usage";
import { contributeCapacity } from "./server/ai-capacity";
import { createRouteEvidence } from "./server/capacity-route-evidence";
import { contributeHostMonitor } from "./server/host-monitor/contribute";
import { contribute, contributePlacement } from "./server/hooks";
import { readFloor, reportFloor } from "./server/floor";
import { organizationFoldersSettings, organizationSettings } from "./shared/organization";
import { keyboardSettings } from "./shared/keyboard";
import { teamsSourceBindings } from "./shared/teams-source-bindings";
import { createTeamsSourceAdapter } from "./server/teams-source-adapter";
import { readTeamsSource } from "./shared/teams-source-snapshot";
import { sourceCatalog, contributeReadSources } from "./server/read-sources";
import { contributeSessionLifecycle } from "./server/session-lifecycle";
import { contributeSessionQuestions } from "./server/session-questions";
import { contributePinnedPermissionDisposition } from "./server/pinned-permission-disposition";
import { resolvePaseoHomeAuthority } from "./server/scoped-permission-goals";
import { contributeSessionCreate } from "./server/session-create";
import { contributeDeskSetup } from "./server/desk-setup-service";
import { contributePlacementReconciliation } from "./server/placement-reconciliation";
import { contributeWorkstreamAssignment } from "./server/workstream-assignment-service";
import { createInstalledWorkstreamRegistryOwner } from "./server/workstream-registry-owner";
import type { WorkstreamRegistryOwner } from "./shared/workstream-assignment";
import { contributeSessionPage } from "./server/session-page";
import { contributeSessionSubagents } from "./server/session-subagents";
import { contributeSessionRename } from "./server/session-rename";
import { contributeSessionSwitch } from "./server/session-switch";
import { contributeLimitSwitch } from "./server/limit-switch";
import { contributeFleet } from "./server/fleet";
import { contributeGoals } from "./server/goals";
import { readConfig } from "./server/config";
import { contributeSessionPromotion } from "./server/session-promotion";
import { contributeResponsibility } from "./server/responsibility";
import { contributeKontorStatus } from "./server/kontor-status";
import { contributeTokenomics } from "./server/tokenomics";
import { contributeDesk } from "./server/pr-desk";
import { contributeLiveDashboard } from "./server/live-dashboard";
import { readInstalledNavigatorCapabilities } from "./server/session-navigator";
import { contributeSessionSummaries } from "./server/session-summaries";
import { contributeWorkCatalog } from "./server/work-catalog";
import { contributeGoalOperations, type GoalOperationAuthority } from "./server/goal-operations";

/** Capabilities only trusted composition code can supply; no file, label, environment value or request can. */
export type TrustedCapabilities = {
  readonly goalOperations?: GoalOperationAuthority;
  /** A configured registry owner that applies or queues an explicitly approved new workstream proposal. */
  readonly workstreamRegistryOwner?: WorkstreamRegistryOwner;
};

/** The installed entry: the host passes one argument, so every trusted capability is absent and inert. */
export default function plugin(server: PluginServerContext): () => void {
  return composePlugin(server, {});
}

/** A separate entry for trusted composition that holds a protected authority. Not installed by default. */
export function withTrustedCapabilities(trusted: TrustedCapabilities): (server: PluginServerContext) => () => void {
  return (server) => composePlugin(server, trusted);
}

function composePlugin(server: PluginServerContext, trusted: TrustedCapabilities): () => void {
  const permissionHome = resolvePaseoHomeAuthority();
  contributeTokenomics(server);
  contributeDesk(server);
  const stopLiveDashboard = contributeLiveDashboard(server);
  contributeSessionLifecycle(server);
  contributeSessionQuestions(server, permissionHome);
  const stopPinnedPermissions = contributePinnedPermissionDisposition(server, { authority: permissionHome });
  contributeProceduralTakeover(server);
  // Registered whatever the floor; each request reads create.json: absent defaults on, explicit off or invalid/unreadable paths fail closed.
  const settings = server.registerSettings(organizationSettings);
  server.registerSettings(organizationFoldersSettings);
  server.handle(readProjectHost, async (_, { paseo }) => (await paseo.hosts.list()).self.serverId);
  contributeSessionPage(server);
  contributeSessionSubagents(server);
  server.handle(readProjectFolder, async (input, { paseo }) => {
    if (input.hostId !== (await paseo.hosts.list()).self.serverId) throw new Error("Choose a folder on the current Paseo host.");
    if (input.action !== "verify") return inspectFolder(input.hostId, input.path, input.action);
    const state = await settings.read();
    if (state.status !== "ready") throw new Error("Project settings are unavailable. Reopen the project picker.");
    return inspectFolder(input.hostId, input.path, input.action, state.values.projectLibrary);
  });
  const stopChatTitles = contributeSessionCreate(server, async () => {
    const state = await settings.read();
    if (state.status !== "ready") throw new Error("New lead settings are unavailable.");
    return state.values.newLeadDefault ?? null;
  }, async () => {
    const state = await settings.read();
    return state.status === "ready" ? state.values.projectLibrary : undefined;
  });
  contributeSessionPromotion(server);
  const sessionConfig = readConfig();
  const stopDeskSetup = contributeDeskSetup(server, sessionConfig);
  const stopPlacementReconciliation = contributePlacementReconciliation(server);
  // The installed entry always has the operator-owned registry authority available. Trusted
  // composition may still supply a different owner; the default file-backed owner reads only
  // operator paths, verifies approvals from the operator file and applies into its own overlay.
  const stopWorkstreamAssignment = contributeWorkstreamAssignment(server, {
    owner: trusted.workstreamRegistryOwner ?? createInstalledWorkstreamRegistryOwner(),
  });
  contributeSessionRename(server, sessionConfig);
  const sessionSwitch = contributeSessionSwitch(server, sessionConfig);
  const capacityRoutes = createRouteEvidence();
  const stopLimitSwitch = contributeLimitSwitch(server, sessionSwitch.switchSession, { routeEvidence: capacityRoutes });
  contributeVendorUsage(server);
  const stopCapacity = contributeCapacity(server, undefined, undefined, undefined, { routes: capacityRoutes });
  const stopFleet = contributeFleet(server);
  const goals = contributeGoals(server);
  contributeTeamRuns(server);
  contributeSessionSummaries(server, { capabilities: (paseo) => readInstalledNavigatorCapabilities(paseo, sessionConfig.paseoHost) });
  server.registerSettings(keyboardSettings);
  const stopHostMonitor = contributeHostMonitor(server);
  server.handle(readTeamsSource, (input) => {
    const catalog = sourceCatalog();
    const bindings = teamsSourceBindings(catalog.sources);
    return createTeamsSourceAdapter(catalog, bindings.formats).read(input);
  });
  const stopSources = contributeReadSources(server, settings, sourceCatalog);
  contributeResponsibility(server);
  // The operator's floor.json is read once per worker start; off registers neither seat hook.
  const floor = readFloor();
  reportFloor(floor);
  // Registered whatever the floor; the floor is only reported, as whether new agents get kontor-observer.
  const stopStatus = contributeKontorStatus(server, floor.enabled);
  const stopCatalog = contributeWorkCatalog(server);
  const stopHooks = floor.enabled ? contribute(server) : () => {};
  // Registered whatever the floor; each creation reads placement.json, and absent follows the floor.
  const stopPlacement = contributePlacement(server, floor.enabled);
  // Inert unless trusted composition supplied the protected authority.
  const stopGoalOperations = contributeGoalOperations(server, trusted.goalOperations);
  return () => { stopDeskSetup(); stopPlacementReconciliation(); stopWorkstreamAssignment(); stopChatTitles(); stopLimitSwitch(); sessionSwitch.stop(); stopSources(); stopStatus(); stopCatalog(); stopLiveDashboard(); stopHooks(); stopPlacement(); stopPinnedPermissions(); stopCapacity(); stopFleet(); goals.stop(); stopHostMonitor(); stopGoalOperations(); };
}

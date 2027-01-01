import { afterEach, describe, expect, it, vi } from "vitest";
import { toDirectoryEntry, type AgentDirectoryPage } from "../../paseo-plugin/client/session-directory";
import {
  buildKontorSessionTree,
  KONTOR_FIXED_PROJECTS,
} from "../../paseo-plugin/client/kontor-session-tree";
import {
  flattenOrganizationTree,
  filterOrganizationTree,
  type OrganizationGroup,
  type OrganizationProject,
  type OrganizationWorkspace,
} from "../../paseo-plugin/client/session-organization";
import { FOLDER_PROJECTS, FOLDER_WORKSPACES, folderSessions } from "../src/fixtures/folders";
import { SCENARIOS } from "../src/scenarios";
import { placementReconciliationReportSchema } from "../../paseo-plugin/shared/placement-reconciliation";

const entries = folderSessions().map((row) => toDirectoryEntry(row as unknown as AgentDirectoryPage));
const projects: OrganizationProject[] = FOLDER_PROJECTS.map((project) => ({ id: project.projectId, name: project.projectCustomName ?? project.projectDisplayName }));
const workspaces: OrganizationWorkspace[] = FOLDER_WORKSPACES.map((workspace) => ({
  id: workspace.id, name: workspace.title ?? workspace.name, projectKey: workspace.projectId, projectName: workspace.projectCustomName ?? workspace.projectDisplayName,
}));
const input = { entries, projects, workspaces, labelsComplete: true as const, grouping: "folders" as const };
const kontor = buildKontorSessionTree({ ...input, treeMode: "kontor" });
const paseo = buildKontorSessionTree({ ...input, treeMode: "paseo" });

function allGroups(groups: readonly OrganizationGroup[]): OrganizationGroup[] {
  return groups.flatMap((group) => [group, ...allGroups(group.groups)]);
}
function allExpanded(groups: readonly OrganizationGroup[]): Record<string, boolean> {
  return Object.fromEntries(allGroups(groups).map((group) => [group.key, true]));
}
function pathOf(tree: readonly OrganizationGroup[], id: string): string[] {
  const rows = flattenOrganizationTree(tree, allExpanded(tree), false, () => true);
  const row = rows.find((item) => item.kind === "session" && item.entry.id === id);
  if (!row || row.kind !== "session") throw new Error(`missing session row ${id}`);
  const byKey = new Map(allGroups(tree).map((group) => [group.key, group]));
  const labels: string[] = [];
  let parent: string | null = row.parentKey;
  while (parent) {
    const group = byKey.get(parent);
    if (!group) break;
    labels.unshift(group.label);
    parent = group.parentKey;
  }
  return labels;
}
function references(tree: readonly OrganizationGroup[]): { id: string; path: string[]; association: string }[] {
  const byKey = new Map(allGroups(tree).map((group) => [group.key, group]));
  return allGroups(tree).flatMap((group) => (group.references ?? []).map((reference) => {
    const path: string[] = [group.label];
    let parent: string | null = group.parentKey;
    while (parent) { const owner = byKey.get(parent); if (!owner) break; path.unshift(owner.label); parent = owner.parentKey; }
    return { id: reference.entry.id, path, association: reference.association };
  }));
}

afterEach(() => { vi.unstubAllGlobals(); vi.resetModules(); });

describe("Kontor folders synthetic prototype coverage", () => {
  it("lists folder scenarios using the synthetic folder inventory and saved folder view", () => {
    expect(SCENARIOS.find((scenario) => scenario.id === "kontor-folders")).toMatchObject({
      inventory: "folders", sources: false, settings: { grouping: "folders", layout: "grouped" }, start: { tab: "Sessions", grouping: "folders" },
    });
    expect(SCENARIOS.find((scenario) => scenario.id === "kontor-folders-sidebar")).toMatchObject({
      inventory: "folders", settings: { grouping: "folders" }, start: { sheet: "switch" },
    });
    expect(SCENARIOS.find((scenario) => scenario.id === "kontor-folders-archived")).toMatchObject({ start: { status: "archived", grouping: "folders" } });
    expect(SCENARIOS.find((scenario) => scenario.id === "kontor-folders-cleanup")).toMatchObject({
      inventory: "folders", settings: { grouping: "folders" }, start: { tab: "Sessions", sheet: "cleanup" },
    });
  });

  it("projects the synthetic fixture through the real shared folder tree with all required homes and exceptions", () => {
    expect(kontor.slice(0, 4).map((group) => group.label)).toEqual(KONTOR_FIXED_PROJECTS.map((project) => project.label));
    expect(kontor.slice(0, 4).map((group) => group.key)).toEqual(["folders:project:adam", "folders:project:tickets", "folders:project:pr-review", "folders:project:pr-keeper"]);
    // Proven Adam conversations (LSA, TPM, promoted ADAM/ADHOC), including archived access.
    for (const id of ["agt_f_lsa_401", "agt_f_lsa_402", "agt_f_tpm_401", "agt_f_adam_promoted", "agt_f_lsa_archived"]) {
      expect(pathOf(kontor, id), id).toEqual(["Adam", "Conversations"]);
    }
    // Unanimous Kontor association wraps epic ASMA-401 and its ticket workspace.
    expect(pathOf(kontor, "agt_f_swe_402")).toEqual(["Kontor", "Epic • ASMA-401", "Ticket • ASMA-402 • Audit export"]);
    expect(pathOf(kontor, "agt_f_qa_402")).toEqual(["Kontor", "Epic • ASMA-401", "Ticket • ASMA-402 • Audit export"]);
    expect(pathOf(kontor, "agt_f_aud_402_archived")).toEqual(["Kontor", "Epic • ASMA-401", "Ticket • ASMA-402 • Audit export"]);
    // Conflicting workstreams never create a speculative wrapper.
    expect(pathOf(kontor, "agt_f_swe_406")).toEqual(["Epic • ASMA-405", "Ticket • ASMA-406 • Parallel build"]);
    expect(allGroups(kontor).some((group) => group.label === "Platform")).toBe(false);
    // Standalone Tickets and duplicate titles stay distinct.
    expect(pathOf(kontor, "agt_f_swe_403")).toEqual(["Tickets", "Ticket • ASMA-403 • Standalone ticket"]);
    expect(pathOf(kontor, "agt_f_swe_403_dup")).toEqual(["Tickets", "Ticket • ASMA-403 • Standalone ticket"]);
    expect(pathOf(kontor, "agt_f_swe_403")).toEqual(pathOf(kontor, "agt_f_swe_403_dup"));
    // Shared owner folders and PR split.
    expect(pathOf(kontor, "agt_f_adv_adam")).toEqual(["Adam", "Advisors"]);
    expect(pathOf(kontor, "agt_f_adv_401")).toEqual(["Kontor", "Epic • ASMA-401", "Advisors"]);
    expect(pathOf(kontor, "agt_f_csw_402")).toEqual(["Tickets", "Committees"]);
    expect(pathOf(kontor, "agt_f_inv_401")).toEqual(["Adam", "Investigations"]);
    expect(pathOf(kontor, "agt_f_rev_general")).toEqual(["PR Review", "Reviews"]);
    expect(pathOf(kontor, "agt_f_rev_specialist")).toEqual(["PR Review", "Specialists"]);
    expect(pathOf(kontor, "agt_f_keeper_followup")).toEqual(["PR Keeper", "Follow-ups"]);
    // Other projects, repeated names, empty workspaces and unresolved reasons are preserved.
    expect(pathOf(kontor, "agt_f_site_a")).toEqual(["Website · proj_f_site_a", "website"]);
    expect(pathOf(kontor, "agt_f_site_b")).toEqual(["Website · proj_f_site_b", "website"]);
    expect(pathOf(kontor, "agt_f_site_archived")).toEqual(["Website · proj_f_site_a", "website"]);
    expect(allGroups(kontor).some((group) => group.label === "docs" && group.sessions.length === 0)).toBe(true);
    expect(kontor.some((group) => group.label === "Empty native project")).toBe(true);
    const unresolved = kontor.find((group) => group.label === "Unresolved")!;
    expect(unresolved.groups.map((group) => group.label)).toEqual(expect.arrayContaining([
      "Conflicting desk signals", "Unrecognized desk label", "Workspace reference not found", "Project reference not found",
      "Conflicting ticket labels", "Unmatched — no confirmed home",
    ]));
    for (const id of ["agt_f_conflict_desk", "agt_f_unknown_desk", "agt_f_missing_ws", "agt_f_missing_proj", "agt_f_conflict_labels", "agt_f_unmatched"]) {
      expect(pathOf(kontor, id)[0], id).toBe("Unresolved");
    }
    // Tickets owns its desk sessions directly even without a ticket key; no ticket workspace is invented.
    expect(pathOf(kontor, "agt_f_tickets_no_key")).toEqual(["Tickets"]);
  });

  it("keeps Kontor-only references and workstream wrappers out of the Paseo sidebar projection while sharing the folders", () => {
    expect(references(paseo)).toEqual([]);
    expect(allGroups(paseo).some((group) => group.kind === "workstream")).toBe(false);
    expect(pathOf(paseo, "agt_f_swe_402")).toEqual(["Epic • ASMA-401", "Ticket • ASMA-402 • Audit export"]);
    expect(pathOf(paseo, "agt_f_lsa_401")).toEqual(["Adam", "Conversations"]);
    expect(pathOf(paseo, "agt_f_rev_specialist")).toEqual(["PR Review", "Specialists"]);
    const kontorReferences = references(kontor);
    expect(kontorReferences.map((reference) => reference.id).sort()).toEqual(["agt_f_lsa_401", "agt_f_lsa_402", "agt_f_tpm_401"]);
    expect(kontorReferences.find((reference) => reference.id === "agt_f_lsa_402")).toMatchObject({
      path: ["Kontor", "Epic • ASMA-401", "Ticket • ASMA-402 • Audit export"], association: "ticket key ASMA-402 · epic key ASMA-401",
    });
    // Every session row exists once; references are not another session row.
    const sessionIds = flattenOrganizationTree(kontor, allExpanded(kontor), false, () => true).flatMap((row) => row.kind === "session" ? [row.entry.id] : []);
    expect(sessionIds).toHaveLength(entries.length);
    expect(new Set(sessionIds).size).toBe(entries.length);
  });

  it("keeps fixed roots in unfiltered All work and hides empty ones under filters, preserving archive access", () => {
    const all = filterOrganizationTree(kontor, () => true, (group) => group.alwaysVisible === true);
    expect(all.slice(0, 4).map((group) => group.label)).toEqual(["Adam", "Tickets", "PR Review", "PR Keeper"]);
    const filtered = filterOrganizationTree(kontor, (entry) => entry.id === "agt_f_lsa_402");
    expect(filtered.map((group) => group.label)).toEqual(["Adam", "Kontor"]);
    // The archived fixture row is present in the shared tree, and its status filter is owned by the native view.
    expect(entries.find((entry) => entry.id === "agt_f_lsa_archived")?.archivedAt).toBeTruthy();
    expect(allGroups(kontor).some((group) => group.sessions.some((session) => session.id === "agt_f_lsa_archived"))).toBe(true);
  });

  it("serves the synthetic folder scenario through the fixture host and keeps saved folder choice in its own settings document", async () => {
    vi.stubGlobal("window", { location: { search: "?scenario=kontor-folders" } });
    const runtime = await import("../src/host/runtime");
    expect(runtime.fixtureSessions()).toHaveLength(entries.length);
    expect(runtime.settingsSnapshot().values.grouping).toBe("hierarchy");
    expect(runtime.settingsSnapshot().values).not.toHaveProperty("folders");
    expect(runtime.foldersSnapshot().values).toEqual({ folders: true });
    // Saving another v1 preference leaves the folder document unchanged and never stores "folders" in the v1 document.
    expect(await runtime.saveSettings({ ...runtime.settingsSnapshot().values, appearance: "dark" }, runtime.settingsSnapshot().revision)).toBe(true);
    expect(runtime.settingsSnapshot().values.appearance).toBe("dark");
    expect(runtime.foldersSnapshot().values).toEqual({ folders: true });
    expect(runtime.settingsSnapshot().values).not.toHaveProperty("folders");
    // The seeded fixture is page memory only; a simulated update changes only its in-memory row.
    const before = runtime.fixtureSessions().find((row) => row.agent.id === "agt_f_swe_402")!.agent.updatedAt;
    runtime.simulateUpdate("agt_f_swe_402", { status: "idle" }, "synthetic review update");
    expect(runtime.fixtureSessions().find((row) => row.agent.id === "agt_f_swe_402")!.agent.status).toBe("idle");
    expect(runtime.fixtureSessions().find((row) => row.agent.id === "agt_f_swe_402")!.agent.updatedAt).not.toBe(before);
  });

  it("serves the read-only cleanup investigation from the fixture host with zero writes and protected rows", async () => {
    vi.stubGlobal("window", { location: { search: "?scenario=kontor-folders-cleanup" } });
    const runtime = await import("../src/host/runtime");
    const before = JSON.stringify(runtime.fixtureSessions());
    const report = placementReconciliationReportSchema.parse(await runtime.invokeRpc("sessions.placement-reconciliation", {}));
    expect(report).toMatchObject({ dryRun: true, writeCount: 0, writes: [], inventoryComplete: true, blockedByInventory: false });
    expect(report.comparison.unchanged).toBe(true);
    // The unresolved synthetic row with no linked work is a manual-review recommendation; linked and unresolved rows stay protected.
    expect(report.candidates.find((candidate) => candidate.sessionId === "agt_f_unmatched")).toMatchObject({
      eligible: true, action: "review-archive-unresolved-placement", placement: "unresolved", blockers: [],
    });
    expect(report.candidates.find((candidate) => candidate.sessionId === "agt_f_missing_ws")?.blockers).toContain("Uncertain placement");
    expect(report.candidates.find((candidate) => candidate.sessionId === "agt_f_lsa_401")?.blockers).toEqual(expect.arrayContaining([
      "Missing work-owner completion declaration", "Missing tracker closed-root verification",
    ]));
    expect(report.candidates.some((candidate) => !candidate.eligible)).toBe(true);
    // The read changes nothing in the fixture host.
    expect(JSON.stringify(runtime.fixtureSessions())).toBe(before);
  });

  it("serves the folder inventory's workspaces and projects through the fixture host, including the sidebar host", async () => {
    vi.stubGlobal("window", { location: { search: "?scenario=kontor-folders-sidebar" } });
    const runtime = await import("../src/host/runtime");
    const fakePaseo = runtime.fakePaseo as unknown as { workspaces: { list: () => Promise<{ entries: { id: string }[] }> }; projects: { list: () => Promise<{ projects: { projectId: string }[] }> } };
    const workspaces = await fakePaseo.workspaces.list();
    expect(workspaces.entries.map((workspace) => workspace.id)).toEqual(FOLDER_WORKSPACES.map((workspace) => workspace.id));
    const projects = await fakePaseo.projects.list();
    expect(projects.projects.map((project) => project.projectId)).toEqual(FOLDER_PROJECTS.map((project) => project.projectId));
    expect(runtime.settingsSnapshot().values.grouping).toBe("hierarchy");
    expect(runtime.foldersSnapshot().values).toEqual({ folders: true });
  });
});

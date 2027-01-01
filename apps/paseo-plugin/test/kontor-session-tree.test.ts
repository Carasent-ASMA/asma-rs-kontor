import { describe, expect, it } from "vitest";
import type { DirectoryEntry } from "../client/session-directory";
import { analyzeKontorPlacements, buildKontorSessionTree, KONTOR_FIXED_PROJECTS } from "../client/kontor-session-tree";
import { buildOrganizationTree, defaultGroupExpanded, filterOrganizationTree, flattenOrganizationTree, type OrganizationGroup, type OrganizationRow } from "../client/session-organization";
import { sessionEntry } from "./session-fixtures";

const projects = [
  { id: "proj_desk_adam", name: "DESK • ADAM" },
  { id: "proj_desk_tickets", name: "DESK • TICKETS" },
  { id: "proj_desk_pr", name: "DESK • PR REVIEW" },
  { id: "proj_desk_pr_keeper", name: "DESK • PR KEEPER" },
  { id: "proj_esw_100", name: "ESW • ASMA-100" },
  { id: "proj_site_a", name: "Website" },
  { id: "proj_site_b", name: "Website" },
  { id: "proj_empty", name: "Empty native project" },
];
const workspaces = [
  { id: "wks_adam_lsa", name: "LSA", projectKey: "proj_desk_adam", projectName: "DESK • ADAM" },
  { id: "wks_adam_tpm", name: "TPM", projectKey: "proj_desk_adam", projectName: "DESK • ADAM" },
  { id: "wks_adam_adhoc", name: "ADHOC", projectKey: "proj_desk_adam", projectName: "DESK • ADAM" },
  { id: "wks_tsw_102", name: "TSW • ASMA-102 • audit export", projectKey: "proj_desk_tickets", projectName: "DESK • TICKETS" },
  { id: "wks_tickets_triage", name: "TICKETS • triage", projectKey: "proj_desk_tickets", projectName: "DESK • TICKETS" },
  { id: "wks_esw_101", name: "TSW • ASMA-101 • fix login", projectKey: "proj_esw_100", projectName: "ESW • ASMA-100" },
  { id: "wks_ecp_100", name: "ECP • ASMA-100", projectKey: "proj_esw_100", projectName: "ESW • ASMA-100" },
  { id: "wks_rsw_1", name: "RSW • ASMA-101 • repo#1", projectKey: "proj_desk_pr", projectName: "DESK • PR REVIEW" },
  { id: "wks_rsw_2", name: "RSW • ASMA-102 • repo#2", projectKey: "proj_desk_pr", projectName: "DESK • PR REVIEW" },
  { id: "wks_prk", name: "PR KEEPER • follow-ups", projectKey: "proj_desk_pr_keeper", projectName: "DESK • PR KEEPER" },
  { id: "wks_asw_100", name: "ASW • ASMA-100 • advisory", projectKey: "proj_esw_100", projectName: "ESW • ASMA-100" },
  { id: "wks_asw_adam", name: "ASW • ASMA-9999 • advisory", projectKey: "proj_desk_adam", projectName: "DESK • ADAM" },
  { id: "wks_asw_empty", name: "ASW • ASMA-8888 • empty advisory", projectKey: "proj_desk_adam", projectName: "DESK • ADAM" },
  { id: "wks_csw_102", name: "CSW • ASMA-102 • committee", projectKey: "proj_desk_tickets", projectName: "DESK • TICKETS" },
  { id: "wks_inv_9912", name: "ISW • Investigations • ASMA-9912", projectKey: "proj_desk_adam", projectName: "DESK • ADAM" },
  { id: "wks_site_a_website", name: "website", projectKey: "proj_site_a", projectName: "Website" },
  { id: "wks_site_a_docs", name: "docs", projectKey: "proj_site_a", projectName: "Website" },
  { id: "wks_site_b_website", name: "website", projectKey: "proj_site_b", projectName: "Website" },
  { id: "wks_isw_plain", name: "ISW • ASMA-7777 • notes", projectKey: "proj_site_a", projectName: "Website" },
  { id: "wks_orphan", name: "Orphan", projectKey: "proj_missing", projectName: null },
];

type Seed = {
  id: string; title: string; ws: string | null; labels?: Record<string, string>; archived?: boolean;
  status?: DirectoryEntry["status"]; workspaceName?: string | null; projectKey?: string | null; projectName?: string | null;
};
function entry(seed: Seed): DirectoryEntry {
  const workspace = workspaces.find((value) => value.id === seed.ws);
  const base = sessionEntry(seed.id, {
    title: seed.title,
    status: seed.status ?? "idle",
    archivedAt: seed.archived ? "2026-12-29T00:00:00.000Z" : null,
    workspaceId: seed.ws,
    workspaceName: seed.workspaceName === undefined ? workspace?.name ?? null : seed.workspaceName,
    projectKey: seed.projectKey === undefined ? workspace?.projectKey ?? null : seed.projectKey,
    projectName: seed.projectName === undefined ? workspace?.projectName ?? null : seed.projectName,
    labels: seed.labels ?? {},
  });
  return {
    ...base,
    workspaceName: seed.workspaceName === undefined ? workspace?.name ?? null : seed.workspaceName,
    projectKey: seed.projectKey === undefined ? workspace?.projectKey ?? null : seed.projectKey,
    projectName: seed.projectName === undefined ? workspace?.projectName ?? null : seed.projectName,
  };
}

const seeds: Seed[] = [
  { id: "agt_tree_lsa_101", title: "LSA • ASMA-101 • Fix login lead", ws: "wks_adam_lsa", status: "running", labels: { workstream: "Kontor", role: "LSA", "jira.issue": "ASMA-101", epic: "ASMA-100" } },
  { id: "agt_tree_tpm_100", title: "TPM • ASMA-101 • Epic delivery lead", ws: "wks_adam_tpm", labels: { workstream: "Kontor", role: "TPM", epic: "ASMA-100", "jira.issue": "ASMA-101" } },
  { id: "agt_tree_lsa_adhoc", title: "LSA • ADHOC • Promoted ad hoc thread", ws: "wks_adam_adhoc", status: "running", labels: { workstream: "Kontor", role: "LSA" } },
  { id: "agt_tree_lsa_unlinked", title: "LSA • ADHOC • Unlinked conversation", ws: "wks_adam_lsa", labels: { role: "LSA" } },
  { id: "agt_tree_lsa_archived", title: "LSA • ADHOC • Archived thread", ws: "wks_adam_lsa", archived: true, labels: { workstream: "Kontor", role: "LSA" } },
  { id: "agt_tree_lsa_epic_only", title: "LSA • ASMA-100 • Epic-only lead", ws: "wks_adam_lsa", labels: { workstream: "Kontor", role: "LSA", epic: "ASMA-100" } },
  { id: "agt_tree_swe_102", title: "SWE • ASMA-102 • Audit export", ws: "wks_tsw_102", labels: { workstream: "Kontor", role: "SWE", "jira.issue": "ASMA-102" } },
  { id: "agt_tree_qa_102", title: "QA • ASMA-102 • Verify export", ws: "wks_tsw_102", labels: { workstream: "Kontor", role: "QA", task: "ASMA-102" } },
  { id: "agt_tree_aud_102_archived", title: "AUD • ASMA-102 • Archived audit", ws: "wks_tsw_102", archived: true, labels: { role: "AUD", "jira.issue": "ASMA-102" } },
  { id: "agt_tree_swe_103", title: "SWE • ASMA-103 • Standalone ticket", ws: "wks_tsw_102", status: "running", labels: { role: "SWE", "jira.issue": "ASMA-103" } },
  { id: "agt_tree_tickets_no_key", title: "SWE • ADHOC • Tickets desk without ticket key", ws: "wks_tickets_triage", labels: { role: "SWE" } },
  { id: "agt_tree_swe_101", title: "SWE • ASMA-101 • Fix login implementation", ws: "wks_esw_101", status: "running", labels: { workstream: "Kontor", role: "SWE", "jira.issue": "ASMA-101" } },
  { id: "agt_tree_qa_101", title: "QA • ASMA-101 • Verify login fix", ws: "wks_esw_101", labels: { workstream: "Kontor", role: "QA", task: "ASMA-101" } },
  { id: "agt_tree_aud_101", title: "AUD • ASMA-101 • Audit login fix", ws: "wks_esw_101", labels: { role: "AUD", "jira.issue": "ASMA-101" } },
  { id: "agt_tree_epic_only", title: "SWE • ASMA-100 • Epic coordination", ws: "wks_ecp_100", labels: { role: "SWE", epic: "ASMA-100" } },
  { id: "agt_tree_rev_a", title: "REV A • ASMA-101 • General review", ws: "wks_rsw_1", labels: { desk: "pr-review", "desk.role": "rev a", workstream: "Kontor" } },
  { id: "agt_tree_rev_tpm", title: "TPM • EX-1 • Review coordination", ws: "wks_rsw_1", labels: { desk: "pr-review", "desk.role": "adam", role: "TPM" } },
  { id: "agt_tree_rev_db", title: "REV DB • ASMA-102 • Database review", ws: "wks_rsw_2", labels: { desk: "pr-review", "desk.role": "rev db" } },
  { id: "agt_tree_rev_sec", title: "REV SEC • ASMA-102 • Security review", ws: "wks_rsw_2", labels: { desk: "pr-review", "desk.role": "rev sec", role: "REV SEC" } },
  { id: "agt_tree_pr_keeper", title: "SWE • ASMA-101 • PR follow-up", ws: "wks_prk", labels: { desk: "pr-keeper", role: "SWE", workstream: "Kontor" } },
  { id: "agt_tree_adv_a", title: "ADV A • ASMA-100 • Advisory seat A", ws: "wks_asw_100", labels: { role: "ADV", epic: "ASMA-100", workstream: "Kontor" } },
  { id: "agt_tree_adv_b", title: "ADV B • ASMA-100 • Advisory seat B", ws: "wks_asw_100", labels: { role: "ADV", epic: "ASMA-100", workstream: "Kontor" } },
  { id: "agt_tree_csw_a", title: "SEAT A • ASMA-102 • Committee seat A", ws: "wks_csw_102", labels: { role: "SEAT A", "jira.issue": "ASMA-102", workstream: "Kontor" } },
  { id: "agt_tree_csw_judge", title: "JUDGE • ASMA-102 • Committee judge", ws: "wks_csw_102", labels: { role: "JUDGE", "jira.issue": "ASMA-102", workstream: "Kontor" } },
  { id: "agt_tree_inv_a", title: "RESEARCH • ADHOC • Investigation interview", ws: "wks_inv_9912", labels: { role: "RESEARCH", workstream: "Kontor" } },
  { id: "agt_tree_adv_adam", title: "ADV C • ADHOC • Advisory seat under Adam", ws: "wks_asw_adam", labels: { role: "ADV", workstream: "Kontor" } },
  { id: "agt_tree_isw_plain", title: "RESEARCH • ADHOC • Plain ISW workspace", ws: "wks_isw_plain", labels: { role: "RESEARCH", workstream: "Kontor" } },
  { id: "agt_tree_site_a", title: "SWE • ADHOC • Marketing site maintenance", ws: "wks_site_a_website", labels: { role: "SWE" } },
  { id: "agt_tree_site_b", title: "DESIGN • ADHOC • Second site session", ws: "wks_site_b_website", labels: { role: "DESIGN" } },
  { id: "agt_tree_site_archived", title: "SWE • ADHOC • Archived site session", ws: "wks_site_a_website", archived: true, labels: { role: "SWE" } },
  { id: "agt_tree_conflict_desk", title: "REV A • ASMA-102 • Conflicting desk signals", ws: "wks_csw_102", labels: { desk: "pr-review", workstream: "Kontor" } },
  { id: "agt_tree_unknown_desk", title: "SWE • ASMA-555 • Mystery desk", ws: "wks_site_a_website", labels: { desk: "mystery-desk", role: "SWE" } },
  { id: "agt_tree_missing_ws", title: "SWE • ASMA-404 • Missing workspace ref", ws: "wks_missing", workspaceName: null, projectKey: null, projectName: null, labels: { role: "SWE", "jira.issue": "ASMA-404", workstream: "Kontor" } },
  { id: "agt_tree_missing_proj", title: "QA • ASMA-405 • Orphan project ref", ws: "wks_orphan", workspaceName: "Orphan", projectKey: null, projectName: null, labels: { role: "QA", task: "ASMA-405", workstream: "Kontor" } },
  { id: "agt_tree_unmatched", title: "SWE • ADHOC • No workspace or key", ws: null, workspaceName: null, projectKey: null, projectName: null, labels: { role: "SWE" } },
  { id: "agt_tree_conflict_labels", title: "SWE • ASMA-101 • Conflicting ticket labels", ws: "wks_tsw_102", labels: { role: "SWE", "jira.issue": "ASMA-101", task: "ASMA-102" } },
];
const entries = seeds.map(entry);
const input = { entries, projects, workspaces, labelsComplete: true };

type Located = { readonly group: OrganizationGroup; readonly path: readonly OrganizationGroup[] };
function locate(groups: readonly OrganizationGroup[], predicate: (group: OrganizationGroup) => boolean, path: readonly OrganizationGroup[] = []): Located | null {
  for (const group of groups) {
    if (predicate(group)) return { group, path: [...path, group] };
    const nested = locate(group.groups, predicate, [...path, group]);
    if (nested) return nested;
  }
  return null;
}
function findAll(groups: readonly OrganizationGroup[], predicate: (group: OrganizationGroup) => boolean, path: readonly OrganizationGroup[] = [], found: Located[] = []): Located[] {
  for (const group of groups) {
    if (predicate(group)) found.push({ group, path: [...path, group] });
    findAll(group.groups, predicate, [...path, group], found);
  }
  return found;
}
function rowsOf(groups: readonly OrganizationGroup[], expanded: Record<string, boolean> = {}): OrganizationRow[] {
  return flattenOrganizationTree(groups, expanded, false, (group) => group.defaultExpanded ?? defaultGroupExpanded(group));
}

const kontor = buildKontorSessionTree({ ...input, treeMode: "kontor" });
const paseo = buildKontorSessionTree({ ...input, treeMode: "paseo" });

function pathLabels(located: Located): string[] {
  return located.path.map((group) => group.label);
}
function groupOf(id: string, tree: readonly OrganizationGroup[] = kontor): Located {
  const rows = rowsOf(tree, Object.fromEntries(allGroupKeys(tree).map((key) => [key, true])));
  const row = rows.find((item) => item.kind === "session" && item.entry.id === id);
  if (!row || row.kind !== "session") throw new Error(`missing session ${id}`);
  // Walk the full group tree by parentKey.
  const byKey = new Map(allGroups(tree).map((group) => [group.key, group]));
  const path: OrganizationGroup[] = [];
  let parent: string | null = row.parentKey;
  while (parent) {
    const group = byKey.get(parent);
    if (!group) break;
    path.unshift(group);
    parent = group.parentKey;
  }
  return { group: path[path.length - 1]!, path };
}
function allGroups(groups: readonly OrganizationGroup[]): OrganizationGroup[] {
  return groups.flatMap((group) => [group, ...allGroups(group.groups)]);
}
function allGroupKeys(groups: readonly OrganizationGroup[]): string[] {
  return allGroups(groups).map((group) => group.key);
}

describe("Kontor folder projection", () => {
  it("uses the four fixed top-level folders in order and gives each epic its own top-level project", () => {
    expect(kontor.slice(0, 4).map((group) => group.label)).toEqual(KONTOR_FIXED_PROJECTS.map((project) => project.label));
    expect(kontor.slice(0, 4).every((group) => group.kind === "project" && group.alwaysVisible)).toBe(true);
    const epic = locate(kontor, (group) => group.label === "Epic • ASMA-100")!;
    expect(epic.path.map((group) => group.label)).toEqual(["Kontor", "Epic • ASMA-100"]);
    const paseoEpic = locate(paseo, (group) => group.label === "Epic • ASMA-100")!;
    expect(paseoEpic.path.map((group) => group.label)).toEqual(["Epic • ASMA-100"]);
    expect(kontor.some((group) => /^(Advisors|Committees|Investigations)$/.test(group.label))).toBe(false);
    expect(epic.group.parentKey).toBe("folders:workstream:Kontor");
    expect(paseoEpic.group.parentKey).toBeNull();
  });

  it("places conversations, tickets, epics, reviews and follow-ups by authoritative folders", () => {
    for (const tree of [kontor, paseo]) {
      for (const id of ["agt_tree_lsa_101", "agt_tree_tpm_100", "agt_tree_lsa_adhoc", "agt_tree_lsa_unlinked", "agt_tree_lsa_archived", "agt_tree_lsa_epic_only"]) {
        expect(pathLabels(groupOf(id, tree))).toEqual(["Adam", "Conversations"]);
      }
      expect(pathLabels(groupOf("agt_tree_rev_tpm", tree))).toEqual(["PR Review", "Reviews"]);
      expect(pathLabels(groupOf("agt_tree_rev_a", tree))).toEqual(["PR Review", "Reviews"]);
      expect(pathLabels(groupOf("agt_tree_rev_db", tree))).toEqual(["PR Review", "Specialists"]);
      expect(pathLabels(groupOf("agt_tree_rev_sec", tree))).toEqual(["PR Review", "Specialists"]);
      expect(pathLabels(groupOf("agt_tree_pr_keeper", tree))).toEqual(["PR Keeper", "Follow-ups"]);
      expect(pathLabels(groupOf("agt_tree_swe_102", tree))).toEqual(["Tickets", "Ticket • ASMA-102 • Audit export"]);
      expect(pathLabels(groupOf("agt_tree_swe_103", tree))).toEqual(["Tickets", "Ticket • ASMA-103 • Standalone ticket"]);
      expect(pathLabels(groupOf("agt_tree_swe_101", tree))).toEqual(tree === kontor
        ? ["Kontor", "Epic • ASMA-100", "Ticket • ASMA-101 • Fix login implementation"]
        : ["Epic • ASMA-100", "Ticket • ASMA-101 • Fix login implementation"]);
    }
    expect(entries.every((value) => value.id.length > 0)).toBe(true);
  });

  it("consolidates shared Advisors, Committees and Investigations inside their owning folder", () => {
    for (const tree of [kontor, paseo]) {
      const epicSharedPath = tree === kontor ? ["Kontor", "Epic • ASMA-100", "Advisors"] : ["Epic • ASMA-100", "Advisors"];
      expect(pathLabels(groupOf("agt_tree_adv_a", tree))).toEqual(epicSharedPath);
      expect(pathLabels(groupOf("agt_tree_adv_b", tree))).toEqual(epicSharedPath);
      expect(groupOf("agt_tree_adv_a", tree).group.key).toBe(groupOf("agt_tree_adv_b", tree).group.key);
      expect(pathLabels(groupOf("agt_tree_adv_adam", tree))).toEqual(["Adam", "Advisors"]);
      expect(pathLabels(groupOf("agt_tree_csw_a", tree))).toEqual(["Tickets", "Committees"]);
      expect(pathLabels(groupOf("agt_tree_csw_judge", tree))).toEqual(["Tickets", "Committees"]);
      expect(pathLabels(groupOf("agt_tree_inv_a", tree))).toEqual(["Adam", "Investigations"]);
      // ISW is a structured shared-workspace prefix even under another project.
      expect(pathLabels(groupOf("agt_tree_isw_plain", tree))).toEqual(["Adam", "Investigations"]);
      const shared = findAll(tree, (group) => ["Advisors", "Committees", "Investigations"].includes(group.label));
      expect(shared.filter((item) => item.group.label === "Advisors").map((item) => item.path.at(-2)?.label).sort()).toEqual(["Adam", "Epic • ASMA-100"]);
      expect(shared.filter((item) => item.group.label === "Committees")).toHaveLength(1);
      expect(shared.filter((item) => item.group.label === "Investigations")).toHaveLength(1);
      expect(findAll(tree, (group) => /^(ASW|CSW) •/.test(group.label))).toEqual([]);
    }
  });

  it("adds Kontor-only workstream wrappers and lead references, never duplicating session rows", () => {
    const standalone = groupOf("agt_tree_swe_102");
    expect(standalone.path.map((group) => group.label)).toEqual(["Tickets", "Ticket • ASMA-102 • Audit export"]);
    const epicTicket = groupOf("agt_tree_swe_101");
    expect(epicTicket.path.map((group) => group.label)).toEqual(["Kontor", "Epic • ASMA-100", "Ticket • ASMA-101 • Fix login implementation"]);
    const references = findAll(kontor, (group) => (group.references?.length ?? 0) > 0).flatMap((item) => (item.group.references ?? []).map((reference) => ({ reference, group: item.group, path: item.path })));
    expect(references.map(({ reference }) => reference.entry.id).sort()).toEqual(["agt_tree_lsa_101", "agt_tree_lsa_epic_only", "agt_tree_tpm_100"]);
    expect(findAll(paseo, (group) => (group.references?.length ?? 0) > 0)).toEqual([]);
    expect(findAll(kontor, (group) => group.kind === "workstream").map((item) => item.group.label)).toEqual(["Kontor"]);
    expect(findAll(paseo, (group) => group.kind === "workstream")).toEqual([]);
    const ticketRef = references.find(({ reference }) => reference.entry.id === "agt_tree_lsa_101")!;
    expect(ticketRef.group.label).toBe("Ticket • ASMA-101 • Fix login implementation");
    expect(pathLabels({ group: ticketRef.group, path: [...ticketRef.path.slice(0, -1), ticketRef.group] })).toContain("Ticket • ASMA-101 • Fix login implementation");
    const epicRef = references.find(({ reference }) => reference.entry.id === "agt_tree_lsa_epic_only")!;
    expect(epicRef.group.label).toBe("Epic • ASMA-100");
    const rows = rowsOf(kontor);
    const sessionRows = rows.filter((row) => row.kind === "session").map((row) => row.kind === "session" ? row.entry.id : "");
    expect(sessionRows.filter((id) => id === "agt_tree_lsa_101")).toHaveLength(1);
    expect(rows.filter((row) => row.kind === "reference").map((row) => row.kind === "reference" ? row.entry.id : "").sort()).toEqual(["agt_tree_lsa_101", "agt_tree_lsa_epic_only", "agt_tree_tpm_100"]);
  });

  it("preserves other projects, repeated names, empty workspaces and unresolved reasons", () => {
    const websites = findAll(kontor, (group) => group.label.startsWith("Website"));
    expect(websites.map((item) => item.group.label).sort()).toEqual(["Website · proj_site_a", "Website · proj_site_b"]);
    expect(websites.map((item) => item.group.key)).toHaveLength(2);
    expect(pathLabels(groupOf("agt_tree_site_a"))).toEqual(["Website · proj_site_a", "website"]);
    expect(pathLabels(groupOf("agt_tree_site_b"))).toEqual(["Website · proj_site_b", "website"]);
    expect(findAll(kontor, (group) => group.label === "docs")).toHaveLength(1);
    expect(findAll(kontor, (group) => group.label === "Empty native project")).toHaveLength(1);
    const unresolved = locate(kontor, (group) => group.label === "Unresolved")!;
    const reasons = unresolved.group.groups.map((group) => group.label);
    expect(reasons).toEqual(expect.arrayContaining([
      "Conflicting desk signals", "Unrecognized desk label", "Workspace reference not found", "Project reference not found",
      "Conflicting ticket labels", "Unmatched — no confirmed home",
    ]));
    for (const id of ["agt_tree_conflict_desk", "agt_tree_unknown_desk", "agt_tree_missing_ws", "agt_tree_missing_proj", "agt_tree_conflict_labels", "agt_tree_unmatched"]) {
      expect(pathLabels(groupOf(id))[0], id).toBe("Unresolved");
    }
    // Ticketless Tickets-desk and epic-team sessions stay directly on Tickets or Epic without a ticket workspace.
    expect(pathLabels(groupOf("agt_tree_tickets_no_key"))).toEqual(["Tickets"]);
    expect(pathLabels(groupOf("agt_tree_epic_only"))).toEqual(["Kontor", "Epic • ASMA-100"]);
    const analysis = analyzeKontorPlacements(input).byId;
    expect(analysis.get("agt_tree_missing_ws")?.uncertainReason).toBe("workspace-missing");
    expect(analysis.get("agt_tree_missing_proj")?.uncertainReason).toBe("project-missing");
    expect(analysis.get("agt_tree_conflict_labels")?.uncertainReason).toBe("ticket-labels-conflict");
  });

  it("keeps fixed roots in unfiltered All work, hides empty ones when filtering, keeps duplicate IDs distinct and preserves saved disclosure/order", () => {
    const allWork = filterOrganizationTree(kontor, () => true, (group) => group.kind === "project" && group.alwaysVisible === true);
    expect(allWork.slice(0, 4).map((group) => group.label)).toEqual(["Adam", "Tickets", "PR Review", "PR Keeper"]);
    const allRows = flattenOrganizationTree(allWork, {}, false, (group) => group.defaultExpanded ?? false);
    expect(allRows.filter((row) => row.kind === "group" && row.group.alwaysVisible === true).map((row) => row.kind === "group" ? row.group.label : "")).toEqual(["Adam", "Tickets", "PR Review", "PR Keeper"]);
    // Unfiltered All work hides no root, but the sidebar's always-filtered tree drops empty preserved projects.
    const sidebarAll = filterOrganizationTree(kontor, () => true);
    expect(sidebarAll.some((group) => group.label === "Empty native project")).toBe(false);
    // A fixed root with no sessions stays in unfiltered All work and disappears under any filter.
    const emptyTree = buildKontorSessionTree({ entries: [], projects: [], workspaces: [], treeMode: "kontor" });
    const allEmpty = filterOrganizationTree(emptyTree, () => true, (group) => group.alwaysVisible === true);
    expect(allEmpty.map((group) => group.label)).toEqual(["Adam", "Tickets", "PR Review", "PR Keeper"]);
    expect(flattenOrganizationTree(allEmpty, {}, false, (group) => group.defaultExpanded ?? false).some((row) => row.kind === "empty" && row.note === "No sessions")).toBe(true);
    expect(filterOrganizationTree(emptyTree, (entry) => entry.id === "none")).toEqual([]);
    const myWork = filterOrganizationTree(kontor, (entry) => entry.id === "agt_tree_lsa_101");
    expect(myWork.find((group) => group.label === "PR Keeper")).toBeUndefined();
    const filtered = filterOrganizationTree(kontor, (entry) => entry.id === "agt_tree_lsa_101");
    // The lead's own home and its Kontor reference under the owning ticket both match.
    expect(filtered.map((group) => group.label)).toEqual(["Adam", "Kontor"]);
    const adam = filtered.find((group) => group.label === "Adam")!;
    expect(adam.groups.map((group) => group.label)).toEqual(["Conversations"]);
    expect(adam.groups.find((group) => group.label === "Conversations")!.sessions.map((entry) => entry.id)).toEqual(["agt_tree_lsa_101"]);
    expect(filterOrganizationTree(kontor, () => false)).toEqual([]);
    const ordered = buildOrganizationTree({ ...input, grouping: "folders", siblingOrder: { "folders:project:adam/conversations": ["session:agt_tree_tpm_100", "session:agt_tree_lsa_101"] } });
    const orderedAdam = ordered.find((group) => group.label === "Adam")!;
    expect(orderedAdam.groups.find((group) => group.label === "Conversations")!.sessions[0]!.id).toBe("agt_tree_tpm_100");
    const disclosure = rowsOf(kontor, { "folders:project:adam": false });
    expect(disclosure.some((row) => row.kind === "session" && row.entry.id === "agt_tree_lsa_101")).toBe(false);
    expect(disclosure.some((row) => row.kind === "group" && row.group.key === "folders:project:adam")).toBe(true);
  });

  it("does not merge aliased projects by title and preserves exact native titles", () => {
    const tree = buildKontorSessionTree({ ...input, treeMode: "kontor" });
    const sessions = rowsOf(tree).flatMap((row) => row.kind === "session" ? [row.entry] : []);
    expect(new Set(sessions.map((entry) => entry.id)).size).toBe(entries.length);
    for (const entry of entries) expect(sessions.find((item) => item.id === entry.id)?.title).toBe(entry.title);
  });
});
describe("Kontor folder precedence and native preservation", () => {
  function localEntry(seed: { id: string; title: string; ws: { id: string; name: string; projectKey: string | null; projectName: string | null } | null; labels?: Record<string, string>; workspaceName?: string | null; projectKey?: string | null; projectName?: string | null }): DirectoryEntry {
    const ws = seed.ws;
    return {
      ...sessionEntry(seed.id, {
        title: seed.title,
        workspaceId: ws?.id ?? null,
        workspaceName: seed.workspaceName === undefined ? ws?.name ?? null : seed.workspaceName,
        projectKey: seed.projectKey === undefined ? ws?.projectKey ?? null : seed.projectKey,
        projectName: seed.projectName === undefined ? ws?.projectName ?? null : seed.projectName,
        labels: seed.labels ?? {},
      }),
      workspaceName: seed.workspaceName === undefined ? ws?.name ?? null : seed.workspaceName,
      projectKey: seed.projectKey === undefined ? ws?.projectKey ?? null : seed.projectKey,
      projectName: seed.projectName === undefined ? ws?.projectName ?? null : seed.projectName,
    };
  }

  it("applies primary DESK identity before LSA/TPM/ADHOC workspace hints and promotes ADHOC only for leadership", () => {
    const localProjects = [
      { id: "p_adam", name: "DESK • ADAM" },
      { id: "p_tickets", name: "DESK • TICKETS" },
      { id: "p_review", name: "DESK • PR REVIEW" },
      { id: "p_keeper", name: "DESK • PR KEEPER" },
      { id: "p_plain", name: "Website" },
    ];
    const ws = (id: string, name: string, projectKey: string, projectName: string) => ({ id, name, projectKey, projectName });
    const localWorkspaces = [
      ws("w_adam_lsa", "LSA", "p_adam", "DESK • ADAM"),
      ws("w_adam_adhoc", "ADHOC", "p_adam", "DESK • ADAM"),
      ws("w_tickets_lsa", "LSA", "p_tickets", "DESK • TICKETS"),
      ws("w_tickets_tpm", "TPM", "p_tickets", "DESK • TICKETS"),
      ws("w_tickets_adhoc", "ADHOC", "p_tickets", "DESK • TICKETS"),
      ws("w_review_lsa", "LSA", "p_review", "DESK • PR REVIEW"),
      ws("w_review_adhoc", "ADHOC", "p_review", "DESK • PR REVIEW"),
      ws("w_keeper_lsa", "LSA", "p_keeper", "DESK • PR KEEPER"),
      ws("w_plain_adhoc", "ADHOC", "p_plain", "Website"),
      ws("w_plain_lsa", "LSA", "p_plain", "Website"),
    ];
    const localEntries = [
      localEntry({ id: "prec_adam_lsa", title: "LSA • ADHOC • Adam lead", ws: localWorkspaces[0]!, labels: { role: "LSA" } }),
      localEntry({ id: "prec_adam_adhoc", title: "ADAM • ADHOC • Adam promoted", ws: localWorkspaces[1]!, labels: { role: "ADAM" } }),
      localEntry({ id: "prec_tickets_lsa", title: "LSA • ADHOC • Tickets lead", ws: localWorkspaces[2]!, labels: { role: "LSA" } }),
      localEntry({ id: "prec_tickets_tpm", title: "TPM • ADHOC • Tickets TPM", ws: localWorkspaces[3]!, labels: { role: "TPM" } }),
      localEntry({ id: "prec_tickets_adhoc", title: "SWE • ADHOC • Tickets worker", ws: localWorkspaces[4]!, labels: { role: "SWE" } }),
      localEntry({ id: "prec_review_lsa", title: "LSA • ADHOC • Review lead", ws: localWorkspaces[5]!, labels: { role: "LSA" } }),
      localEntry({ id: "prec_review_adhoc", title: "REV A • ASMA-700 • Review room", ws: localWorkspaces[6]!, labels: { role: "REV A" } }),
      localEntry({ id: "prec_keeper_lsa", title: "SWE • ASMA-701 • Keeper follow-up", ws: localWorkspaces[7]!, labels: { role: "SWE", "jira.issue": "ASMA-701" } }),
      localEntry({ id: "prec_plain_adhoc_swe", title: "SWE • ADHOC • Ordinary worker", ws: localWorkspaces[8]!, labels: { role: "SWE" } }),
      localEntry({ id: "prec_plain_lsa_lead", title: "LSA • ADHOC • Promoted lead", ws: localWorkspaces[9]!, labels: { role: "LSA" } }),
    ];
    const tree = buildKontorSessionTree({ entries: localEntries, projects: localProjects, workspaces: localWorkspaces, labelsComplete: true, treeMode: "kontor" });
    const path = (id: string) => pathLabels({ group: groupOf(id, tree).group, path: groupOf(id, tree).path });
    expect(path("prec_adam_lsa")).toEqual(["Adam", "Conversations"]);
    expect(path("prec_adam_adhoc")).toEqual(["Adam", "Conversations"]);
    expect(path("prec_tickets_lsa")).toEqual(["Tickets"]);
    expect(path("prec_tickets_tpm")).toEqual(["Tickets"]);
    expect(path("prec_tickets_adhoc")).toEqual(["Tickets"]);
    expect(path("prec_review_lsa")).toEqual(["PR Review", "Reviews"]);
    expect(path("prec_review_adhoc")).toEqual(["PR Review", "Reviews"]);
    expect(path("prec_keeper_lsa")).toEqual(["PR Keeper", "Follow-ups"]);
    expect(path("prec_plain_adhoc_swe")).toEqual(["Website", "ADHOC"]);
    expect(path("prec_plain_lsa_lead")).toEqual(["Adam", "Conversations"]);
    // No false desk conflict from workspace hints under a primary desk project.
    expect(findAll(tree, (group) => group.label === "Conflicting desk signals")).toEqual([]);
  });

  it("preserves native projects and sessions through missing, failed and duplicate inventory", () => {
    const nativeProjects = [
      { id: "p_site", name: "Website" },
      { id: "p_site_dup_id", name: "Website" },
      { id: "p_site", name: "Website duplicate inventory row" },
      { id: "p_inv_name", name: "Investigations notes" },
      { id: "p_keeper_name", name: "PR Keeper Tooling" },
    ];
    const nativeWorkspaces = [
      { id: "w_site_website", name: "website", projectKey: "p_site", projectName: "Website" },
      { id: "w_site_website", name: "website", projectKey: "p_site", projectName: "Website" },
      { id: "w_site_second", name: "website", projectKey: "p_site", projectName: "Website" },
      { id: "w_plain_inv", name: "Investigations • notes", projectKey: "p_inv_name", projectName: "Investigations notes" },
      { id: "w_plain_keeper", name: "PR KEEPER • follow-ups", projectKey: "p_keeper_name", projectName: "PR Keeper Tooling" },
    ];
    const siteWorkspace = nativeWorkspaces[0]!;
    const nativeEntries = [
      localEntry({ id: "native_site", title: "SWE • ADHOC • Native site", ws: siteWorkspace, labels: { role: "SWE" } }),
      localEntry({ id: "native_site", title: "SWE • ADHOC • Native site duplicate row", ws: siteWorkspace, labels: { role: "SWE" } }),
      localEntry({ id: "native_plain_inv", title: "SWE • ADHOC • Ordinary investigations name", ws: nativeWorkspaces[3]!, labels: { role: "SWE" } }),
      localEntry({ id: "native_plain_keeper", title: "SWE • ADHOC • Ordinary keeper name", ws: nativeWorkspaces[4]!, labels: { role: "SWE" } }),
      localEntry({ id: "native_missing_inventory", title: "SWE • ADHOC • Missing inventory workspace", ws: { id: "w_missing_inventory", name: "Ghost workspace", projectKey: "p_site", projectName: "Website" }, labels: { role: "SWE" } }),
    ];
    const input = { entries: nativeEntries, projects: nativeProjects, workspaces: nativeWorkspaces, labelsComplete: true as const, treeMode: "kontor" as const };
    const tree = buildKontorSessionTree(input);
    const path = (id: string) => {
      const located = groupOf(id, tree);
      return pathLabels(located);
    };
    expect(path("native_site")).toEqual(["Website · p_site", "website · w_site_website"]);
    expect(path("native_plain_inv")).toEqual(["Investigations notes", "Investigations • notes"]);
    expect(path("native_plain_keeper")).toEqual(["PR Keeper Tooling", "PR KEEPER • follow-ups"]);
    expect(path("native_missing_inventory")).toEqual(["Website · p_site", "Ghost workspace"]);
    // Duplicate inventory workspace/project IDs and duplicate entry IDs render once; every session is reachable once.
    const sessionRows = rowsOf(tree).flatMap((row) => row.kind === "session" ? [row.entry.id] : []);
    expect(sessionRows.sort()).toEqual(["native_missing_inventory", "native_plain_inv", "native_plain_keeper", "native_site"]);
    expect(new Set(sessionRows).size).toBe(sessionRows.length);
    const siteWorkspaces = findAll(tree, (group) => group.workspace?.projectKey === "p_site").map((item) => item.group.workspace!.id).sort();
    expect(siteWorkspaces).toEqual(["w_missing_inventory", "w_site_second", "w_site_website"]);
    expect(findAll(tree, (group) => group.label === "Website · p_site")).toHaveLength(1);
    expect(findAll(tree, (group) => group.label === "Website · p_site_dup_id")).toHaveLength(1);
    const ghost = findAll(tree, (group) => group.label === "Ghost workspace")[0]!;
    expect(ghost.group.workspace?.id).toBe("w_missing_inventory");
    // Loading/failed inventory (undefined or empty) still keeps rows reachable by observed native identity.
    for (const workspaces of [undefined, []]) {
      const partial = buildKontorSessionTree({ entries: [nativeEntries[4]!], projects: [], workspaces, labelsComplete: true, treeMode: "kontor" });
      expect(pathLabels(groupOf("native_missing_inventory", partial))).toEqual(["Website", "Ghost workspace"]);
    }
  });

  it("keeps truly empty matched native groups but drops populated groups whose rows all filter out", () => {
    const projects = [{ id: "p_site", name: "Website" }];
    const workspaces = [
      { id: "w_filled", name: "website", projectKey: "p_site", projectName: "Website" },
      { id: "w_empty", name: "docs", projectKey: "p_site", projectName: "Website" },
    ];
    const entries = [localEntry({ id: "filter_site", title: "SWE • ADHOC • Site", ws: workspaces[0]!, labels: { role: "SWE" } })];
    const tree = buildKontorSessionTree({ entries, projects, workspaces, labelsComplete: true, treeMode: "kontor" });
    expect(filterOrganizationTree(tree, () => false, (group) => group.label === "website", () => false)).toEqual([]);
    const keptEmpty = filterOrganizationTree(tree, () => false, (group) => group.label === "docs", () => false);
    expect(keptEmpty.map((group) => group.label)).toEqual(["Website"]);
    expect(keptEmpty[0]!.groups.map((group) => group.label)).toEqual(["docs"]);
    expect(keptEmpty[0]!.groups[0]!.sessions).toEqual([]);
  });
});
describe("Kontor folder projection at 10k sessions", () => {
  it("builds, filters and flattens ten thousand synthetic sessions within a bounded time and keeps every ID", () => {
    const count = 10_000;
    const largeProjects = Array.from({ length: 50 }, (_, index) => ({ id: `proj_large_${index}`, name: `ESW • ASMA-${5000 + index}` }));
    const largeWorkspaces = largeProjects.flatMap((project, index) => [0, 1].map((slot) => ({
      id: `wks_large_${index}_${slot}`, name: `TSW • ASMA-${5000 + index} • task ${slot}`,
      projectKey: project.id, projectName: project.name,
    })));
    const largeEntries = Array.from({ length: count }, (_, index) => {
      const projectIndex = index % 50;
      const project = largeProjects[projectIndex]!;
      const workspace = largeWorkspaces[projectIndex * 2 + (index % 2)]!;
      const key = `ASMA-${5000 + projectIndex}`;
      return sessionEntry(`agt_large_${index}`, {
        title: `SWE • ${key} • Synthetic session ${index}`, workspaceId: workspace.id, workspaceName: workspace.name,
        projectKey: project.id, projectName: project.name,
        labels: { workstream: "Kontor", epic: key, role: index % 3 === 0 ? "SWE" : index % 3 === 1 ? "QA" : "AUD", "jira.issue": key },
      });
    });
    const started = performance.now();
    const tree = buildKontorSessionTree({ entries: largeEntries, projects: largeProjects, workspaces: largeWorkspaces, labelsComplete: true, treeMode: "kontor", grouping: "folders" });
    const elapsed = performance.now() - started;
    expect(tree.some((group) => group.label === "Kontor")).toBe(true);
    const flattened = flattenOrganizationTree(filterOrganizationTree(tree, () => true), {}, false, () => true);
    const ids = flattened.flatMap((row) => row.kind === "session" ? [row.entry.id] : []);
    expect(ids).toHaveLength(count);
    expect(new Set(ids).size).toBe(count);
    // Generous bound: guards accidental O(n²) work without being a machine-speed benchmark.
    expect(elapsed).toBeLessThan(4000);
  });
});

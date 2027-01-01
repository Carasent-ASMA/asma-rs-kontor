import type { FixtureAgent, FixtureProject, FixtureSession, FixtureWorkspace } from "./sessions";

/**
 * Fictional inventory for Kontor folders. All IDs, keys, people and paths are synthetic; nothing
 * here is read from a live host. It exercises the four fixed roots, proven conversations, epic and
 * standalone ticket workspaces, shared owner folders, PR review/keeper split, unanimous and
 * conflicting workstream associations, duplicate titles, other projects, empty workspaces and
 * unresolved reasons, plus archived rows.
 */
const at = (minutesAgo: number) => new Date(Date.parse("2026-12-20T09:00:00Z") - minutesAgo * 60_000).toISOString();

const ADAM = { projectKey: "proj_f_adam", projectName: "DESK • ADAM" };
const TICKETS = { projectKey: "proj_f_tickets", projectName: "DESK • TICKETS" };
const REVIEW = { projectKey: "proj_f_pr_review", projectName: "DESK • PR REVIEW" };
const KEEPER = { projectKey: "proj_f_pr_keeper", projectName: "DESK • PR KEEPER" };
const EPIC_401 = { projectKey: "proj_f_esw_401", projectName: "ESW • ASMA-401" };
const EPIC_405 = { projectKey: "proj_f_esw_405", projectName: "ESW • ASMA-405" };
const SITE_A = { projectKey: "proj_f_site_a", projectName: "Website" };
const SITE_B = { projectKey: "proj_f_site_b", projectName: "Website" };
const EMPTY = { projectKey: "proj_f_empty", projectName: "Empty native project" };

const PROJECTS = [ADAM, TICKETS, REVIEW, KEEPER, EPIC_401, EPIC_405, SITE_A, SITE_B, EMPTY];

function ws(id: string, name: string, project: { projectKey: string; projectName: string }): FixtureWorkspace {
  return { id, projectId: project.projectKey, projectDisplayName: project.projectName, projectCustomName: project.projectName,
    title: name, name, directory: `/fixture/${project.projectKey}/${id}`, status: "active" };
}

export const FOLDER_WORKSPACES: FixtureWorkspace[] = [
  ws("wks_f_adam_lsa", "LSA", ADAM), ws("wks_f_adam_tpm", "TPM", ADAM), ws("wks_f_adam_adhoc", "ADHOC", ADAM),
  ws("wks_f_tickets_task", "TSW • ASMA-403 • Standalone ticket", TICKETS),
  ws("wks_f_tickets_triage", "TICKETS • triage", TICKETS),
  ws("wks_f_tickets_empty", "TSW • ASMA-409 • Not started", TICKETS),
  ws("wks_f_epic_ticket", "TSW • ASMA-402 • Audit export", EPIC_401),
  ws("wks_f_epic_adv", "ASW • ASMA-401 • Advisory", EPIC_401),
  ws("wks_f_adam_adv", "ASW • ASMA-499 • Advisory", ADAM),
  ws("wks_f_adam_inv", "ISW • Investigations • ASMA-401", ADAM),
  ws("wks_f_tickets_csw", "CSW • ASMA-402 • Committee", TICKETS),
  ws("wks_f_esw_405_ticket", "TSW • ASMA-406 • Parallel build", EPIC_405),
  ws("wks_f_rev_rsw", "RSW • ASMA-402 • General review", REVIEW),
  ws("wks_f_rev_spec", "RSW • ASMA-402 • Security specialist", REVIEW),
  ws("wks_f_keeper", "PR KEEPER • follow-ups", KEEPER),
  ws("wks_f_site_a_website", "website", SITE_A), ws("wks_f_site_a_docs", "docs", SITE_A),
  ws("wks_f_site_b_website", "website", SITE_B),
  ws("wks_f_orphan", "Orphan", { projectKey: "proj_f_missing", projectName: "" }),
];

export const FOLDER_PROJECTS = PROJECTS.map((project) => ({
  projectId: project.projectKey, projectKey: project.projectKey,
  projectDisplayName: project.projectName, projectCustomName: project.projectName,
  projectRootPath: `/fixture/${project.projectKey}`, projectKind: "non_git" as const,
  projectCustomIconRevision: null, projectIconRevision: "automatic:none:v1",
}));

type Seed = {
  id: string; title: string; ws: string | null; minutes: number; labels?: Record<string, string>;
  project?: { projectKey: string; projectName: string } | null; archived?: boolean; status?: FixtureAgent["status"];
  attention?: FixtureAgent["attentionReason"]; workspaceName?: string | null; projectKey?: string | null; projectName?: string | null;
};

function folderSession(seed: Seed): FixtureSession {
  const workspace = FOLDER_WORKSPACES.find((value) => value.id === seed.ws) ?? null;
  const baseProject = seed.project === undefined ? (workspace ? { projectKey: workspace.projectId, projectName: workspace.projectDisplayName } : null) : seed.project;
  const project: FixtureProject | null = baseProject ? { ...baseProject, workspaceName: seed.workspaceName === undefined ? workspace?.name ?? null : seed.workspaceName } : null;
  return {
    agent: {
      id: seed.id, title: seed.title, status: seed.status ?? "idle",
      requiresAttention: seed.attention === "finished" || seed.attention === "error",
      attentionReason: seed.attention ?? null,
      attentionTimestamp: seed.attention ? at(seed.minutes) : null,
      pendingPermissions: [],
      archivedAt: seed.archived ? at(seed.minutes - 1) : null,
      createdAt: at(seed.minutes + 240), updatedAt: at(seed.minutes), lastUserMessageAt: at(seed.minutes + 2),
      cwd: workspace?.directory ?? `/fixture/unplaced/${seed.id}`, workspaceId: seed.ws,
      provider: "claude", model: "claude-opus-5-5", currentModeId: "default", parentAgentId: null, labels: seed.labels ?? {},
    },
    project,
  };
}

export function folderSessions(): FixtureSession[] {
  const kontor = (epic: string, extra: Record<string, string>) => ({ workstream: "Kontor", epic, role: "SWE", ...extra });
  const seeds: Seed[] = [
    // Proven Adam conversations: LSA, TPM and promoted ADAM/ADHOC; an archived thread stays reachable.
    { id: "agt_f_lsa_401", title: "LSA • ASMA-401 • Fix login lead", ws: "wks_f_adam_lsa", minutes: 5, labels: { role: "LSA", workstream: "Kontor", epic: "ASMA-401" } },
    { id: "agt_f_lsa_402", title: "LSA • ASMA-402 • Ticket lead", ws: "wks_f_adam_lsa", minutes: 7, labels: { role: "LSA", workstream: "Kontor", epic: "ASMA-401", "jira.issue": "ASMA-402" } },
    { id: "agt_f_tpm_401", title: "TPM • ASMA-401 • Delivery lead", ws: "wks_f_adam_tpm", minutes: 8, labels: { role: "TPM", workstream: "Kontor", epic: "ASMA-401" } },
    { id: "agt_f_adam_promoted", title: "ADAM • ADHOC • Promoted triage", ws: "wks_f_adam_adhoc", minutes: 12, labels: { role: "ADAM", workstream: "Kontor" } },
    { id: "agt_f_lsa_archived", title: "LSA • ADHOC • Archived thread", ws: "wks_f_adam_lsa", minutes: 2200, archived: true, labels: { role: "LSA", workstream: "Kontor" } },

    // Epic ASMA-401 has unanimous Kontor association and a ticket workspace under its own project.
    { id: "agt_f_swe_402", title: "SWE • ASMA-402 • Audit export", ws: "wks_f_epic_ticket", minutes: 3, status: "running", labels: kontor("ASMA-401", { "jira.issue": "ASMA-402" }) },
    { id: "agt_f_qa_402", title: "QA • ASMA-402 • Verify export", ws: "wks_f_epic_ticket", minutes: 6, attention: "finished", labels: kontor("ASMA-401", { role: "QA", task: "ASMA-402" }) },
    { id: "agt_f_aud_402_archived", title: "AUD • ASMA-402 • Archived audit", ws: "wks_f_epic_ticket", minutes: 2400, archived: true, labels: { role: "AUD", "jira.issue": "ASMA-402" } },

    // Epic ASMA-405 has two conflicting workstreams, so no Kontor workstream wrapper is inferred.
    { id: "agt_f_swe_406", title: "SWE • ASMA-406 • Parallel build", ws: "wks_f_esw_405_ticket", minutes: 9, labels: { workstream: "Kontor", epic: "ASMA-405", role: "SWE", "jira.issue": "ASMA-406" } },
    { id: "agt_f_qa_406", title: "QA • ASMA-406 • Parallel checks", ws: "wks_f_esw_405_ticket", minutes: 15, labels: { workstream: "Platform", epic: "ASMA-405", role: "QA", task: "ASMA-406" } },

    // Standalone ticket on Tickets, plus a duplicate title in another workspace that must stay separate.
    { id: "agt_f_swe_403", title: "SWE • ASMA-403 • Standalone ticket", ws: "wks_f_tickets_task", minutes: 4, labels: { role: "SWE", "jira.issue": "ASMA-403" } },
    { id: "agt_f_swe_403_dup", title: "SWE • ASMA-403 • Standalone ticket", ws: "wks_f_tickets_task", minutes: 16, labels: { role: "SWE", "jira.issue": "ASMA-403" } },

    // Shared owner folders: Advisors under Adam and Epic 401, Committees under Tickets, Investigations under Adam.
    { id: "agt_f_adv_adam", title: "ADV • ADHOC • Adam advisory", ws: "wks_f_adam_adv", minutes: 20, labels: { role: "ADV", workstream: "Kontor" } },
    { id: "agt_f_adv_401", title: "ADV • ASMA-401 • Epic advisory", ws: "wks_f_epic_adv", minutes: 21, labels: { role: "ADV", epic: "ASMA-401", workstream: "Kontor" } },
    { id: "agt_f_csw_402", title: "JUDGE • ASMA-402 • Committee judge", ws: "wks_f_tickets_csw", minutes: 22, labels: { role: "JUDGE", "jira.issue": "ASMA-402", workstream: "Kontor" } },
    { id: "agt_f_inv_401", title: "RESEARCH • ADHOC • Investigation interview", ws: "wks_f_adam_inv", minutes: 23, labels: { role: "RESEARCH", workstream: "Kontor" } },

    // PR Review splits Reviews and Specialists; PR Keeper holds only real follow-up sessions.
    { id: "agt_f_rev_general", title: "REV A • ASMA-402 • General review", ws: "wks_f_rev_rsw", minutes: 25, labels: { desk: "pr-review", "desk.role": "rev a", workstream: "Kontor" } },
    { id: "agt_f_rev_specialist", title: "REV SEC • ASMA-402 • Security specialist", ws: "wks_f_rev_spec", minutes: 26, labels: { desk: "pr-review", "desk.role": "rev sec", role: "REV SEC" } },
    { id: "agt_f_keeper_followup", title: "SWE • ASMA-402 • PR follow-up", ws: "wks_f_keeper", minutes: 27, labels: { desk: "pr-keeper", role: "SWE", workstream: "Kontor" } },

    // Other real projects with duplicate project and workspace names.
    { id: "agt_f_site_a", title: "SWE • ADHOC • Marketing site maintenance", ws: "wks_f_site_a_website", minutes: 30, labels: { role: "SWE" } },
    { id: "agt_f_site_b", title: "DESIGN • ADHOC • Second site session", ws: "wks_f_site_b_website", minutes: 31, labels: { role: "DESIGN" } },
    { id: "agt_f_site_archived", title: "SWE • ADHOC • Archived site session", ws: "wks_f_site_a_website", minutes: 2300, archived: true, labels: { role: "SWE" } },

    // Unresolved and unknown cases are preserved with their reasons.
    { id: "agt_f_conflict_desk", title: "REV A • ASMA-402 • Conflicting desk signals", ws: "wks_f_tickets_csw", minutes: 35, labels: { desk: "pr-review", workstream: "Kontor" } },
    { id: "agt_f_unknown_desk", title: "SWE • ASMA-555 • Mystery desk", ws: "wks_f_site_a_website", minutes: 36, labels: { desk: "mystery-desk", role: "SWE" } },
    { id: "agt_f_missing_ws", title: "SWE • ASMA-404 • Missing workspace ref", ws: "wks_f_missing", minutes: 37, workspaceName: null, projectKey: null, projectName: null, labels: { role: "SWE", "jira.issue": "ASMA-404", workstream: "Kontor" } },
    { id: "agt_f_missing_proj", title: "QA • ASMA-405 • Orphan project ref", ws: "wks_f_orphan", minutes: 38, workspaceName: "Orphan", project: null, labels: { role: "QA", task: "ASMA-405", workstream: "Kontor" } },
    { id: "agt_f_conflict_labels", title: "SWE • ASMA-401 • Conflicting ticket labels", ws: "wks_f_tickets_task", minutes: 39, labels: { role: "SWE", "jira.issue": "ASMA-401", task: "ASMA-403" } },
    { id: "agt_f_tickets_no_key", title: "SWE • ADHOC • Tickets desk without ticket key", ws: "wks_f_tickets_triage", minutes: 40, labels: { role: "SWE" } },
    { id: "agt_f_unmatched", title: "SWE • ADHOC • No workspace or key", ws: null, minutes: 41, project: null, labels: { role: "SWE" } },
  ];
  return seeds.map(folderSession);
}

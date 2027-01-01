import type { PaseoApi, PaseoAgentListResult } from "@getpaseo/client";
import { ROLE_ORDER, TASK_JIRA_LABELS } from "../shared/ticket-roles";
import type { Specialist, TeamRun } from "../shared/team-runs";
import { belongsToProject } from "../shared/tracker-key";
import { digest, requirePlacement as check, scopeKey, type Scope } from "./team-placement";
import { runJiraSearch } from "./session-create";

type Child = PaseoAgentListResult["entries"][number]["agent"];
function unique(values: Array<string | undefined>) {
  const present = new Set(values.map(v => v?.trim().toUpperCase()).filter(Boolean));
  return present.size === 1 ? [...present][0] : undefined;
}

export function ticketRole(agent: Child, project: string) {
  const ticket = unique(TASK_JIRA_LABELS.map(key => agent.labels?.[key]));
  const role = unique([agent.labels?.role, agent.labels?.["kontor.role"]]);
  return ticket && role && belongsToProject(ticket, project) && role.length <= 64 && !/[\x00-\x1f]/.test(role)
    ? { ticket, role } : null;
}

// The client directory might only have a page. Read every page for the exact
// parent on this host. A failed walk cannot be represented as a complete team.
export async function directChildren(api: PaseoApi, lead: string) {
  const children = new Map<string, Child>();
  const seen = new Set<string>();
  let cursor: string | undefined;
  for (;;) {
    const result = await api.agents.list({ filter: { labels: { "paseo.parent-agent-id": lead }, includeArchived: false, includeBackground: true },
      page: { limit: 200, ...(cursor ? { cursor } : {}) } });
    for (const { agent } of result.entries) children.set(agent.id, agent);
    if (!result.pageInfo.hasMore) return children;
    const next = result.pageInfo.nextCursor;
    check(next && !seen.has(next));
    seen.add(next);
    cursor = next;
  }
}

type Title = { summary: string | null; until: number };
// A chip poll never starts Jira requests. Warm at most three distinct titles
// while a roster is open. Display the ticket key if the tracker is unavailable.
const titles = new Map<string, Title>();
const loading = new Set<string>();
function summary(scope: Scope, ticket: string, open: boolean) {
  const key = digest([scopeKey(scope), ticket]);
  const hit = titles.get(key);
  if (hit && hit.until > Date.now()) return hit.summary;
  if (open && !loading.has(key) && loading.size < 3) {
    loading.add(key);
    void runJiraSearch({ query: ticket, openOnly: false, issueClass: null }).then(result =>
      result.issues.find(i => i.key === ticket)?.summary ?? null, () => null).then(value => {
      if (titles.size >= 500) titles.delete(titles.keys().next().value!);
      titles.set(key, { summary: value, until: Date.now() + (value ? 600_000 : 60_000) });
    }).finally(() => loading.delete(key));
  }
  return null;
}

export type Observation = { ticket: string; slot: Specialist; created: number };
function rank(role: string) {
  const i = ROLE_ORDER.indexOf(role);
  return i < 0 ? ROLE_ORDER.length : i;
}

// This is a display grouping, never a new placement record. An existing
// decision retains its own run ID, revision and slot for goals.reply.
export function byTicket(scope: Scope, placed: TeamRun[], found: Observation[], open: boolean) {
  const groups = new Map<string, TeamRun>();
  for (const r of [...placed].sort((a,b) => Number(!!b.decision) - Number(!!a.decision) || a.id.localeCompare(b.id))) {
    const existing = groups.get(r.ticket);
    if (!existing) groups.set(r.ticket, { ...r, slots: [...r.slots] });
    else {
      (existing.groupedRunIds ??= [existing.id]).push(r.id);
      if (existing.templateId !== r.templateId) existing.template = "Multiple templates";
      existing.slots.push(...r.slots.map(s => ({ ...s, id: r.id + "/" + s.id, caption: s.caption ?? s.id })));
    }
  }
  for (const { ticket, slot, created } of found.sort((a,b) => a.created - b.created || a.slot.id.localeCompare(b.slot.id))) {
    const team: TeamRun = groups.get(ticket) ?? {
      id: "ticket-" + digest([scopeKey(scope), ticket]), ticket, title: null, started: created,
      template: "Direct", templateId: "", templateRevision: "", revision: 0, decision: null, slots: [],
    };
    team.slots.push(slot);
    groups.set(ticket, team);
  }
  for (const team of groups.values()) {
    team.title ??= summary(scope, team.ticket, open);
    team.slots.sort((a,b) => rank(a.role) - rank(b.role) || a.role.localeCompare(b.role));
  }
  const priority = (r: TeamRun) => r.decision ? 0 : r.slots.some(s => s.state === "working") ? 1 : 2;
  return [...groups.values()].sort((a,b) => priority(a) - priority(b) || a.ticket.localeCompare(b.ticket));
}

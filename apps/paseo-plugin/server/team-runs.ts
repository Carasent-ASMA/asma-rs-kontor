import { archiveMember, archiveMembers } from "./team-archive";
import { inactive, seatInfo, seatStamp } from "./team-seat";
import { routeModel } from "../shared/model-vendor";
import { byTicket, directChildren, ticketRole, type Observation } from "./ticket-teams";
import { homedir } from "node:os";
import { lstatSync, realpathSync, readFileSync } from "node:fs";
import { basename, dirname, join, resolve } from "node:path";
import { createHash } from "node:crypto";
import { defineAgentTool, type PluginServerContext } from "@getpaseo/plugin/server";
import type { PaseoApi, PaseoAgentListResult } from "@getpaseo/client";
import { parse } from "yaml";
import { z } from "zod";
import { canReplyToGoal, goalSchema } from "../shared/goal";
import { archiveSeat, archiveSeats, readSeat, selectable, teamDisplay, mobileMembers, teamIndex, readTeamRuns, teamScope,
  type SeatRef, type TeamSnapshot, type Specialist, type TeamDecision } from "../shared/team-runs";
import { belongsToProject } from "../shared/tracker-key";
import { placedLeads, command, placements, digest, requirePlacement as check, scopeKey, type Scope, type Template, type Placement, type Evidence, type PlacementSlot } from "./team-placement";
import { projectIdentity } from "./project-identity";
import { parentBinding, seatBinding } from "./labels";
import { readBinding, promptsRoot } from "./session-prompts";
import { resolveTrustedPaseoHome } from "./scoped-permission-goals";
import { fleetCommand, rolesFromBindings, runEditCommand } from "./fleet";
import { rawPaseoHome as rawHome, readConfig } from "./config";
import { goalFolder, personalSession } from "./goals";
import { runJiraSearch } from "./session-create";

type Agent = PaseoAgentListResult["entries"][number]["agent"];
type Owner = { agentId: string; workspaceId: string | null; cwd: string };
const policy = z.object({ active: z.literal(true), folder: z.string().min(1), revision: z.string().min(1),
  bindings: z.record(z.string(), z.string()), groups: z.record(z.string(), z.string()).optional() });
const mapping = z.record(z.string(), z.string()).default({});
const config = z.object({ direct_delivery: z.object({ slot_roles: mapping, roles: mapping }) });

/** Use the same selected Fleet, binding order and role precedence as direct._delivery. */
export async function activeTemplates(project: string): Promise<Template[]> {
  const result = await runEditCommand(fleetCommand(readConfig()), ["edit"], "");
  check(result.code === 0 && !result.failure);
  const p = policy.parse(JSON.parse(result.stdout));
  const file = (name: string) => readFileSync(join(p.folder, "orchestration", name), "utf8");
  const tooling = file("tooling.yml");
  const selection = parse(file("orchestration.yml"), { maxAliasCount: 0 });
  check(selection?.project?.key === project && selection.project.tracker?.project_key === project);
  const path = resolve(p.folder, selection.fleet);
  check(realpathSync(path).startsWith(realpathSync(p.folder) + "/"));
  check(createHash("sha256").update(readFileSync(path)).digest("hex") === p.revision);
  const rules = config.parse(parse(tooling, { maxAliasCount: 0 })).direct_delivery;
  const templates = new Map<string, Template>();
  const revision = digest([p.revision, tooling]);
  for (const row of rolesFromBindings(p.bindings, {}, [], p.groups)) {
    const [kind, id, slot] = row.ref.split("/");
    if (kind !== "team" || !id || !slot) continue;
    const template = templates.get(id) ?? { id, name: row.team, revision, slots: [] };
    const role = rules.roles[row.ref] ?? rules.slot_roles[slot] ?? slot.toUpperCase();
    template.slots.push({ id: slot, role });
    templates.set(id, template);
  }
  return [...templates.values()];
}

async function workspace(api: PaseoApi, id: string) {
  const w = await api.workspaces.ref(id).refresh();
  check(w && w.id === id && !w.archivingAt && w.projectId);
  return w;
}
async function authorize(api: PaseoApi, home: string, owner: Owner) {
  const serverId = (await api.hosts.list()).self.serverId;
  const lead = (await api.agents.ref(owner.agentId).refresh())?.agent, parent = lead && parentBinding(lead);
  check(serverId && lead?.id === owner.agentId && lead.labels?.role === "LSA" && !lead.archivedAt && !lead.background &&
    parent?.status === "ok" && !parent.parent && lead.workspaceId && lead.workspaceId === owner.workspaceId && (!owner.cwd || owner.cwd === lead.cwd));
  const nativeProject = (await workspace(api, lead.workspaceId)).projectId!;
  const binding = await readBinding(promptsRoot(home), nativeProject);
  check(binding && binding.project_key === projectIdentity().key);
  return { serverId, workspaceId: lead.workspaceId, nativeProject, lead: lead.id, project: binding.project_key };
}

// The configured data root may be on a separate volume. Only that root
// may resolve through a link. Both task components must remain physical.
export function verifyEpicPath(root: string, dir: string, epic: string, ticket: string) {
  const physical = realpathSync(root), expected = join(physical, epic, ticket);
  check((dir === join(root, epic, ticket) || dir === expected) && realpathSync(dir) === expected);
  for (const path of [physical, join(physical, epic), expected]) {
    const meta = lstatSync(path);
    check(meta.isDirectory() && meta.uid === process.getuid?.() && !(meta.mode & 0o022));
  }
}

// A Fleet delivery or QA worktree can live outside the epic directory.
// Validate its native project root and workspace attachment independently
// of the ticket label. No project can opt in by changing a chat title.
export function attachedTicket(root: string, w: Awaited<ReturnType<typeof workspace>>, scope: Scope, ticket: string) {
  const dir = w.projectRootPath, epic = dir && basename(dir);
  const name = w.title ?? w.name;
  if (!dir || !epic || !belongsToProject(epic, scope.project) || !belongsToProject(ticket, scope.project) ||
      (w.projectCustomName ?? w.projectDisplayName) !== "ESW • " + epic ||
      !("parentWorkspaceId" in w) || w.parentWorkspaceId !== scope.workspaceId ||
      !(name === "TSW • " + ticket || name === "ASW • " + ticket || name?.startsWith("ASW • " + ticket + " • "))) return false;
  const physical = realpathSync(root), expected = join(physical, epic);
  if ((dir !== join(root, epic) && dir !== expected) || realpathSync(dir) !== expected) return false;
  return [physical, expected].every(path => {
    const meta = lstatSync(path);
    return meta.isDirectory() && meta.uid === process.getuid?.() && !(meta.mode & 0o022);
  });
}

async function target(api: PaseoApi, home: string, scope: Scope, id: string, ticket: string) {
  const w = await workspace(api, id), projectId = w.projectId!;
  // An epic has its own native workspace group. Pin that exact ID at reservation.
  const binding = await readBinding(promptsRoot(home), projectId);
  if (binding) check(binding.project_key === scope.project);
  else if (!attachedTicket(join(homedir(), ".local/share/paseo/epic-projects"), w, scope, ticket)) {
    // Direct ticket workspaces are outside the desk project. Match the private
    // checkout and both native names, never an arbitrary unbound directory.
    const dir = w.workspaceDirectory, epic = dir && basename(dirname(dir));
    check(dir && epic && belongsToProject(epic, scope.project) && belongsToProject(ticket, scope.project) &&
      (w.projectCustomName ?? w.projectDisplayName) === "ESW • " + epic && (w.title ?? w.name) === "TSW • " + ticket);
    verifyEpicPath(join(homedir(), ".local/share/paseo/epic-projects"), dir, epic, ticket);
  }
  return { projectId, workspace: id };
}

function identity(a: Agent) { return { agentId: a.id, created: a.createdAt, provider: a.provider }; }
function turn(a: Agent) {
  return "lastSettledTurnId" in a && typeof a.lastSettledTurnId === "string" ? a.lastSettledTurnId : null;
}
function attachedChild(a: Agent, s: Scope) {
  const parent = parentBinding(a), server = a.labels?.["paseo.parent-server-id"];
  return !a.internal && !a.archivedAt && a.id !== s.lead && parent.status === "ok" && parent.parent === s.lead &&
    (server === undefined || server === s.serverId) && !seatBinding(a.labels).seat;
}
export function ownedChild(a: Agent, s: Scope) {
  return !a.background && attachedChild(a, s);
}
function eligible(a: Agent, s: Scope, r: Placement, slot: PlacementSlot) {
  return ownedChild(a, s) && a.workspaceId === r.target.workspace && a.labels?.orchestration === "paseo-direct"
    && a.labels.task === r.ticket && a.labels.role === slot.role;
}
function outstanding(a: Agent) { return !!(a.pendingPermissions?.length || a.attentionReason === "permission"); }
function working(a: Agent) { return !!(a.activeTurn || a.status === "running" || a.backgroundWork?.runningCount); }
function cleanIdle(a: Agent) { return a.status === "idle" && !working(a) && !("waitingOn" in a && a.waitingOn) && !a.backgroundWork?.count && !outstanding(a) && !a.lastError && a.attentionReason !== "error"; }

function liveQuestion(s: Scope, d: TeamDecision) {
  try {
    const raw = JSON.parse(readFileSync(join(goalFolder(), s.lead + ".json"), "utf8"));
    const goal = goalSchema.parse(raw);
    return !raw.halted && goal.owner === s.lead && goal.id === d.goalId && goal.version === d.version &&
      goal.now === d.question && canReplyToGoal(goal);
  } catch { return null; }
}

export function placementTool(owner: Owner) {
  return defineAgentTool({
    name: "team_placement",
    description: "Record and inspect your own Direct team runs. List for exact configured templates and existing reservations. Reserve once per run BEFORE placing any roles. Bind only exact newly created native children, including idle ones. Use move for verified idle reuse before new work. Detach before replacement. Every edit needs the latest revision. Never grants work authority.",
    input: z.object({ command }).strict(),
    async execute(input, { agent, paseo, signal }) {
      try {
        const action = command.parse(input.command);
        check(agent.id === owner.agentId && z.uuid().safeParse(agent.id).success && !signal.aborted);
        const home = resolveTrustedPaseoHome(rawHome()).root;
        const s = await authorize(paseo, home, owner);
        const current = placements(home, s);
        const present = async (r: Placement) => {
          const visible = !r.retired && (await target(paseo, home, s, r.target.workspace, r.ticket).catch(() => null))?.projectId === r.target.projectId;
          if (!visible) return { request: r.request, revision: r.revision, retired: !!r.retired, unavailable: true };
          const slots = await Promise.all(r.slots.map(async slot => {
            const agent = slot.binding && (await paseo.agents.ref(slot.binding.agentId).refresh().catch(() => null))?.agent;
            const { agentId } = projectSlot(s, r, slot, agent);
            return { slot: slot.id, role: slot.role, operation: slot.operation, occupied: !!slot.binding,
              agentId, turn: agentId && agent ? turn(agent) : null };
          }));
          check(placements(home, s).runs.find(x => x.id === r.id)?.revision === r.revision && !signal.aborted);
          return { request: r.request, id: r.id, revision: r.revision, retired: !!r.retired,
          ticket: r.ticket, template: r.template, workspace: r.target.workspace,
          slots };
        };
        if (action.action === "list") {
          const templates = await activeTemplates(s.project);
          return { text: JSON.stringify({ templates, runs: await Promise.all(current.runs.filter(r => !r.retired).map(present)) }) };
        }
        const run = current.runs.find(r => r.request === action.request);
        const evidence: Evidence = {};
        if (action.action === "reserve") {
          check(belongsToProject(action.ticket, s.project));
          evidence.target = await target(paseo, home, s, action.workspace, action.ticket);
          if (!run) {
            evidence.template = (await activeTemplates(s.project)).find(t => t.id === action.templateId);
            check(evidence.template);
            const issues = await runJiraSearch({ query: action.ticket, openOnly: false, issueClass: null });
            evidence.title = issues.issues.find(i => i.key === action.ticket)?.summary ?? null;
          } else check(evidence.target.projectId === run.target.projectId);
        } else if (action.action !== "retire" && action.action !== "detach") {
          check(run && (await target(paseo, home, s, run.target.workspace, run.ticket)).projectId === run.target.projectId);
          const slot = run.slots.find(slot => slot.id === ("decision" in action ? action.decision.slot : action.slot));
          const id = "agentId" in action ? action.agentId : slot?.binding?.agentId;
          check(slot && id);
          const child = (await paseo.agents.ref(id).refresh())?.agent;
          check(child && child.id === id && eligible(child, s, run, slot));
          evidence.binding = identity(child);
          if (action.action === "bind") check(child.labels?.["team.placement"] === slot.operation);
          if (action.action === "bind" || action.action === "move" || (action.action === "progress" && action.state === "done")) {
            const queue = await paseo.agents.ref(id).queue.list();
            check(turn(child) && cleanIdle(child) && queue.held === false && queue.items.length === 0);
          }
          evidence.turn = turn(child) ?? undefined;
          if (action.action === "progress") check(evidence.turn === action.turn);
          if (action.action === "decision") check(digest(slot.binding) === digest(evidence.binding) && liveQuestion(s, action.decision));
        }
        check(scopeKey(await authorize(paseo, home, owner)) === scopeKey(s) && !signal.aborted);
        const changed = placements(home, s, { input: action, evidence });
        return { text: JSON.stringify(await present(changed.runs.find(r => r.request === action.request)!)) };
      } catch {
        return { isError: true, text: "Team placement is unconfirmed. Check the selected Fleet, current request, workspace, revision and exact session. Never repeat a create after an uncertain result." };
      }
    },
  });
}

export function projectSlot(s: Scope, r: Placement, slot: PlacementSlot, agent?: Agent): Specialist {
  const base = { id: slot.id, role: slot.role };
  if (!agent || !slot.binding || !eligible(agent, s, r, slot) || digest(identity(agent)) !== digest(slot.binding))
    return { ...base, agentId: null, model: null, state: "unknown", detail: "Placement unconfirmed" };
  return projectActivity(base, agent, slot.progress);
}

function projectActivity(base: Pick<Specialist, "id" | "role" | "caption">, agent: Agent, recorded?: PlacementSlot["progress"]): Specialist {
  const progress = turn(agent) && turn(agent) === recorded?.turn ? recorded : undefined;
  const state = outstanding(agent) ? "permission" : agent.status === "error" || agent.lastError || agent.attentionReason === "error" ? "blocked" :
    working(agent) || agent.status === "initializing" ? "working" : agent.status === "closed" ? "closed" : progress?.state === "blocked" ? "blocked" : cleanIdle(agent) && progress?.state === "done" ? "done" : "idle";
  const detail = state === "permission" ? "Open chat for native controls" : state === progress?.state ? progress.detail :
    state === "blocked" ? "Check the specialist chat" : state === "closed" ? "Session closed" : state === "working" ? "In progress" : "No active turn";
  // Follow the sidebar's telemetry precedence. A routed selection may contain a private account name.
  const runtime = agent.runtimeInfo;
  const reported = runtime?.extra?.runtimeModel;
  const raw = (typeof reported === "string" && reported.trim()) || runtime?.model?.trim() || agent.model?.trim() || null;
  const model = raw?.startsWith("[") ? routeModel(raw)?.model ?? null : raw;
  const effort = agent.effectiveThinkingOptionId?.trim() || agent.thinkingOptionId?.trim() || runtime?.thinkingOptionId?.trim();
  return { ...base, agentId: agent.id, stamp: seatStamp(agent), ...(!inactive(agent) && { protected: true }), model, ...(effort && { effort }), state, detail };
}

type Query = z.infer<typeof teamScope>;
export async function projectRuns(api: PaseoApi, query: Query, candidates: string[] = [], discover = false, titles = false): Promise<TeamSnapshot> {
  const home = resolveTrustedPaseoHome(rawHome()).root;
  const owner = { agentId: query.lead, workspaceId: query.workspaceId, cwd: "" };
  const s = await authorize(api, home, owner);
  check(s.serverId === query.serverId);
  const { revision, runs } = placements(home, s);
  const visible = runs.filter(r => !r.retired);
  const agents = new Map<string, Promise<Agent | undefined>>();
  function get(id: string) {
    if (!agents.has(id)) agents.set(id, api.agents.ref(id).refresh().then(r => r?.agent.id === id ? r.agent : undefined).catch(() => undefined));
    return agents.get(id)!;
  }
  const targets = new Map<string, Promise<string | null>>();
  function project(id: string, ticket: string) {
    const key = JSON.stringify([id, ticket]);
    if (!targets.has(key)) targets.set(key, target(api, home, s, id, ticket).then(t => t.projectId).catch(() => null));
    return targets.get(key)!;
  }
  const data = await Promise.all(visible.map(async r => {
    const ok = await project(r.target.workspace, r.ticket) === r.target.projectId;
    if (!ok) return null;
    const slots = await Promise.all(r.slots.map(async slot => projectSlot(s, r, slot, slot.binding && await get(slot.binding.agentId))));
    // An unreadable Goal cannot authorize a reply or release a decision seat.
    // Protect before grouping because a ticket can have several pending runs.
    const seat = r.decision && slots.find(slot => slot.id === r.decision!.slot && slot.agentId);
    const live = seat && r.decision && liveQuestion(s, r.decision);
    if (seat && live !== false) seat.protected = true;
    const decision = live ? r.decision! : null;
    return { id: r.id, revision: r.revision, started: r.started, ticket: r.ticket, title: r.title, template: r.template,
      templateId: r.templateId, templateRevision: r.templateRevision, slots, decision };
  }));
  const listed = data.filter(r => r !== null);
  const linked = new Set(listed.flatMap(r => r.slots.map(slot => slot.agentId)));
  const observed: Observation[] = [];
  const native = discover ? await directChildren(api, s.lead) : new Map<string, Agent>();
  for (const [id, child] of native) if (!agents.has(id)) agents.set(id, Promise.resolve(child));
  const reserved = new Set(runs.flatMap(r => r.slots.map(slot => slot.binding?.agentId)));
  const other = await Promise.all([...new Set([...native.keys(), ...candidates])].filter(id => !linked.has(id)).map(async id => {
    const a = await get(id);
    if (!a || !attachedChild(a, s) || !a.workspaceId) return null;
    const key = ticketRole(a, s.project);
    const projectId = await project(a.workspaceId, key?.ticket ?? "");
    if (!projectId) return null;
    if (!a.background && discover && key && !reserved.has(id) && !a.labels?.["team.placement"]) {
      const slot = projectActivity({ id: "native-" + a.id, role: key.role, caption: a.title?.trim() || "Specialist" }, a);
      observed.push({ ticket: key.ticket, slot, created: Date.parse(a.createdAt) || 0 });
      return null;
    }
    if (projectId !== s.nativeProject && !visible.some(r =>
      r.target.workspace === a.workspaceId && r.target.projectId === projectId)) return null;
    const { state } = projectActivity({ id, role: "" }, a);
    return { agentId: id, title: a.title || "Untitled session", workspaceId: a.workspaceId, state, background: !!a.background };
  }));
  check(scopeKey(s) === scopeKey(await authorize(api, home, owner)) && revision === placements(home, s).revision);
  const groups = discover ? byTicket(s, listed, observed, titles) : listed;
  // The client directory can omit workspace-less children. Never send details
  // of an excluded child, just withhold permission to hide the native control.
  const members = new Set(groups.flatMap(group => group.slots.flatMap(slot => slot.agentId ? [slot.agentId] : [])));
  const foreground = [...native.values()].filter(a => !a.background);
  const allChildrenListed = discover ? foreground.length > 0 && members.size === foreground.length && foreground.every(a => members.has(a.id)) : undefined;
  const related = other.filter(a => a !== null);
  const covered = new Set([...members, ...related.filter(a => !a.background).map(a => a.agentId)]);
  const mobileCoverage = discover ? foreground.length > 0 && covered.size === foreground.length &&
    foreground.every(a => covered.has(a.id) && !outstanding(a)) : undefined;
  const sessions = (background: boolean) => related.filter(a => a.background === background)
    .map(({ agentId, title, workspaceId, state }) => ({ agentId, title, workspaceId, state }));
  return { ...query, project: s.project, observed: Date.now(), schema: 1, revision, runs: groups,
    allChildrenListed, mobileCoverage, ungrouped: sessions(false), backgroundSessions: sessions(true) };
}

async function resolveSeat(api: PaseoApi, scope: Query, seat: SeatRef, archive: boolean) {
  check(seat.agentId !== scope.lead);
  const snapshot = await projectRuns(api, scope, [seat.agentId], true);
  const run = snapshot.runs.find(r => r.id === seat.run && r.ticket === seat.ticket);
  const slot = run?.slots.find(s => s.id === seat.slot && s.agentId === seat.agentId);
  check(run && slot && slot.role === seat.role && slot.stamp === seat.stamp && slot.state === seat.state);
  check(!archive || selectable(run, slot));
  const a = (await api.agents.ref(seat.agentId).refresh())?.agent;
  check(a && a.id === seat.agentId && seatStamp(a) === seat.stamp && (!archive || inactive(a)));
  return { a, slot };
}

export function contributeTeamRuns(server: PluginServerContext) {
  server.handle(readSeat, async (input, context) => {
    check(personalSession.safeParse(context).success);
    const { seat, ...scope } = readSeat.input.parse(input);
    const { a, slot } = await resolveSeat(context.paseo, scope, seat, false);
    return seatInfo(context.paseo, a, slot);
  });
  server.handle(archiveSeats, async (input, context) => {
    check(personalSession.safeParse(context).success);
    const { seats, confirmed, ...scope } = archiveSeats.input.parse(input);
    const api = context.paseo;
    // One fresh roster for the whole selection per pass. Never substitute a
    // new assignment or a different occupant of the same numbered seat.
    const verify = async () => {
      const snapshot = await projectRuns(api, scope, seats.map(seat => seat.agentId), true);
      return new Set(seats.filter(seat => {
        const run = snapshot.runs.find(r => r.id === seat.run && r.ticket === seat.ticket);
        const slot = run?.slots.find(s => s.id === seat.slot && s.agentId === seat.agentId);
        return seat.agentId !== scope.lead && run && slot && slot.role === seat.role && slot.stamp === seat.stamp &&
          slot.state === seat.state && selectable(run, slot);
      }).map(seat => seat.agentId));
    };
    return archiveMembers(api, scope.lead, scope.serverId, seats, verify);
  });
  server.handle(archiveSeat, async (input, context) => {
    check(personalSession.safeParse(context).success);
    const { seat, confirmed, ...scope } = archiveSeat.input.parse(input);
    const verify = () => resolveSeat(context.paseo, scope, seat, true);
    try { await verify(); }
    catch { return { outcome: "skipped" as const, message: "Seat changed or protected. Review it again." }; }
    return archiveMember(context.paseo, scope.lead, scope.serverId, seat, verify);
  });
  server.handle(teamDisplay, async (input, context) => {
    check(personalSession.safeParse(context).success);
    const request = teamDisplay.input.parse(input);
    const lead = request.action === "probe" ? null : request.lead;
    const fallback = { version: 0 as const, lead, ids: [] };
    if (request.action !== "renew") return fallback;
    const { serverId, workspaceId } = request;
    // Compute from the authorized lead again. Never relay caller-supplied IDs
    // as instructions to the daemon, even when the client has a recent poll.
    const fresh = await projectRuns(context.paseo, { serverId, workspaceId, lead: request.lead }, [], true);
    const ids = mobileMembers(fresh);
    return ids.length === request.ids.length && ids.every(id => request.ids.includes(id))
      ? { ...fallback, ids } : fallback;
  });
  server.handle(teamIndex, async (input, context) => {
    check(personalSession.safeParse(context).success);
    const { serverId, leads } = teamIndex.input.parse(input);
    check((await context.paseo.hosts.list()).self.serverId === serverId);
    const home = resolveTrustedPaseoHome(rawHome()).root;
    const hits = new Set(placedLeads(home, serverId, projectIdentity().key, leads));
    const confirmed = await Promise.all(leads.filter(q => hits.has(q.lead)).map(async q => {
      try {
        const scope = await authorize(context.paseo, home, { agentId: q.lead, workspaceId: q.workspaceId, cwd: "" });
        if (scope.serverId === serverId && placements(home, scope).runs.some(r => !r.retired)) return q.lead;
      } catch { /* A lost binding is never a positive lookup. */ }
      return null;
    }));
    return confirmed.filter(id => id !== null);
  });
  server.handle(readTeamRuns, async (input, context) => {
    check(personalSession.safeParse(context).success);
    const { candidates, discover, titles, ...scope } = readTeamRuns.input.parse(input);
    return projectRuns(context.paseo, scope, candidates, discover, titles);
  });
}

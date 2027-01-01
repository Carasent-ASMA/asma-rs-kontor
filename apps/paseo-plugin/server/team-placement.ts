import { DatabaseSync } from "node:sqlite";
import { randomUUID, createHash } from "node:crypto";
import { closeSync, constants, existsSync, lstatSync, mkdirSync, openSync } from "node:fs";
import { join } from "node:path";
import { z } from "zod";
import { decisionSchema, type TeamDecision } from "../shared/team-runs";
import { ISSUE_KEY } from "../shared/tracker-key";

export type Scope = { serverId: string; project: string; lead: string; workspaceId: string; nativeProject: string };
export type Target = { workspace: string; projectId: string };
export type Template = { id: string; name: string; revision: string; slots: { id: string; role: string }[] };
export type Binding = { agentId: string; created: string; provider: string };
export type PlacementSlot = {
  id: string; role: string; operation: string; binding?: Binding; previousTurn?: string;
  progress?: { state: "done" | "blocked"; detail: string; turn: string };
};
export type Placement = {
  id: string; request: string; revision: number; started: number; ticket: string; title: string | null;
  target: Target; template: string; templateId: string; templateRevision: string; slots: PlacementSlot[];
  decision?: TeamDecision; retired?: boolean;
};
export const digest = (value: unknown) => createHash("sha256").update(JSON.stringify(value)).digest("hex");
export const scopeKey = (s: Scope) => digest([s.serverId, s.project, s.lead, s.workspaceId, s.nativeProject]);
const name = z.string().trim().min(1).max(180);
const request = z.object({ request: name });
const pinned = request.extend({ revision: z.number().int().positive() });
const exact = pinned.extend({ slot: name, operation: z.uuid(), agentId: z.uuid() });
export const command = z.discriminatedUnion("action", [
  z.object({ action: z.literal("list") }).strict(),
  request.extend({ action: z.literal("reserve"), ticket: z.string().regex(ISSUE_KEY), templateId: name, workspace: name }).strict(),
  exact.extend({ action: z.literal("bind") }).strict(),
  exact.extend({ action: z.literal("move"), from: name, fromRevision: z.number().int().positive() }).strict(),
  exact.extend({ action: z.literal("detach") }).strict(),
  exact.extend({ action: z.literal("progress"), turn: name, state: z.enum(["done", "blocked", "clear"]), detail: z.string().trim().min(1).max(240) }).strict(),
  pinned.extend({ action: z.literal("decision"), decision: decisionSchema }).strict(),
  pinned.extend({ action: z.literal("retire") }).strict(),
]);
export type Command = z.infer<typeof command>;
export type Mutation = Exclude<Command, { action: "list" }>;
export type Evidence = { template?: Template; target?: Target; title?: string | null; binding?: Binding; turn?: string };
type Row = { data: string; rev: number };
export function requirePlacement(condition: unknown): asserts condition {
  if (!condition) throw new Error("Placement changed or could not be verified. Check the current team before continuing.");
}
function directory(home: string, write: boolean) {
  let dir = home;
  for (const part of ["plugin-state", "kontor", "team-placement-v1"]) {
    dir = join(dir, part);
    if (write && !existsSync(dir)) mkdirSync(dir, { mode: 0o700, recursive: true });
    if (!existsSync(dir)) return null;
    const info = lstatSync(dir);
    requirePlacement(info.isDirectory() && info.uid === process.getuid?.() && !(info.mode & (part === "team-placement-v1" ? 0o077 : 0o022)));
  }
  return dir;
}

// The placement tool is the sole writer. A transaction stores each predecessor and the new
// roster together. No attempt to reconstruct old runs is made when the store is absent.
function openStore(home: string, change: boolean) {
  const dir = directory(home, !!change);
  if (!dir) return null;
  const file = join(dir, "runs.sqlite");
  if (!change && !existsSync(file)) return null;
  if (change) closeSync(openSync(file, constants.O_CREAT | constants.O_RDWR | constants.O_NOFOLLOW | constants.O_NONBLOCK, 0o600));
  const info = lstatSync(file);
  requirePlacement(info.isFile() && info.nlink === 1 && info.uid === process.getuid?.() && !(info.mode & 0o077));
  return new DatabaseSync(file, { readOnly: !change, timeout: 500 });
}

type Lookup = Pick<Scope, "lead" | "workspaceId">;
const lookup = (server: string, project: string, s: Lookup) => digest([server, project, s.lead, s.workspaceId]);

// One host-local probe even when the directory has hundreds of unrelated chats.
export function placedLeads(home: string, server: string, project: string, leads: Lookup[]) {
  const db = openStore(home, false);
  if (!db) return [];
  try {
    const find = db.prepare("SELECT 1 FROM rosters WHERE lookup=?");
    return leads.filter(s => find.get(lookup(server, project, s))).map(s => s.lead);
  } finally { db.close(); }
}

export function placements(home: string, scope: Scope, change?: { input: Mutation; evidence: Evidence }) {
  const db = openStore(home, !!change);
  if (!db) return { revision: 0, runs: [] as Placement[] };
  try {
    const scopeId = scopeKey(scope);
    if (change) db.exec(`CREATE TABLE IF NOT EXISTS rosters (scope TEXT PRIMARY KEY, rev INTEGER, data TEXT, lookup TEXT);
      CREATE INDEX IF NOT EXISTS by_lead ON rosters(lookup);
      CREATE TABLE IF NOT EXISTS history (scope TEXT, rev INTEGER, data TEXT, PRIMARY KEY(scope,rev));
      CREATE TABLE IF NOT EXISTS occupants (host TEXT, agent TEXT, scope TEXT, PRIMARY KEY(host,agent));`);
    db.exec(change ? "BEGIN IMMEDIATE" : "BEGIN");
    const row = db.prepare("SELECT rev,data FROM rosters WHERE scope=?").get(scopeId) as Row | undefined;
    const runs: Placement[] = row ? JSON.parse(row.data) : [];
    let revision = row?.rev ?? 0;
    if (change && applyPlacement(runs, change.input, change.evidence)) {
      if (row) db.prepare("INSERT INTO history VALUES(?,?,?)").run(scopeId, revision, row.data);
      db.prepare("DELETE FROM occupants WHERE scope=?").run(scopeId);
      const occupy = db.prepare("INSERT INTO occupants VALUES(?,?,?)");
      for (const r of runs) if (!r.retired) for (const slot of r.slots)
        if (slot.binding) occupy.run(scope.serverId, slot.binding.agentId, scopeId);
      db.prepare("INSERT OR REPLACE INTO rosters VALUES(?,?,?,?)").run(scopeId, ++revision, JSON.stringify(runs),
        runs.some(r => !r.retired) ? lookup(scope.serverId, scope.project, scope) : null);
    }
    db.exec("COMMIT");
    return { revision, runs };
  } finally { db.close(); }
}

function advance(run: Placement) { run.revision++; delete run.decision; }
function release(slot: PlacementSlot) {
  delete slot.binding;
  delete slot.progress;
  delete slot.previousTurn;
  slot.operation = randomUUID();
}

function applyPlacement(runs: Placement[], input: Mutation, evidence: Evidence) {
  const run = runs.find(r => r.request === input.request);
  if (input.action === "reserve") {
    if (run) {
      requirePlacement(run.ticket === input.ticket && run.templateId === input.templateId && run.target.workspace === input.workspace);
      return false;
    }
    const { target, template } = evidence;
    requirePlacement(target && template && template.id === input.templateId && target.workspace === input.workspace &&
      template.slots.length > 0 && new Set(template.slots.map(s => s.id)).size === template.slots.length);
    runs.push({ id: randomUUID(), request: input.request, revision: 1, started: Date.now(), target,
      ticket: input.ticket, title: evidence.title ?? null, template: template.name, templateId: template.id,
      templateRevision: template.revision, slots: template.slots.map(s => ({ ...s, operation: randomUUID() })) });
    return true;
  }
  requirePlacement(run && !run.retired);
  const slot = "slot" in input ? run.slots.find(s => s.id === input.slot) : undefined;
  if (input.action === "bind" && slot?.binding && slot.operation === input.operation && slot.binding.agentId === input.agentId &&
    evidence.binding && digest(slot.binding) === digest(evidence.binding)) return false;
  requirePlacement(run.revision === input.revision);
  if (input.action === "progress") run.revision++;
  else advance(run);
  if (input.action === "retire") { run.retired = true; return true; }
  if (input.action === "decision") {
    const d = input.decision;
    requirePlacement(run.slots.find(s => s.id === d.slot)?.binding && d.recommended < d.options.length &&
      new Set(d.options.map(o => o.label)).size === d.options.length);
    requirePlacement(!runs.some(r => r.decision?.goalId === d.goalId && r.decision.version === d.version));
    run.decision = d;
    return true;
  }
  requirePlacement(slot && slot.operation === input.operation);
  if (input.action === "bind" || input.action === "move") {
    requirePlacement(!slot.binding && evidence.binding?.agentId === input.agentId);
    if (input.action === "move") {
      const old = runs.find(r => r.request === input.from);
      const previous = old?.slots.find(s => s.binding?.agentId === input.agentId);
      requirePlacement(old && old !== run && !old.retired && old.revision === input.fromRevision &&
        previous && digest(previous.binding) === digest(evidence.binding));
      release(previous);
      advance(old);
    } else requirePlacement(Date.parse(evidence.binding.created) >= run.started);
    slot.binding = evidence.binding;
    slot.previousTurn = evidence.turn;
  } else {
    requirePlacement(slot.binding?.agentId === input.agentId);
    if (input.action === "detach") release(slot);
    else if (input.state === "clear") delete slot.progress;
    else {
      requirePlacement(evidence.turn && input.turn === evidence.turn && slot.previousTurn !== input.turn && digest(slot.binding) === digest(evidence.binding));
      slot.progress = { state: input.state, detail: input.detail, turn: evidence.turn };
    }
  }
  return true;
}

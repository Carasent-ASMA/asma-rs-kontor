import { defineRpc } from "@getpaseo/plugin";
import { z } from "zod";

export const decisionSchema = z.object({
  goalId: z.string().min(1), version: z.number().int().positive(), question: z.string().min(1).max(4000),
  slot: z.string().min(1), kind: z.enum(["Architecture", "Product", "Business", "Scope", "Safety"]),
  why: z.string().trim().min(1).max(600), reason: z.string().trim().min(1).max(600),
  options: z.array(z.object({ label: z.string().trim().min(1).max(250), consequence: z.string().trim().min(1).max(600) })).min(2).max(6),
  recommended: z.number().int().nonnegative(),
}).strict();
const slotSchema = z.object({
  id: z.string(), role: z.string(), caption: z.string().optional(), agentId: z.string().nullable(), model: z.string().nullable(),
  effort: z.string().optional(), stamp: z.string().optional(), protected: z.boolean().optional(),
  state: z.enum(["unknown", "idle", "closed", "working", "blocked", "done", "permission"]), detail: z.string(),
});
const runSchema = z.object({
  id: z.string(), ticket: z.string(), title: z.string().nullable(), template: z.string(),
  groupedRunIds: z.array(z.string()).optional(),
  templateId: z.string(), templateRevision: z.string(), started: z.number(), revision: z.number(),
  slots: z.array(slotSchema), decision: decisionSchema.nullable(),
});
const relatedSession = z.object({
  agentId: z.string(), title: z.string(),
  // Older hosts return only a title for ungrouped children.
  workspaceId: z.string().optional(), state: slotSchema.shape.state.optional(),
});
export const snapshotSchema = z.object({
  schema: z.literal(1), serverId: z.string(), lead: z.string(), workspaceId: z.string(), project: z.string(),
  observed: z.number(), revision: z.number(), runs: z.array(runSchema),
  /** Omitted by older servers and when discovery was not requested. */
  mobileCoverage: z.boolean().optional(),
  allChildrenListed: z.boolean().optional(),
  ungrouped: z.array(relatedSession),
  backgroundSessions: z.array(relatedSession).optional(),
});
export type TeamSnapshot = z.infer<typeof snapshotSchema>;
export type TeamRun = z.infer<typeof runSchema>;
export type Specialist = z.infer<typeof slotSchema>;
export type TeamDecision = z.infer<typeof decisionSchema>;
export const teamScope = z.object({ serverId: z.string().min(1), lead: z.uuid(), workspaceId: z.string().min(1) }).strict();
export const readTeamRuns = defineRpc({ name: "teams.runs", input: teamScope.extend({ candidates: z.array(z.uuid()).max(80), discover: z.boolean().optional(), titles: z.boolean().optional() }), output: snapshotSchema });
export const teamIndex = defineRpc({
  name: "teams.index",
  input: z.object({ serverId: z.string().min(1), leads: z.array(teamScope.omit({ serverId: true })).max(500) }).strict(),
  output: z.array(z.uuid()),
});

// The unpatched daemon passes through version zero. A matching mobile socket
// can negotiate version one on a probe only.
export const teamDisplay = defineRpc({
  name: "teams.display",
  input: z.discriminatedUnion("action", [
    z.object({ action: z.literal("probe") }).strict(),
    z.object({ action: z.literal("clear"), lead: z.uuid() }).strict(),
    teamScope.extend({ action: z.literal("renew"), ids: z.array(z.uuid()).min(1).max(80) }),
  ]),
  output: z.object({ version: z.union([z.literal(0), z.literal(1)]), lead: z.uuid().nullable(), ids: z.array(z.uuid()).max(80) }),
});

export function mobileMembers(snapshot: TeamSnapshot) {
  if (!snapshot.mobileCoverage || !snapshot.runs.length) return [];
  const rows = [...snapshot.runs.flatMap(run => run.slots), ...snapshot.ungrouped];
  const ids: string[] = [];
  for (const row of rows) {
    if (!row.agentId || !row.state || row.state === "unknown" || row.state === "permission") return [];
    ids.push(row.agentId);
  }
  return ids.length <= 80 && new Set(ids).size === ids.length ? ids : [];
}

// A review follows one assignment and observation, never the next occupant of a role.
const seatRef = z.object({
  run: z.string(), ticket: z.string(), slot: z.string(), role: z.string(),
  agentId: z.uuid(), stamp: z.string().length(64), state: slotSchema.shape.state,
}).strict();
export type SeatRef = z.infer<typeof seatRef>;
export function reference(run: TeamRun, s: Specialist): SeatRef | null {
  return s.agentId && s.stamp ? { run: run.id, ticket: run.ticket, slot: s.id, role: s.role,
    agentId: s.agentId, stamp: s.stamp, state: s.state } : null;
}
export function selectable(run: TeamRun, s: Specialist) {
  return !s.protected && run.decision?.slot !== s.id && ["idle", "closed", "done", "blocked"].includes(s.state)
    ? reference(run, s) : null;
}
const info = z.object({
  provider: z.string(), providerLabel: z.string().optional(), modelLabel: z.string().optional(),
  effortLabel: z.string().optional(), report: z.string().max(200).nullable(),
});
export type SeatInfo = z.infer<typeof info>;
export const readSeat = defineRpc({ name: "teams.seat", input: teamScope.extend({ seat: seatRef }), output: info });
export const archiveSeat = defineRpc({
  name: "teams.archive", input: teamScope.extend({ seat: seatRef, confirmed: z.literal(true) }),
  output: z.object({ outcome: z.enum(["archived", "skipped", "uncertain"]), message: z.string(), runtimeWarning: z.boolean().optional() }),
});
export type ArchiveResult = z.infer<typeof archiveSeat.output>;

// Match Paseo's closeItems chunk size. A new chunk requires a fresh operator scope.
export const TEAM_ARCHIVE_LIMIT = 15;
export const archiveSeats = defineRpc({
  name: "teams.archive-batch",
  input: teamScope.extend({
    seats: z.array(seatRef).min(1).max(TEAM_ARCHIVE_LIMIT)
      .refine(rows => new Set(rows.map(row => row.agentId)).size === rows.length),
    confirmed: z.literal(true),
  }),
  output: z.array(archiveSeat.output.extend({ agentId: z.uuid() })).max(TEAM_ARCHIVE_LIMIT),
});

import type { SessionSubagents, SessionSubagentsInput } from "../../../paseo-plugin/shared/session-subagents";
import { baseSessions, type FixtureAgent, type FixtureSession } from "./sessions";

type Row = { readonly id: string; readonly title: string; readonly status: FixtureAgent["status"]; readonly work?: FixtureAgent["backgroundWork"]; readonly parent?: string;
  /** Working provider subagents; absent leaves the session out of the answer, as a failed read does. */
  readonly working?: number };

/** Entirely fictional: every way a row can report the work beside a session's own turn. */
const ROWS: readonly Row[] = [
  { id: "only", title: "Subagents only", status: "running", work: { count: 0 }, working: 2 },
  { id: "both", title: "Background task and subagents", status: "running", work: { count: 1 }, working: 2 },
  { id: "idle", title: "Idle with a working subagent", status: "idle", work: { count: 0 }, working: 1 },
  { id: "waiting", title: "Waiting background work", status: "idle", work: { count: 1, runningCount: 0 }, working: 0 },
  { id: "parent", title: "Child session working", status: "idle", work: { count: 0 }, working: 0 },
  { id: "child", title: "The working child", status: "running", work: { count: 0 }, working: 0, parent: "parent" },
  { id: "unknown", title: "Subagents not reported", status: "running", work: { count: 0 } },
];
const nativeId = (id: string) => `agt_subagents_${id}`;

export function subagentSessions(): FixtureSession[] {
  const seed = baseSessions()[0]!;
  return ROWS.map((row, index) => {
    const at = new Date(Date.now() - (index + 1) * 60_000).toISOString();
    const agent: FixtureAgent = { ...seed.agent, id: nativeId(row.id), title: row.title, status: row.status, createdAt: at, updatedAt: at,
      lastUserMessageAt: at, backgroundWork: row.work, parentAgentId: row.parent ? nativeId(row.parent) : null, labels: { workstream: "Subagent examples", role: "SWE" } };
    return { ...seed, agent };
  });
}

/** The fixture host's answer to `sessions.subagents`: only the sessions it was asked about and knows. */
export function subagentAnswer({ sessionIds }: Pick<SessionSubagentsInput, "sessionIds">): NonNullable<SessionSubagents> {
  return { sessions: ROWS.flatMap(({ id, working }) => working !== undefined && sessionIds.includes(nativeId(id)) ? [{ id: nativeId(id), working }] : []) };
}

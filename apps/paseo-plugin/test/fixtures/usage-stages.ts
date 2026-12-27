import { stageTimingSchema, type StageRoleTimeData, type StageTiming } from "../../shared/tokenomics-stages";
import type { UsageLedger } from "../../shared/usage-ledger";

type StageRoleRecord = { at: string; ws: string | null; epic: string | null; ticket: string | null; role: string; seconds: number };

/**
 * Synthetic role time for the tokenomics-stages scenario, in November 2026 UTC.
 * The same records feed the staged usage ledger so every level reconciles with Agent hours.
 * DEMO-4 has no LSA record; DEMO-6 has no QA or PR review record.
 * DEMO-1 carries epic-only LSA time, review-only work has no ticket, and Direct chat is unattributed.
 */
const STAGE_ROLE_RECORDS: readonly StageRoleRecord[] = [
  // Epic DEMO-1 architecture and follow-up: epic-only LSA, never in a ticket row.
  { at: "2026-11-02T10:00:00Z", ws: "build", epic: "DEMO-1", ticket: null, role: "LSA", seconds: 9000 },
  { at: "2026-11-16T09:00:00Z", ws: "build", epic: "DEMO-1", ticket: null, role: "LSA", seconds: 5400 },
  // DEMO-2: LSA 90 m, Implementation 240 m (180 + 60), QA 135 m (75 + 60), PR review 35 m, TPM 15 m.
  { at: "2026-11-03T09:00:00Z", ws: "build", epic: "DEMO-1", ticket: "DEMO-2", role: "LSA", seconds: 5400 },
  { at: "2026-11-03T12:00:00Z", ws: "build", epic: "DEMO-1", ticket: "DEMO-2", role: "TPM", seconds: 900 },
  { at: "2026-11-04T09:00:00Z", ws: "build", epic: "DEMO-1", ticket: "DEMO-2", role: "SWE", seconds: 10800 },
  { at: "2026-11-09T09:00:00Z", ws: "build", epic: "DEMO-1", ticket: "DEMO-2", role: "QA", seconds: 4500 },
  { at: "2026-11-10T08:00:00Z", ws: "build", epic: "DEMO-1", ticket: "DEMO-2", role: "SWE", seconds: 3600 },
  { at: "2026-11-10T09:00:00Z", ws: "build", epic: "DEMO-1", ticket: "DEMO-2", role: "QA", seconds: 3600 },
  { at: "2026-11-12T10:00:00Z", ws: "build", epic: "DEMO-1", ticket: "DEMO-2", role: "REV", seconds: 2100 },
  // DEMO-3: LSA 60 m, Implementation 180 m, QA 60 m, PR review 20 m.
  { at: "2026-11-05T10:00:00Z", ws: "build", epic: "DEMO-1", ticket: "DEMO-3", role: "LSA", seconds: 3600 },
  { at: "2026-11-06T09:00:00Z", ws: "build", epic: "DEMO-1", ticket: "DEMO-3", role: "SWE", seconds: 10800 },
  { at: "2026-11-09T13:00:00Z", ws: "build", epic: "DEMO-1", ticket: "DEMO-3", role: "QA", seconds: 3600 },
  { at: "2026-11-10T15:00:00Z", ws: "build", epic: "DEMO-1", ticket: "DEMO-3", role: "REV", seconds: 1200 },
  // DEMO-4: no LSA. Implementation 300 m, QA 120 m, PR review 25 m.
  { at: "2026-11-12T09:00:00Z", ws: "build", epic: "DEMO-1", ticket: "DEMO-4", role: "SWE", seconds: 18000 },
  { at: "2026-11-13T09:00:00Z", ws: "build", epic: "DEMO-1", ticket: "DEMO-4", role: "QA", seconds: 7200 },
  { at: "2026-11-13T14:00:00Z", ws: "build", epic: "DEMO-1", ticket: "DEMO-4", role: "REV", seconds: 1500 },
  // DEMO-5: LSA 120 m, Implementation 150 m, QA 90 m, PR review 30 m.
  { at: "2026-11-16T09:00:00Z", ws: "review", epic: null, ticket: "DEMO-5", role: "LSA", seconds: 7200 },
  { at: "2026-11-16T13:00:00Z", ws: "review", epic: null, ticket: "DEMO-5", role: "SWE", seconds: 9000 },
  { at: "2026-11-17T09:00:00Z", ws: "review", epic: null, ticket: "DEMO-5", role: "QA", seconds: 5400 },
  { at: "2026-11-17T14:00:00Z", ws: "review", epic: null, ticket: "DEMO-5", role: "REV", seconds: 1800 },
  // DEMO-6: LSA 180 m, Implementation 240 m; no QA or PR review time.
  { at: "2026-11-25T09:00:00Z", ws: "review", epic: null, ticket: "DEMO-6", role: "LSA", seconds: 10800 },
  { at: "2026-11-26T09:00:00Z", ws: "review", epic: null, ticket: "DEMO-6", role: "SWE", seconds: 14400 },
  // Review desk work with no ticket: PR review recorded at the workstream's own level.
  { at: "2026-11-20T11:00:00Z", ws: "review", epic: null, ticket: null, role: "REV", seconds: 1800 },
  // Unattributed Direct chat with no workstream, epic or ticket.
  { at: "2026-11-30T12:00:00Z", ws: null, epic: null, ticket: null, role: "DIRECT", seconds: 600 },
];

export const stageRoleTimes = (): StageRoleTimeData[] => STAGE_ROLE_RECORDS.map((record) => ({ ...record }));

export const stageTicketTitles: Record<string, string> = {
  "DEMO-1": "Faster builds",
  "DEMO-2": "Cache the compiler",
  "DEMO-3": "Measure it",
  "DEMO-4": "Trim cache headers",
  "DEMO-5": "Review desk follow-up",
  "DEMO-6": "Release checklist automation",
};

/**
 * Synthetic stage-timing dataset for the Tokenomics Overview proposal.
 * Times are UTC in November 2026. Demo tickets and PRs are fictional.
 * DEMO-2 carries two QA rounds, an overlap between QA round 2 and an
 * implementation fix, a wait, two PRs and a verified release.
 * DEMO-3 has a merged PR with no verified release evidence.
 * DEMO-4 has no LSA evidence, DEMO-6 has no QA evidence and an unmerged PR.
 */
export const usageStagesFixture = (): StageTiming => stageTimingSchema.parse({
  schema: "tokenomics/stages@1",
  generated: "2026-11-30T16:00:00+00:00",
  workstreams: { build: "Build", review: "Review desk" },
  tickets: [
    {
      key: "DEMO-2",
      summary: "Cache the compiler",
      ws: "build",
      epic: "DEMO-1",
      stages: {
        lsa: [{ start: "2026-11-03T09:10:00Z", end: "2026-11-03T10:40:00Z", label: "LSA" }],
        implementation: [
          { start: "2026-11-04T09:00:00Z", end: "2026-11-04T12:00:00Z", label: "Implementation" },
          { start: "2026-11-10T08:30:00Z", end: "2026-11-10T09:30:00Z", label: "Implementation fix (QA 1)" },
        ],
        qa: [
          { start: "2026-11-09T09:00:00Z", end: "2026-11-09T10:15:00Z", label: "QA round 1" },
          { start: "2026-11-10T09:00:00Z", end: "2026-11-10T10:00:00Z", label: "QA round 2" },
        ],
      },
      prs: [
        { ref: "demo-repo#14", title: "Cache compiler output", openedAt: "2026-11-11T14:00:00Z", mergedAt: "2026-11-13T09:20:00Z", release: { tag: "v1.8.0", verifiedAt: "2026-11-14T10:00:00Z", evidence: "Release checklist signed" } },
        { ref: "demo-repo#15", title: "Fix cache key", openedAt: "2026-11-13T11:00:00Z", mergedAt: "2026-11-13T15:00:00Z", release: { tag: "v1.8.0", verifiedAt: "2026-11-14T10:00:00Z", evidence: "Release checklist signed" } },
      ],
    },
    {
      key: "DEMO-3",
      summary: "Measure it",
      ws: "build",
      epic: "DEMO-1",
      stages: {
        lsa: [{ start: "2026-11-05T10:00:00Z", end: "2026-11-05T11:00:00Z", label: "LSA" }],
        implementation: [{ start: "2026-11-06T09:00:00Z", end: "2026-11-06T12:00:00Z", label: "Implementation" }],
        qa: [{ start: "2026-11-09T13:00:00Z", end: "2026-11-09T14:00:00Z", label: "QA round 1" }],
      },
      prs: [
        { ref: "demo-repo#16", title: "Measure build step", openedAt: "2026-11-10T09:00:00Z", mergedAt: "2026-11-11T12:00:00Z", release: null },
      ],
    },
    {
      key: "DEMO-4",
      summary: "Trim cache headers",
      ws: "build",
      epic: "DEMO-1",
      stages: {
        lsa: [],
        implementation: [{ start: "2026-11-12T09:00:00Z", end: "2026-11-12T14:00:00Z", label: "Implementation" }],
        qa: [{ start: "2026-11-13T09:00:00Z", end: "2026-11-13T11:00:00Z", label: "QA round 1" }],
      },
      prs: [
        { ref: "demo-repo#17", title: "Trim cache headers", openedAt: "2026-11-13T13:00:00Z", mergedAt: "2026-11-13T16:00:00Z", release: { tag: "v1.8.0", verifiedAt: "2026-11-14T10:00:00Z", evidence: "Release checklist signed" } },
      ],
    },
    {
      key: "DEMO-5",
      summary: "Review desk follow-up",
      ws: "review",
      epic: null,
      stages: {
        lsa: [{ start: "2026-11-16T09:00:00Z", end: "2026-11-16T11:00:00Z", label: "LSA" }],
        implementation: [{ start: "2026-11-16T13:00:00Z", end: "2026-11-16T15:30:00Z", label: "Implementation" }],
        qa: [{ start: "2026-11-17T09:00:00Z", end: "2026-11-17T10:30:00Z", label: "QA round 1" }],
      },
      prs: [
        { ref: "demo-repo#18", title: "Review desk follow-up", openedAt: "2026-11-17T09:00:00Z", mergedAt: "2026-11-18T09:00:00Z", release: { tag: "v1.9.0", verifiedAt: "2026-11-19T12:00:00Z", evidence: "Release checklist signed" } },
      ],
    },
    {
      key: "DEMO-6",
      summary: "Release checklist automation",
      ws: "review",
      epic: null,
      stages: {
        lsa: [{ start: "2026-11-25T09:00:00Z", end: "2026-11-25T12:00:00Z", label: "LSA" }],
        implementation: [{ start: "2026-11-26T09:00:00Z", end: "2026-11-26T13:00:00Z", label: "Implementation" }],
        qa: [],
      },
      prs: [
        { ref: "demo-repo#19", title: "Automate release checklist", openedAt: "2026-11-27T09:00:00Z", mergedAt: null, release: null },
      ],
    },
  ],
  epicLsa: [
    {
      ws: "build",
      epic: "DEMO-1",
      spans: [
        { start: "2026-11-02T10:00:00Z", end: "2026-11-02T12:30:00Z", label: "Epic architecture" },
        { start: "2026-11-16T09:00:00Z", end: "2026-11-16T10:30:00Z", label: "Epic follow-up" },
      ],
    },
  ],
  roleTime: stageRoleTimes(),
});

/**
 * Synthetic usage ledger for the tokenomics-stages scenario only.
 * Every usage fact is one recorded role-time entry, so active seconds reconcile with role time at every level.
 */
export const usageStagesLedgerFixture = (): UsageLedger => {
  const entries = STAGE_ROLE_RECORDS.map((record, order) => ({ record, order }))
    .sort((a, b) => Date.parse(a.record.at) - Date.parse(b.record.at) || a.order - b.order)
    .map(({ record }) => ({ ...record }));
  const sessionKeys: string[] = [], sessions: UsageLedger["sessions"] = [];
  const sessionIndex = new Map<string, number>();
  const sessionsOf = (record: StageRoleRecord): number => {
    const key = [record.ws ?? "", record.epic ?? "", record.ticket ?? "", record.role].join("|");
    const existing = sessionIndex.get(key);
    if (existing !== undefined) return existing;
    const index = sessions.length, ticket = record.ticket, role = record.role;
    const title = ticket ? stageTicketTitles[ticket] ?? ticket : record.epic ? "Epic architecture" : record.ws === "review" ? "Review a pull request" : "Quick question";
    const workspace = record.ws === "build" ? "Build" : record.ws === "review" ? "Review desk" : "Terminal";
    const tool = role === "REV" ? "OpenCode" : role === "SWE" || role === "DIRECT" ? "Claude Code" : "Codex";
    sessions.push([`stage-${index}`, title, workspace, tool, record.ws ? "work" : "own", record.ws, record.epic, ticket, role]);
    sessionKeys.push(key); sessionIndex.set(key, index);
    return index;
  };
  const modelIndex: Record<string, number> = { LSA: 0, SWE: 0, QA: 1, REV: 2, TPM: 1, DIRECT: 1 };
  const facts: UsageLedger["facts"] = entries.map((record, i) => {
    const hour = Date.parse(record.at) / 3_600_000;
    if (!Number.isInteger(hour)) throw new Error("Stage fixture timestamps must fall on the hour");
    return [hour, sessionsOf(record), modelIndex[record.role] ?? 0, 2400, 6400, 800, 1200, 4 + (i % 3), Number((0.45 + (i % 4) * 0.18).toFixed(2)), 0];
  });
  const active = entries.map((record) => record.seconds);
  if (sessions.length !== sessionKeys.length) throw new Error("Session fixture mismatch");
  return {
    schema: "tokenomics/usage@1",
    generated: "2026-11-30T16:00:00+00:00",
    newest: "2026-11-30T15:00:00+00:00",
    since: "2026-10-25T17:00:00+00:00",
    gaps: [],
    jiraBase: "https://example.test/browse/",
    workstreams: [["build", "Build", "epics"], ["review", "Review desk", "desk"]],
    issues: {
      "DEMO-1": ["Faster builds", "In Progress"],
      "DEMO-2": ["Cache the compiler", "Done"],
      "DEMO-3": ["Measure it", "Done"],
      "DEMO-4": ["Trim cache headers", "Done"],
      "DEMO-5": ["Review desk follow-up", "Done"],
      "DEMO-6": ["Release checklist automation", "In Progress"],
    },
    roles: [["LSA", "architect lead"], ["SWE", "builder"], ["QA", "qa"], ["REV", "reviewer"], ["TPM", "program manager"], ["DIRECT", "direct"]],
    models: [["demo-large", "OpenAI"], ["demo-small", "Anthropic"], ["demo-medium", "OpenAI"]],
    sessions,
    facts,
    active,
  };
};

import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { EPIC_IDENTITY_SCHEMA, jiraHistorySchema, type JiraHistory, type ReadSourceSummary, type SourceRead } from "../shared/read-sources";
import { projectJiraHistory } from "../server/jira-history";
import { readConfiguredSource, readConfiguredSummary } from "../server/read-sources";
import { jiraCapture } from "../client/page-data";
import { localWorkstreamOptions } from "../client/plan-workstreams";
import { buildOrganizationTree, organizationScope, visibleSessions } from "../client/session-organization";
import { sessionEntry } from "./session-fixtures";

// The live shapes of 2026-10-24: the host's capture labels ASMA-7675 ws:qnr-v2 and ASMA-8633/8639 ws:kontor. That capture is the
// host's Jira access, not a viewer's: none of its workstreams may reach a client or file a session.
const generated = "2026-10-24T16:07+00:00";
const history: JiraHistory = { schema: "consumption/data@2", generated, provenance: { path: "/captures/data.json", sha256: "c".repeat(64), capturedEpics: 171 },
  selection: ["ASMA-7675", "ASMA-8633", "ASMA-8639", "ASMA-8701"],
  epics: [
    { key: "ASMA-7675", ws: "qnr-v2", status: "In Development", cat: "indeterminate", children: [{ key: "ASMA-8350", status: "In Development", cat: "indeterminate" }] },
    { key: "ASMA-8633", ws: "kontor", status: "In Development", cat: "indeterminate", children: [{ key: "ASMA-8634", status: "In Review", cat: "indeterminate" }] },
    { key: "ASMA-8639", ws: "kontor", status: "In Development", cat: "indeterminate", children: [] },
    { key: "ASMA-8701", status: "Groomed", cat: "new", children: [] },
  ] };
const jiraSource: ReadSourceSummary = { id: "jira", title: "Historical Jira", kind: "jira", path: "/captures/projection.json", workstream: null, epic: null, projectId: null, revisionKind: "working copy" };
const jiraRead: SourceRead = { source: jiraSource, status: "ready", revision: "d".repeat(64), readAt: "now", modifiedAt: null, content: null, graph: null, records: null, diagnostics: [], jiraHistory: history };
const jira = jiraCapture([jiraRead]);
const adam = { projectKey: "prj_adam", projectName: "DESK • ADAM", workspaceId: "wks_adam", workspaceName: "ADAM" };
const entries = [
  // ASMA-7675: committee seats with an epic label, an LSA with jira.epic, and one LSA nothing labels.
  sessionEntry("seat-a", { projectKey: "prj_qnr", projectName: "ESW • ASMA-7675 • QNR-P1", workspaceId: "wks_qnr", labels: { epic: "ASMA-7675" } }),
  sessionEntry("lsa-8350", { projectKey: "prj_qnr", projectName: "ESW • ASMA-7675 • QNR-P1", workspaceId: "wks_8350", labels: { role: "lsa", "jira.epic": "ASMA-7675" } }),
  sessionEntry("lsa-qnr-bare", { title: "LSA • ASMA-7675 • QNR-P1", projectKey: "prj_qnr", projectName: "ESW • ASMA-7675 • QNR-P1", workspaceId: "wks_qnr" }),
  // ASMA-8633: a task-only child, the LSA and TPM in DESK • ADAM (only the TPM labels a workstream).
  sessionEntry("qa-8634", { projectKey: "prj_8634", projectName: "ESW • ASMA-8634", workspaceId: "wks_8634", labels: { role: "qa", task: "ASMA-8634" } }),
  sessionEntry("lsa-8633", { ...adam, labels: { role: "LSA", epic: "ASMA-8633" } }),
  sessionEntry("tpm-8633", { ...adam, labels: { role: "tpm", epic: "ASMA-8633", workstream: "kontor" } }),
  // ASMA-8639: LSA and TPM in DESK • ADAM, neither labels a workstream.
  sessionEntry("lsa-8639", { ...adam, labels: { role: "LSA", epic: "ASMA-8639" } }),
  sessionEntry("tpm-8639", { ...adam, labels: { role: "TPM", epic: "ASMA-8639" } }),
  // Precedence and the desks that keep their sessions.
  sessionEntry("pr-desk", { projectKey: "prj_review", projectName: "DESK • PR REVIEW", workspaceId: "wks_review", labels: { epic: "ASMA-8633" } }),
  sessionEntry("qsw-desk", { projectKey: "prj_qsw", projectName: "DESK • QSW", workspaceId: "wks_qsw", labels: { epic: "ASMA-8633" } }),
  sessionEntry("labelled", { workspaceId: "wks_l", labels: { epic: "ASMA-7675", workstream: "tokenomics" } }),
  sessionEntry("mapped", { workspaceId: "wks_m", labels: { epic: "ASMA-7675" } }),
  sessionEntry("archived", { workspaceId: "wks_x", archivedAt: "2026-10-20T00:00:00.000Z", labels: { epic: "ASMA-8639" } }),
  sessionEntry("adam-adhoc", { ...adam, labels: { role: "LSA" } }),
  sessionEntry("unlabelled-epic", { workspaceId: "wks_u", labels: { epic: "ASMA-8701" } }),
].map((entry) => ({ ...entry, jira }));
const saved = { "session:mapped": { workstream: "custom" } };
const scope = (mappings: Record<string, { workstream?: string }>) => Object.fromEntries(entries.map((entry) => [entry.id, organizationScope(entry, mappings).workstream]));

describe("captured Jira workstreams stay on the host", () => {
  it("still projects and validates ws on the host, on epics only", () => {
    const raw = { schema: "consumption/data@2", generated, facts: ["dropped"], epics: [
      { key: "ASMA-7675", ws: "qnr-v2", summary: "dropped", type: "Epic", status: "In Development", cat: "indeterminate", children: [{ key: "ASMA-8350", summary: "dropped", status: "Open", cat: "new", resolved: "" }] },
      ...Array.from({ length: 70 }, (_, index) => ({ key: `ASMA-${9000 + index}`, ws: "kontor", status: "Open", cat: "new", children: [] }))] };
    const keys = raw.epics.map((epic) => epic.key);
    const projected = projectJiraHistory(raw, keys, { path: "/captures/data.json", sha256: "c".repeat(64) });
    expect(projected.epics).toHaveLength(71);
    expect(projected.epics[0]).toEqual({ key: "ASMA-7675", ws: "qnr-v2", status: "In Development", cat: "indeterminate", children: [{ key: "ASMA-8350", status: "Open", cat: "new" }] });
    expect(JSON.stringify(projected)).not.toContain("dropped");
    expect(jiraHistorySchema.parse({ ...history, epics: history.epics.map(({ ws: _ws, ...epic }) => epic) }).epics[0]).not.toHaveProperty("ws");
    for (const ws of ["QNR v2", "ws:qnr-v2", ""]) expect(() => jiraHistorySchema.parse({ ...history, epics: [{ ...history.epics[0]!, ws }] })).toThrow();
    expect(() => jiraHistorySchema.parse({ ...history, epics: [{ ...history.epics[0]!, children: [{ key: "ASMA-8350", ws: "kontor", status: "Open", cat: "new" }] }] })).toThrow();
  });

  it("sends a client no captured ws, from a historical capture or an identity export, through either read", async () => {
    const dir = await mkdtemp(join(tmpdir(), "kontor-epic-ws-"));
    try {
      const capture = join(dir, "capture.json");
      await writeFile(capture, JSON.stringify(history));
      const identity = join(dir, "identity.json");
      const issue = { id: "1", key: "ASMA-8633", type: "Epic", level: 1, parent: null, labels: ["ws:kontor", "team-x", " WS:Access "], status: "Open", cat: "new",
        updated: "2026-10-24T16:07:00Z", summary: "Synthetic", observed_at: "2026-10-24T16:07:00Z", via: "scope" };
      await writeFile(identity, JSON.stringify({ schema: EPIC_IDENTITY_SCHEMA, order: 1, as_of: "2026-10-24T16:07:00Z", source: { kind: "jira-rest", realm: "tracker.example" },
        scope: { jql: "project = SYN", project: "SYN", declared: [] }, provenance: { collector: "synthetic", adapter: "synthetic", label_keys: [], sessions: { read: 0, unreadable: 0 } },
        coverage: { scope_issues: 1, declared: 0, found: 1, missing: [], out_of_scope: [], unresolved: [] }, conflicts: [], issues: [issue] }));
      for (const reader of [readConfiguredSource, readConfiguredSummary]) {
        const historical = await reader({ ...jiraSource, path: capture });
        expect(historical.status).toBe("ready");
        expect(historical.jiraHistory?.epics.map((epic) => epic.key)).toEqual(history.epics.map((epic) => epic.key));
        expect(historical.jiraHistory?.epics.some((epic) => "ws" in epic)).toBe(false);
        expect(JSON.stringify(historical)).not.toMatch(/qnr-v2|"kontor"|"ws"/);
        const current = await reader({ ...jiraSource, id: "identity", path: identity });
        expect(current.status).toBe("ready");
        expect(current.epicIdentity?.issues[0]?.labels).toEqual(["team-x"]);
        expect(JSON.stringify(current)).not.toMatch(/ws:/i);
      }
    } finally { await rm(dir, { recursive: true, force: true }); }
  });

  it("files sessions by their own labels, this person's mappings and native desks only; no captured key is offered", () => {
    const local = scope(saved);
    expect(local).toEqual({
      "seat-a": "Other work", "lsa-8350": "Other work", "lsa-qnr-bare": "Other work",
      "qa-8634": "Other work", "lsa-8633": "adam", "tpm-8633": "kontor", "lsa-8639": "adam", "tpm-8639": "adam",
      "pr-desk": "pr-review", "qsw-desk": "qsw", labelled: "tokenomics", mapped: "custom", archived: "Other work", "adam-adhoc": "adam", "unlabelled-epic": "Other work",
    });
    const options = localWorkstreamOptions(entries, saved);
    expect(options.map((option) => option.key)).toEqual(["adam", "custom", "kontor", "other work", "pr-review", "qsw", "tokenomics"]);
    // kontor is offered because a session here carries it as its own label, with that one session; the capture adds none.
    expect(options.find((option) => option.key === "kontor")).toMatchObject({ sessions: 1, shownUnder: { "DESK • ADAM": 1 } });
    expect(options.map((option) => option.key)).not.toContain("qnr-v2");
    const tree = buildOrganizationTree({ entries, displayMappings: saved });
    const top = Object.fromEntries(tree.map((group) => [group.label, visibleSessions([group]).map((entry) => entry.id).sort()]));
    expect(Object.keys(top)).not.toContain("qnr-v2");
    expect(Object.values(top).flat().sort()).toEqual(entries.map((entry) => entry.id).sort());
    expect(top["DESK • ADAM"]).toEqual(["adam-adhoc", "lsa-8633", "lsa-8639", "tpm-8633", "tpm-8639"]);
  });
});

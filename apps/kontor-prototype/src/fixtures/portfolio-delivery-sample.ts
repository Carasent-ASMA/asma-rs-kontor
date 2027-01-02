import type { CanonicalGraph, JiraHistory, SourceRead } from "../../../paseo-plugin/shared/read-sources";
import type { DirectoryEntry } from "../../../paseo-plugin/client/session-directory";
import type { PortfolioDeliveryEvidence } from "../../../paseo-plugin/client/portfolio-delivery-model";

/** Synthetic only: fictional workstreams, goals, sessions and delivery history. No live host data. */
export const PORTFOLIO_DELIVERY_NOW = Date.parse("2026-12-29T11:00:00Z"); // 12:00 Oslo
export const PORTFOLIO_DELIVERY_ZONE = "Europe/Oslo";
export const PORTFOLIO_DELIVERY_WORKSTREAM_LABELS = {
  harbor: "Harbor",
  lumen: "Lumen",
  quarry: "Quarry",
  signal: "Signal",
} as const;
export type PortfolioDeliverySampleState = "complete" | "partial" | "stale" | "unavailable";

const sha = (char: string) => char.repeat(64);
const NOW_ISO = "2026-12-29T11:00:00Z";
function hash32(text: string, seed: number): string {
  let value = seed >>> 0;
  for (let index = 0; index < text.length; index += 1) {
    value ^= text.charCodeAt(index);
    value = Math.imul(value, 0x01000193);
  }
  return (value >>> 0).toString(16).padStart(8, "0");
}
/** Matches the live dashboard reader's stable projection id for a recorded decision. */
function liveRecordedDecisionId(sourceId: string, recordId: string): string {
  const idBase = recordId.length <= 180 ? `${sourceId}:${recordId}` : `${sourceId}:${recordId.slice(0, 120)}`;
  const text = ["issues", "recorded", idBase, "", "", ""].join("\u241f");
  return `dec_${hash32(text, 0x811c9dc5)}${hash32(text, 0x9e3779b9)}`;
}

function sourceSummary(
  id: string,
  title: string,
  kind: SourceRead["source"]["kind"],
  epic: string | null,
  workstream: string | null,
): SourceRead["source"] {
  return {
    id,
    title,
    kind,
    path: `/synthetic/portfolio-delivery/${id}.json`,
    workstream,
    epic,
    projectId: "prj_synthetic",
    revisionKind: "approved revision",
  };
}

function planRead(
  id: string,
  title: string,
  epic: string,
  workstream: string,
  nodes: CanonicalGraph["nodes"],
  graphAvailable = true,
): SourceRead {
  const graph: CanonicalGraph = {
    schema_version: 1,
    source: `synthetic://plans/${id}.md`,
    source_sha256: sha("3"),
    graph_sha256: sha("4"),
    epic: { jira: epic, kontor_id: null },
    nodes,
    edges: nodes.flatMap((node) => node.depends_on.map((from) => ({ from, to: node.id }))),
    waves: [{ wave: 0, tasks: nodes.map((node) => node.id) }],
    external_fences: [],
  };
  const read: SourceRead = {
    source: sourceSummary(id, title, "plan", epic, workstream),
    status: graphAvailable ? "ready" : "partial",
    revision: sha("3"),
    readAt: NOW_ISO,
    modifiedAt: NOW_ISO,
    content: `# ${title}\n\nSynthetic plan for portfolio delivery preview. No live source is read.`,
    graph: graphAvailable ? graph : null,
    records: null,
    diagnostics: graphAvailable ? [] : ["Synthetic: plan graph unavailable in this fixture."],
  };
  if (!graphAvailable) read.planMetadata = { workstream, epic, diagnostics: [] };
  return read;
}

function node(id: string, title: string, jira: string | null, dependsOn: string[] = []): CanonicalGraph["nodes"][number] {
  return { id, title, phase: "Synthetic phase", jira, kontor_id: null, depends_on: dependsOn, wave: 0 };
}

function deliveryRecordsRead(epic: string, records: NonNullable<NonNullable<SourceRead["records"]>["delivery"]>): SourceRead {
  return {
    source: sourceSummary(`delivery-${epic.toLowerCase()}`, `Synthetic delivery records for ${epic}`, "delivery", epic, null),
    status: "ready",
    revision: sha("1"),
    readAt: NOW_ISO,
    modifiedAt: NOW_ISO,
    content: null,
    graph: null,
    records: { teams: [], decisions: [], delivery: records },
    diagnostics: [],
  };
}

function decisionsRead(epic: string, records: NonNullable<NonNullable<SourceRead["records"]>["decisions"]>): SourceRead {
  return {
    source: sourceSummary(`decisions-${epic.toLowerCase()}`, `Synthetic decision records for ${epic}`, "decisions", epic, null),
    status: "ready",
    revision: sha("2"),
    readAt: NOW_ISO,
    modifiedAt: NOW_ISO,
    content: null,
    graph: null,
    records: { teams: [], decisions: records, delivery: [] },
    diagnostics: [],
  };
}

function jiraRead(): SourceRead {
  const epics: JiraHistory["epics"] = [
    {
      key: "ASMA-4101", status: "Done", cat: "done", ws: "harbor", children: [
        { key: "ASMA-5101", status: "Done", cat: "done" },
        { key: "ASMA-5102", status: "Done", cat: "done" },
        { key: "ASMA-5103", status: "Done", cat: "done" },
        { key: "ASMA-5104", status: "Done", cat: "done" },
        { key: "ASMA-5105", status: "Won’t Do", cat: "done" },
      ],
    },
    {
      key: "ASMA-4102", status: "In Progress", cat: "indeterminate", ws: "signal", children: [
        { key: "ASMA-5201", status: "Done", cat: "done" },
        { key: "ASMA-5202", status: "In Progress", cat: "indeterminate" },
        { key: "ASMA-5203", status: "To Do", cat: "new" },
      ],
    },
    {
      key: "ASMA-4103", status: "In Progress", cat: "indeterminate", ws: "quarry", children: [
        { key: "ASMA-5301", status: "Done", cat: "done" },
        { key: "ASMA-5302", status: "Done", cat: "done" },
        { key: "ASMA-5303", status: "In Progress", cat: "indeterminate" },
      ],
    },
    {
      key: "ASMA-4104", status: "In Progress", cat: "indeterminate", ws: "lumen", children: [
        { key: "ASMA-5401", status: "Done", cat: "done" },
        { key: "ASMA-5402", status: "Done", cat: "done" },
        { key: "ASMA-5403", status: "Done", cat: "done" },
      ],
    },
    {
      key: "ASMA-4105", status: "In Progress", cat: "indeterminate", ws: "signal", children: [
        { key: "ASMA-5501", status: "Done", cat: "done" },
        { key: "ASMA-5502", status: "In Progress", cat: "indeterminate" },
      ],
    },
  ];
  const history: JiraHistory = {
    schema: "consumption/data@2",
    generated: NOW_ISO,
    provenance: { path: "/synthetic/portfolio-delivery/jira-history.json", sha256: sha("5"), capturedEpics: epics.length },
    selection: epics.map((epic) => epic.key),
    epics,
  };
  return {
    source: sourceSummary("jira", "Synthetic Jira capture", "jira", null, null),
    status: "ready",
    revision: sha("5"),
    readAt: NOW_ISO,
    modifiedAt: NOW_ISO,
    content: null,
    graph: null,
    records: null,
    diagnostics: [],
    jiraHistory: history,
  };
}

function sessionEntry(id: string, title: string, epic: string, workstream: string, status: DirectoryEntry["status"]): DirectoryEntry {
  return {
    id,
    title,
    status,
    requiresAttention: false,
    attentionReason: null,
    attentionTimestamp: null,
    pendingPermissionCount: 0,
    needsInput: false,
    activeTurn: status === "running",
    activeTurnStartedAt: null,
    archivedAt: null,
    createdAt: "2026-12-20T08:00:00Z",
    updatedAt: "2026-12-29T10:00:00Z",
    cwd: "/synthetic/portfolio-delivery/work",
    workspaceId: "wks_synthetic",
    provider: "synthetic-provider",
    model: null,
    mode: "build",
    parentAgentId: null,
    labels: { epic, workstream },
    projectKey: "prj_synthetic",
    projectName: "Synthetic project",
    workspaceName: "Synthetic workspace",
    searchText: `${title}\n${epic}\n${workstream}`.toLowerCase(),
  };
}

const stage = (state: "proven" | "unknown", at: string | null = null) => ({ state, at });
const merged = (at: string) => ({ state: "merged" as const, at });
const notMerged = { state: "unknown" as const, at: null };

function evidenceItem(
  id: string,
  ref: string,
  title: string,
  issueKeys: string[],
  stages: Partial<{
    merged: { state: "merged" | "not_merged" | "unknown"; at: string | null };
    qualified: { state: "proven" | "unknown"; at: string | null };
    released: { state: "proven" | "unknown"; at: string | null };
    deployed: { state: "proven" | "unknown"; at: string | null };
  }> = {},
) {
  return {
    id,
    ref,
    title,
    state: stages.deployed?.state === "proven" ? "deployed" : stages.merged?.state === "merged" ? "merged" : "open",
    issueKeys,
    goalIds: [] as string[],
    merged: stages.merged ?? notMerged,
    qualified: stages.qualified ?? stage("unknown"),
    released: stages.released ?? stage("unknown"),
    deployed: stages.deployed ?? stage("unknown"),
  };
}

function syntheticDeploymentsItem(n: number, at: string) {
  return evidenceItem(`synthetic-delivery-${n}`, `synthetic/workspace#${n}`, `Synthetic deployment ${n}`, [], {
    merged: merged(at),
    qualified: stage("proven", at),
    released: stage("proven", at),
    deployed: stage("proven", at),
  });
}

function syntheticDeployments() {
  return [
    // Linked goal evidence: only Harbor has a proven deployment.
    evidenceItem("synthetic-delivery-harbor", "synthetic/workspace#101", "Harbor export release", ["ASMA-4101"], {
      merged: merged("2026-12-27T10:00:00Z"),
      qualified: stage("proven", "2026-12-27T12:00:00Z"),
      released: stage("proven", "2026-12-27T14:00:00Z"),
      deployed: stage("proven", "2026-12-28T12:00:00Z"),
    }),
    // Other linked milestones stop before deployment.
    evidenceItem("synthetic-delivery-search", "synthetic/workspace#102", "Search latency release candidate", ["ASMA-4104"], {
      merged: merged("2026-12-26T10:00:00Z"),
      qualified: stage("proven", "2026-12-26T12:00:00Z"),
      released: stage("proven", "2026-12-26T14:00:00Z"),
    }),
    evidenceItem("synthetic-delivery-invoice", "synthetic/workspace#103", "Invoice sync qualified change", ["ASMA-4103"], {
      merged: merged("2026-12-18T10:00:00Z"),
      qualified: stage("proven", "2026-12-19T10:00:00Z"),
    }),
    evidenceItem("synthetic-delivery-account", "synthetic/workspace#104", "Account routing merge", ["ASMA-4105"], {
      merged: merged("2026-12-22T10:00:00Z"),
    }),
    // Portfolio-wide delivery history, not attributed to the six listed goals.
    syntheticDeploymentsItem(105, "2026-12-24T10:00:00Z"),
    syntheticDeploymentsItem(106, "2026-12-21T15:00:00Z"),
    syntheticDeploymentsItem(107, "2026-12-18T09:00:00Z"),
    syntheticDeploymentsItem(108, "2026-12-14T12:00:00Z"),
    syntheticDeploymentsItem(109, "2026-12-10T16:00:00Z"),
    syntheticDeploymentsItem(110, "2026-12-08T11:00:00Z"),
    syntheticDeploymentsItem(111, "2026-12-05T09:00:00Z"),
    syntheticDeploymentsItem(112, "2026-12-03T14:00:00Z"),
    syntheticDeploymentsItem(113, "2026-12-01T10:00:00Z"),
    // Previous period.
    syntheticDeploymentsItem(114, "2026-11-25T15:00:00Z"),
    syntheticDeploymentsItem(115, "2026-11-20T11:00:00Z"),
    syntheticDeploymentsItem(116, "2026-11-16T14:00:00Z"),
    syntheticDeploymentsItem(117, "2026-11-11T09:00:00Z"),
    syntheticDeploymentsItem(118, "2026-11-06T12:00:00Z"),
    syntheticDeploymentsItem(119, "2026-11-02T10:00:00Z"),
  ];
}

function gitSource(state: PortfolioDeliverySampleState): NonNullable<PortfolioDeliveryEvidence["sources"]>[number] {
  if (state === "partial") {
    return {
      id: "git", status: "partial", confidence: "partial", stale: false, partial: true, asOf: NOW_ISO, checkedAt: NOW_ISO,
      coverage: {
        basis: "history",
        from: "2026-12-11T00:00:00Z",
        to: NOW_ISO,
        complete: false,
        truncated: false,
        gaps: [],
      },
      detail: "Synthetic: delivery history starts after the requested period.",
    };
  }
  if (state === "stale") {
    return {
      id: "git", status: "stale", confidence: "stale", stale: true, partial: false, asOf: "2026-12-25T10:00:00Z", checkedAt: NOW_ISO,
      coverage: { basis: "history", from: "2025-01-01T00:00:00Z", to: "2026-12-25T10:00:00Z", complete: true, truncated: false, gaps: [] },
      detail: "Synthetic: delivery history is older than 48 hours.",
    };
  }
  if (state === "unavailable") {
    return {
      id: "git", status: "absent", confidence: "unknown", stale: false, partial: false, asOf: null, checkedAt: NOW_ISO,
      coverage: { basis: "none", from: null, to: null, complete: false, truncated: false, gaps: [] },
      detail: "Synthetic: no delivery history captured.",
    };
  }
  return {
    id: "git", status: "ready", confidence: "confirmed", stale: false, partial: false, asOf: NOW_ISO, checkedAt: NOW_ISO,
    coverage: {
      basis: "history",
      from: "2025-01-01T00:00:00Z",
      to: NOW_ISO,
      complete: true,
      truncated: false,
      gaps: [],
    },
    detail: null,
  };
}

function usageSource(state: PortfolioDeliverySampleState): NonNullable<PortfolioDeliveryEvidence["sources"]>[number] {
  const readFrom = "2026-10-30T23:00:00Z";
  if (state === "partial") {
    return {
      id: "usage", status: "partial", confidence: "partial", stale: false, partial: true, asOf: NOW_ISO, checkedAt: NOW_ISO,
      coverage: {
        basis: "history",
        from: "2026-12-11T00:00:00Z",
        to: NOW_ISO,
        complete: false,
        truncated: false,
        gaps: [{ from: readFrom, to: "2026-12-11T00:00:00Z", reason: "Usage ledger starts after the requested window." }],
      },
      detail: "Synthetic: usage ledger coverage starts after the requested period.",
    };
  }
  if (state === "stale") {
    return {
      id: "usage", status: "stale", confidence: "stale", stale: true, partial: true, asOf: "2026-12-25T10:00:00Z", checkedAt: NOW_ISO,
      coverage: {
        basis: "history",
        from: "2025-01-01T00:00:00Z",
        to: "2026-12-25T10:00:00Z",
        complete: false,
        truncated: false,
        gaps: [{ from: "2026-12-25T10:00:00Z", to: NOW_ISO, reason: "Usage ledger has not checked the rest of the requested window." }],
      },
      detail: "Synthetic: usage ledger is older than 48 hours.",
    };
  }
  if (state === "unavailable") {
    return {
      id: "usage", status: "absent", confidence: "unknown", stale: false, partial: false, asOf: null, checkedAt: NOW_ISO,
      coverage: { basis: "none", from: null, to: null, complete: false, truncated: false, gaps: [] },
      detail: "Synthetic: no usage ledger is configured.",
    };
  }
  return {
    id: "usage", status: "ready", confidence: "confirmed", stale: false, partial: false, asOf: NOW_ISO, checkedAt: NOW_ISO,
    coverage: { basis: "history", from: "2025-01-01T00:00:00Z", to: NOW_ISO, complete: true, truncated: false, gaps: [] },
    detail: null,
  };
}

export function portfolioDeliverySample(state: PortfolioDeliverySampleState = "complete") {
  const reads: Record<string, SourceRead> = {
    "plan-harbor": planRead("plan-harbor", "Harbor export", "ASMA-4101", "harbor", [
      node("h1", "Export schema", "ASMA-5101"),
      node("h2", "Streaming builder", "ASMA-5102", ["h1"]),
      node("h3", "Verify manifest", "ASMA-5103", ["h2"]),
      node("h4", "Ship release", "ASMA-5104", ["h3"]),
    ]),
    "plan-signal": planRead("plan-signal", "Signal alerts", "ASMA-4102", "signal", [
      node("s1", "Route table", "ASMA-5201"),
      node("s2", "Fallback queue", "ASMA-5202", ["s1"]),
      node("s3", "Alert delivery", "ASMA-5203", ["s2"]),
    ]),
    "plan-invoice": planRead("plan-invoice", "Invoice sync", "ASMA-4103", "quarry", [
      node("i1", "Idempotency key", "ASMA-5301"),
      node("i2", "Retry ledger", "ASMA-5302", ["i1"]),
      node("i3", "Reconciliation pass", "ASMA-5303", ["i2"]),
    ]),
    "plan-search": planRead("plan-search", "Search latency", "ASMA-4104", "lumen", [
      node("l1", "Profile query plan", "ASMA-5401"),
      node("l2", "Cache hot keys", "ASMA-5402", ["l1"]),
      node("l3", "Verify p95", "ASMA-5403", ["l2"]),
    ]),
    "plan-account": planRead("plan-account", "Account routing", "ASMA-4105", "signal", [
      node("a1", "Routing table", "ASMA-5501"),
      node("a2", "Fallback seat", "ASMA-5502", ["a1"]),
    ]),
    "plan-quarry": planRead("plan-quarry", "Quarry ledger", "ASMA-4106", "quarry", [
      node("q1", "Ledger reconciliation", null),
    ], false),
    jira: jiraRead(),
    "delivery-account": deliveryRecordsRead("ASMA-4105", [
      { id: "record-account-pr", title: "Synthetic routing pull request", kind: "pull request", state: "merged", recordedAt: "2026-12-22T10:00:00Z", url: "https://example.invalid/synthetic/evidence/account-pr" },
      { id: "record-account-check", title: "Synthetic publication check", kind: "check", state: "COMPLETED: SUCCESS", recordedAt: "2026-12-22T09:30:00Z", url: "https://example.invalid/synthetic/evidence/account-check" },
      { id: "record-account-release", title: "Synthetic release note", kind: "release", state: "Captured release", recordedAt: "2026-12-22T11:00:00Z", url: "https://example.invalid/synthetic/evidence/account-release" },
    ]),
    "decisions-invoice": decisionsRead("ASMA-4103", [
      { id: "synthetic-decision-invoice-record", title: "Allow retry cap on shared queue?", state: "open", owner: "TPM", url: "https://example.invalid/synthetic/decisions/retry-cap" },
    ]),
    "decisions-signal": decisionsRead("ASMA-4102", [
      { id: "synthetic-decision-signal-record", title: "Route alerts through fallback?", state: "open", owner: "QA lead", url: "https://example.invalid/synthetic/decisions/fallback-route" },
    ]),
    "decisions-search": decisionsRead("ASMA-4104", [
      { id: "synthetic-decision-closed-record", title: "Earlier rollout note", state: "closed", url: "https://example.invalid/synthetic/decisions/earlier-rollout" },
    ]),
  };
  const entries = [
    sessionEntry("synthetic-session-harbor-1", "Harbor export build", "ASMA-4101", "harbor", "running"),
    sessionEntry("synthetic-session-harbor-2", "Harbor export QA", "ASMA-4101", "harbor", "idle"),
    sessionEntry("synthetic-session-signal-1", "Signal alerts route", "ASMA-4102", "signal", "running"),
    sessionEntry("synthetic-session-invoice-1", "Invoice sync ledger", "ASMA-4103", "quarry", "idle"),
    sessionEntry("synthetic-session-search-1", "Search latency profile", "ASMA-4104", "lumen", "idle"),
    sessionEntry("synthetic-session-account-1", "Account routing fallback", "ASMA-4105", "signal", "running"),
  ];
  const readFrom = "2026-10-30T23:00:00Z";
  const readHours = Math.round((PORTFOLIO_DELIVERY_NOW - Date.parse(readFrom)) / 3600_000);
  const decisionSourceStates: NonNullable<PortfolioDeliveryEvidence["sources"]> = [
    { id: "issues", status: "ready", confidence: "confirmed", stale: false, partial: false, asOf: NOW_ISO, checkedAt: NOW_ISO,
      coverage: { basis: "snapshot", from: NOW_ISO, to: NOW_ISO, complete: false, truncated: false, gaps: [] }, detail: null },
    { id: "desk", status: "absent", confidence: "unknown", stale: false, partial: false, asOf: null, checkedAt: NOW_ISO,
      coverage: { basis: "none", from: null, to: null, complete: false, truncated: false, gaps: [] }, detail: "Synthetic: no PR desk state." },
    { id: "keeper", status: "absent", confidence: "unknown", stale: false, partial: false, asOf: null, checkedAt: NOW_ISO,
      coverage: { basis: "none", from: null, to: null, complete: false, truncated: false, gaps: [] }, detail: "Synthetic: no Keeper state." },
  ];
  const evidence: PortfolioDeliveryEvidence = {
    schema: "kontor/live-dashboard@1",
    hostId: "synthetic-preview-host",
    readAt: NOW_ISO,
    window: { from: readFrom, to: NOW_ISO, hours: readHours },
    sources: [gitSource(state), usageSource(state), ...decisionSourceStates],
    delivery: { items: syntheticDeployments(), truncated: false, records: [] },
    decisions: [
      {
        id: liveRecordedDecisionId("decisions-asma-4103", "synthetic-decision-invoice-record"), source: "issues", kind: "recorded",
        title: "Allow retry cap on shared queue?", detail: null,
        state: "open", owner: "TPM", sourceTime: NOW_ISO, sourceRevision: sha("2"), deadlineAt: null,
        confidence: "confirmed", goalId: "ASMA-4103", goalIds: ["ASMA-4103"], chatId: null, chatIds: [], issueKeys: ["ASMA-4103"], prRef: null,
      },
      {
        id: liveRecordedDecisionId("decisions-asma-4102", "synthetic-decision-signal-record"), source: "issues", kind: "recorded",
        title: "Route alerts through fallback?", detail: null,
        state: "open", owner: "QA lead", sourceTime: NOW_ISO, sourceRevision: sha("2"), deadlineAt: null,
        confidence: "confirmed", goalId: "ASMA-4102", goalIds: ["ASMA-4102"], chatId: null, chatIds: [], issueKeys: ["ASMA-4102"], prRef: null,
      },
      {
        id: liveRecordedDecisionId("decisions-asma-4104", "synthetic-decision-closed-record"), source: "issues", kind: "recorded",
        title: "Earlier rollout note", detail: null,
        state: "closed", owner: null, sourceTime: NOW_ISO, sourceRevision: sha("2"), deadlineAt: null,
        confidence: "confirmed", goalId: "ASMA-4104", goalIds: ["ASMA-4104"], chatId: null, chatIds: [], issueKeys: ["ASMA-4104"], prRef: null,
      },
    ],
    effort: {
      available: true,
      timed: true,
      roles: [
        { role: "SWE", activeSeconds: 72_000, tokens: 7_200_000, requests: 320, cost: 74.2, unpricedTokens: 0 },
        { role: "QA", activeSeconds: 36_000, tokens: 3_400_000, requests: 140, cost: 38.9, unpricedTokens: 0 },
        { role: "TPM", activeSeconds: 18_000, tokens: 1_800_000, requests: 80, cost: 15.3, unpricedTokens: 0 },
      ],
      totals: { activeSeconds: 126_000, tokens: 12_400_000, requests: 540, cost: 128.4, unpricedTokens: 0 },
    },
  };
  return {
    entries,
    reads,
    directory: { labelsComplete: true, inventoryComplete: true },
    workstreamLabels: PORTFOLIO_DELIVERY_WORKSTREAM_LABELS,
    evidence,
    now: PORTFOLIO_DELIVERY_NOW,
    timeZone: PORTFOLIO_DELIVERY_ZONE,
  };
}

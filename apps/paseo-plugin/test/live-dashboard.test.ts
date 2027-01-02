import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PaseoAgentListOptions } from "@getpaseo/client";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { WORKSTREAM_CONFLICT, canonicalGraphSchema, epicIdentitySchema, jiraHistorySchema, type ReadSourceSummary, type SourceRead, type WorkstreamRegistry } from "../shared/read-sources";
import { tokenomicsLiveSchema, type TokenomicsLive } from "../shared/tokenomics";
import { usageLedgerSchema, type UsageLedger } from "../shared/usage-ledger";
import {
  LIVE_DASHBOARD_MAX_EVENTS,
  boundLiveDashboardEvents,
  dedupeLiveDashboardEvents,
  liveDashboardEventId,
  liveDashboardEventInWindow,
  liveDashboardQuerySchema,
  liveDashboardReadSchema,
  liveDashboardSourceState,
  liveDashboardWindow,
  recordedDecisionId,
  type LiveDashboardEvent,
} from "../shared/live-dashboard";
import {
  contributeLiveDashboard,
  readLiveDashboardChats,
  readLiveDashboardData,
  type LiveChatReading,
  type LiveDashboardDeps,
} from "../server/live-dashboard";

const NOW = Date.parse("2026-12-29T12:00:00Z");
const TO = "2026-12-29T12:00:00Z";
const WINDOW = { from: "2026-12-28T12:00:00Z", to: TO, hours: 24 };
const project = { key: "ASMA", organization: "Carasent-ASMA", site: "https://carasent.atlassian.net" };
const sha = (char: string) => char.repeat(64);
const hour = (iso: string) => Math.floor(Date.parse(iso) / 3600_000);

const basePr = (patch: Partial<NonNullable<TokenomicsLive["delivery"]>["prs"][number]> = {}) => ({
  ref: "app#7", a: "person-a", t: "Live dashboard", st: "merged", dr: false, c: "2026-12-28", m: "2026-12-29",
  hc: "2026-12-28T14:00:00Z", hm: "2026-12-29T09:00:00Z", base: "master", cm: 2, keys: ["ASMA-101"], main: true,
  la: 10, ld: 1, ta: 5, td: 1, da: 2, dd: 0, rw: 1, ...patch,
});

function liveFixture(): TokenomicsLive {
  return tokenomicsLiveSchema.parse({
    review: {
      schema: "consumption/review@1", org: "Carasent-ASMA", since: "2026-12-01", asOf: "2026-12-29T10:00:00Z",
      prs: {
        "app#7": { repo: "Carasent-ASMA/app", n: 7, key: "ASMA-101", title: "Live dashboard", author: "person-a", status: "merged", created: "2026-12-28", draft: false },
      },
      findings: [
        { pr: "app#7", r: "1", d: "2026-12-28", dl: "2026-12-29", seats: ["REV A"], lab: "blocking", file: "src/a.ts", line: "1", out: "fixed" },
        { pr: "app#7", r: "1", d: "2026-12-28", dl: "2026-12-28", seats: ["REV A"], lab: "suggestion", file: "src/b.ts", line: "2", out: "open" },
        { pr: "app#7", r: "1", d: "2026-12-28", dl: "2026-12-28", seats: ["REV A"], lab: "suggestion", file: "src/c.ts", line: "3", out: "noanswer" },
        { pr: "app#7", r: "2", d: "2026-12-28", dl: "2026-12-28", seats: ["REV B"], lab: "suggestion", file: "src/d.ts", line: "4", out: "rejected" },
      ],
      fixes: [{ pr: "app#7", r: 1, st: "merged", d: "2026-12-29", n: 1, fx: 1, fixPr: 2 }],
    },
    delivery: {
      schema: "consumption/delivery@1", org: "Carasent-ASMA", since: "2026-12-27T00:00:00Z", asOf: "2026-12-29T11:00:00Z",
      churnDays: 21, viewer: "secret-viewer", repos: ["app"], people: { "person-a": "Secret Person" }, bots: ["demo-bot"],
      prs: [
        basePr(),
        basePr({ ref: "app#8", hc: "2026-12-28T15:00:00Z", hm: "not-a-time" }),
        basePr({ ref: "app#9", st: "open", hc: "2026-12-29T08:00:00Z", hm: null, m: null }),
        basePr({ ref: "app#10", a: "demo-bot", hc: "2026-12-29T07:00:00Z", hm: "2026-12-29T08:30:00Z" }),
      ],
      direct: [{ repo: "app", c: "abc123", a: "person-a", d: "2026-12-29", s: "secret commit", keys: ["ASMA-101"], la: 0, ld: 0, ta: 0, td: 0, da: 0, dd: 0, rw: 0 }],
      churn: [], issues: {}, bugs: [], jira: true, errors: [],
    },
    dev: null,
  });
}

function usageFixture(): UsageLedger {
  return usageLedgerSchema.parse({
    schema: "tokenomics/usage@1", generated: "2026-12-29T11:30:00Z", newest: "2026-12-29T11:00:00Z", since: "2026-12-20T00:00:00Z",
    gaps: [["2026-12-28T20:00:00Z", "2026-12-28T22:00:00Z"]], jiraBase: "https://example.test/browse/",
    workstreams: [["kontor", "Kontor", "epics"]], issues: { "ASMA-101": ["Live reader", "In Progress"] },
    roles: [["SWE", "builder"], ["QA", "qa"]], models: [["m1", "OpenAI"]],
    sessions: [
      ["u-s1", "Secret session title", "Workspace", "Codex", "work", "kontor", "ASMA-100", "ASMA-101", "SWE"],
      ["u-s2", "Other secret title", "Workspace", "Claude", "work", "kontor", "ASMA-100", null, "QA"],
    ],
    facts: [
      [hour("2026-12-29T09:00:00Z"), 0, 0, 100, 200, 10, 20, 2, 1.5, 0],
      [hour("2026-12-29T09:00:00Z"), 1, 0, 10, 20, 0, 0, 1, 0.5, 5],
      [hour("2026-12-29T10:00:00Z"), 0, 0, 100, 0, 0, 0, 1, 0.2, 0],
      [hour("2026-12-27T10:00:00Z"), 0, 0, 999, 0, 0, 0, 1, 9, 0],
    ],
    active: [600, 300, 60, 100],
  });
}

function identitySource(): { source: ReadSourceSummary; read: SourceRead } {
  const source: ReadSourceSummary = { id: "identity", title: "Jira identity", kind: "jira", path: "/configured/identity.json", epic: null, workstream: null, projectId: null, revisionKind: "working copy" };
  const epicIdentity = epicIdentitySchema.parse({
    schema: "kontor/epic-identity@1", order: 1, as_of: "2026-12-29T11:00:00Z",
    source: { kind: "jira-rest", realm: "tracker.example" },
    scope: { jql: "project = ASMA", project: "ASMA", declared: ["ASMA-100", "ASMA-101", "ASMA-102"] },
    provenance: { collector: "test", adapter: "test", label_keys: ["epic", "task"], sessions: { read: 0, unreadable: 0 } },
    coverage: { scope_issues: 3, declared: 3, found: 3, missing: [], out_of_scope: [], unresolved: [] },
    conflicts: [],
    issues: [
      { id: "1", key: "ASMA-100", type: "Epic", level: 1, parent: null, labels: ["ws:kontor"], status: "In Progress", cat: "indeterminate", updated: "2026-12-29T09:00:00Z", summary: "Unify dashboard", observed_at: "2026-12-29T11:00:00Z", via: "scope" },
      { id: "2", key: "ASMA-101", type: "Task", level: 2, parent: "ASMA-100", labels: ["ws:kontor"], status: "In Progress", cat: "indeterminate", updated: "2026-12-29T10:00:00Z", summary: "Live reader", observed_at: "2026-12-29T11:00:00Z", via: "declared" },
      { id: "3", key: "ASMA-102", type: "Task", level: 2, parent: "ASMA-100", labels: ["ws:kontor"], status: "Done", cat: "done", updated: "2026-12-27", summary: "Date only issue", observed_at: "2026-12-29T11:00:00Z", via: "declared" },
    ],
  });
  return {
    source,
    read: { source, status: "ready", revision: sha("a"), readAt: "2026-12-29T11:59:00Z", modifiedAt: null, content: null, graph: null, records: null, diagnostics: [], epicIdentity },
  };
}

function planSource(): { source: ReadSourceSummary; read: SourceRead } {
  const source: ReadSourceSummary = { id: "plan-dash", title: "Live dashboard plan", kind: "plan", path: "/configured/dashboard-plan.md", workstream: "kontor", epic: "ASMA-100", projectId: null, revisionKind: "working copy" };
  const graph = canonicalGraphSchema.parse({
    schema_version: 1, source: source.path, source_sha256: sha("b"), graph_sha256: "g".repeat(64),
    epic: { jira: "ASMA-100", kontor_id: null },
    nodes: [{ id: "TASK-001", title: "Unify live dashboard", phase: "Phase 1", jira: "ASMA-101", kontor_id: null, depends_on: [], wave: 0 }],
    edges: [], waves: [{ wave: 0, tasks: ["TASK-001"] }], external_fences: [],
  });
  return {
    source,
    read: { source, status: "ready", revision: sha("b"), readAt: "2026-12-29T11:59:00Z", modifiedAt: "2026-12-29T08:00:00Z", content: "# Plan", graph, records: null, diagnostics: [], planMetadata: { workstream: "kontor", epic: "ASMA-100", diagnostics: [] } },
  };
}

function decisionsSource(): { source: ReadSourceSummary; read: SourceRead } {
  const source: ReadSourceSummary = { id: "decisions-dash", title: "Decisions", kind: "decisions", path: "/configured/decisions.json", workstream: "kontor", epic: "ASMA-100", projectId: null, revisionKind: "working copy" };
  return {
    source,
    read: { source, status: "ready", revision: sha("c"), readAt: "2026-12-29T11:59:00Z", modifiedAt: "2026-12-29T07:00:00Z", content: null, graph: null, records: { teams: [], delivery: [], decisions: [
      { id: "D-1", title: "Proceed with dashboard", state: "open", owner: "Platform Owner", detail: "Keep read-only" },
      { id: "D-2", title: "Closed choice", state: "closed" },
    ] }, diagnostics: [] },
  };
}

function deliverySource(): { source: ReadSourceSummary; read: SourceRead } {
  const source: ReadSourceSummary = { id: "delivery-dash", title: "Delivery records", kind: "delivery", path: "/configured/delivery.json", workstream: "kontor", epic: "ASMA-100", projectId: null, revisionKind: "working copy" };
  return {
    source,
    read: { source, status: "ready", revision: sha("d"), readAt: "2026-12-29T11:59:00Z", modifiedAt: "2026-12-29T06:30:00Z", content: null, graph: null, records: { teams: [], decisions: [], delivery: [
      { id: "rel-1", title: "Release 1.2", kind: "release", state: "released", recordedAt: "2026-12-29T06:00:00Z" },
      { id: "rel-2", title: "Missing time", kind: "release", state: "released" },
    ] }, diagnostics: [] },
  };
}

const rawChat = {
  id: "c-1", title: "Live reader seat", role: "SWE", status: "running", desk: "kontor", projectKey: null,
  issueKeys: ["ASMA-101", "ASMA-100"], epicKeys: ["ASMA-100"], prRefs: ["Carasent-ASMA/app#7"],
  archivedAt: null, parentChatId: null, createdAt: "2026-12-29T08:30:00Z", updatedAt: "2026-12-29T09:20:00Z", lastUserMessageAt: "2026-12-29T09:15:00Z",
};
const chatReading = (chats: LiveChatReading["chats"] = [rawChat]): LiveChatReading => ({ status: "ready", chats, truncated: false, detail: null });

type Seeded = { root: string; configDir: string; keeperDir: string; tokenomicsRoot: string; dataHome: string };

async function seed(): Promise<Seeded> {
  const root = await mkdtemp(join(tmpdir(), "kontor-live-dashboard-"));
  const configDir = join(root, "config");
  const keeperDir = join(root, "keeper");
  const tokenomicsRoot = join(root, "tokenomics");
  const dataHome = join(root, "data");
  await mkdir(join(configDir, "orchestration"), { recursive: true });
  await mkdir(keeperDir, { recursive: true });
  await mkdir(join(tokenomicsRoot, "_stats"), { recursive: true });
  await mkdir(join(dataHome, "kontor", "review-desk"), { recursive: true });
  await writeFile(join(configDir, "orchestration", "orchestration.yml"), [
    "project:",
    "  key: ASMA",
    "  tracker:",
    "    project_key: ASMA",
    "    site: https://carasent.atlassian.net",
    "    kind: jira",
    "  forge:",
    "    organization: Carasent-ASMA",
    "    kind: github",
    "",
  ].join("\n"));
  await writeFile(join(configDir, "orchestration", "pr-keeper.yml"), `server: host-a\npaseo: /usr/local/bin/paseo\ngh: /usr/local/bin/gh\nfolder: ${keeperDir}\nrepositories:\n  - Carasent-ASMA/app\nticket: ASMA\nsend: true\n`);
  await writeFile(join(keeperDir, "keeper.json"), JSON.stringify({
    lost: false, started_at: "2026-12-20T00:00:00Z", prs: {
      "Carasent-ASMA/app#7": {
        chat: "c-1", admitted: true, active: [{ id: "k1", thread: null, handed_at: "2026-12-29T09:10:00Z" }], undelivered: [],
        desk_handed: 2, decisions: {}, owner_ask: { reason: "missing_answers", at: "2026-12-29T09:20:00Z", sentence: "SECRET KEEPER SENTENCE", follow_active: true, covered: ["k1"], message: "msg-1" },
        pending: { id: "msg-2", chat: "c-1", text: "SECRET PENDING TEXT", comments: [], kind: "handover", track: [], threads: {}, at: "2026-12-29T09:25:00Z", attempted: true, unknown_since: null, unknown_asked: false, attempt_refused: false },
        trouble: null, refusals: 0, start_failures: 0, started: true, start_unconfirmed: false,
        creation: { identity: "create-1", confirmed: "c-1", unresolved: false, unresolved_since: null },
        lookup_unknown_since: null, needs_baseline: false, retired: ["old-chat"], selected: { chat: "c-1", role: "LSA" },
      },
      "Carasent-ASMA/app#8": {
        chat: null, admitted: false, active: [], undelivered: ["u1"], desk_handed: 0, decisions: {},
        pending: { id: "msg-3", chat: "c-2", text: "SECRET PENDING 2", comments: [], kind: "owner", track: [], threads: {}, at: null, attempted: false, unknown_since: "2026-12-29T09:40:00Z", unknown_asked: false, attempt_refused: true },
        trouble: "SECRET TROUBLE", refusals: 1, start_failures: 1, started: false, start_unconfirmed: true,
        creation: null, lookup_unknown_since: null, needs_baseline: false, retired: [], selected: null,
      },
    },
  }));
  await writeFile(join(tokenomicsRoot, "_stats", "live.js"), `window.ASMA_LIVE = ${JSON.stringify(liveFixture())};`);
  await writeFile(join(tokenomicsRoot, "_stats", "usage.json"), JSON.stringify(usageFixture()));
  const head = "a".repeat(40), other = "b".repeat(40);
  await writeFile(join(dataHome, "kontor", "review-desk", "state.json"), JSON.stringify({
    schema_version: 1, updated_at: "2026-12-29T11:55:00Z", seen: {}, queue: [], failed: {}, fixes: {}, attention: {},
    active: {
      "app#7": {
        repo: "Carasent-ASMA/app", key: "ASMA-101", head_sha: head, github_head: head, base_sha: other, draft: false, stage: "fixing",
        last_event_at: "2026-12-29T09:30:00Z", awaits_takeover: { head },
        review_budget: { exhausted: { head, at: "2026-12-29T09:00:00Z", spent: 4, allowed: 5 }, rounds: [{ head, requested_at: "2026-12-29T07:50:00Z", started_at: "2026-12-29T08:00:00Z", completed_at: "2026-12-29T08:30:00Z" }] },
        correction_attempts: 2,
      },
      "app#8": { repo: "Carasent-ASMA/app", key: "ASMA-101", head_sha: head, github_head: other, base_sha: other, draft: false, stage: "reviewing", last_event_at: "2026-12-29T09:45:00Z" },
    },
    events: [{ at: "2026-12-29T09:05:00Z", pr: "app#7", kind: "refresh", text: "secret desk text" }],
  }));
  vi.stubEnv("KONTOR_CONFIG_DIR", configDir);
  vi.stubEnv("KONTOR_PLUGIN_TOKENOMICS_ROOT", tokenomicsRoot);
  vi.stubEnv("XDG_DATA_HOME", dataHome);
  vi.stubEnv("PR_DESK_DIR", "");
  return { root, configDir, keeperDir, tokenomicsRoot, dataHome };
}

function deps(seeded: Seeded, overrides: Partial<LiveDashboardDeps> = {}): LiveDashboardDeps {
  const sources = [identitySource(), planSource(), decisionsSource(), deliverySource()];
  const byId = new Map(sources.map(({ source, read }) => [source.id, read]));
  return {
    now: () => NOW,
    sourceCatalog: () => ({ sources: sources.map(({ source }) => source), diagnostics: [] }),
    readConfiguredSource: async (source) => byId.get(source.id) ?? { ...sources[0]!.read, source, status: "unavailable", diagnostics: ["missing"] },
    readWorkstreamRegistry: async () => ({ path: join(seeded.configDir, "orchestration", "workstreams.yml"), revision: null, workstreams: {}, desks: {}, diagnostics: [] } satisfies WorkstreamRegistry),
    readChats: async () => chatReading(),
    ...overrides,
  };
}

const cleanups: string[] = [];
const seededRoot = { current: "" as string };
beforeEach(async () => {
  const seeded = await seed();
  cleanups.push(seeded.root);
  seededRoot.current = seeded.root;
});
afterEach(async () => {
  vi.unstubAllEnvs();
  await Promise.all(cleanups.splice(0).map((path) => rm(path, { recursive: true, force: true })));
});

describe("live dashboard projection primitives", () => {
  it("computes bounded [from, to) windows, rejects future end points and counts a shared edge once", () => {
    const query = liveDashboardQuerySchema.parse({ hostId: "host-a" });
    expect(query.hours).toBe(24);
    expect(liveDashboardWindow(query, NOW)).toEqual(WINDOW);
    expect(liveDashboardWindow({ hours: 1, to: TO }, NOW)).toEqual({ from: "2026-12-29T11:00:00Z", to: TO, hours: 1 });
    expect(() => liveDashboardWindow({ hours: 1, to: "2026-12-29T12:05:01Z" }, NOW)).toThrow(/future/);
    expect(() => liveDashboardQuerySchema.parse({ hostId: "host-a", hours: 8761 })).toThrow();

    const shared = TO;
    const earlier = liveDashboardWindow({ hours: 1, to: shared }, NOW);
    const later = liveDashboardWindow({ hours: 1, to: "2026-12-29T13:00:00Z" }, Date.parse("2026-12-29T13:00:00Z"));
    expect(earlier.to).toBe(later.from);
    const edge = (id: string, at: string): LiveDashboardEvent => ({
      id, kind: "work", type: "issue.updated", at, source: "issues", revision: null,
      subject: { kind: "issue", id: "ASMA-101" }, goalId: null, goalIds: [], chatId: null, chatIds: [],
      scope: { projectKey: "ASMA", workstream: null, epic: null }, title: "Edge", detail: null, confidence: "confirmed",
    });
    const atEdge = edge("evt_edge", shared);
    expect(boundLiveDashboardEvents([atEdge], earlier).events).toEqual([]);
    expect(boundLiveDashboardEvents([atEdge], later).events.map((item) => item.id)).toEqual(["evt_edge"]);
    const countedOnce = [earlier, later].flatMap((window) => boundLiveDashboardEvents([atEdge], window).events);
    expect(countedOnce.filter((item) => item.id === "evt_edge")).toHaveLength(1);
    expect(liveDashboardEventInWindow(atEdge, { from: earlier.from, to: earlier.to })).toBe(false);
    expect(liveDashboardEventInWindow(atEdge, { from: later.from, to: later.to })).toBe(true);
  });

  it("derives source confidence from source state and never guesses it", () => {
    expect(liveDashboardSourceState({ id: "issues", status: "ready", stale: false, partial: false, asOf: null, checkedAt: TO, coverage: { basis: "none", from: null, to: null, complete: false, truncated: false, gaps: [] }, detail: null }).confidence).toBe("confirmed");
    expect(liveDashboardSourceState({ id: "issues", status: "partial", stale: false, partial: true, asOf: null, checkedAt: TO, coverage: { basis: "none", from: null, to: null, complete: false, truncated: false, gaps: [] }, detail: null }).confidence).toBe("partial");
    expect(liveDashboardSourceState({ id: "issues", status: "stale", stale: true, partial: false, asOf: null, checkedAt: TO, coverage: { basis: "none", from: null, to: null, complete: false, truncated: false, gaps: [] }, detail: null }).confidence).toBe("stale");
    for (const status of ["absent", "unavailable", "invalid"] as const) {
      expect(liveDashboardSourceState({ id: "issues", status, stale: false, partial: false, asOf: null, checkedAt: TO, coverage: { basis: "none", from: null, to: null, complete: false, truncated: false, gaps: [] }, detail: null }).confidence).toBe("unknown");
    }
  });

  it("builds stable bounded event ids, keeps revisions distinct and deduplicates repeated events", () => {
    const base = { source: "review" as const, kind: "review" as const, type: "review.observed", subject: { kind: "pr" as const, id: "app#7" }, at: "2026-12-29T10:00:00Z" };
    expect(liveDashboardEventId(base)).toBe(liveDashboardEventId(base));
    expect(liveDashboardEventId({ ...base, revision: "head-a" })).not.toBe(liveDashboardEventId({ ...base, revision: "head-b" }));
    expect(liveDashboardEventId(base).length).toBeLessThanOrEqual(240);
    const event = (id: string, at: string, title = "Title"): LiveDashboardEvent => ({
      id, kind: "work", type: "issue.updated", at, source: "issues", revision: null, subject: { kind: "issue", id: "ASMA-101" },
      goalId: null, goalIds: [], chatId: null, chatIds: [], scope: { projectKey: "ASMA", workstream: null, epic: null },
      title, detail: null, confidence: "confirmed",
    });
    const a = event("evt_a", "2026-12-29T10:00:00Z"), b = event("evt_b", "2026-12-28T12:00:00Z");
    const deduped = dedupeLiveDashboardEvents([b, a, a]);
    expect(deduped.conflicts).toEqual([]);
    expect(deduped.events.map((item) => item.id)).toEqual(["evt_a", "evt_b"]);
    expect(dedupeLiveDashboardEvents([a, event("evt_a", "2026-12-29T10:00:00Z", "Other")]).conflicts).toEqual(["evt_a"]);
    expect(boundLiveDashboardEvents([a, b, event("evt_c", "2026-12-30T00:00:00Z")], WINDOW).events.map((item) => item.id)).toEqual(["evt_a", "evt_b"]);
    expect(boundLiveDashboardEvents([a, b], WINDOW, 1)).toMatchObject({ truncated: true, events: [{ id: "evt_a" }] });
    expect(boundLiveDashboardEvents(Array.from({ length: LIVE_DASHBOARD_MAX_EVENTS + 1 }, (_, i) => event(`evt_${i}`, "2026-12-29T10:00:00Z")), WINDOW).truncated).toBe(true);
  });
});

describe("live dashboard read model", () => {
  it("joins goals, multi-goal chats, decisions, events, desk and Keeper with stable ids and no merged release claim", async () => {
    const seeded = { root: seededRoot.current, configDir: join(seededRoot.current, "config"), keeperDir: join(seededRoot.current, "keeper"), tokenomicsRoot: join(seededRoot.current, "tokenomics"), dataHome: join(seededRoot.current, "data") };
    const first = await readLiveDashboardData({ hostId: "host-a", hours: 24, to: TO }, deps(seeded));
    expect(liveDashboardReadSchema.parse(first)).toEqual(first);
    expect(first.schema).toBe("kontor/live-dashboard@1");
    expect(first.window).toEqual(WINDOW);
    expect(first.scope.project).toEqual(project);

    const source = (id: string) => first.sources.find((item) => item.id === id)!;
    expect(first.sources.map((item) => item.id)).toEqual(["issues", "chats", "usage", "git", "review", "desk", "keeper"]);
    expect(source("issues").status).toBe("partial"); // ASMA-102 carries a date-only update, which is not an instant.
    expect(source("issues").confidence).toBe("partial");
    expect(source("chats")).toMatchObject({ status: "ready", confidence: "confirmed" });
    expect(source("usage")).toMatchObject({ status: "partial", partial: true, confidence: "partial" });
    expect(source("git")).toMatchObject({ status: "partial", partial: true, confidence: "partial" });
    expect(source("review")).toMatchObject({ status: "ready", confidence: "confirmed" });
    expect(source("desk")).toMatchObject({ status: "ready", confidence: "confirmed", stale: false });
    expect(source("keeper")).toMatchObject({ status: "ready", confidence: "confirmed" });
    expect(source("issues").coverage).toMatchObject({ basis: "snapshot", from: "2026-12-29T07:00:00Z", to: "2026-12-29T11:00:00Z", complete: false, truncated: false });
    expect(source("usage").coverage).toMatchObject({ basis: "history", from: "2026-12-20T00:00:00Z", to: "2026-12-29T11:30:00Z", complete: false, truncated: false });
    expect(source("usage").coverage.gaps).toEqual(expect.arrayContaining([
      expect.objectContaining({ from: "2026-12-28T20:00:00Z", to: "2026-12-28T22:00:00Z" }),
      expect.objectContaining({ from: "2026-12-29T11:30:00Z", to: "2026-12-29T12:00:00Z" }),
    ]));
    expect(source("git").coverage).toMatchObject({ basis: "history", from: "2026-12-27T00:00:00Z", to: "2026-12-29T11:00:00Z", complete: false });
    expect(source("review").coverage).toMatchObject({ basis: "snapshot", from: "2026-12-29T10:00:00Z", to: "2026-12-29T10:00:00Z" });
    expect(source("desk").coverage).toMatchObject({ basis: "snapshot", from: "2026-12-29T11:55:00Z", to: "2026-12-29T11:55:00Z" });
    expect(source("keeper").coverage).toMatchObject({ basis: "snapshot", from: "2026-12-29T09:40:00Z", to: "2026-12-29T09:40:00Z" });

    const goals = new Map(first.goals.map((goal) => [goal.id, goal]));
    const issueEpic = goals.get("issue:ASMA-100");
    const issueTask = goals.get("issue:ASMA-101");
    const planRoot = goals.get("plan:plan-dash");
    const planTask = goals.get("plan:plan-dash:TASK-001");
    expect(issueEpic).toMatchObject({ kind: "issue", key: "ASMA-100", scope: { projectKey: "ASMA", workstream: "kontor", epic: "ASMA-100" }, sourceTime: "2026-12-29T09:00:00Z", revision: sha("a") });
    expect(issueTask).toMatchObject({ parentGoalId: "issue:ASMA-100", state: "indeterminate" });
    expect(planRoot).toMatchObject({ kind: "plan", key: "ASMA-100", sourceTime: "2026-12-29T08:00:00Z", revision: sha("b"), scope: { workstream: "kontor", epic: "ASMA-100" } });
    expect(planTask).toMatchObject({ key: "ASMA-101", parentGoalId: "plan:plan-dash", state: "unknown" });
    expect(goals.has("issue:ASMA-102")).toBe(true);
    expect(issueTask!.chatIds).toContain("c-1");
    expect(issueEpic!.chatIds).toContain("c-1");
    expect(issueTask!.prRefs).toContain("app#7");

    const chat = first.chats.find((item) => item.id === "c-1")!;
    expect(chat).toMatchObject({ role: "SWE", desk: "kontor", scope: { projectKey: "ASMA", epic: "ASMA-100", workstream: "kontor" }, issueKeys: ["ASMA-100", "ASMA-101"], prRefs: ["Carasent-ASMA/app#7"] });
    expect(new Set(chat.goalIds)).toEqual(new Set(["issue:ASMA-100", "issue:ASMA-101", "plan:plan-dash", "plan:plan-dash:TASK-001"]));
    expect(chat.createdAt).toBe("2026-12-29T08:30:00Z");

    // Review and delivery counts are independent of the chat joins.
    const deliveryItem = first.delivery.items.find((item) => item.ref === "app#7")!;
    expect(deliveryItem).toMatchObject({
      state: "merged", openedAt: "2026-12-28T14:00:00Z", merged: { state: "merged", at: "2026-12-29T09:00:00Z" },
      qualified: { state: "unknown", at: null }, released: { state: "unknown", at: null }, deployed: { state: "unknown", at: null },
      issueKeys: ["ASMA-101"], scope: { projectKey: "ASMA", epic: "ASMA-100" },
    });
    expect(deliveryItem.goalIds).toEqual(expect.arrayContaining(["issue:ASMA-101", "plan:plan-dash:TASK-001"]));
    expect(deliveryItem.chatIds).toContain("c-1");
    expect(first.delivery.items.map((item) => item.ref)).not.toContain("app#10"); // bot PR excluded
    const missingMerge = first.delivery.items.find((item) => item.ref === "app#8")!;
    expect(missingMerge.merged).toEqual({ state: "unknown", at: null });
    expect(first.delivery.items.find((item) => item.ref === "app#9")!.merged).toEqual({ state: "not_merged", at: null });
    expect(first.delivery.records.map((record) => record.id)).toEqual(["rel-1", "rel-2"]);
    expect(first.delivery.records.find((record) => record.id === "rel-1")?.recordedAt).toBe("2026-12-29T06:00:00Z");
    expect(first.delivery.records.find((record) => record.id === "rel-2")?.recordedAt).toBeNull();

    const review = first.review.items.find((item) => item.ref === "app#7")!;
    expect(review).toMatchObject({ status: "merged", draft: false, findings: { total: 4, open: 1, fixed: 1, rejected: 1, merged: 0, noAnswer: 1 }, fixes: 1 });
    expect(review.goalIds).toEqual(expect.arrayContaining(["issue:ASMA-101", "plan:plan-dash:TASK-001"]));
    expect(review.chatIds).toContain("c-1");

    const desk = first.desk;
    expect(desk).toMatchObject({ available: true, stale: false, alertsAvailable: true, asOf: "2026-12-29T11:55:00Z" });
    expect(desk.rows.find((row) => row.ref === "app#7")).toMatchObject({
      key: "ASMA-101", changed: false, takeover: true, reviewExhausted: true, correctionExhausted: false, head: "aaaaaaaa", github: "aaaaaaaa",
      scope: { projectKey: "ASMA", epic: "ASMA-100" }, limit: { spent: 4, allowed: 5, at: "2026-12-29T09:00:00Z" },
    });
    expect(desk.rows.find((row) => row.ref === "app#8")).toMatchObject({ changed: true, head: "aaaaaaaa", github: "bbbbbbbb" });

    const keeper = first.keeper;
    expect(keeper).toMatchObject({ available: true, lost: false, startedAt: "2026-12-20T00:00:00Z", stateTime: "2026-12-29T09:40:00Z", truncated: false });
    expect(keeper.prs.find((pr) => pr.ref === "Carasent-ASMA/app#7")).toMatchObject({
      chatId: "c-1", admitted: true, active: 1, handedAt: "2026-12-29T09:10:00Z", undelivered: 0, deskHanded: 2,
      trouble: false, started: true, startUnconfirmed: false,
      ownerAsk: { reason: "missing_answers", at: "2026-12-29T09:20:00Z", covered: 1, followActive: true, messageId: "msg-1" },
      pending: { id: "msg-2", chatId: "c-1", kind: "handover", at: "2026-12-29T09:25:00Z", unknownSince: null, attempted: true, refused: false },
      creation: { confirmedChatId: "c-1", unresolved: false, unresolvedSince: null },
      selected: { chatId: "c-1", role: "LSA" }, retiredChatIds: ["old-chat"],
    });
    expect(keeper.prs.find((pr) => pr.ref === "Carasent-ASMA/app#8")).toMatchObject({
      chatId: null, admitted: false, undelivered: 1, startUnconfirmed: true, trouble: true,
      pending: { id: "msg-3", chatId: "c-2", kind: "owner", at: null, unknownSince: "2026-12-29T09:40:00Z", attempted: false, refused: true },
    });

    const decisions = first.decisions;
    const recorded = decisions.find((item) => item.kind === "recorded" && item.state === "open")!;
    expect(recorded).toMatchObject({ source: "issues", title: "Proceed with dashboard", owner: "Platform Owner", confidence: "confirmed", sourceTime: "2026-12-29T07:00:00Z", sourceRevision: sha("c") });
    expect(recorded.id).toBe(recordedDecisionId("decisions-dash", "D-1"));
    expect(recorded.goalIds).toEqual(expect.arrayContaining(["issue:ASMA-100", "plan:plan-dash"]));
    expect(recorded.chatIds).toContain("c-1");
    expect(decisions.some((item) => item.kind === "recorded" && item.title === "Closed choice" && item.state === "closed")).toBe(true);

    const takeover = decisions.find((item) => item.kind === "desk_takeover")!;
    expect(takeover).toMatchObject({ source: "desk", state: "open", confidence: "confirmed", prRef: "app#7", goalId: expect.any(String), chatId: "c-1" });
    expect(takeover.goalIds).toEqual(expect.arrayContaining(["issue:ASMA-101", "plan:plan-dash:TASK-001"]));
    expect(takeover.chatIds).toContain("c-1");
    const reviewExhausted = decisions.find((item) => item.kind === "desk_review_exhausted")!;
    expect(reviewExhausted).toMatchObject({ sourceTime: "2026-12-29T09:00:00Z", sourceRevision: "aaaaaaaa", prRef: "app#7" });
    expect(decisions.some((item) => item.kind === "desk_correction_exhausted")).toBe(false);

    const ownerAsk = decisions.find((item) => item.kind === "keeper_owner_ask")!;
    expect(ownerAsk).toMatchObject({ source: "keeper", state: "open", confidence: "confirmed", prRef: "Carasent-ASMA/app#7", chatId: "c-1", sourceTime: "2026-12-29T09:20:00Z" });
    expect(ownerAsk.goalIds).toEqual(expect.arrayContaining(["issue:ASMA-101", "issue:ASMA-100", "plan:plan-dash:TASK-001"]));
    expect(ownerAsk.chatIds).toEqual(expect.arrayContaining(["c-1"]));
    // No duplicate decisions when the same source data is read again.
    expect(new Set(decisions.map((item) => item.id)).size).toBe(decisions.length);
    expect(decisions.filter((item) => item.kind === "desk_takeover")).toHaveLength(1);

    // Role effort is calculated from the ledger rows inside the window, with active time absent only when untimed.
    expect(first.effort.available).toBe(true);
    expect(first.effort.timed).toBe(true);
    expect(first.effort.totals).toEqual({ activeSeconds: 960, tokens: 460, requests: 4, cost: 2.2, unpricedTokens: 5 });
    expect(first.effort.roles.map((role) => [role.role, role.activeSeconds, role.tokens, role.requests, role.cost, role.unpricedTokens])).toEqual([
      ["Implementation", 660, 430, 3, 1.7, 0],
      ["QA", 300, 30, 1, 0.5, 5],
    ]);

    const event = (sourceName: string, type: string, subjectId?: string) => first.events.find((item) => item.source === sourceName && item.type === type && (!subjectId || item.subject.id === subjectId));
    expect(event("issues", "issue.updated", "ASMA-101")).toMatchObject({ at: "2026-12-29T10:00:00Z", kind: "work", revision: sha("a"), confidence: "partial", goalIds: expect.arrayContaining(["issue:ASMA-101", "plan:plan-dash:TASK-001"]) });
    expect(event("issues", "issue.updated", "ASMA-102")).toBeUndefined();
    expect(event("issues", "plan.revised", "plan:plan-dash")).toMatchObject({ at: "2026-12-29T08:00:00Z", revision: sha("b"), confidence: "partial" });
    expect(event("git", "delivery.recorded", "delivery-dash:rel-1")).toMatchObject({ at: "2026-12-29T06:00:00Z", confidence: "partial" });
    expect(event("git", "delivery.recorded", "delivery-dash:rel-2")).toBeUndefined();
    expect(event("chats", "chat.created", "c-1")).toMatchObject({ at: "2026-12-29T08:30:00Z", chatId: "c-1", chatIds: ["c-1"], confidence: "confirmed" });
    expect(event("chats", "chat.message", "c-1")).toMatchObject({ at: "2026-12-29T09:15:00Z", confidence: "confirmed" });
    expect(event("chats", "chat.updated", "c-1")).toMatchObject({ at: "2026-12-29T09:20:00Z" });
    const roleAt = (role: string, at: string) => first.events.find((item) => item.source === "usage" && item.type === "role.active" && item.subject.id === role && item.at === at);
    expect(roleAt("SWE", "2026-12-29T09:00:00Z")).toMatchObject({ kind: "role", confidence: "partial", detail: expect.stringContaining("600s") });
    expect(roleAt("QA", "2026-12-29T09:00:00Z")).toMatchObject({ detail: expect.stringContaining("300s") });
    expect(first.events.filter((item) => item.source === "usage" && item.kind === "role" && item.subject.id === "SWE" && item.at === "2026-12-29T09:00:00Z")).toHaveLength(1);
    expect(event("git", "pr.opened", "app#7")).toMatchObject({ at: "2026-12-28T14:00:00Z", confidence: "partial", goalIds: expect.arrayContaining(["issue:ASMA-101"]) });
    expect(event("git", "pr.merged", "app#7")).toMatchObject({ at: "2026-12-29T09:00:00Z", goalIds: expect.arrayContaining(["issue:ASMA-101"]), detail: "Live dashboard" });
    expect(event("git", "pr.merged", "app#8")).toBeUndefined();
    expect(event("git", "pr.opened", "app#9")).toMatchObject({ at: "2026-12-29T08:00:00Z" });
    expect(event("review", "review.observed", "app#7")).toMatchObject({ at: "2026-12-29T10:00:00Z", confidence: "confirmed", detail: "4 findings, 1 open, 1 fixes" });
    expect(event("desk", "desk.review_started", "app#7")).toMatchObject({ at: "2026-12-29T08:00:00Z", revision: "aaaaaaaa", confidence: "confirmed" });
    expect(event("keeper", "keeper.owner_asked", "Carasent-ASMA/app#7")).toMatchObject({ at: "2026-12-29T09:20:00Z", kind: "keeper", confidence: "confirmed", chatIds: expect.arrayContaining(["c-1"]) });
    expect(event("keeper", "keeper.pending", "Carasent-ASMA/app#7")).toMatchObject({ at: "2026-12-29T09:25:00Z" });
    expect(event("keeper", "keeper.delivery_unknown", "Carasent-ASMA/app#8")).toMatchObject({ at: "2026-12-29T09:40:00Z" });
    expect(first.events.filter((item) => item.at === "2026-12-20T00:00:00Z")).toEqual([]); // keeper start is before the window
    expect(first.events.every((item) => Date.parse(item.at) >= Date.parse(WINDOW.from) && Date.parse(item.at) < Date.parse(WINDOW.to))).toBe(true);
    expect(first.events.every((item) => first.events.filter((other) => other.id === item.id).length === 1)).toBe(true);
    expect(new Set(first.events.map((item) => item.id)).size).toBe(first.events.length);
    expect(first.events.some((item) => item.type.includes("release") || item.type.includes("deploy") || item.type.includes("qualified"))).toBe(false);

    // Explicit gaps: stale/partial windows, conflicting desk head, missing timestamps and unsupported stages.
    const gaps = first.gaps;
    expect(gaps).toEqual(expect.arrayContaining([
      expect.objectContaining({ source: "issues", kind: "missing_metadata", subject: "ASMA-102" }),
      expect.objectContaining({ source: "git", kind: "missing_metadata", subject: "delivery-dash:rel-2" }),
      expect.objectContaining({ source: "usage", kind: "partial" }),
      expect.objectContaining({ source: "git", kind: "missing_metadata", subject: "app#8" }),
      expect.objectContaining({ source: "git", kind: "missing_metadata", subject: "direct" }),
      expect.objectContaining({ source: "review", kind: "missing_metadata" }),
      expect.objectContaining({ source: "desk", kind: "conflict", subject: "app#8" }),
      expect.objectContaining({ source: "keeper", kind: "partial", subject: "Carasent-ASMA/app#8" }),
      expect.objectContaining({ source: "keeper", kind: "missing_metadata", subject: "Carasent-ASMA/app#8" }),
      expect.objectContaining({ source: "git", kind: "unsupported" }),
    ]));
    expect(gaps.filter((gap) => gap.kind === "conflict" && gap.subject === "app#8")).toHaveLength(1);

    // No raw chat bodies, credentials, author names, paths or keeper prose leave the model.
    const serialized = JSON.stringify(first);
    for (const secret of ["SECRET KEEPER SENTENCE", "SECRET PENDING TEXT", "SECRET PENDING 2", "SECRET TROUBLE", "secret desk text", "Secret Person", "secret-viewer", "Secret session title", "Other secret title", "secret commit", "/configured/identity.json", "/configured/dashboard-plan.md"]) {
      expect(serialized, secret).not.toContain(secret);
    }

    // Deterministic repeat read: the same inputs yield the same stable ids and order.
    const second = await readLiveDashboardData({ hostId: "host-a", hours: 24, to: TO }, deps(seeded));
    expect(second.events.map((item) => item.id)).toEqual(first.events.map((item) => item.id));
    expect(second.decisions.map((item) => item.id)).toEqual(first.decisions.map((item) => item.id));
    expect(second.goals.map((item) => item.id)).toEqual(first.goals.map((item) => item.id));
  });

  it("keeps absent and stale inputs explicit and never turns missing data into zero effort or delivery", async () => {
    const seeded = { root: seededRoot.current, configDir: join(seededRoot.current, "config"), keeperDir: join(seededRoot.current, "keeper"), tokenomicsRoot: join(seededRoot.current, "tokenomics"), dataHome: join(seededRoot.current, "data") };
    await rm(join(seeded.tokenomicsRoot, "_stats", "usage.json"));
    await rm(join(seeded.tokenomicsRoot, "_stats", "live.js"));
    await rm(join(seeded.dataHome, "kontor", "review-desk", "state.json"));
    await rm(join(seeded.configDir, "orchestration", "pr-keeper.yml"));
    const result = await readLiveDashboardData({ hostId: "host-a", hours: 24, to: TO }, deps(seeded, {
      sourceCatalog: () => ({ sources: [], diagnostics: ["No read sources configured on this host."] }),
      readChats: async () => ({ status: "unavailable", chats: [], truncated: false, detail: "No local Paseo connection." }),
    }));
    const byId = (id: string) => result.sources.find((item) => item.id === id)!;
    expect(byId("issues")).toMatchObject({ status: "absent", confidence: "unknown" });
    expect(byId("chats")).toMatchObject({ status: "unavailable", confidence: "unknown" });
    expect(byId("usage")).toMatchObject({ status: "absent", confidence: "unknown" });
    expect(byId("git")).toMatchObject({ status: "absent", confidence: "unknown" });
    expect(byId("review")).toMatchObject({ status: "absent", confidence: "unknown" });
    expect(byId("desk")).toMatchObject({ status: "absent", confidence: "unknown" });
    expect(byId("keeper")).toMatchObject({ status: "absent", confidence: "unknown" });
    expect(result.effort).toEqual({ available: false, timed: false, roles: [], totals: null });
    expect(result.delivery.items).toEqual([]);
    expect(result.review.items).toEqual([]);
    expect(result.desk).toEqual({ available: false, asOf: null, stale: false, alertsAvailable: false, rows: [] });
    expect(result.keeper).toMatchObject({ available: false, prs: [], startedAt: null, lost: false, stateTime: null, truncated: false });
    expect(result.events).toEqual([]);
    expect(result.gaps).toEqual(expect.arrayContaining([
      ["issues", "absent"], ["chats", "unavailable"], ["usage", "absent"], ["git", "absent"],
      ["review", "absent"], ["desk", "absent"], ["keeper", "absent"],
    ].map(([source, kind]) => expect.objectContaining({ source, kind }))));

    // Stale live and desk reports keep their age and lower confidence; untimed usage is not zero active time.
    await writeFile(join(seeded.tokenomicsRoot, "_stats", "live.js"), `window.ASMA_LIVE = ${JSON.stringify({
      ...liveFixture(),
      review: { ...liveFixture().review!, asOf: "2026-12-20T10:00:00Z" },
      delivery: { ...liveFixture().delivery!, asOf: "2026-12-20T11:00:00Z" },
    })};`);
    const untimed = { ...usageFixture(), generated: "2026-12-29T11:30:00Z", active: undefined, gaps: [] } satisfies UsageLedger;
    await writeFile(join(seeded.tokenomicsRoot, "_stats", "usage.json"), JSON.stringify(untimed));
    const stale = await readLiveDashboardData({ hostId: "host-a", hours: 24, to: TO }, deps(seeded, { sourceCatalog: () => ({ sources: [], diagnostics: ["No read sources configured on this host."] }), readChats: async () => chatReading([]) }));
    expect(stale.sources.find((item) => item.id === "git")).toMatchObject({ status: "stale", stale: true, confidence: "stale" });
    expect(stale.sources.find((item) => item.id === "review")).toMatchObject({ status: "stale", stale: true, confidence: "stale" });
    expect(stale.sources.find((item) => item.id === "usage")).toMatchObject({ status: "partial", partial: true, confidence: "partial" });
    expect(stale.effort).toMatchObject({ available: true, timed: false, roles: expect.arrayContaining([expect.objectContaining({ activeSeconds: null, role: "Implementation" })]) });
    expect(stale.effort.roles.every((role) => role.activeSeconds === null)).toBe(true);
    expect(stale.events.filter((item) => item.source === "review" || item.source === "git").every((item) => item.confidence === "stale")).toBe(true);
  });

  it("keeps conflicting revision sources and duplicate PRs fail-closed", async () => {
    const seeded = { root: seededRoot.current, configDir: join(seededRoot.current, "config"), keeperDir: join(seededRoot.current, "keeper"), tokenomicsRoot: join(seededRoot.current, "tokenomics"), dataHome: join(seededRoot.current, "data") };
    const first = identitySource();
    const altered = identitySource();
    altered.source.id = "identity-2";
    altered.read.revision = sha("e");
    altered.read.epicIdentity!.issues[0]!.summary = "Different revision summary";
    altered.read.epicIdentity!.issues[0]!.status = "Done";
    altered.read.epicIdentity!.issues[0]!.cat = "done";
    const mismatch = planSource();
    mismatch.read.status = "unavailable";
    mismatch.read.revision = sha("f");
    mismatch.read.content = null;
    mismatch.read.graph = null;
    mismatch.read.diagnostics = [`${mismatch.source.id} (${mismatch.source.path}): Configured revision mismatch: expected ${sha("0")}, read ${sha("f")}`];

    const duplicateLive: TokenomicsLive = liveFixture();
    duplicateLive.delivery!.prs.push(basePr({ ref: "app#7", st: "open", hm: null, hc: "2026-12-29T06:00:00Z" }));
    await writeFile(join(seeded.tokenomicsRoot, "_stats", "live.js"), `window.ASMA_LIVE = ${JSON.stringify(duplicateLive)};`);

    const result = await readLiveDashboardData({ hostId: "host-a", hours: 24, to: TO }, deps(seeded, {
      sourceCatalog: () => ({ sources: [first.source, altered.source, mismatch.source], diagnostics: [] }),
      readConfiguredSource: async (source) => source.id === first.source.id ? first.read : source.id === altered.source.id ? altered.read : mismatch.read,
      readChats: async () => chatReading([]),
    }));
    const issues = result.sources.find((item) => item.id === "issues")!;
    expect(issues).toMatchObject({ status: "invalid", stale: false });
    expect(issues.partial).toBe(true);
    expect(result.goals).toEqual([]);
    expect(result.events.filter((item) => item.source === "issues")).toEqual([]);
    expect(result.gaps).toEqual(expect.arrayContaining([
      expect.objectContaining({ source: "issues", kind: "conflict" }),
      expect.objectContaining({ source: "issues", kind: "invalid" }),
    ]));
    const conflictPr = result.delivery.items.find((item) => item.ref === "app#7")!;
    expect(conflictPr.merged).toEqual({ state: "unknown", at: null });
    expect(result.events.some((item) => item.source === "git" && item.type === "pr.merged" && item.subject.id === "app#7")).toBe(false);
    expect(result.gaps).toEqual(expect.arrayContaining([expect.objectContaining({ source: "git", kind: "conflict", subject: "app#7" })]));
  });

  it("uses Jira history without identity, disables conflicting plan workstreams and rejects a ready pinned revision mismatch", async () => {
    const seeded = { root: seededRoot.current, configDir: join(seededRoot.current, "config"), keeperDir: join(seededRoot.current, "keeper"), tokenomicsRoot: join(seededRoot.current, "tokenomics"), dataHome: join(seededRoot.current, "data") };
    const historySource: ReadSourceSummary = { id: "history-dash", title: "Jira history", kind: "jira", path: "/configured/history.json", epic: null, workstream: null, projectId: null, revisionKind: "working copy" };
    const historyRead: SourceRead = {
      source: historySource, status: "ready", revision: sha("h"), readAt: "2026-12-29T11:59:00Z", modifiedAt: null,
      content: null, graph: null, records: null, diagnostics: [],
      jiraHistory: jiraHistorySchema.parse({
        schema: "consumption/data@2", generated: "2026-12-29T10:30:00Z",
        provenance: { path: "/configured/capture.json", sha256: sha("1"), capturedEpics: 1 },
        selection: ["ASMA-200"],
        epics: [{ key: "ASMA-200", status: "In Progress", cat: "indeterminate", ws: "kontor", children: [{ key: "ASMA-201", status: "Done", cat: "done" }] }],
      }),
    };
    const conflictingPlan = planSource();
    conflictingPlan.source.id = "plan-conflict";
    conflictingPlan.source.path = "/configured/conflict-plan.md";
    conflictingPlan.read.source = conflictingPlan.source;
    conflictingPlan.read.diagnostics = [WORKSTREAM_CONFLICT];
    conflictingPlan.read.planMetadata = { workstream: null, epic: "ASMA-100", diagnostics: [WORKSTREAM_CONFLICT] };
    const unpinned = planSource();
    unpinned.source.id = "plan-pinned";
    unpinned.source.expectedSha256 = sha("0");
    unpinned.read.source = unpinned.source;
    unpinned.read.revision = sha("9");

    const result = await readLiveDashboardData({ hostId: "host-a", hours: 24, to: TO }, deps(seeded, {
      sourceCatalog: () => ({ sources: [historySource, conflictingPlan.source, unpinned.source], diagnostics: [] }),
      readConfiguredSource: async (source) => source.id === historySource.id ? historyRead : source.id === conflictingPlan.source.id ? conflictingPlan.read : unpinned.read,
      readChats: async () => chatReading([]),
    }));
    expect(liveDashboardReadSchema.parse(result)).toEqual(result);
    const goals = new Map(result.goals.map((goal) => [goal.id, goal]));
    expect(goals.get("issue:ASMA-200")).toMatchObject({ state: "indeterminate", scope: { workstream: "kontor", epic: "ASMA-200" }, sourceTime: "2026-12-29T10:30:00Z" });
    expect(goals.get("issue:ASMA-201")).toMatchObject({ parentGoalId: "issue:ASMA-200", state: "done", sourceTime: "2026-12-29T10:30:00Z" });
    expect(goals.get("plan:plan-conflict")).toMatchObject({ scope: { workstream: null, epic: "ASMA-100" } });
    expect(goals.has("plan:plan-pinned")).toBe(false);
    expect(result.sources.find((item) => item.id === "issues")).toMatchObject({ status: "partial", partial: true });
    expect(result.gaps).toEqual(expect.arrayContaining([
      expect.objectContaining({ source: "issues", kind: "conflict", subject: "plan-conflict" }),
      expect.objectContaining({ source: "issues", kind: "conflict", subject: "plan-pinned" }),
    ]));
    expect(result.events.find((item) => item.type === "jira.capture_observed" && item.subject.id === "history-dash")).toMatchObject({ at: "2026-12-29T10:30:00Z" });
    expect(result.events.some((item) => item.type === "plan.revised" && item.subject.id === "plan:plan-pinned")).toBe(false);
  });

  it("bounds repeated events and exposes truncation", async () => {
    const seeded = { root: seededRoot.current, configDir: join(seededRoot.current, "config"), keeperDir: join(seededRoot.current, "keeper"), tokenomicsRoot: join(seededRoot.current, "tokenomics"), dataHome: join(seededRoot.current, "data") };
    const base = usageFixture();
    const facts = Array.from({ length: 120 }, (_, i) => {
      const at = Math.floor((Date.parse("2026-12-28T12:00:00Z") + i * 5 * 60_000) / 3600_000);
      return [at, 0, 0, 1, 0, 0, 0, 1, 0, 0] as [number, number, number, number, number, number, number, number, number, number];
    });
    await writeFile(join(seeded.tokenomicsRoot, "_stats", "usage.json"), JSON.stringify(usageLedgerSchema.parse({ ...base, facts, active: facts.map(() => 1), gaps: [] })));
    const result = await readLiveDashboardData({ hostId: "host-a", hours: 24, to: TO }, deps(seeded, {
      sourceCatalog: () => ({ sources: [], diagnostics: ["No read sources configured on this host."] }),
      readChats: async () => chatReading([]),
    }));
    expect(liveDashboardReadSchema.parse(result)).toEqual(result);
    expect(result.events.length).toBeLessThanOrEqual(LIVE_DASHBOARD_MAX_EVENTS);
    expect(result.eventsTruncated).toBe(false); // bounded by source hour-role buckets, never above the cap
  });

  it("maps only safe native chat fields and reports offline or truncated directory reads", async () => {
    const nativeChat = {
      agent: {
        id: "c-9", title: "Seat title", status: "running", archivedAt: null, createdAt: "2026-12-29T08:00:00Z",
        updatedAt: "2026-12-29T09:00:00Z", lastUserMessageAt: "2026-12-29T08:30:00Z", parentAgentId: "c-0",
        labels: { epic: "ASMA-100", task: "ASMA-101", pr: "Carasent-ASMA/app#7", role: "swe", desk: "kontor", secretLabel: "SECRET LABEL" },
        cwd: "/very/secret/path", options: { token: "SECRET OPTION" }, lastError: "SECRET ERROR", pendingPermissions: [{ id: "p1", input: { content: "SECRET BODY" } }],
      },
      project: { projectKey: "prj", projectName: "DESK • PR Review", workspaceName: "Workspace" },
    };
    let handler: ((input: unknown, context: unknown) => Promise<unknown>) | undefined;
    contributeLiveDashboard({
      handle: (contract: { name: string }, callback: (input: unknown, context: unknown) => Promise<unknown>) => {
        expect(contract.name).toBe("live-dashboard.read");
        handler = callback;
      },
    } as unknown as PluginServerContext, {
      now: () => NOW,
      sourceCatalog: () => ({ sources: [], diagnostics: ["No read sources configured on this host."] }),
      readConfiguredSource: async () => { throw new Error("unused"); },
      readWorkstreamRegistry: async () => ({ path: null, revision: null, workstreams: {}, desks: {}, diagnostics: [] }),
      openChats: () => ({
        connect: async () => {},
        getLastServerInfoMessage: () => ({ serverId: "host-a" }),
        fetchAgents: async (options: PaseoAgentListOptions) => ({ entries: [nativeChat], pageInfo: { hasMore: false, nextCursor: null, prevCursor: null, requestId: options.requestId } }),
        close: async () => {},
      }) as never,
    });
    expect(handler).toBeTypeOf("function");
    const output = await handler!({ hostId: "host-a", hours: 24, to: TO }, { paseo: { hosts: { list: async () => ({ self: { serverId: "host-a" } }) } } }) as ReturnType<typeof liveDashboardReadSchema.parse>;
    expect(liveDashboardReadSchema.parse(output)).toEqual(output);
    expect(output.chats[0]).toMatchObject({
      id: "c-9", title: "Seat title", role: "SWE", status: "running", desk: "kontor",
      issueKeys: ["ASMA-100", "ASMA-101"], prRefs: ["Carasent-ASMA/app#7"], parentChatId: "c-0",
    });
    expect(JSON.stringify(output)).not.toContain("SECRET");
    await expect(handler!({ hostId: "host-b", hours: 24, to: TO }, { paseo: { hosts: { list: async () => ({ self: { serverId: "host-a" } }) } } })).rejects.toThrow(/current Paseo host/);
    await expect(handler!({ hostId: "host-a", hours: 0, to: TO }, { paseo: { hosts: { list: async () => ({ self: { serverId: "host-a" } }) } } })).rejects.toThrow();

    const nativeRead = await readLiveDashboardChats("host-a", () => ({
      connect: async () => {},
      getLastServerInfoMessage: () => ({ serverId: "host-a" }),
      fetchAgents: async () => ({ entries: [nativeChat], pageInfo: { hasMore: true, nextCursor: "next", prevCursor: null } }),
      close: async () => {},
    }) as never);
    expect(nativeRead.status).toBe("partial");
    expect(nativeRead.truncated).toBe(true);
    expect(nativeRead.chats[0]).toMatchObject({ id: "c-9", role: "SWE", desk: "kontor" });
    expect(JSON.stringify(nativeRead)).not.toContain("SECRET");

    const offline = await readLiveDashboardChats("host-a", () => null);
    expect(offline).toMatchObject({ status: "unavailable", chats: [], truncated: false });
    const refused = await readLiveDashboardChats("host-a", () => ({
      connect: async () => { throw new Error("refused"); },
      getLastServerInfoMessage: () => ({ serverId: "host-a" }),
      fetchAgents: async () => { throw new Error("must not be called"); },
      close: async () => {},
    }) as never);
    expect(refused.status).toBe("unavailable");
  });

  it("reads Keeper state from the selected config without exposing prose and invalidates malformed state", async () => {
    const seededRootPath = seededRoot.current;
    const seeded = { root: seededRootPath, configDir: join(seededRootPath, "config"), keeperDir: join(seededRootPath, "keeper"), tokenomicsRoot: join(seededRootPath, "tokenomics"), dataHome: join(seededRootPath, "data") };
    const read = async () => readLiveDashboardData({ hostId: "host-a", hours: 24, to: TO }, deps(seeded, {
      sourceCatalog: () => ({ sources: [], diagnostics: ["No read sources configured on this host."] }),
      readChats: async () => chatReading([]),
    }));
    const ok = await read();
    expect(ok.keeper.available).toBe(true);
    expect(JSON.stringify(ok)).not.toContain("SECRET");
    expect(ok.gaps).toEqual(expect.arrayContaining([expect.objectContaining({ source: "keeper", kind: "partial", subject: "Carasent-ASMA/app#8" })]));

    await writeFile(join(seeded.keeperDir, "keeper.json"), "{broken");
    const broken = await read();
    expect(broken.keeper.available).toBe(false);
    expect(broken.sources.find((item) => item.id === "keeper")).toMatchObject({ status: "invalid", confidence: "unknown" });
    expect(broken.gaps).toEqual(expect.arrayContaining([expect.objectContaining({ source: "keeper", kind: "invalid" })]));

    await writeFile(join(seeded.configDir, "orchestration", "pr-keeper.yml"), "folder: relative/path\n");
    const badConfig = await read();
    expect(badConfig.sources.find((item) => item.id === "keeper")).toMatchObject({ status: "invalid" });
  });

  it("links review-only pull requests through chat, desk, keeper rows and their decisions without direct labels", async () => {
    const seeded = await freshSeeded();
    const live = liveFixture();
    live.delivery = { ...live.delivery!, prs: [] };
    await writeLive(seeded, live);
    const head = "a".repeat(40), other = "b".repeat(40);
    await writeFile(join(seeded.dataHome, "kontor", "review-desk", "state.json"), JSON.stringify({
      schema_version: 1, updated_at: "2026-12-29T11:55:00Z", seen: {}, queue: [], failed: {}, fixes: {}, attention: {},
      active: {
        "app#7": {
          repo: "Carasent-ASMA/app", key: "", head_sha: head, github_head: head, base_sha: other, draft: false, stage: "fixing",
          last_event_at: "2026-12-29T09:30:00Z", awaits_takeover: { head },
          review_budget: { exhausted: { head, at: "2026-12-29T09:00:00Z", spent: 4, allowed: 5 }, rounds: [] },
        },
      },
      events: [],
    }));
    await writeFile(join(seeded.keeperDir, "keeper.json"), JSON.stringify({
      lost: false, started_at: "2026-12-20T00:00:00Z", prs: {
        "Carasent-ASMA/app#7": {
          chat: null, admitted: true, active: [], undelivered: [], desk_handed: 0, decisions: {},
          owner_ask: { reason: "missing_answers", at: "2026-12-29T09:20:00Z", sentence: "SECRET", follow_active: false, covered: [], message: "msg-1" },
          pending: null, trouble: null, refusals: 0, start_failures: 0, started: true, start_unconfirmed: false,
          creation: null, lookup_unknown_since: null, needs_baseline: false, retired: [], selected: null,
        },
      },
    }));
    const chat = { ...rawChat, issueKeys: [], epicKeys: [], prRefs: ["Carasent-ASMA/app#7"] };
    const identity = identitySource(), plan = planSource();
    const result = await readLiveDashboardData({ hostId: "host-a", hours: 24, to: TO }, deps(seeded, {
      sourceCatalog: () => ({ sources: [identity.source, plan.source], diagnostics: [] }),
      readConfiguredSource: async (source) => source.id === identity.source.id ? identity.read : plan.read,
      readChats: async () => chatReading([chat]),
    }));
    expect(liveDashboardReadSchema.parse(result)).toEqual(result);
    const expectation = expect.arrayContaining(["issue:ASMA-101", "plan:plan-dash:TASK-001"]);
    const review = result.review.items.find((item) => item.ref === "app#7")!;
    expect(review.goalIds).toEqual(expectation);
    const linkedChat = result.chats.find((item) => item.id === "c-1")!;
    expect(linkedChat.goalIds).toEqual(expectation);
    const deskRow = result.desk.rows.find((row) => row.ref === "app#7")!;
    expect(deskRow.prVerified).toBe(true);
    expect(deskRow.goalIds).toEqual(expectation);
    expect(deskRow.chatIds).toContain("c-1");
    const deskDecision = result.decisions.find((item) => item.kind === "desk_takeover")!;
    expect(deskDecision.goalIds).toEqual(expectation);
    expect(deskDecision.chatIds).toContain("c-1");
    const keeperPr = result.keeper.prs.find((pr) => pr.ref === "Carasent-ASMA/app#7")!;
    expect(keeperPr.goalIds).toEqual(expectation);
    expect(keeperPr.chatIds).toContain("c-1");
    const keeperDecision = result.decisions.find((item) => item.kind === "keeper_owner_ask")!;
    expect(keeperDecision.goalIds).toEqual(expectation);
    expect(keeperDecision.chatIds).toContain("c-1");
  });

  it("fails closed when delivery and review links disagree while keeping the delivery goal", async () => {
    const seeded = await freshSeeded();
    const live = liveFixture();
    live.review!.prs["app#7"] = { ...live.review!.prs["app#7"]!, key: "ASMA-100" };
    await writeLive(seeded, live);
    const chat = { ...rawChat, issueKeys: [], epicKeys: [], prRefs: ["Carasent-ASMA/app#7"] };
    const result = await readLiveDashboardData({ hostId: "host-a", hours: 24, to: TO }, await linkDeps(seeded, chat));
    const delivery = result.delivery.items.find((item) => item.ref === "app#7")!;
    expect(delivery.goalIds).toContain("issue:ASMA-101");
    expect(delivery.goalIds).not.toContain("issue:ASMA-100");
    const linkedChat = result.chats.find((item) => item.id === "c-1")!;
    expect(linkedChat.goalIds).toContain("issue:ASMA-101");
    expect(linkedChat.goalIds).not.toContain("issue:ASMA-100");
    const review = result.review.items.find((item) => item.ref === "app#7")!;
    expect(review.goalIds).not.toContain("issue:ASMA-100");
    expect(result.gaps).toEqual(expect.arrayContaining([
      expect.objectContaining({ source: "review", kind: "conflict", subject: "app#7" }),
    ]));
  });

  it("fails closed on disagreeing duplicate delivery and review entries including bare and qualified references", async () => {
    {
      const seeded = await freshSeeded();
      const live = liveFixture();
      live.delivery!.prs.push(basePr({ ref: "Carasent-ASMA/app#7", st: "open", hm: null, hc: "2026-12-29T06:00:00Z" }));
      await writeLive(seeded, live);
      const chat = { ...rawChat, issueKeys: [], epicKeys: [], prRefs: ["app#7"] };
      const result = await readLiveDashboardData({ hostId: "host-a", hours: 24, to: TO }, await linkDeps(seeded, chat));
      expect(result.delivery.items.find((item) => item.ref === "app#7")!.goalIds).toEqual([]);
      expect(result.review.items.find((item) => item.ref === "app#7")!.goalIds).toEqual([]);
      expect(result.chats.find((item) => item.id === "c-1")!.goalIds).toEqual([]);
      expect(result.gaps).toEqual(expect.arrayContaining([expect.objectContaining({ source: "git", kind: "conflict", subject: "app#7" })]));
    }
    {
      const seeded = await freshSeeded();
      const live = liveFixture();
      live.delivery = { ...live.delivery!, prs: [] };
      live.review!.prs = {
        "app#7": { ...live.review!.prs["app#7"]!, key: "ASMA-101" },
        "Carasent-ASMA/app#7": { ...live.review!.prs["app#7"]!, key: "ASMA-100" },
      };
      await writeLive(seeded, live);
      const chat = { ...rawChat, issueKeys: [], epicKeys: [], prRefs: ["app#7"] };
      const result = await readLiveDashboardData({ hostId: "host-a", hours: 24, to: TO }, await linkDeps(seeded, chat));
      expect(result.review.items.length).toBe(2);
      expect(result.review.items.every((item) => item.goalIds.length === 0)).toBe(true);
      expect(result.chats.find((item) => item.id === "c-1")!.goalIds).toEqual([]);
      expect(result.gaps).toEqual(expect.arrayContaining([expect.objectContaining({ source: "review", kind: "conflict" })]));
    }
  });

  it("rejects review entries whose repository, owner or number contradict the reference", async () => {
    for (const override of [{ repo: "OtherOrg/app", n: 7 }, { repo: "Carasent-ASMA/app", n: 8 }]) {
      const seeded = await freshSeeded();
      const live = liveFixture();
      live.delivery = { ...live.delivery!, prs: [] };
      live.review!.prs = { "app#7": { ...live.review!.prs["app#7"]!, ...override } };
      await writeLive(seeded, live);
      const chat = { ...rawChat, issueKeys: [], epicKeys: [], prRefs: ["app#7"] };
      const result = await readLiveDashboardData({ hostId: "host-a", hours: 24, to: TO }, await linkDeps(seeded, chat));
      expect(result.review.items.find((item) => item.ref === "app#7")!.goalIds).toEqual([]);
      expect(result.chats.find((item) => item.id === "c-1")!.goalIds).toEqual([]);
      expect(result.gaps).toEqual(expect.arrayContaining([expect.objectContaining({ source: "review", kind: "conflict", subject: "app#7" })]));
    }
  });

  it("never matches a different repository or owner by number and leaves a missing review key unlinked", async () => {
    {
      const seeded = await freshSeeded();
      const live = liveFixture();
      live.review!.prs["app#7"] = { ...live.review!.prs["app#7"]!, key: "ASMA-101" };
      await writeLive(seeded, live);
      const chat = { ...rawChat, issueKeys: [], epicKeys: [], prRefs: ["Carasent-ASMA/other#7"] };
      const result = await readLiveDashboardData({ hostId: "host-a", hours: 24, to: TO }, await linkDeps(seeded, chat));
      expect(result.chats.find((item) => item.id === "c-1")!.goalIds).toEqual([]);
    }
    {
      const seeded = await freshSeeded();
      const live = liveFixture();
      live.delivery = { ...live.delivery!, prs: [] };
      live.review!.prs["app#7"] = { ...live.review!.prs["app#7"]!, key: "" };
      await writeLive(seeded, live);
      const chat = { ...rawChat, issueKeys: [], epicKeys: [], prRefs: ["app#7"] };
      const result = await readLiveDashboardData({ hostId: "host-a", hours: 24, to: TO }, await linkDeps(seeded, chat));
      expect(result.review.items.find((item) => item.ref === "app#7")!.goalIds).toEqual([]);
      expect(result.chats.find((item) => item.id === "c-1")!.goalIds).toEqual([]);
    }
  });

  it("gives an unverified desk row and its decision no goal or chat links", async () => {
    const seeded = await freshSeeded();
    const live = liveFixture();
    live.delivery = { ...live.delivery!, prs: [] };
    await writeLive(seeded, live);
    const head = "a".repeat(40), other = "b".repeat(40);
    await writeFile(join(seeded.dataHome, "kontor", "review-desk", "state.json"), JSON.stringify({
      schema_version: 1, updated_at: "2026-12-29T11:55:00Z", seen: {}, queue: [], failed: {}, fixes: {}, attention: {},
      active: {
        "app#7": {
          repo: "OtherOrg/app", key: "ASMA-101", head_sha: head, github_head: head, base_sha: other, draft: false, stage: "fixing",
          last_event_at: "2026-12-29T09:30:00Z", awaits_takeover: { head },
        },
      },
      events: [],
    }));
    const result = await readLiveDashboardData({ hostId: "host-a", hours: 24, to: TO }, deps(seeded, {
      sourceCatalog: () => ({ sources: [identitySource().source], diagnostics: [] }),
      readConfiguredSource: async () => identitySource().read,
      readChats: async () => chatReading([]),
    }));
    const row = result.desk.rows.find((item) => item.ref === "app#7")!;
    expect(row.prVerified).toBe(false);
    expect(row.goalIds).toEqual([]);
    expect(row.chatIds).toEqual([]);
    const decision = result.decisions.find((item) => item.kind === "desk_takeover")!;
    expect(decision.goalIds).toEqual([]);
    expect(decision.chatIds).toEqual([]);
  });

  it("keeps goal links independent of the reporting window", async () => {
    const seeded = await freshSeeded();
    const live = liveFixture();
    live.review!.prs["app#7"] = { ...live.review!.prs["app#7"]!, key: "" };
    await writeLive(seeded, live);
    const chat = { ...rawChat, issueKeys: [], epicKeys: [], prRefs: ["Carasent-ASMA/app#7"] };
    const linkDepsFor = async () => await linkDeps(seeded, chat);
    const wide = await readLiveDashboardData({ hostId: "host-a", hours: 24, to: TO }, await linkDepsFor());
    const narrow = await readLiveDashboardData({ hostId: "host-a", hours: 1, to: TO }, await linkDepsFor());
    expect(wide.chats.find((item) => item.id === "c-1")!.goalIds).toContain("issue:ASMA-101");
    expect(narrow.delivery.items.some((item) => item.ref === "app#7")).toBe(false);
    expect(narrow.chats.find((item) => item.id === "c-1")!.goalIds).toContain("issue:ASMA-101");
    expect(narrow.review.items.find((item) => item.ref === "app#7")!.goalIds).toContain("issue:ASMA-101");
  });

  it("keeps a desk decision id stable across snapshots when its source has no since time", async () => {
    const seeded = await freshSeeded();
    const live = liveFixture();
    live.delivery = { ...live.delivery!, prs: [] };
    await writeLive(seeded, live);
    const head = "a".repeat(40), other = "b".repeat(40);
    const writeDesk = (updatedAt: string) => writeFile(join(seeded.dataHome, "kontor", "review-desk", "state.json"), JSON.stringify({
      schema_version: 1, updated_at: updatedAt, seen: {}, queue: [], failed: {}, fixes: {}, attention: {},
      active: {
        "app#7": {
          repo: "Carasent-ASMA/app", key: "", head_sha: head, github_head: head, base_sha: other, draft: false, stage: "fixing",
          last_event_at: "", awaits_takeover: { head },
        },
      },
      events: [],
    }));
    const read = () => readLiveDashboardData({ hostId: "host-a", hours: 24, to: TO }, deps(seeded, {
      sourceCatalog: () => ({ sources: [], diagnostics: ["No read sources configured on this host."] }),
      readChats: async () => chatReading([]),
    }));
    await writeDesk("2026-12-29T11:55:00Z");
    const first = (await read()).decisions.find((item) => item.kind === "desk_takeover")!;
    await writeDesk("2026-12-29T11:57:00Z");
    const second = (await read()).decisions.find((item) => item.kind === "desk_takeover")!;
    expect(first.id).toBe(second.id);
    expect(first.sourceTime).toBe("2026-12-29T11:55:00Z");
    expect(second.sourceTime).toBe("2026-12-29T11:57:00Z");
  });

  it("stops reads before opening a chat client, during the directory read, after completion and twice", async () => {
    let handler: ((input: unknown, context: unknown) => Promise<unknown>) | undefined;
    let stop: (() => void) | undefined;
    const register = (depsOverride: LiveDashboardDeps) => {
      const dispose = contributeLiveDashboard({
        handle: (_contract: { name: string }, callback: (input: unknown, context: unknown) => Promise<unknown>) => { handler = callback; },
      } as unknown as PluginServerContext, { now: () => NOW, selfHostId: async () => "host-a", ...depsOverride });
      stop = dispose;
      return handler!;
    };
    const baseDeps = (over: Partial<LiveDashboardDeps>): LiveDashboardDeps => ({
      now: () => NOW,
      sourceCatalog: () => ({ sources: [], diagnostics: ["No read sources configured on this host."] }),
      readChats: undefined,
      ...over,
    });

    // Stop before any connection opens.
    const openBefore = vi.fn();
    let releaseRoot: (() => void) | undefined;
    const before = register(baseDeps({
      configuredRoot: () => new Promise((resolve) => { releaseRoot = () => resolve({ root: null, sourceKind: "unconfigured" }); }),
      openChats: openBefore as never,
    }));
    const pendingBefore = before({ hostId: "host-a", hours: 24, to: TO }, {});
    await Promise.resolve();
    stop!();
    await expect(pendingBefore).rejects.toThrow(/cancelled/i);
    expect(openBefore).not.toHaveBeenCalled();
    releaseRoot?.();
    await expect(before({ hostId: "host-a", hours: 24, to: TO }, {})).rejects.toThrow(/cancelled/i);
    expect(openBefore).not.toHaveBeenCalled();

    // Stop during the directory read closes the open client exactly once.
    let releaseFetch: ((value: unknown) => void) | undefined;
    let fetchStarted: (() => void) | undefined;
    const started = new Promise<void>((resolve) => { fetchStarted = resolve; });
    const closeDuring = vi.fn(async () => {});
    const openDuring = vi.fn(() => ({
      connect: async () => {},
      getLastServerInfoMessage: () => ({ serverId: "host-a" }),
      fetchAgents: () => { fetchStarted!(); return new Promise((resolve) => { releaseFetch = resolve; }); },
      close: closeDuring,
    }));
    const during = register(baseDeps({ openChats: openDuring as never }));
    const pendingDuring = during({ hostId: "host-a", hours: 24, to: TO }, {});
    await started;
    stop!();
    stop!();
    await expect(pendingDuring).rejects.toThrow(/cancelled/i);
    expect(openDuring).toHaveBeenCalledTimes(1);
    expect(closeDuring).toHaveBeenCalledTimes(1);
    releaseFetch?.({ entries: [], pageInfo: { hasMore: false, nextCursor: null } });

    // Stop after completion leaves exactly one close and opens nothing more.
    const closeAfter = vi.fn(async () => {});
    const openAfter = vi.fn(() => ({
      connect: async () => {},
      getLastServerInfoMessage: () => ({ serverId: "host-a" }),
      fetchAgents: async () => ({ entries: [], pageInfo: { hasMore: false, nextCursor: null } }),
      close: closeAfter,
    }));
    const after = register(baseDeps({ openChats: openAfter as never }));
    const result = await after({ hostId: "host-a", hours: 24, to: TO }, {});
    expect(result).toMatchObject({ schema: "kontor/live-dashboard@1" });
    expect(openAfter).toHaveBeenCalledTimes(1);
    expect(closeAfter).toHaveBeenCalledTimes(1);
    stop!();
    stop!();
    expect(closeAfter).toHaveBeenCalledTimes(1);
    await expect(after({ hostId: "host-a", hours: 24, to: TO }, {})).rejects.toThrow(/cancelled/i);
    expect(openAfter).toHaveBeenCalledTimes(1);
  });
});

describe("effort attribution and explicit calendar windows", () => {
  it("keeps 1,000 tokens in one denominator across roles, attribution, scopes and concurrent active seconds", async () => {
    const seeded = await freshSeeded();
    const at = hour("2026-12-29T09:00:00Z");
    const ledger = usageLedgerSchema.parse({
      schema: "tokenomics/usage@1", generated: "2026-12-29T12:00:00Z", newest: "2026-12-29T12:00:00Z", since: "2026-12-01T00:00:00Z",
      gaps: [], jiraBase: "https://example.test/browse/",
      workstreams: [["kontor", "Kontor", "epics"]], issues: { "ASMA-101": ["Live reader", "In Progress"] },
      roles: [["SWE", "builder"]], models: [["m1", "OpenAI"]],
      sessions: [
        ["u-k", "Keeper", "Workspace", "Codex", "review", "kontor", "ASMA-100", "ASMA-101", "Keeper"],
        ["u-d", "PR Desk", "Workspace", "Codex", "review", "kontor", "ASMA-100", "ASMA-101", "PR Desk"],
        ["u-o", "Builder", "Workspace", "Codex", "work", "kontor", "ASMA-100", "ASMA-101", "SWE"],
        ["u-u", "Direct", "Workspace", "Codex", "direct", "", null, null, ""],
      ],
      facts: [
        [at, 0, 0, 300, 0, 0, 0, 1, 1, 0],
        [at, 1, 0, 100, 0, 0, 0, 1, 1, 0],
        [at, 2, 0, 400, 0, 0, 0, 1, 1, 0],
        [at, 3, 0, 200, 0, 0, 0, 1, 1, 0],
      ],
      active: [900, 900, 900, 900],
    });
    const result = await readLiveDashboardData(
      { hostId: "host-a", hours: 24, from: "2026-12-28T12:00:00Z", to: TO },
      deps(seeded, {
        readUsageLedger: async () => ({ data: ledger, revision: "rev-1" }),
        readChats: async () => chatReading([]),
        deskDirectory: () => join(seeded.root, "missing-desk"),
      }),
    );
    expect(result.window).toEqual({ from: "2026-12-28T12:00:00Z", to: TO, hours: 24 });
    expect(result.sources.find((source) => source.id === "usage")).toMatchObject({ status: "ready", stale: false, partial: false });
    expect(result.effort.available).toBe(true);
    expect(result.effort.timed).toBe(true);
    expect(result.effort.totals).toEqual({ activeSeconds: 3600, tokens: 1000, requests: 4, cost: 4, unpricedTokens: 0 });
    // Four concurrent half-hours sum to one agent hour (3,600 seconds); clock time is never substituted for agent time.
    expect(result.effort.roles.reduce((sum, role) => sum + (role.activeSeconds ?? 0), 0)).toBe(3600);
    expect(result.effort.roles.map((role) => [role.role, role.tokens])).toEqual([
      ["Implementation", 400], ["Keeper", 300], ["No role", 200], ["PR Desk", 100],
    ]);
    const attribution = Object.fromEntries((result.effort.attribution ?? []).map((entry) => [entry.key, entry.tokens]));
    expect(attribution).toEqual({ keeper: 300, pr_desk: 100, unattributed: 200, other: 400 });
    expect(result.effort.attribution?.reduce((sum, entry) => sum + entry.tokens, 0)).toBe(1000);
    expect(result.effort.scopes?.reduce((sum, scope) => sum + scope.tokens, 0)).toBe(1000);
    expect(result.effort.series?.reduce((sum, point) => sum + point.tokens, 0)).toBe(1000);
    expect(result.effort.scopesTruncated).toBe(false);
    // Unknown attribution is queryable from the scopes without dropping tokens from any grouping.
    expect(result.effort.scopes?.filter((scope) => scope.role === "No role").map((scope) => scope.tokens)).toEqual([200]);
  });

  it("accepts explicit adjacent DST boundaries and rejects malformed windows", () => {
    const springNow = Date.parse("2026-03-30T10:00:00Z");
    const spring = liveDashboardWindow({ hours: 24, from: "2026-03-27T23:00:00Z", to: "2026-03-29T22:00:00Z" }, springNow);
    expect(spring).toEqual({ from: "2026-03-27T23:00:00Z", to: "2026-03-29T22:00:00Z", hours: 47 });
    expect(() => liveDashboardWindow({ hours: 24, from: "2026-03-29T22:00:00Z", to: "2026-03-27T23:00:00Z" }, springNow)).toThrow(/Invalid dashboard window/);
    expect(liveDashboardQuerySchema.safeParse({ hostId: "h", from: "2026-03-27T23:00:00Z" }).success).toBe(false);
    expect(liveDashboardQuerySchema.safeParse({ hostId: "h", from: "2026-03-27T23:00:00Z", to: "2026-03-29T22:00:00Z" }).success).toBe(true);
    const seededNow = Date.parse("2026-12-29T12:00:00Z");
    const explicit = liveDashboardWindow({ hours: 1, from: "2026-12-28T12:00:00Z", to: TO }, seededNow);
    expect(explicit).toEqual({ from: "2026-12-28T12:00:00Z", to: TO, hours: 24 });
    expect(() => liveDashboardWindow({ hours: 24, from: "2025-01-01T00:00:00Z", to: TO }, seededNow)).toThrow(/maximum span/);
  });
});

async function freshSeeded(): Promise<Seeded> {
  const seeded = await seed();
  cleanups.push(seeded.root);
  return seeded;
}

async function writeLive(seeded: Seeded, live: TokenomicsLive) {
  await writeFile(join(seeded.tokenomicsRoot, "_stats", "live.js"), `window.ASMA_LIVE = ${JSON.stringify(live)};`);
}

async function linkDeps(seeded: Seeded, chat: LiveChatReading["chats"][number]): Promise<LiveDashboardDeps> {
  await rm(join(seeded.configDir, "orchestration", "pr-keeper.yml"), { force: true });
  await writeFile(join(seeded.dataHome, "kontor", "review-desk", "state.json"), JSON.stringify({
    schema_version: 1, updated_at: "2026-12-29T11:55:00Z", seen: {}, queue: [], failed: {}, fixes: {}, attention: {}, active: {}, events: [],
  }));
  const identity = identitySource(), plan = planSource();
  return deps(seeded, {
    sourceCatalog: () => ({ sources: [identity.source, plan.source], diagnostics: [] }),
    readConfiguredSource: async (source) => source.id === identity.source.id ? identity.read : plan.read,
    readChats: async () => chatReading([chat]),
    deskDirectory: () => join(seeded.root, "missing-desk"),
  });
}

import { isValidElement, type ReactElement, type ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { DirectoryEntry, DirectoryState } from "../client/session-directory";
import type { SourceRead } from "../shared/read-sources";
import { LIVE_DASHBOARD_SCHEMA, LIVE_DASHBOARD_SOURCE_IDS, liveDashboardReadSchema } from "../shared/live-dashboard";
import { resolvePortfolioPeriod } from "../shared/portfolio-period";

const model = vi.hoisted(() => ({
  view: null as null | { filter: string | null; open: string | null; limit: number; seen: number | null; eventLimit: number },
  other: null as unknown,
}));

vi.mock("react", async (original) => ({
  ...await original<typeof import("react")>(),
  useContext: () => null,
  useEffect: () => {},
  useRef: <T,>(current: T) => ({ current }),
  useMemo: (factory: () => unknown) => factory(),
  useCallback: (callback: unknown) => callback,
  useState: (initial: unknown) => {
    if (initial !== null && typeof initial === "object" && "eventLimit" in (initial as object) && "seen" in (initial as object)) {
      if (model.view === null) model.view = initial as NonNullable<typeof model.view>;
      return [model.view, (next: unknown) => {
        const value = typeof next === "function" ? (next as (previous: unknown) => unknown)(model.view) : next;
        model.view = value as typeof model.view;
      }];
    }
    return [initial, (value: unknown) => { model.other = value; }];
  },
}));
vi.mock("../client/effectiveness", () => ({ Effectiveness: ({ epics }: { epics: string[] }) => "Pilot scope " + epics.join(",") }));
vi.mock("react-native", () => ({
  ActivityIndicator: "ActivityIndicator", Platform: { OS: "web" }, ScrollView: "ScrollView", Text: "Text", View: "View", Pressable: "Pressable",
}));
vi.mock("@getpaseo/plugin/client/react-native", () => ({ TextInput: "TextInput", Icon: "Icon" }));

import { MissionControl, initialMission, type MissionEvidence, type MissionView } from "../client/mission-control";
import { OverviewPage } from "../client/overview-page";
import { SessionDirectory } from "../client/session-directory";
import { sessionEntry } from "./session-fixtures";

const colors = {
  surface0: "#ffffff", surface1: "#f4f4f4", surface2: "#e8e8e8", foreground: "#111111",
  foregroundMuted: "#555555", border: "#aaaaaa", accent: "#00803f", accentForeground: "#ffffff",
  statusSuccess: "#008000", statusWarning: "#855000", statusDanger: "#b00000",
} as never;

type El = ReactElement<Record<string, unknown>>;
function walk(node: ReactNode, out: El[] = [], strings: string[] = []): { out: El[]; strings: string[] } {
  if (Array.isArray(node)) { node.forEach((child) => walk(child, out, strings)); return { out, strings }; }
  if (typeof node === "string" || typeof node === "number") { strings.push(String(node)); return { out, strings }; }
  if (!isValidElement(node)) return { out, strings };
  const element = node as El;
  out.push(element);
  if (typeof element.type === "function") {
    walk((element.type as (props: unknown) => ReactNode)(element.props), out, strings);
  } else {
    walk(element.props.children as ReactNode, out, strings);
  }
  return { out, strings };
}
const text = (rendered: { strings: string[] }) => rendered.strings.join("");
const joined = (rendered: { strings: string[] }) => rendered.strings.join("|");
function press(rendered: { out: El[]; strings: string[] }, label: string) {
  const target = rendered.out.find((element) => (element.props.accessibilityLabel === label || element.props.label === label) && typeof element.props.onPress === "function");
  if (!target) throw new Error("Missing control " + label + " in " + joined(rendered).slice(0, 800));
  (target.props.onPress as () => void)();
}
function findControl(rendered: { out: El[]; strings: string[] }, label: string) {
  return rendered.out.find((element) => (element.props.accessibilityLabel === label || element.props.label === label) && typeof element.props.onPress === "function");
}
function control(rendered: { out: El[]; strings: string[] }, label: string) {
  const target = findControl(rendered, label);
  if (!target) throw new Error("Missing control " + label + " in " + joined(rendered).slice(0, 800));
  return target;
}
function tile(rendered: { out: El[]; strings: string[] }, name: string) {
  return rendered.out.find((element) => String(element.props.accessibilityLabel).startsWith(name + " · "));
}
const dir = (over: Partial<DirectoryState> = {}): DirectoryState => ({
  entries: [], status: "ready", live: true, lastUpdatedAt: Date.parse("2026-12-31T08:00:00Z"),
  error: null, staleReason: null, pages: 1, includeArchived: false, labelsComplete: true,
  inventoryComplete: true, directKnownThrough: null, ...over,
});
const baseRead: SourceRead = {
  source: { id: "choices", title: "Recorded decisions", kind: "decisions", path: "/configured/decisions.json", projectId: null, epic: null, workstream: null, revisionKind: "working copy" },
  status: "ready", revision: "a".repeat(64), readAt: "2026-10-01T00:00:00Z", modifiedAt: null,
  content: null, graph: null, diagnostics: [], jiraHistory: null,
  records: { teams: [], delivery: [], decisions: [] },
};
function decisionRead(decisions: Array<{ id: string; title: string; owner?: string; detail?: string; url?: string }>, over: Partial<SourceRead> = {}): SourceRead {
  return { ...baseRead, ...over, records: { teams: [], delivery: [], decisions: decisions.map((decision) => ({
    id: decision.id, title: decision.title, state: "open" as const,
    ...(decision.owner === undefined ? {} : { owner: decision.owner }),
    ...(decision.detail === undefined ? {} : { detail: decision.detail }),
    ...(decision.url === undefined ? {} : { url: decision.url }),
  })) } };
}
function goal(entry: DirectoryEntry, value: NonNullable<DirectoryEntry["goal"]>): DirectoryEntry {
  return { ...entry, goal: value };
}
function overview(reads: Record<string, SourceRead> = {}, extra: Record<string, unknown> = {}) {
  const props: Record<string, unknown> = {
    tab: "Overview", contextLabel: "All projects", colors, entries: [] as DirectoryEntry[], directory: dir(),
    sources: Object.values(reads).map((value) => value.source), reads, sourceId: null, sourceError: null,
    query: "", setQuery: vi.fn(), onSource: vi.fn(), onOpen: vi.fn(), onTab: vi.fn(), onEpicTab: vi.fn(),
    initialOffset: 0, onScroll: vi.fn(), ...extra,
  };
  return { ...props, portfolio: props.tab === "Portfolio" } as Parameters<typeof OverviewPage>[0];
}
function mission(entries: readonly DirectoryEntry[], directory: DirectoryState = dir(), extra: Record<string, unknown> = {}) {
  return <MissionControl entries={entries} directory={directory} colors={colors} onOpen={() => {}} unknown={false} wide={false} narrow={false} {...extra} />;
}

function liveRead(options: { previous?: boolean; tokens?: number } = {}) {
  const now = Date.parse("2026-12-29T11:00:00Z");
  const period = resolvePortfolioPeriod({ kind: "preset", preset: "30d" }, now, { timeZone: "Europe/Oslo" });
  const from = new Date(options.previous ? period.previous.from : period.from).toISOString();
  const to = new Date(options.previous ? period.previous.to : now).toISOString();
  const readAt = new Date(now).toISOString();
  const source = (id: string) => ({ id, status: "ready" as const, confidence: "confirmed" as const, stale: false, partial: false, asOf: readAt, checkedAt: readAt,
    coverage: { basis: "history" as const, from: "2025-01-01T00:00:00Z", to: readAt, complete: true, truncated: false, gaps: [] }, detail: null });
  const tokens = options.tokens ?? (options.previous ? 0 : 1000);
  return liveDashboardReadSchema.parse({
    schema: LIVE_DASHBOARD_SCHEMA, hostId: "host-a", readAt,
    window: { from, to, hours: Math.ceil((Date.parse(to) - Date.parse(from)) / 3600_000) },
    scope: { project: { key: "ASMA", organization: "Carasent-ASMA", site: "https://carasent.atlassian.net" } },
    sources: LIVE_DASHBOARD_SOURCE_IDS.map((id) => id === "git" || id === "usage" ? source(id) : ({ ...source(id), status: "absent", confidence: "unknown" })),
    goals: [{ id: "issue:ASMA-101", kind: "issue", key: "ASMA-101", title: "Live reader", status: "In Progress", state: "active", scope: { projectKey: "ASMA", workstream: null, epic: "ASMA-100" }, source: "issues", sourceTime: readAt, revision: null, parentGoalId: null, chatIds: [], prRefs: [] }],
    chats: [], decisions: [{ id: "dec_live_1", source: "desk", kind: "desk_takeover", title: "Takeover needed: repo#1", detail: "PR repo#1 awaits takeover", state: "open", owner: null, sourceTime: readAt, sourceRevision: null, deadlineAt: null, confidence: "confirmed", goalId: "issue:ASMA-101", goalIds: ["issue:ASMA-101"], chatId: null, chatIds: [], issueKeys: ["ASMA-101"], prRef: "repo#1" }],
    events: [], goalsTruncated: false, chatsTruncated: false, decisionsTruncated: false, eventsTruncated: false, gapsTruncated: false, gaps: [],
    delivery: { items: options.previous ? [{ id: "del-prev", ref: "repo#2", title: "Previous deploy", state: "deployed", scope: { projectKey: "ASMA", workstream: null, epic: "ASMA-100" }, goalId: "issue:ASMA-101", goalIds: ["issue:ASMA-101"], chatId: null, chatIds: [], issueKeys: ["ASMA-101"], openedAt: null, merged: { state: "merged", at: new Date(period.previous.from + 3600_000).toISOString() }, qualified: { state: "proven", at: readAt }, released: { state: "proven", at: readAt }, deployed: { state: "proven", at: new Date(period.previous.from + 7200_000).toISOString() } }] : [{ id: "del-now", ref: "repo#1", title: "Current deploy", state: "deployed", scope: { projectKey: "ASMA", workstream: null, epic: "ASMA-100" }, goalId: "issue:ASMA-101", goalIds: ["issue:ASMA-101"], chatId: null, chatIds: [], issueKeys: ["ASMA-101"], openedAt: null, merged: { state: "merged", at: new Date(now - 7200_000).toISOString() }, qualified: { state: "proven", at: readAt }, released: { state: "proven", at: readAt }, deployed: { state: "proven", at: new Date(now - 3600_000).toISOString() } }], truncated: false, records: [] },
    review: { asOf: null, items: [], truncated: false },
    desk: { available: true, asOf: readAt, stale: false, alertsAvailable: true, rows: [] },
    keeper: { available: true, startedAt: readAt, lost: false, stateTime: readAt, truncated: false, prs: [] },
    effort: {
      available: true, timed: true,
      roles: options.previous ? [] : [{ role: "Keeper", activeSeconds: 1800, tokens: 300, requests: 1, cost: 1, unpricedTokens: 0 }, { role: "PR Desk", activeSeconds: 900, tokens: 100, requests: 1, cost: 1, unpricedTokens: 0 }, { role: "Builder (SWE)", activeSeconds: 3600, tokens: 400, requests: 1, cost: 1, unpricedTokens: 0 }, { role: "No role", activeSeconds: 900, tokens: 200, requests: 1, cost: 1, unpricedTokens: 0 }],
      totals: { tokens, activeSeconds: options.previous ? 0 : 7200, requests: options.previous ? 0 : 4, cost: options.previous ? 0 : 4, unpricedTokens: 0 },
      attribution: options.previous ? [] : [{ key: "keeper", tokens: 300, activeSeconds: 1800, requests: 1, cost: 1, unpricedTokens: 0 }, { key: "pr_desk", tokens: 100, activeSeconds: 900, requests: 1, cost: 1, unpricedTokens: 0 }, { key: "unattributed", tokens: 200, activeSeconds: 900, requests: 1, cost: 1, unpricedTokens: 0 }, { key: "other", tokens: 400, activeSeconds: 3600, requests: 1, cost: 1, unpricedTokens: 0 }],
      scopes: [], scopesTruncated: false, series: [],
    },
  });
}
beforeEach(() => { model.view = null; model.other = null; });

describe("Mission Control live evidence", () => {
  it("includes a live permission update after the full read, then Mark seen clears the new count", async () => {
    let observer: { snapshot: (page: unknown) => void; update: (message: unknown) => void } | undefined;
    const makeAgent = (over: object) => ({
      agent: { id: "a", provider: "opencode/deepseek/deepseek-flash", cwd: "/tmp", workspaceId: "w", model: null,
        createdAt: "2026-01-01T00:00:00Z", updatedAt: "2026-01-01T00:00:00Z", lastUserMessageAt: null, status: "idle",
        capabilities: { supportsStreaming: true, supportsSessionPersistence: true, supportsDynamicModes: true, supportsMcpServers: true,
          supportsReasoningStream: true, supportsToolInvocations: true },
        currentModeId: null, availableModes: [], pendingPermissions: [], persistence: null, title: "Live chat",
        labels: {}, requiresAttention: false, attentionReason: null, attentionTimestamp: null, archivedAt: null, ...over },
      project: { projectKey: "p", projectName: "P", workspaceName: "W", checkout: { kind: "not_git", projectRootPath: "/tmp" } },
    });
    const first = makeAgent({});
    const page = { requestId: "r", entries: [first], pageInfo: { hasMore: false, nextCursor: null, prevCursor: null } };
    const client = {
      agents: {
        list: async (options: { subscribe?: unknown }) => options?.subscribe ? {
          ...page, subscriptionId: "s",
          subscription: {
            subscriptionId: "s", ready: Promise.resolve(page),
            subscribe: (listener: typeof observer) => { observer = listener; listener!.snapshot({ ...page, subscriptionId: "s" }); return () => {}; },
            release: async () => {},
          },
        } : page,
      },
    } as never;
    let state!: DirectoryState;
    const directory = new SessionDirectory({ client: () => client, includeArchived: false, onChange: (next) => { state = next; } });
    try {
      await directory.start();
      await vi.waitFor(() => { expect(state?.status).toBe("ready"); expect(state.live).toBe(true); expect(state.inventoryComplete).toBe(true); }, { timeout: 3000 });
      const walked = state.lastUpdatedAt!;
      await new Promise((resolve) => setTimeout(resolve, 20));
      const now = new Date(Math.max(Date.now(), walked + 60_000)).toISOString();
      const updated = makeAgent({ updatedAt: now, lastUserMessageAt: null, status: "running", requiresAttention: true,
        attentionReason: "permission", attentionTimestamp: now, pendingPermissions: [{}] });
      observer!.update({ type: "agent_update", payload: { kind: "upsert", agent: updated.agent, project: updated.project } });
      const render = () => walk(mission(state.entries, state));
      model.view = null;
      const before = render();
      expect(text(before)).toContain("Live chat");
      expect(text(before)).toContain("Needs you");
      expect(text(before)).toContain("Permission requested");
      expect(text(before)).toContain("1 recorded");
      expect(text(before)).not.toContain("0 recorded");
      expect(tile(before, "Needs you")?.props.accessibilityLabel).toBe("Needs you · 1");
      // The row strip and axis end at the live evidence instant, not the older full read.
      expect(joined(before)).toContain("latest evidence");
      press(before, "Mark seen");
      const after = render();
      expect(text(after)).toContain("0 recorded since ");
      expect(text(after)).toContain("Show full day");
      expect(findControl(after, "Mark seen")).toBeUndefined();
      // A later live change is newer than the marked instant and is counted again.
      const later = new Date(Math.max(Date.now(), Date.parse(now) + 60_000)).toISOString();
      const next = makeAgent({ updatedAt: later, lastUserMessageAt: null, status: "running", requiresAttention: true,
        attentionReason: "permission", attentionTimestamp: later, pendingPermissions: [{}] });
      observer!.update({ type: "agent_update", payload: { kind: "upsert", agent: next.agent, project: next.project } });
      const again = render();
      expect(text(again)).toContain("1 recorded since ");
    } finally {
      await directory.dispose();
    }
  });

  it("keeps Mark seen available alongside Show more events", () => {
    const entries = [1, 2, 3, 4, 5].map((id) => ({
      ...sessionEntry("event-" + id, { title: "Event chat " + id, createdAt: "2026-12-31T07:0" + id + ":00Z", updatedAt: "2026-12-31T07:0" + id + ":00Z" }),
    }));
    const rendered = walk(mission(entries, dir(), { initial: { ...initialMission, eventLimit: 3 } }));
    expect(text(rendered)).toContain("5 recorded");
    expect(findControl(rendered, "Show more events · 2")).toBeDefined();
    expect(findControl(rendered, "Mark seen")).toBeDefined();
  });

  it("reports finished unread as Turn finished and keeps At risk for failures only", () => {
    const entries = [
      sessionEntry("done", { title: "Finished chat", requiresAttention: true, attentionReason: "finished" }),
      sessionEntry("failed", { title: "Failed chat", status: "error", requiresAttention: true, attentionReason: "error" }),
    ];
    const rendered = walk(mission(entries));
    expect(tile(rendered, "At risk")?.props.accessibilityLabel).toBe("At risk · 1");
    expect(tile(rendered, "Needs you")?.props.accessibilityLabel).toBe("Needs you · 0");
    const rows = rendered.out.filter((element) => element.props.accessibilityRole === "button" && String(element.props.accessibilityLabel).includes("Finished chat"));
    expect(rows).toHaveLength(1);
    expect(String(rows[0]!.props.accessibilityLabel)).toContain("Turn finished");
    expect(String(rows[0]!.props.accessibilityLabel)).not.toContain("At risk");
    expect(text(rendered)).toContain("Turn finished");
    const failed = rendered.out.find((element) => element.props.accessibilityRole === "button" && String(element.props.accessibilityLabel).includes("Failed chat"));
    expect(String(failed!.props.accessibilityLabel)).toContain("At risk");
  });

  it("shows goal status, roles, waits and wait navigation in Mission Control", () => {
    const lead = sessionEntry("lead", { title: "Some chat", status: "idle", updatedAt: "2026-12-31T07:50:00Z", labels: { role: "LSA" } });
    const waiter = goal(sessionEntry("waiter", { title: "Waiting chat", updatedAt: "2026-12-31T07:40:00Z", labels: { role: "LSA" } }), {
      label: "Goal · Waiting for QA · ASMA-2", question: false, proposal: false,
      waitingFor: { from: "ASMA-1 · lead", key: "ASMA-2", owner: "lead", name: "Lead goal" },
    });
    const paused = goal(lead, { label: "Goal · Paused by you", question: false, proposal: false });
    const onOpen = vi.fn();
    const rendered = walk(<OverviewPage {...overview({}, { entries: [paused, waiter], onOpen, capacity: "CAPACITY PANEL", desk: "DESK PANEL" })} />);
    const body = joined(rendered);
    expect(text(rendered)).toContain("Lead chats");
    expect(text(rendered)).toContain("Paused by you");
    expect(text(rendered)).toContain("Waiting on other chats");
    expect(text(rendered)).toContain("ASMA-2");
    expect(body.indexOf("Waiting on other chats")).toBeLessThan(body.indexOf("Lead chats"));
    expect(body.indexOf("Waiting on other chats")).toBeLessThan(body.indexOf("Recorded events"));
    expect(text(rendered)).not.toContain("CAPACITY PANEL");
    expect(text(rendered)).not.toContain("DESK PANEL");
    const row = rendered.out.find((element) => element.props.accessibilityRole === "button" && String(element.props.accessibilityLabel).includes("Some chat"));
    expect(String(row!.props.accessibilityLabel)).toContain("Goal · Paused by you");
    press(rendered, "Open ASMA-1 · lead");
    expect(onOpen).toHaveBeenLastCalledWith(waiter);
    press(rendered, "Open ASMA-2 for ASMA-1 · lead");
    expect(onOpen).toHaveBeenLastCalledWith(paused);
    expect(rendered.out.filter((element) => element.props.testID === "goal-waits")).toHaveLength(1);
  });

  it("treats running background work as Running in the rendered rows", () => {
    const entries = [
      sessionEntry("bg", { title: "Background chat", backgroundWork: { count: 2, runningCount: 2 }, updatedAt: "2026-12-31T07:30:00Z" }),
      sessionEntry("heartbeat", { title: "Heartbeat chat", backgroundWork: { count: 1, runningCount: 0 }, updatedAt: "2026-12-31T07:20:00Z" }),
    ];
    const rendered = walk(mission(entries));
    const bg = rendered.out.find((element) => element.props.accessibilityRole === "button" && String(element.props.accessibilityLabel).includes("Background chat"));
    expect(String(bg!.props.accessibilityLabel)).toContain("Running");
    const heartbeat = rendered.out.find((element) => element.props.accessibilityRole === "button" && String(element.props.accessibilityLabel).includes("Heartbeat chat"));
    expect(String(heartbeat!.props.accessibilityLabel)).toContain("Quiet");
  });

  it("ranks the newest chat first so it is not hidden behind More groups", () => {
    const entries = ["a", "b", "c", "d", "e", "f", "z-newest"].map((id) => sessionEntry(id, {
      title: "Chat " + id, status: "running",
      updatedAt: id === "z-newest" ? "2026-12-31T07:55:00Z" : "2026-12-30T00:00:00Z",
    }));
    const rendered = walk(mission(entries));
    const labels = rendered.out.filter((element) => element.props.accessibilityRole === "button" && /^Chat /.test(String(element.props.accessibilityLabel))).map((element) => String(element.props.accessibilityLabel));
    expect(labels.some((label) => label.startsWith("Chat z-newest ·"))).toBe(true);
    expect(control(rendered, "More groups · 2")).toBeDefined();
    expect(labels).toHaveLength(5);
    expect(text(rendered)).toContain("Chat z-newest");
    press(rendered, "More groups · 2");
    const more = walk(mission(entries));
    expect(more.out.filter((element) => element.props.accessibilityRole === "button" && /^Chat /.test(String(element.props.accessibilityLabel)))).toHaveLength(7);
  });

  it("filters and expands threads, opening the chosen member rather than the root", () => {
    const lead = sessionEntry("lead", { title: "Lead chat", status: "running", updatedAt: "2026-12-31T07:30:00Z" });
    const child: DirectoryEntry = { ...sessionEntry("child", { title: "Child chat", pendingPermissionCount: 1, updatedAt: "2026-12-31T07:35:00Z" }), parentAgentId: "lead" };
    const other = sessionEntry("other", { title: "Other running chat", status: "running", updatedAt: "2026-12-31T07:20:00Z" });
    const onOpen = vi.fn();
    model.view = null;
    const element = () => mission([lead, child, other], dir(), { onOpen });
    const initial = walk(element());
    expect(text(initial)).toContain("Lead chat");
    expect(text(initial)).toContain("Other running chat");
    press(initial, "Needs you · 1");
    const filtered = walk(element());
    expect(filtered.out.find((node) => node.props.accessibilityRole === "header" && node.props.children === "Needs you")).toBeDefined();
    expect(text(filtered)).toContain("Lead chat");
    expect(text(filtered)).not.toContain("Other running chat");
    press(filtered, "At risk · 0");
    const empty = walk(element());
    expect(text(empty)).toContain("Show all groups");
    press(empty, "Show all groups");
    const all = walk(element());
    const row = all.out.find((node) => node.props.accessibilityRole === "button" && String(node.props.accessibilityLabel).startsWith("Lead chat ·"));
    expect(row).toBeDefined();
    (row!.props.onPress as () => void)();
    const open = walk(element());
    expect(findControl(open, "Open chat Child chat")).toBeDefined();
    press(open, "Open chat Child chat");
    expect(onOpen).toHaveBeenCalledWith(child);
    expect(onOpen).not.toHaveBeenCalledWith(lead);
  });

  it("keeps unknown and partial inventory honest without leaking host chats", () => {
    const secret = sessionEntry("secret", { title: "Hidden host chat", pendingPermissionCount: 1 });
    const unknown = walk(mission([secret], dir(), { unknown: true }));
    expect(text(unknown)).toContain("Session labels unavailable for this scope.");
    expect(text(unknown)).not.toContain("Hidden host chat");
    expect(tile(unknown, "Needs you")).toBeUndefined();

    const scoped = overview({}, { entries: [secret], epicScoped: true, scoped: true,
      directory: dir({ labelsComplete: false }), onOpen: vi.fn() });
    const scopedTree = walk(<OverviewPage {...scoped} />);
    expect(text(scopedTree)).toContain("Session labels unavailable for this scope.");
    expect(text(scopedTree)).not.toContain("Hidden host chat");
    expect(String(scopedTree.out.find((node) => node.props.testID === "overview-meta")!.props.accessibilityLabel)).toContain("Sessions in this scope: unknown");

    const partial = walk(mission([{ ...sessionEntry("busy", { title: "Busy chat", pendingPermissionCount: 1 }), attentionTimestamp: "2026-12-31T07:59:00Z" }],
      dir({ inventoryComplete: false })));
    expect(text(partial)).toContain("1+");
    expect(text(partial)).toContain("partial");
    expect(tile(partial, "Needs you")?.props.accessibilityLabel).toBe("Needs you · 1+");
    expect(findControl(partial, "Mark seen")).toBeUndefined();
  });

  it("keeps unsupported Advanced and Stale evidence unknown and only marks evidenced chats", () => {
    const entries = [
      sessionEntry("adv", { title: "Advanced chat", updatedAt: "2026-12-31T07:30:00Z" }),
      sessionEntry("plain", { title: "Plain chat", updatedAt: "2026-12-31T07:20:00Z" }),
    ];
    const unknown = walk(mission(entries));
    expect(tile(unknown, "Advanced")?.props.accessibilityLabel).toBe("Advanced · Unknown");
    expect(tile(unknown, "Stale")?.props.accessibilityLabel).toBe("Stale · Unknown");
    const evidence: MissionEvidence = { advanced: new Set(["adv"]) };
    const evidenced = walk(mission(entries, dir(), { evidence }));
    expect(tile(evidenced, "Advanced")?.props.accessibilityLabel).toBe("Advanced · 1");
    expect(tile(evidenced, "Stale")?.props.accessibilityLabel).toBe("Stale · Unknown");
    const plain = evidenced.out.find((node) => node.props.accessibilityRole === "button" && String(node.props.accessibilityLabel).startsWith("Plain chat ·"));
    expect(String(plain!.props.accessibilityLabel)).not.toContain("Advanced");
    const adv = evidenced.out.find((node) => node.props.accessibilityRole === "button" && String(node.props.accessibilityLabel).startsWith("Advanced chat ·"));
    expect(String(adv!.props.accessibilityLabel)).toContain("Advanced");
  });
});

describe("Mission Control priority and Portfolio reports", () => {
  it("shows a live permission and a captured decision together with source age and safe navigation", () => {
    const permission = sessionEntry("perm", { title: "Blocked agent", pendingPermissionCount: 1, attentionReason: "permission", updatedAt: "2026-12-31T07:50:00Z" });
    // A goal question sorts after a pending permission even when it comes first in the directory.
    const asked = goal(sessionEntry("ask", { title: "Asked chat", updatedAt: "2026-12-31T07:55:00Z" }),
      { label: "Goal · Needs answer", question: true, proposal: false });
    const reads = { choices: decisionRead([
      { id: "1", title: "Old captured question", owner: "Operator", detail: "Review both routes", url: "https://example.org/request" },
      { id: "2", title: "Second question" },
    ]) };
    const onOpen = vi.fn(), onExternalLink = vi.fn(), onTab = vi.fn();
    const rendered = walk(<OverviewPage {...overview(reads, { entries: [asked, permission], onOpen, onExternalLink, onTab })} />);
    const body = text(rendered);
    for (const expected of ["Permission requested", "Blocked agent", "1 more waiting in Inbox", "Operator", "Old captured question", "Review both routes", "Deadline unknown", "Source read"]) expect(body).toContain(expected);
    expect(rendered.out.find((node) => node.props.accessibilityLabel === "Source read 2026-10-01T00:00:00Z")).toBeDefined();
    expect(rendered.out.filter((node) => node.props.testID === "mission-priority")).toHaveLength(1);
    const at = (predicate: (node: El) => boolean) => rendered.out.findIndex(predicate);
    const titleIndex = at((node) => node.props.accessibilityRole === "header" && node.props.children === "Mission Control");
    const scopeIndex = at((node) => node.props.children === "All projects");
    const priorityIndex = at((node) => node.props.testID === "mission-priority");
    const metaIndex = at((node) => node.props.testID === "overview-meta");
    const tileIndex = at((node) => String(node.props.accessibilityLabel).startsWith("Needs you · "));
    expect(titleIndex).toBeGreaterThan(-1);
    expect(scopeIndex).toBeGreaterThan(-1);
    expect(titleIndex).toBeLessThan(scopeIndex);
    expect(scopeIndex).toBeLessThan(priorityIndex);
    expect(priorityIndex).toBeLessThan(metaIndex);
    expect(metaIndex).toBeLessThan(tileIndex);
    const permissionIndex = rendered.out.findIndex((node) => node.props.accessibilityLabel === "Open session waiting for input: Blocked agent");
    const decisionIndex = rendered.out.findIndex((node) => node.props.accessibilityLabel === "Open decision source: Old captured question");
    expect(permissionIndex).toBeGreaterThan(-1);
    expect(permissionIndex).toBeLessThan(decisionIndex);
    const permissionTitleIndex = rendered.out.findIndex((node) => node.props.children === "Blocked agent");
    const decisionTitleIndex = rendered.out.findIndex((node) => node.props.children === "Old captured question");
    expect(permissionTitleIndex).toBeGreaterThan(-1);
    expect(decisionTitleIndex).toBeGreaterThan(-1);
    expect(permissionIndex).toBeLessThan(permissionTitleIndex);
    expect(decisionIndex).toBeLessThan(decisionTitleIndex);
    press(rendered, "Open session waiting for input: Blocked agent");
    expect(onOpen).toHaveBeenCalledWith(permission);
    press(rendered, "Open decision source: Old captured question");
    expect(onExternalLink).toHaveBeenCalledWith("https://example.org/request");
    press(rendered, "1 more");
    expect(onTab).toHaveBeenCalledWith("Decisions");
  });

  it("keeps the priority card once before meta and counts through populated, empty and unknown paths", () => {
    const permission = sessionEntry("perm", { title: "Blocked agent", pendingPermissionCount: 1, attentionReason: "permission", updatedAt: "2026-12-31T07:50:00Z" });
    const reads = { choices: decisionRead([{ id: "1", title: "Old captured question", owner: "Operator" }]) };
    const paths = [
      { name: "populated", entries: [permission] as DirectoryEntry[], extra: {}, message: null as string | null },
      { name: "empty", entries: [] as DirectoryEntry[], extra: {}, message: "No current chats." },
      { name: "unknown", entries: [permission] as DirectoryEntry[], extra: { epicScoped: true, scoped: true, directory: dir({ labelsComplete: false }) }, message: "Session labels unavailable for this scope." },
    ];
    for (const path of paths) {
      const rendered = walk(<OverviewPage {...overview(reads, { entries: path.entries, ...path.extra })} />);
      expect(rendered.out.filter((node) => node.props.testID === "mission-priority"), path.name).toHaveLength(1);
      expect(rendered.out.filter((node) => node.props.testID === "goal-waits"), path.name).toHaveLength(0);
      const at = (predicate: (node: El) => boolean) => rendered.out.findIndex(predicate);
      const titleIndex = at((node) => node.props.accessibilityRole === "header" && node.props.children === "Mission Control");
      const scopeIndex = at((node) => node.props.children === "All projects");
      const priorityIndex = at((node) => node.props.testID === "mission-priority");
      const metaIndex = at((node) => node.props.testID === "overview-meta");
      const tileIndex = at((node) => String(node.props.accessibilityLabel).startsWith("Needs you · "));
      expect(titleIndex, path.name).toBeGreaterThan(-1);
      expect(scopeIndex, path.name).toBeGreaterThan(-1);
      expect(priorityIndex, path.name).toBeGreaterThan(-1);
      expect(metaIndex, path.name).toBeGreaterThan(-1);
      expect(titleIndex, path.name).toBeLessThan(scopeIndex);
      expect(scopeIndex, path.name).toBeLessThan(priorityIndex);
      expect(priorityIndex, path.name).toBeLessThan(metaIndex);
      if (path.name === "populated") {
        expect(tileIndex, path.name).toBeGreaterThan(metaIndex);
        expect(text(rendered)).toContain("Blocked agent");
      } else {
        expect(tileIndex, path.name).toBe(-1);
        expect(text(rendered)).toContain(path.message!);
      }
      expect(text(rendered)).toContain("Old captured question");
      if (path.name === "unknown") expect(text(rendered)).not.toContain("Blocked agent");
    }
  });

  it("ranks a pending permission before a goal question before another input request", () => {
    const permission = sessionEntry("perm", { title: "Blocked agent", pendingPermissionCount: 1, attentionReason: "permission", updatedAt: "2026-12-31T07:50:00Z" });
    const asked = goal(sessionEntry("ask", { title: "Asked chat", updatedAt: "2026-12-31T07:55:00Z" }),
      { label: "Goal · Needs answer", question: true, proposal: false });
    const other = sessionEntry("other", { title: "Other request", needsInput: true, updatedAt: "2026-12-31T07:56:00Z" });
    const firstPriority = (entries: DirectoryEntry[]) => {
      const rendered = walk(<OverviewPage {...overview({}, { entries })} />);
      expect(rendered.out.filter((node) => node.props.testID === "mission-priority")).toHaveLength(1);
      const control = rendered.out.find((node) => node.props.accessibilityRole === "button" && /^Open session waiting for input: /.test(String(node.props.accessibilityLabel)));
      return { label: String(control?.props.accessibilityLabel), body: text(rendered) };
    };
    const all = firstPriority([other, asked, permission]);
    expect(all.label).toBe("Open session waiting for input: Blocked agent");
    expect(all.body).toContain("Permission requested");
    expect(all.body).toContain("2 more waiting in Inbox");
    const question = firstPriority([other, asked]);
    expect(question.label).toBe("Open session waiting for input: Asked chat");
    expect(question.body).toContain("Goal · Needs answer");
    expect(question.body).toContain("1 more waiting in Inbox");
    const request = firstPriority([other]);
    expect(request.label).toBe("Open session waiting for input: Other request");
    expect(request.body).toContain("Input requested");
  });

  it("falls back to Decisions without opening unsafe decision links", () => {
    const unsafe = decisionRead([{ id: "1", title: "Unsafe question", owner: "Operator", url: "javascript:alert(1)" }]);
    const onExternalLink = vi.fn(), onTab = vi.fn();
    const rendered = walk(<OverviewPage {...overview({ choices: unsafe }, { onExternalLink, onTab })} />);
    expect(text(rendered)).toContain("Unsafe question");
    expect(findControl(rendered, "Open decision source: Unsafe question")).toBeUndefined();
    expect(findControl(rendered, "Review decisions")).toBeDefined();
    press(rendered, "Review decisions");
    expect(onExternalLink).not.toHaveBeenCalled();
    expect(onTab).toHaveBeenCalledWith("Decisions");
    const http = decisionRead([{ id: "1", title: "Plain HTTP", url: "http://example.org/request" }]);
    const httpTree = walk(<OverviewPage {...overview({ choices: http }, { onExternalLink: vi.fn(), onTab })} />);
    expect(findControl(httpTree, "Open decision source: Plain HTTP")).toBeUndefined();
    expect(findControl(httpTree, "Review decisions")).toBeDefined();
    const credentials = decisionRead([{ id: "1", title: "Credentials URL", url: "https://user:secret@example.org/request" }]);
    const credentialsTree = walk(<OverviewPage {...overview({ choices: credentials }, { onExternalLink: vi.fn(), onTab })} />);
    expect(findControl(credentialsTree, "Open decision source: Credentials URL")).toBeUndefined();
    expect(findControl(credentialsTree, "Review decisions")).toBeDefined();
  });

  it("puts Delivery, Capacity & cost and Effort & effectiveness qualified inside Portfolio and keeps existing tools", () => {
    const entries = [sessionEntry("epic", { title: "Epic session", labels: { epic: "ASMA-1" } })];
    const onTab = vi.fn();
    const props = overview({}, { tab: "Portfolio", entries, onTab,
      directory: dir({ labelsComplete: true, inventoryComplete: true }),
      capacity: "CAPACITY PANEL", desk: "DESK PANEL" });
    const rendered = walk(<OverviewPage {...props} />);
    const body = text(rendered);
    for (const expected of ["Portfolio", "Delivery", "Capacity & cost", "Effort & effectiveness", "DESK PANEL", "Sessions by project", "Inbox · 0", "Decisions · Not captured", "Delivery evidence", "Tokenomics role usage"]) expect(body).toContain(expected);
    expect(body).not.toContain("CAPACITY PANEL");
    expect(rendered.out.find((node) => node.props.accessibilityLabel === "Portfolio views")).toBeDefined();
    expect(findControl(rendered, "Delivery")?.props.selected).toBe(true);
    expect(findControl(rendered, "Capacity & cost")?.props.selected).toBe(false);
    expect(findControl(rendered, "Effort & effectiveness")?.props.selected).toBe(false);
    press(rendered, "Open inbox"); expect(onTab).toHaveBeenCalledWith("Inbox");
    press(rendered, "Open decisions"); expect(onTab).toHaveBeenCalledWith("Decisions");
    press(rendered, "Open Tokenomics role usage"); expect(onTab).toHaveBeenCalledWith("Tokenomics");
    press(rendered, "Delivery evidence"); expect(onTab).toHaveBeenCalledWith("Delivery");

    const capacity = walk(<OverviewPage {...overview({}, { tab: "Portfolio", entries, initialPortfolioView: { tab: "capacity" }, capacity: "CAPACITY PANEL", desk: "DESK PANEL" })} />);
    expect(text(capacity)).toContain("CAPACITY PANEL");
    expect(text(capacity)).not.toContain("DESK PANEL");
    expect(findControl(capacity, "Capacity & cost")?.props.selected).toBe(true);

    const effort = walk(<OverviewPage {...overview({}, { tab: "Portfolio", entries, initialPortfolioView: { tab: "effort" }, liveEvidence: null, liveError: "Read failed" })} />);
    expect(text(effort)).toContain("Effort & effectiveness");
    expect(text(effort)).toContain("Read failed");
    expect(findControl(effort, "Effort & effectiveness")?.props.selected).toBe(true);

    const missionTree = walk(<OverviewPage {...overview({}, { entries, capacity: "CAPACITY PANEL", desk: "DESK PANEL" })} />);
    expect(text(missionTree)).not.toContain("CAPACITY PANEL");
    expect(text(missionTree)).not.toContain("DESK PANEL");
    expect(findControl(missionTree, "Open inbox")).toBeUndefined();
    expect(findControl(missionTree, "Epic portfolio")).toBeUndefined();
    expect(text(missionTree)).toContain("Keeper · Unknown");
    expect(text(missionTree)).not.toContain("Sessions by project");
  });

  it("applies the saved project limit on Portfolio and keeps the epic filter", () => {
    const entries = [1, 2, 3, 4].map((id) => sessionEntry(String(id), { projectName: "Project " + id, projectKey: String(id), labels: { epic: "ASMA-" + id } }));
    const props = overview({}, { tab: "Portfolio", entries, initialProjectLimit: 2, query: "review",
      directory: dir({ labelsComplete: true }) });
    const rendered = walk(<OverviewPage {...props} />);
    const projects = rendered.out.find((node) => node.props.testID === "overview-projects")!;
    const projectText = text(walk(projects));
    expect(projectText).toContain("Project 2");
    expect(projectText).not.toContain("Project 3");
    expect(projectText).toContain("Show more projects · 2 remaining");
    const review = rendered.out.find((node) => String(node.props.accessibilityLabel).startsWith("Needs attention: "));
    expect(review?.props.accessibilityState).toEqual({ selected: true });
  });
  it("wires live reader evidence into Portfolio Effort and Delivery with the selected period", () => {
    const current = liveRead();
    const previous = liveRead({ previous: true });
    const effort = walk(<OverviewPage {...overview({}, { tab: "Portfolio", initialPortfolioView: { tab: "effort" }, liveEvidence: current, previousLiveEvidence: previous, liveLoading: false, portfolioNow: Date.parse("2026-12-29T11:00:00Z"), portfolioTimeZone: "Europe/Oslo" })} />);
    const effortText = text(effort);
    expect(effortText).toContain("Effort & effectiveness");
    expect(effortText).toContain("Attribution unknown: 200 tokens (20%)");
    expect(effortText).toContain("1,000 tokens");
    expect(effortText).toContain("New vs empty previous period");
    expect(effortText).toContain("Keeper");
    expect(effortText).toContain("PR Desk");
    const delivery = walk(<OverviewPage {...overview({}, { tab: "Portfolio", liveEvidence: current, previousLiveEvidence: previous, liveLoading: false, portfolioNow: Date.parse("2026-12-29T11:00:00Z"), portfolioTimeZone: "Europe/Oslo" })} />);
    const deliveryText = text(delivery);
    expect(deliveryText).toContain("Where work stands");
    expect(deliveryText).toContain("Verified deployments");
    expect(deliveryText).toContain("All work");
    expect(deliveryText).toContain("1 vs 1 previously");
    expect(deliveryText).toContain("Current period in progress");
    expect(deliveryText).toContain("Live reader");
  });

  it("sizes the All control and status tiles so enlarged text does not break words", () => {
    const entries = [1, 2].map((id) => sessionEntry(String(id), { title: "Chat " + id, status: "idle" }));
    const rendered = walk(mission(entries));
    const tiles = ["Needs you", "At risk", "Advanced", "Stale"].map((name) => tile(rendered, name)!);
    for (const element of tiles) {
      const style = element.props.style as Record<string, unknown>;
      expect(style.flexGrow).toBe(0);
      expect(style.flexShrink).toBe(0);
    }
    const all = rendered.out.find((element) => element.props.accessibilityRole === "button" && text(walk(element)) === "All 2");
    expect(all).toBeDefined();
    const style = all!.props.style as Record<string, unknown>;
    expect(style.minWidth as number).toBeGreaterThanOrEqual(44);
    expect(style.minHeight as number).toBeGreaterThanOrEqual(44);
  });
});

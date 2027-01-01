import { randomUUID } from "node:crypto";
import { chmodSync, mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setImmediate } from "node:timers/promises";
import { afterEach, describe, expect, it, vi } from "vitest";
import { attachedTicket } from "../server/team-runs";
import { byTicket, directChildren, ticketRole, type Observation } from "../server/ticket-teams";
import type { Scope } from "../server/team-placement";
import type { Specialist, TeamRun } from "../shared/team-runs";

const search = vi.hoisted(() => vi.fn());
vi.mock("../server/session-create", async importOriginal => ({
  ...await importOriginal<typeof import("../server/session-create")>(), runJiraSearch: search,
}));
const roots: string[] = [];
afterEach(() => {
  vi.useRealTimers();
  search.mockReset();
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});

const scope = (): Scope => ({
  serverId: "host", lead: randomUUID(), workspaceId: "desk", nativeProject: "desk-project", project: "DEMO",
});
function observation(ticket: string, role: string, created: number, state: Specialist["state"] = "idle"): Observation {
  const agentId = randomUUID();
  return { ticket, created, slot: {
    id: "native-" + agentId, caption: "Task " + created, agentId, model: null, state, role, detail: "Fixture",
  } };
}

describe("Native ticket discovery", () => {
  it("accepts consistent aliases and requires one exact project ticket and role", () => {
    const read = (labels: Record<string, string | undefined>) => ticketRole({ labels } as Parameters<typeof ticketRole>[0], "DEMO");
    const expected = { ticket: "DEMO-2", role: "REV A" };
    expect(read({ task: " demo-2 ", role: " rev a " })).toEqual(expected);
    expect(read({ "jira.issue": "DEMO-2", "kontor.role": "Rev A" })).toEqual(expected);
    expect(read({ "asma.task": "demo-2", role: "REV A" })).toEqual(expected);
    expect(read({ task: "DEMO-2", "jira.issue": "demo-2", role: "Rev A", "kontor.role": "REV A" })).toEqual(expected);
    for (const patch of [
      { "jira.issue": "DEMO-3" }, { "asma.task": "OTHER-1" }, { "kontor.role": "QA" },
      { task: "DEMO-0" }, { task: "OTHER-2" }, { task: "DEMO-2 notes" }, { task: "" },
      { role: "" }, { role: "A\nB" }, { role: "A".repeat(65) },
    ]) expect(read({ task: "DEMO-2", role: "REV A", ...patch })).toBeNull();
    expect(read({ title: "DEMO-2", role: "SWE" })).toBeNull();
  });

  it("uses the exact lead on each page and deduplicates by native session", async () => {
    const lead = randomUUID();
    const ids = Array.from({ length: 201 }, () => randomUUID());
    const entries = ids.map(id => ({ agent: { id } }));
    const list = vi.fn()
      .mockResolvedValueOnce({ entries: entries.slice(0, 200), pageInfo: { hasMore: true, nextCursor: "two" } })
      .mockResolvedValueOnce({ entries: entries.slice(199), pageInfo: { hasMore: false } });
    const children = await directChildren({ agents: { list } } as unknown as Parameters<typeof directChildren>[0], lead);
    const filter = { labels: { "paseo.parent-agent-id": lead }, includeArchived: false, includeBackground: true };
    expect(list.mock.calls).toEqual([[{ filter, page: { limit: 200 } }], [{ filter, page: { limit: 200, cursor: "two" } }]]);
    expect([...children.keys()]).toEqual(ids);
  });

  it("never returns a partial walk for a missing cursor, repeated cursor or page failure", async () => {
    const page = (nextCursor?: string) => ({ entries: [{ agent: { id: "one" } }], pageInfo: { hasMore: true, nextCursor } });
    for (const next of [undefined, "again", "offline"]) {
      const list = vi.fn().mockResolvedValueOnce(page("again"));
      if (next === "offline") list.mockRejectedValueOnce(new Error("Offline"));
      else list.mockResolvedValueOnce(page(next));
      list.mockResolvedValueOnce({ entries: [], pageInfo: { hasMore: false } });
      await expect(directChildren({ agents: { list } } as unknown as Parameters<typeof directChildren>[0], "lead")).rejects.toThrow();
      expect(list).toHaveBeenCalledTimes(2);
    }
  });
});

describe("Read-only ticket presentation", () => {
  it("groups 14 distinct sessions under three keys and preserves duplicate and custom roles in a stable order", () => {
    const s = scope();
    const found = [
      ...["QA", "SWE", "SA"].map((role, i) => observation("DEMO-1", role, i)),
      ...["SWE", "AUD", "SA", "QA", "UX"].map((role, i) => observation("DEMO-2", role, i)),
      ...["QA", "SWE", "SA", "SWE", "QA", "UX"].map((role, i) => observation("DEMO-3", role, i, i === 3 ? "working" : "idle")),
    ];
    const runs = byTicket(s, [], [...found].reverse(), false);
    expect(runs.map(r => [r.ticket, r.slots.length])).toEqual([["DEMO-3", 6], ["DEMO-1", 3], ["DEMO-2", 5]]);
    expect(runs[0]!.slots.map(v => v.role)).toEqual(["SA", "SWE", "SWE", "QA", "QA", "UX"]);
    expect(runs[0]!.slots.filter(v => v.role === "SWE").map(v => v.caption)).toEqual(["Task 1", "Task 3"]);
    expect(runs.every(r => r.decision === null && r.revision === 0 && r.title === null)).toBe(true);
    expect(new Set(runs.flatMap(r => r.slots.map(v => v.agentId))).size).toBe(14);
    expect(new Set(runs.map(r => r.id)).size).toBe(3);
    expect(byTicket(s, [], found, false)).toEqual(runs);
    const tied = [observation("DEMO-1", "QA", 0), observation("DEMO-1", "QA", 0)];
    expect(byTicket(s, [], [...tied].reverse(), false)).toEqual(byTicket(s, [], [...tied], false));
    expect(search).not.toHaveBeenCalled();
    for (const patch of [{ serverId: "other" }, { lead: randomUUID() }, { workspaceId: "other" }, { nativeProject: "other" }])
      expect(byTicket({ ...s, ...patch }, [], found, false)[0]!.id).not.toBe(runs[0]!.id);
  });

  it("preserves the actual decision owner and unknown slots while combining placed and observed sessions", () => {
    const s = scope(), ticket = "DEMO-2";
    const first: TeamRun = {
      id: "a", ticket, title: "Ticket", template: "A", templateId: "one", templateRevision: "1", revision: 99, started: 1, decision: null,
      slots: [{ id: "check", role: "QA", state: "unknown", agentId: null, detail: "Missing", model: null }],
    };
    const second: TeamRun = {
      ...first, id: "z", template: "B", templateId: "two", revision: 3,
      slots: [{ ...observation(ticket, "QA", 2).slot, id: "check" }],
      decision: { goalId: "goal", version: 7, slot: "check", question: "Where?", kind: "Product", why: "Access",
        options: [{ label: "Here", consequence: "Local" }, { label: "There", consequence: "Shared" }], recommended: 0, reason: "Offline" },
    };
    const placed = [first, second], before = structuredClone(placed);
    const runs = byTicket(s, placed, [observation("DEMO-1", "SWE", 3, "working"), observation(ticket, "SWE", 4)], false);
    expect(placed).toEqual(before);
    expect(runs).toHaveLength(2);
    const team = runs[0]!;
    expect(team.groupedRunIds).toEqual(["z", "a"]);
    expect(team).toMatchObject({ id: second.id, ticket, revision: 3, template: "Multiple templates", decision: before[1]!.decision });
    expect(team.slots.map(v => v.state)).toEqual(["idle", "idle", "unknown"]);
    expect(team.slots.find(v => v.id === team.decision!.slot)?.agentId).toBe(second.slots[0]!.agentId);
    expect(new Set(team.slots.map(v => v.id)).size).toBe(3);
    expect(team.slots[2]!.caption).toBe("check");
  });

  it("loads at most three titles concurrently, matches exact keys and separates scopes and expiry", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    const now = Date.now(), s = scope();
    const found = [1, 2, 3, 4].map(i => observation("DEMO-" + i, "QA", i));
    search.mockImplementation(async ({ query }) => ({ issues: [
      { key: "OTHER-1", summary: "Different" }, { key: query, summary: "Title " + query },
    ] }));
    const read = (open: boolean) => byTicket(s, [], [...found], open).map(r => r.title);
    expect(read(false)).toEqual([null, null, null, null]);
    expect(search).not.toHaveBeenCalled();
    read(true); read(true);
    expect(search).toHaveBeenCalledTimes(3);
    expect(search).toHaveBeenCalledWith({ query: "DEMO-1", openOnly: false, issueClass: null });
    await setImmediate();
    expect(read(true)).toEqual(["Title DEMO-1", "Title DEMO-2", "Title DEMO-3", null]);
    await setImmediate();
    expect(read(false)[3]).toBe("Title DEMO-4");
    expect(search).toHaveBeenCalledTimes(4);
    expect(byTicket({ ...s, lead: randomUUID() }, [], found, false)[0]!.title).toBeNull();
    vi.setSystemTime(now + 600_001);
    expect(read(false)[0]).toBeNull();
    expect(search).toHaveBeenCalledTimes(4);
  });

  it("falls back to a key on Jira failure without retrying on every poll", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    const now = Date.now(), s = scope(), found = [observation("DEMO-1", "QA", 1)];
    search.mockRejectedValueOnce(new Error("Offline")).mockResolvedValue({ issues: [{ key: "DEMO-1", summary: "Recovered" }] });
    byTicket(s, [], found, true);
    byTicket(s, [], found, true);
    await setImmediate();
    expect(byTicket(s, [], found, true)[0]!.title).toBeNull();
    expect(search).toHaveBeenCalledTimes(1);
    vi.setSystemTime(now + 60_001);
    byTicket(s, [], found, true);
    await setImmediate();
    expect(byTicket(s, [], found, false)[0]!.title).toBe("Recovered");
    expect(search).toHaveBeenCalledTimes(2);
  });
});

function attachment() {
  const s = scope(), ticket = "DEMO-2", epic = "DEMO-1";
  const base = realpathSync(mkdtempSync(join(tmpdir(), "attached-ticket-")));
  roots.push(base);
  const root = join(base, "projects"), link = join(base, "relocated"), dir = join(root, epic);
  mkdirSync(dir, { recursive: true, mode: 0o700 });
  symlinkSync(root, link);
  const workspace = {
    projectRootPath: dir, projectDisplayName: "ESW • " + epic, name: "TSW • " + ticket,
    workspaceDirectory: join(base, "independent-worktree"), parentWorkspaceId: s.workspaceId,
  };
  const verify = (patch: object = {}, key = ticket) =>
    attachedTicket(link, { ...workspace, ...patch } as unknown as Parameters<typeof attachedTicket>[1], s, key);
  return { base, root, link, dir, epic, verify };
}

describe("Native ticket workspace attachment", () => {
  it("allows a relocated root and requires matching desk, project, epic and exact TSW or ASW ticket", () => {
    const { verify, link, epic, root } = attachment();
    expect(verify()).toBe(true);
    expect(verify({ projectRootPath: join(link, epic), title: "ASW • DEMO-2 • QA" })).toBe(true);
    expect(verify({ projectCustomName: "ESW • " + epic, title: "ASW • DEMO-2" })).toBe(true);
    for (const patch of [
      { parentWorkspaceId: "other" }, { parentWorkspaceId: undefined }, { projectCustomName: "ESW • DEMO-9" },
      { projectDisplayName: "ESW • OTHER-1" }, { title: "TSW • DEMO-22" }, { title: "ASW • DEMO-22 • QA" },
      { title: "ASW • DEMO-2 text" }, { title: "TSW • DEMO-2 • QA" }, { projectRootPath: null },
    ]) expect(verify(patch)).toBe(false);
    expect(verify({ title: "TSW • OTHER-2" }, "OTHER-2")).toBe(false);
    mkdirSync(join(root, "OTHER-1"));
    expect(verify({ projectRootPath: join(root, "OTHER-1"), projectDisplayName: "ESW • OTHER-1" })).toBe(false);
  });

  it("rejects sibling roots, linked epics, files and writable project directories", () => {
    const { verify, root, dir, base } = attachment();
    const other = join(base, "DEMO-1");
    mkdirSync(other);
    expect(verify({ projectRootPath: other })).toBe(false);
    const alias = join(base, "elsewhere");
    symlinkSync(root, alias);
    expect(verify({ projectRootPath: join(alias, "DEMO-1") })).toBe(false);
    const linked = join(root, "DEMO-3");
    symlinkSync(other, linked);
    expect(verify({ projectRootPath: linked, projectDisplayName: "ESW • DEMO-3" })).toBe(false);
    const file = join(root, "DEMO-4");
    writeFileSync(file, "");
    expect(verify({ projectRootPath: file, projectDisplayName: "ESW • DEMO-4" })).toBe(false);
    chmodSync(dir, 0o770);
    expect(verify()).toBe(false);
    chmodSync(dir, 0o700);
    chmodSync(root, 0o702);
    expect(verify()).toBe(false);
  });
});

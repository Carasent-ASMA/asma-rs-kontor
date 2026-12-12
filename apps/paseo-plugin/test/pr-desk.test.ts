import { describe, expect, it } from "vitest";
import { projectDesk, deskTrend } from "../server/pr-desk";
import { deskFilters, deskSnapshot } from "../shared/pr-desk";

const head = "a".repeat(40), other = "b".repeat(40);
const now = Date.parse("2026-12-11T13:00:00Z");
const at = new Date(now).toISOString();
const entry = { head_sha: head, github_head: head, base_sha: other, draft: false, stage: "done", last_event_at: at };
const state = { schema_version: 1 as const, updated_at: at, seen: {}, queue: [], active: {}, attention: {}, failed: {}, events: [], fixes: {} };
describe("desk supervision", () => {
  it("separates a current ready mark from orders, stale bases, drafts and review completion", () => {
    const ready = { head, base: other };
    const data = projectDesk({ ...state, active: {
      "app#1": { ...entry, ready }, "app#2": { ...entry, merge_order: { comment: "secret" } },
      "app#3": { ...entry, ready, github_head: other }, "app#4": { ...entry, ready, draft: true },
      "app#5": { ...entry, ready, base_sha: head }, "app#6": entry,
    } }, now);
    expect(data.rows.filter(deskFilters.ready).map(r => r.ref)).toEqual(["app#1"]);
    expect(data.rows.filter(deskFilters.orders).map(r => r.ref)).toEqual(["app#2"]);
    expect(JSON.stringify(data)).not.toContain("secret");
    expect(deskSnapshot.safeParse(data).success).toBe(true);
  });
  it("separates holds from failed and closed starts, and times the queue independently", () => {
    const s = projectDesk({ ...state, active: { "app#1": { ...entry, stage: "starting", error: { action: "start", last_error: "RoomHold: private pnpm" } } },
      queue: [{ pr: "app#2", since: "2026-12-11T10:00:00Z" }], failed: { "app#3": { failed_at: at }, "app#4": {} }, seen: { "app#4": { status: "closed" } } }, now);
    expect(s.rows).toHaveLength(3);
    expect(s.rows.filter(deskFilters.setup)).toHaveLength(2);
    expect(s.rows.find(r => r.stage === "queued")?.minutes).toBe(180);
    expect(JSON.stringify(s)).not.toContain("private");
  });
  it("counts only open alerts bound to this round and blockers on the current head", () => {
    const alert = { pr: "app#1", head, round: "r2", state: "open", kind: "question", note: "sensitive" };
    const finding = { label: "blocking", outcome: "open", confirmed_head: head };
    const result = projectDesk({ ...state, active: { "app#1": { ...entry, stage: "fixing", last_event_at: "2026-12-10T11:00:00Z",
      findings: [finding, { ...finding, confirmed_head: other }], review_budget: { active: { id: "r2" } },
      correction_exhausted: { head }, correction_attempts: 2 } },
      attention: { one: alert, two: { ...alert, round: "r1" }, three: { ...alert, state: "cleared" }, four: { ...alert, head: other } } }, now);
    expect(result.rows[0]).toMatchObject({ alerts: 1, blockers: 1, correctionExhausted: true });
    expect(result.rows.filter(deskFilters.quiet)).toHaveLength(1);
    expect(JSON.stringify(result)).not.toContain("sensitive");
  });
  it("refuses malformed input and marks an old snapshot stale", () => {
    expect(() => projectDesk({}, now)).toThrow();
    expect(projectDesk(state, now + 3600000).stale).toBe(true);
  });
  it("deduplicates review and fix evidence, excludes unrelated merges and leaves uncovered dates unknown", () => {
    const data = { ...state, seen: { "app#1": { status: "closed" } }, active: { "app#1": { ...entry, reviewed_at: at } } };
    const r = deskTrend(data, { review: { asOf: at, findings: [{ pr: "app#1", d: "2026-12-11", dl: "2026-12-11", out: "fixed" }] },
      delivery: { asOf: at, prs: [{ ref: "app#1", c: "2026-12-08", m: "2026-12-11" }, { ref: "other#9", c: "2026-12-01", m: "2026-12-11" }] } }, now + 86400000);
    expect(r.days).toHaveLength(7);
    expect(r.days.at(-2)).toMatchObject({ reviewed: 1, corrected: 1, merged: 1, medianDays: 3 });
    expect(r.days.at(-1)?.merged).toBeNull();
  });
});

it("keeps takeover, review and correction decisions apart from attempts and previous heads", () => {
  const result = projectDesk({ ...state, active: {
    "api#1": { ...entry, review_budget: { exhausted: { head } } },
    "api#2": { ...entry, correction_attempts: 2, correction_exhausted: { head: other } },
    "api#3": { ...entry, awaits_takeover: { head } },
    "api#4": { ...entry, correction_exhausted: { head }, review_budget: { exhausted: { head } } },
  } }, now);
  expect(result.rows.filter(deskFilters.decisions).map(r => r.ref)).toEqual(["api#1", "api#3", "api#4"]);
  expect(result.rows.filter(deskFilters.exhausted)).toHaveLength(2);
});

it("keeps stale and failing PRs out of readiness and preserves an unavailable attention source", () => {
  const e = { ...entry, ready: { head, base: other } };
  const result = projectDesk({ ...state, attention_failure: { error: "private" }, active: { "api#1": e } }, now + 3600000);
  expect(result.rows[0]).toMatchObject({ ready: false, alerts: null });
  expect(result.alertsAvailable).toBe(false);
  expect(projectDesk({ ...state, active: { "api#2": { ...e, ci: "failing (1 of 3)" } } }, now).rows[0]?.ready).toBe(false);
});

it("keeps a usable queue without history and rolls days at Oslo midnight", () => {
  const result = projectDesk({ ...state, queue: [{ pr: "app#7", since: "invalid" }] }, Date.parse("2026-12-11T23:10:00Z"));
  expect(result.rows[0]?.minutes).toBeNull();
  expect(result.trend?.days.at(-1)).toEqual({ date: "2026-12-12", corrected: null, reviewed: null, merged: null, medianDays: null });
  expect(() => projectDesk({ ...state, queue: [{ pr: "../bad#1" }] }, now)).toThrow();
});

it("loads the desk independently of missing reports and refuses a symlink in place of the state file", async () => {
  const { mkdtemp, writeFile, symlink, rm } = await import("node:fs/promises");
  const { tmpdir } = await import("node:os");
  const { join } = await import("node:path");
  const { readDeskSnapshot } = await import("../server/pr-desk");
  const root = await mkdtemp(join(tmpdir(), "desk-view-"));
  try {
    const path = join(root, "state.json");
    await writeFile(path, JSON.stringify({ ...state, active: { "repo#4": entry } }));
    const view = await readDeskSnapshot(root, root, now);
    expect(view.rows[0]?.ref).toBe("repo#4");
    expect(view.trend?.reviewAt).toBeNull();
    await rm(path);
    await writeFile(join(root, "private.json"), JSON.stringify(state));
    await symlink(join(root, "private.json"), path);
    await expect(readDeskSnapshot(root, null, now)).rejects.toThrow();
  } finally { await rm(root, { recursive: true, force: true }); }
});

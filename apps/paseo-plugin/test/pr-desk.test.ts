import { afterEach, describe, expect, it, vi } from "vitest";
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { deskDirectory, projectDesk, deskTrend } from "../server/pr-desk";
import { deskFilters, deskSnapshot } from "../shared/pr-desk";

const head = "a".repeat(40), other = "b".repeat(40);
const now = Date.parse("2026-12-11T13:00:00Z");
const at = new Date(now).toISOString();
const entry = { head_sha: head, github_head: head, base_sha: other, draft: false, stage: "done", last_event_at: at };
const state = { schema_version: 1 as const, updated_at: at, seen: {}, queue: [], active: {}, attention: {}, failed: {}, events: [], fixes: {} };
afterEach(() => { vi.unstubAllEnvs(); });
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
  it("shows why the desk did not review", () => {
    const s = projectDesk({ ...state, failed: { "app#1": { failed_at: at, error: "Not reviewed: usage limit reached. Tried again in an hour." } } }, now);
    expect(s.rows[0]).toMatchObject({ stage: "failed", setup: "usage limit reached. Tried again in an hour." });
  });
  it("reads the desk of the Kontor server as soon as it has worked", () => {
    const data = mkdtempSync(join(tmpdir(), "desk-"));
    vi.stubEnv("XDG_DATA_HOME", data);
    vi.stubEnv("PR_DESK_DIR", "");
    expect(deskDirectory()).toBe(join(data, "paseo", "desk-projects", "PR-REVIEW"));
    mkdirSync(join(data, "kontor", "review-desk"), { recursive: true });
    writeFileSync(join(data, "kontor", "review-desk", "state.json"), "{}");
    expect(deskDirectory()).toBe(join(data, "kontor", "review-desk"));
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

it("retains matching review and limit evidence after history rolls off without copying notes or round IDs", () => {
  const old = "a".repeat(39) + "f";
  const started_at = "2026-12-10T10:00:00Z";
  const budget = { exhausted: { head, at, spent: 4, allowed: 5, owner: "private" }, rounds: [
    { head: old, id: "private", started_at: at }, { head, started_at, completed_at: at },
  ] };
  const record = { ...entry, repo: "Carasent-ASMA/api", review_budget: budget, reviewed_at: at, title: "private",
    findings: [{ confirmed_head: head }, { confirmed_head: old }] };
  const data = projectDesk({ ...state, active: {
    "api#1": record, "api#2": { ...record, github_head: old }, "api#3": { ...record, head_sha: old, github_head: old },
    "api#4": { ...record, github_head: null }, "api#5": { ...record, review_budget: { exhausted: { head, at: "private", spent: -1 } } },
  } }, now);
  expect(data.rows[0]).toMatchObject({ limit: { at, spent: 4, allowed: 5 }, reviewedAt: at, completedAt: at, confirmed: 1,
    events: [{ label: "Review started", at: started_at }], prVerified: true });
  for (const row of data.rows.slice(1, 4)) expect(row).toMatchObject({ limit: null, reviewedAt: null, completedAt: null, reviewExhausted: false });
  expect(data.rows[1]?.events).toEqual([]);
  expect(data.rows[4]?.limit).toEqual({ at: null, spent: null, allowed: null });
  expect(JSON.stringify(data)).not.toContain("private");
});

it("bounds, sorts and allowlists chronology and verifies exact PR destinations including queued records", () => {
  const result = projectDesk({ ...state, active: { "api#1": { ...entry, repo: "Other/api", last_event_at: "2026-12-12T10:00:00Z" } },
    seen: { "api#1": { repo: "Carasent-ASMA/api" }, "api#2": { repo: "Carasent-ASMA/api", key: "ASMA-100" } },
    queue: [{ pr: "api#2", since: "2026-12-10T10:00:00Z" }],
    events: ["start", "stage", "refresh", "stage", "queue", "private"].map((kind, i) => ({
      kind, at: "2026-12-10T10:0" + i + ":00Z", pr: "api#1", text: "private" })) }, now);
  expect(result.rows[0]).toMatchObject({ prVerified: false, minutes: null, since: null });
  expect(result.rows[0]?.events.map(e => e.label)).toEqual(["Queued", "Stage updated", "Commit updated", "Stage updated"]);
  expect(result.rows.filter(deskFilters.aged)).toMatchObject([{ ref: "api#2", key: "ASMA-100", prVerified: true, events: [] }]);
  expect(JSON.stringify(result)).not.toContain("private");
  expect(() => projectDesk({ ...state, queue: [{ pr: "..#1" }] }, now)).toThrow();
});

it("excludes the sole open alert for a different round at an identical head", () => {
  const record = { ...entry, stage: "reviewing", review_budget: { active: { id: "r2", head } } };
  const alert = { pr: "api#1", head, round: "r1", state: "open" };
  const result = projectDesk({ ...state, active: { "api#1": record }, attention: { one: alert } }, now);
  expect(result.rows[0]?.alerts).toBe(0);
});

it("surfaces desk availability, missing coverage and recovery without private details", () => {
  const none = projectDesk({ ...state, availability: { reviewer: "none", missing_advisors: [], at, note: "private" } }, now);
  expect(none.availability).toEqual({ reviewer: "none", missing: [], at });
  expect(JSON.stringify(none)).not.toContain("private");

  const partial = projectDesk({ ...state, availability: {
    reviewer: "general", missing_advisors: ["REV DB", "REV DB", "/private/path", "REV API"], at,
  } }, now);
  expect(partial.availability).toEqual({ reviewer: "general", missing: ["REV DB", "REV API"], at });
  expect(JSON.stringify(partial)).not.toContain("private");
  expect(deskSnapshot.safeParse(partial).success).toBe(true);

  const recovered = projectDesk({ ...state, availability: { reviewer: "covered", missing_advisors: [], at } }, now);
  expect(recovered.availability).toEqual({ reviewer: "covered", missing: [], at });
  expect(deskSnapshot.safeParse(recovered).success).toBe(true);
});

it("shows an incomplete review mark as missing coverage and keeps setup errors separate", () => {
  const result = projectDesk({ ...state, availability: { reviewer: "general", missing_advisors: ["REV DB"], at },
    failed: {
      "app#1": { failed_at: at, error: "Not reviewed: specialist missing: REV DB, /private/path. Tried again in an hour." },
      "app#2": { failed_at: at, error: "Not reviewed: usage limit reached. Tried again in an hour." },
      "app#3": { failed_at: at, error: "Not reviewed: specialist missing: /private/path. Tried again in an hour." },
    } }, now);
  expect(result.rows.find(r => r.ref === "app#1")).toMatchObject({ stage: "incomplete", setup: "", coverageMissing: ["REV DB"] });
  expect(result.rows.find(r => r.ref === "app#3")).toMatchObject({ stage: "incomplete", setup: "", coverageMissing: [] });
  expect(result.rows.filter(deskFilters.coverage).map(r => r.ref)).toEqual(["app#1"]);
  expect(result.rows.find(r => r.ref === "app#2")).toMatchObject({ stage: "failed", setup: "usage limit reached. Tried again in an hour." });
  expect(JSON.stringify(result)).not.toContain("private");
  expect(deskSnapshot.safeParse(result).success).toBe(true);
});

it("clears missing coverage after recovery and hides availability from stale snapshots", () => {
  const broken = projectDesk({ ...state,
    availability: { reviewer: "general", missing_advisors: ["REV DB"], at },
    failed: { "app#1": { failed_at: at, error: "Not reviewed: specialist missing: REV DB. Tried again in an hour." } },
  }, now);
  expect(broken.rows.find(r => r.ref === "app#1")).toMatchObject({ stage: "incomplete", coverageMissing: ["REV DB"] });

  const recovered = projectDesk({ ...state,
    availability: { reviewer: "covered", missing_advisors: [], at },
    active: { "app#1": entry },
  }, now);
  expect(recovered.availability).toEqual({ reviewer: "covered", missing: [], at });
  expect(recovered.rows.find(r => r.ref === "app#1")).toMatchObject({ stage: "done", coverageMissing: [] });
  expect(recovered.rows.filter(deskFilters.coverage)).toEqual([]);

  const stale = projectDesk({ ...state, availability: { reviewer: "covered", missing_advisors: [], at } }, now + 3600000);
  expect(stale.stale).toBe(true);
  expect(stale.availability).toBeNull();
});

it("keeps old desk state without availability compatible", () => {
  const old = projectDesk({ ...state, active: { "app#1": entry } }, now);
  expect(old.availability).toBeNull();
  expect(old.rows[0]?.coverageMissing).toEqual([]);
  expect(deskSnapshot.safeParse(old).success).toBe(true);
});

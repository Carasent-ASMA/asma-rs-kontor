import { mkdir, mkdtemp, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it, vi } from "vitest";
vi.mock("react-native", () => ({ Pressable: "Pressable", ScrollView: "ScrollView", Text: "Text", View: "View", useWindowDimensions: () => ({ width: 390, fontScale: 1 }) }));
vi.mock("@getpaseo/plugin/client/ui", () => ({ Icon: "Icon", ScrollView: "ScrollView", TextInput: "TextInput", Modal: "Modal" }));
vi.mock("@getpaseo/plugin/client/react-native", () => ({ Icon: "Icon" }));
import { reportHours } from "../client/tokenomics-format";
import { usageChange, usageWarning } from "../client/usage-overview";
import { REPORT_MAX_BYTES, usageCsvExport } from "../server/tokenomics";
import { readUsageView } from "../server/usage-ledger";
import { tokenomicsLiveSchema, tokenomicsQuerySchema, type TokenomicsQuery } from "../shared/tokenomics";
import { nextGroup, splitName, usageCsv, usageLedgerSchema, usageView, usageViewSchema, type UsageLedger } from "../shared/usage-ledger";
import { formatElapsedSeconds, LIVE_TIMELINE_LIMIT, LIVE_TIMELINE_PRS, livePrOpenToMergeSeconds, ROLE_TIME_OVERFLOW_KEY, roleIdentityLabel, roleTimeLabel } from "../shared/tokenomics-stages";
import { usageLedgerFixture } from "./fixtures/usage-ledger";
import { tokenomicsLiveFixture } from "./fixtures/tokenomics";

type Usage = Partial<TokenomicsQuery["usage"]>;
const NOW = Date.parse("2026-11-30T18:00:00Z"), hour = (iso: string) => Math.floor(Date.parse(iso) / 3600000);
const over = (data: UsageLedger, usage: Usage = {}, now = NOW) => usageViewSchema.parse(usageView(usageLedgerSchema.parse(data), tokenomicsQuerySchema.parse({ usage }), "fixture", undefined, now));
const view = (usage: Usage = {}) => over(usageLedgerFixture(), usage);
/** One token in each named hour, all in the first session. */
const at = (...hours: string[]): UsageLedger => ({ ...usageLedgerFixture(), gaps: [], active: undefined, facts: hours.map((t) => [hour(t), 0, 0, 1, 0, 0, 0, 1, 0, 0]) });
const labels = (v: ReturnType<typeof view>) => v.rows.map((r) => [r.label, r.totals.tokens]);

describe("Tokenomics usage overview", () => {
  it("shows all recorded work, including work outside every workstream, and compares equal periods", () => {
    const v = view();
    expect(v.period).toMatchObject({ from: "2026-11-01", to: "2026-11-30" });
    expect(labels(v)).toEqual([["Build", 1500], ["Review desk", 250], ["No workstream", 250]]);
    expect(v.totals).toMatchObject({ tokens: 2000, cost: 13, requests: 10, sessions: 4, unpriced: 250 });
    expect(v.series).toHaveLength(30); expect(v.series.reduce((a, s) => a + s.tokens, 0)).toBe(v.totals.tokens);
    // Daily checks began on 25 October; comparing with incomplete records before that would invent growth.
    expect(v.prior).toBeNull(); expect(v.coverage).toMatchObject({ since: "25 Oct", partialBefore: false });
    expect(usageWarning(view({ period: "90" }))).toBe("Records before 25 Oct are incomplete, checks were missed 10 Nov – 12 Nov and 250 tokens have no price; totals are a lower bound.");
  });
  it("opens a row into its own work and keeps every number inside it", () => {
    const epic = view({ by: "epic", path: [{ by: "ws", value: "build" }] });
    expect(labels(epic)).toEqual([["DEMO-1", 1500]]); expect(epic.path[0]).toMatchObject({ label: "Build" });
    const tickets = view({ by: "ticket", path: [{ by: "ws", value: "build" }, { by: "epic", value: "DEMO-1" }] });
    expect(labels(tickets)).toEqual([["DEMO-2", 1000], ["DEMO-3", 500]]);
    expect(tickets.rows[0]).toMatchObject({ title: "Cache the compiler", parts: [["SWE", 2]] }); expect(tickets.totals.tokens).toBe(1500);
    expect(labels(view({ by: "session", path: [{ by: "ws", value: "" }] }))).toEqual([["Quick question", 250]]);
    expect(nextGroup("ws", "build", [])).toBe("epic"); expect(nextGroup("ws", "", [])).toBe("session");
    expect(nextGroup("role", "SWE", [{ by: "ws" }, { by: "epic" }])).toBe("session");
  });
  it("splits every row by role, provider or tool without losing a token", () => {
    for (const split of ["role", "vendor", "tool"] as const) for (const by of ["ws", "epic", "ticket", "role", "model", "tool", "session"] as const)
      for (const r of view({ by, split, measure: "tok" }).rows) expect(r.parts.reduce((a, p) => a + p[1], 0), `${by}/${split}/${r.label}`).toBe(r.totals.tokens);
    expect(view({ measure: "cost" }).rows[0]).toMatchObject({ label: "Build", parts: [["SWE", 4], ["QA", 6]] });
  });
  it("adds up agent hours in every total, and does without them in a ledger that has none", () => {
    const v = view({ measure: "act" }); expect(v.timed).toBe(true); expect(v.totals.hours).toBeCloseTo(3 + 2 / 3); expect(v.series.reduce((a, s) => a + s.hours, 0)).toBeCloseTo(v.totals.hours);
    expect(v.rows.map((r) => [r.label, r.parts])).toEqual([["Build", [["SWE", 2], ["QA", 1]]], ["Review desk", [["REV", 0.5]]], ["No workstream", [["DIRECT", 600 / 3600]]]]);
    expect(view({ measure: "act", period: "14" })).toMatchObject({ prior: { hours: 2 } }); expect(view({ measure: "act", period: "14" }).rows.find((r) => r.key === "build")).toMatchObject({ prior: 2, totals: { hours: 1 } }); expect(view({ measure: "act", rows: 1 }).rest).toBeCloseTo(2 / 3);
    const csv = (data: UsageLedger) => usageCsv(data, tokenomicsQuerySchema.parse({ usage: { measure: "act", period: "14" } }), "rev"), old = { ...usageLedgerFixture(), active: undefined };
    expect(csv(usageLedgerFixture())).toContain('"Agent hours","Agent hours in the previous period"'); expect(csv(usageLedgerFixture())).toMatch(/^"build".*"1","2"$/m); expect(over(old)).toMatchObject({ timed: false, totals: { tokens: 2000, hours: 0 } }); expect(csv(old)).not.toContain("Agent hours"); expect(csv(old)).toContain("Tokens in the previous period");
    expect(usageLedgerSchema.safeParse({ ...old, active: [1] }).success).toBe(false);
    // A host with an older plugin answers without either field.
    const { timed: _, totals: { hours: __, ...totals }, ...older } = view(); expect(usageViewSchema.parse({ ...older, totals })).toMatchObject({ timed: false, totals: { tokens: 2000, hours: 0 } });
    expect([0, 0.004, 0.75, 0.995, 1, 9.96, 1455.4].map(reportHours)).toEqual(["0 h", "1 min", "45 min", "1 h", "1 h", "10 h", "1,455 h"]);
  });
  it("counts a day by Oslo time and marks days with a missed check", () => {
    const v = view(); expect(v.series.filter((s) => s.incomplete).map((s) => s.at)).toEqual(["2026-11-10", "2026-11-11", "2026-11-12"]);
    expect(over(at("2026-11-29T23:00:00Z"), { period: "7" }).series.at(-1)).toMatchObject({ at: "2026-11-30", tokens: 1 });
    expect(over(at("2026-11-23T22:00:00Z", "2026-11-23T23:00:00Z", "2026-11-30T22:00:00Z"), { period: "7" }).totals.tokens).toBe(2);
    // The clock changed on 25 October; each day still owns exactly its own hours.
    const autumn = at("2026-10-24T21:59:00Z", "2026-10-24T22:00:00Z", "2026-10-25T22:59:00Z", "2026-10-25T23:00:00Z"), days = over(autumn, { period: "m:2026-10" }).series;
    expect(days).toHaveLength(31); expect(days.slice(22, 27).map((s) => s.tokens)).toEqual([0, 1, 2, 1, 0]);
    autumn.generated = "2026-10-25T22:59:00+00:00"; const hours = over(autumn, { period: "1" }, Date.parse(autumn.generated)).series;
    expect(hours).toHaveLength(25); expect([hours[2], hours[3], hours[24]].map((h) => h!.label)).toEqual(["02:00", "02:00", "23:00"]);
  });
  it("sums weeks and coverage from the same requests as the total", () => {
    const v = view({ period: "90" }); expect(v.step).toBe("week"); expect(v.series.every((s, i) => !i || Date.parse(s.at) - Date.parse(v.series[i - 1]!.at) === 7 * 86400000)).toBe(true);
    expect(v.series.filter((s) => s.tokens).map((s) => s.tokens)).toEqual([500, 1000, 750, 250]); expect(v.totals.tokens).toBe(2500);
    expect(view().coverage).toMatchObject({ epic: 1500, workstream: 1750 });
  });
  it("compares equal hours, so an unfinished day never looks like a fall", () => {
    // The last check ran at 17:00 in Oslo; the evening before it has no counterpart yet.
    const evening = at("2026-11-29T09:00:00Z", "2026-11-29T16:00:00Z", "2026-11-29T17:00:00Z", "2026-11-29T22:00:00Z", "2026-11-30T09:00:00Z", "2026-11-30T10:00:00Z");
    expect(over(evening, { period: "1" })).toMatchObject({ totals: { tokens: 2 }, prior: { tokens: 2 }, period: { prior: "the day before, up to the same hour" } });
    // Seven days before 24 November start at midnight on the 17th; the hour before belongs to nobody.
    const v = over(at("2026-11-16T22:00:00Z", "2026-11-16T23:00:00Z", "2026-11-23T16:00:00Z", "2026-11-24T09:00:00Z"), { period: "7" }); expect([v.prior!.tokens, v.totals.tokens]).toEqual([2, 1]);
    expect(view({ period: "14", measure: "cost" }).rows.find((r) => r.key === "build")).toMatchObject({ prior: 4, totals: { cost: 6 } });
  });
  it("calls a comparison approximate when a check was missed in either period", () => {
    const v = view({ period: "14" }); expect(v.prior).toMatchObject({ tokens: 1000 }); expect(v.coverage).toMatchObject({ gaps: [], priorGaps: [["10 Nov", "12 Nov"]] });
    expect(usageWarning(v)).toBe("Checks were missed 10 Nov – 12 Nov and 250 tokens have no price; cost is a lower bound and changes are approximate.");
  });
  it("shows that checks have stopped instead of presenting old usage as today", () => {
    expect(view({ period: "1" }).options.period[0]).toEqual({ value: "1", label: "Today" }); expect(view().coverage.gaps).toHaveLength(1);
    const v = over(usageLedgerFixture(), { period: "1" }, Date.parse("2026-12-24T18:00:00Z"));
    expect(v.options.period[0]!.label).toBe("Last day (30 Nov)"); expect(v.coverage.gaps).toEqual([["30 Nov", "24 Dec"]]); expect(v.series.at(-1)!.incomplete).toBe(true);
    expect(usageWarning(v)).toBe("Checks were missed 30 Nov – 24 Dec; totals are a lower bound and changes are approximate.");
  });
  it("gives models that share a short name their full one", () => {
    const twins = usageLedgerFixture(); twins.models[0]![0] = "plan-a/large"; twins.models[1]![0] = "plan-b/large";
    expect(over(twins, { by: "model" }).rows.slice(0, 2).map((r) => [r.label, r.title])).toEqual([["large", "plan-a/large"], ["large", "plan-b/large"]]);
  });
  it("says why a total is too low and never shows a missing price as free", () => {
    expect(usageWarning(view())).toBe("Checks were missed 10 Nov – 12 Nov and 250 tokens have no price; totals are a lower bound.");
    expect(usageWarning(view({ period: "1" }))).toBe("");
    expect(view().coverage.unpricedModels).toEqual(["demo-unpriced"]);
    expect([usageChange(150, 100), usageChange(50, 100), usageChange(5, 0), usageChange(5, null), usageChange(5000, 1)]).toEqual(["▲ 50%", "▼ 50%", "new", "", "▲ >10×"]);
  });
  it("limits rows on screen, states the rest, and exports all of them", () => {
    const v = view({ rows: 1, measure: "tok" }); expect(v.rows).toHaveLength(1); expect(v.rowCount).toBe(3); expect(v.rest).toBe(500);
    const csv = usageCsv(usageLedgerFixture(), tokenomicsQuerySchema.parse({ usage: { rows: 1 } }), "rev");
    expect(csv).toContain('"build","Build","1500"'); expect(csv).toContain('"","No workstream","250"'); expect(csv).toContain("Checks missed");
    const compared = usageCsv(usageLedgerFixture(), tokenomicsQuerySchema.parse({ usage: { period: "14" } }), "rev"); expect(compared).toContain('"Checks missed in the previous period","10 Nov to 12 Nov; the comparison is approximate"');
  });
  it("reads only a valid ledger inside the configured root", async () => {
    const root = await mkdtemp(join(tmpdir(), "usage-ledger-")), outside = await mkdtemp(join(tmpdir(), "usage-outside-")), query = tokenomicsQuerySchema.parse({ page: "ledger" });
    try {
      expect((await readUsageView(null, query)).status).toBe("unavailable");
      await mkdir(join(root, "_stats")); expect((await readUsageView(root, query)).message).toContain("no usage ledger yet");
      await writeFile(join(root, "_stats/usage.json"), JSON.stringify(usageLedgerFixture())); expect((await readUsageView(root, query)).totals.tokens).toBe(2000);
      expect(await usageCsvExport(root, query)).toMatchObject({ filename: "usage-by-ws.csv", content: expect.stringContaining('"build","Build","1500"') });
      const mixed = usageLedgerFixture(), hours = (await readUsageView(root, tokenomicsQuerySchema.parse({ page: "ledger", usage: { measure: "act", period: "all" } }))).rows; mixed.facts.reverse(); mixed.active!.reverse();
      await writeFile(join(root, "_stats/usage.json"), `${JSON.stringify(mixed)}\n`); expect((await readUsageView(root, tokenomicsQuerySchema.parse({ page: "ledger", usage: { measure: "act", period: "all" } }))).rows).toEqual(hours);
      const wrong = usageLedgerFixture(); wrong.facts[0]![1] = 99; await writeFile(join(root, "_stats/usage.json"), JSON.stringify(wrong));
      expect(await readUsageView(root, query)).toMatchObject({ status: "unavailable", message: expect.stringContaining("malformed") });
      await writeFile(join(outside, "usage.json"), JSON.stringify(usageLedgerFixture())); await rm(join(root, "_stats/usage.json")); await symlink(join(outside, "usage.json"), join(root, "_stats/usage.json")); expect((await readUsageView(root, query)).status).toBe("unavailable");
      await rm(join(root, "_stats/usage.json")); await writeFile(join(root, "_stats/usage.json"), JSON.stringify(usageLedgerFixture()).padEnd(REPORT_MAX_BYTES + 1)); expect((await readUsageView(root, query)).status).toBe("unavailable");
      await rm(join(root, "_stats"), { recursive: true }); await symlink(outside, join(root, "_stats"));
      expect((await readUsageView(root, query)).status).toBe("unavailable");
    } finally { await rm(root, { recursive: true, force: true }); await rm(outside, { recursive: true, force: true }); }
  });
});

function largeUsageLedger(tickets = 120, factsPerTicket = 84): UsageLedger {
  const base = usageLedgerFixture(), roles = ["SWE", "QA", "REV", "DIRECT", "SA", "ECW", ""], workstreams: UsageLedger["workstreams"] = [["ws-0", "WS 0", "epics"], ["ws-1", "WS 1", "epics"], ["ws-2", "WS 2", "epics"]];
  const sessions: UsageLedger["sessions"] = [], issues: UsageLedger["issues"] = {}, facts: UsageLedger["facts"] = [], active: number[] = [];
  for (let i = 0; i < tickets; i += 1) {
    const ticket = `SYN-${i + 1}`;
    sessions.push([`s-${i}`, `Synthetic ticket ${i + 1}`, "Workspace", "Codex", "work", `ws-${i % 3}`, `EPIC-${(i % 7) + 1}`, ticket, roles[i % roles.length]!]);
    issues[ticket] = [`Synthetic ticket ${i + 1}`, "In Progress"];
    for (let j = 0; j < factsPerTicket; j += 1) {
      const day = 2 + ((i + j) % 28), hour = 8 + ((j * 3 + i) % 12);
      const at = Math.floor(Date.parse(`2026-11-${String(day).padStart(2, "0")}T${String(hour).padStart(2, "0")}:00:00Z`) / 3600000);
      facts.push([at, i, (i + j) % base.models.length, 100, 200, 10, 0, 1, 0.1, 0]);
      active.push(30 + ((i + j) % 7) * 10);
    }
  }
  return { ...base, workstreams, issues, sessions, facts, active };
}

function roleLedger(entries: { role: string; at?: string; active: number; ws?: string | null; ticket?: string | null; tokens?: number; cost?: number }[]): UsageLedger {
  const base = usageLedgerFixture(), issues: UsageLedger["issues"] = {};
  const sessions: UsageLedger["sessions"] = entries.map((entry, index) => {
    const ticket = entry.ticket ?? null, ws = entry.ws === undefined ? "build" : entry.ws;
    if (ticket && !issues[ticket]) issues[ticket] = [`Ticket ${ticket}`, "In Progress"];
    return [`role-s-${index}`, `Session ${index}`, "Workspace", "Codex", "work", ws, ticket ? "DEMO-1" : null, ticket, entry.role];
  });
  const ordered = entries.map((entry, index) => ({ hour: Math.floor(Date.parse(entry.at ?? "2026-11-20T10:00:00Z") / 3600000), index, entry })).sort((a, b) => a.hour - b.hour || a.index - b.index);
  const facts: UsageLedger["facts"] = ordered.map(({ hour, index, entry }) => [hour, index, 0, entry.tokens ?? 100, 0, 0, 0, 1, entry.cost ?? 1, 0]);
  const active = ordered.map(({ entry }) => entry.active);
  return { ...base, workstreams: [["build", "Build", "epics"], ["review", "Review desk", "desk"]], issues, sessions, facts, active };
}

function liveDeliveryFixture() {
  const live = tokenomicsLiveFixture(), delivery = live.delivery!;
  delivery.asOf = "2026-11-30T15:00:00Z"; delivery.jira = true; delivery.errors = []; delivery.bots = ["demo-bot"];
  delivery.issues = {
    ...delivery.issues,
    "DEMO-2": { t: "Task", s: "In Progress", cat: "indeterminate", sum: "Cache the compiler", c: "2026-11-01" },
    "DEMO-3": { t: "Task", s: "Done", cat: "done", sum: "Measure it", c: "2026-11-01" },
  };
  const base = delivery.prs[0]!, pr = (over: Partial<typeof base>): typeof base => ({ ...base, a: "person-a", t: "Synthetic pull request", st: "merged", main: true, ...over });
  delivery.prs = [
    pr({ ref: "repo#10", t: "Cache compiler", hc: "2026-11-11T08:30:00Z", hm: "2026-11-11T12:00:00Z", keys: ["DEMO-2"] }),
    pr({ ref: "repo#11", t: "Not the same key", hc: "2026-11-11T09:00:00Z", hm: "2026-11-11T10:00:00Z", keys: ["DEMO-2-extra"] }),
    pr({ ref: "repo#12", t: "Bot PR", a: "demo-bot", hc: "2026-11-11T09:00:00Z", hm: "2026-11-11T10:00:00Z", keys: ["DEMO-2"] }),
    pr({ ref: "repo#13", t: "Lowercase key", hc: "2026-11-11T09:00:00Z", hm: "2026-11-11T10:00:00Z", keys: ["demo-2"] }),
    pr({ ref: "repo#14", t: "Open PR", st: "open", hc: "2026-11-20T09:00:00Z", hm: "2026-11-21T09:00:00Z", keys: ["DEMO-3"] }),
    pr({ ref: "repo#15", t: "Merged with missing time", st: "merged", hc: "2026-11-20T10:00:00Z", hm: "not-a-time", keys: ["DEMO-3"] }),
  ];
  return live;
}

describe("live Tokenomics role timing and task timeline", () => {
  it("reads validated live role aggregates and exact-key PR timestamps through the production reader", async () => {
    const root = await mkdtemp(join(tmpdir(), "usage-live-"));
    try {
      await mkdir(join(root, "_stats"));
      await writeFile(join(root, "_stats/usage.json"), JSON.stringify(usageLedgerFixture()));
      await writeFile(join(root, "_stats/live.js"), `window.ASMA_LIVE=${JSON.stringify(liveDeliveryFixture())};`);
      const query = tokenomicsQuerySchema.parse({ page: "ledger", usage: { period: "30", measure: "act", split: "role", by: "ticket" } });
      const view = usageViewSchema.parse(await readUsageView(root, query));
      expect(view.stages).toBeUndefined();
      expect(view.roleTime).toBeDefined();
      expect(view.roleTime!.scope.totalSeconds).toBe(13200);
      expect(Math.round(view.totals.hours * 3600)).toBe(view.roleTime!.scope.totalSeconds);
      for (const row of view.rows) expect(view.roleTime!.rows.find((entry) => entry.key === row.key)?.totalSeconds).toBe(Math.round(row.totals.hours * 3600));
      expect(view.timelines).toBeDefined();
      const timelines = Object.fromEntries(view.timelines!.rows.map((row) => [row.key, row]));
      expect(Object.keys(timelines).sort()).toEqual(["DEMO-2", "DEMO-3"]);
      expect(timelines["DEMO-2"]).toMatchObject({
        summary: "Cache the compiler", ws: "build", wsLabel: "Build", epic: "DEMO-1", totalSeconds: 7200, roleSeconds: { SWE: 7200 },
        days: [{ day: "2026-11-11", totalSeconds: 7200, roleSeconds: { SWE: 7200 } }], daysTruncated: false,
        delivery: { status: "available", asOf: "2026-11-30T15:00:00Z", incomplete: false, issueFound: true, prsTruncated: false },
      });
      expect(timelines["DEMO-2"]!.delivery.prs.map((pr) => ({ ref: pr.ref, opened: pr.openedAt, merged: pr.mergedAt, state: pr.state }))).toEqual([
        { ref: "repo#10", opened: "2026-11-11T08:30:00Z", merged: "2026-11-11T12:00:00Z", state: "merged" },
      ]);
      expect(timelines["DEMO-3"]!.delivery.prs.map((pr) => ({ ref: pr.ref, opened: pr.openedAt, merged: pr.mergedAt, state: pr.state }))).toEqual([
        { ref: "repo#14", opened: "2026-11-20T09:00:00Z", merged: null, state: "open" },
        { ref: "repo#15", opened: "2026-11-20T10:00:00Z", merged: null, state: "merged" },
      ]);
      expect(timelines["DEMO-2"]).not.toHaveProperty("release");
      expect(JSON.stringify(timelines["DEMO-2"])).not.toContain("release");
      const selected = usageViewSchema.parse(await readUsageView(root, tokenomicsQuerySchema.parse({
        page: "ledger", usage: { period: "30", measure: "act", split: "role", by: "session", path: [{ by: "ws", value: "build" }, { by: "epic", value: "DEMO-1" }, { by: "ticket", value: "DEMO-2" }] },
      })));
      expect(selected.roleTime!.scope.totalSeconds).toBe(7200);
      expect(selected.timelines!.rows.map((row) => row.key)).toEqual(["DEMO-2"]);
      expect(selected.timelines!.rows[0]!.roleSeconds).toEqual({ SWE: 7200 });
      const one = usageViewSchema.parse(await readUsageView(root, tokenomicsQuerySchema.parse({ page: "ledger", usage: { period: "30", measure: "act", split: "role", by: "ticket", rows: 1 } })));
      expect(one.roleTime!.rows).toHaveLength(1);
      expect(one.timelines!.rows.map((row) => row.key)).toEqual(["DEMO-2"]);

      await writeFile(join(root, "_stats/live.js"), "not a valid assignment");
      const missing = usageViewSchema.parse(await readUsageView(root, query));
      expect(missing.roleTime!.scope.totalSeconds).toBe(13200);
      expect(missing.timelines!.rows.find((row) => row.key === "DEMO-2")!.delivery).toMatchObject({ status: "unavailable", asOf: null, incomplete: false, issueFound: false, prs: [], prsTruncated: false });
      const incompleteLive = liveDeliveryFixture(); incompleteLive.delivery!.jira = false;
      await writeFile(join(root, "_stats/live.js"), `window.ASMA_LIVE=${JSON.stringify(incompleteLive)};`);
      expect(usageViewSchema.parse(await readUsageView(root, query)).timelines!.rows.find((row) => row.key === "DEMO-2")!.delivery.incomplete).toBe(true);

      await writeFile(join(root, "_stats/usage.json"), JSON.stringify({ ...usageLedgerFixture(), active: undefined }));
      const older = usageViewSchema.parse(await readUsageView(root, query));
      expect(older).toMatchObject({ timed: false });
      expect(older).not.toHaveProperty("roleTime");
      expect(older).not.toHaveProperty("timelines");
    } finally { await rm(root, { recursive: true, force: true }); }
  });

  it("reads verified PR timestamps for elapsed merge duration and rejects invalid, date-only, impossible and out-of-order values", async () => {
    const root = await mkdtemp(join(tmpdir(), "usage-live-duration-"));
    try {
      await mkdir(join(root, "_stats"));
      await writeFile(join(root, "_stats/usage.json"), JSON.stringify(usageLedgerFixture()));
      const live = liveDeliveryFixture(), delivery = live.delivery!, base = delivery.prs[0]!;
      const pr = (over: Partial<typeof base>): typeof base => ({ ...base, a: "person-a", t: "Synthetic pull request", st: "merged", main: true, ...over });
      delivery.prs = [
        pr({ ref: "repo#30", hc: "2026-11-11T08:30:00Z", hm: "2026-11-11T12:00:00Z", keys: ["DEMO-2"] }),
        pr({ ref: "repo#31", hc: "2026-11-12T09:00:00Z", hm: "2026-11-12T09:00:30Z", keys: ["DEMO-2"] }),
        pr({ ref: "repo#32", hc: "2026-11-12T09:00:00.000Z", hm: "2026-11-12T09:00:00.400Z", keys: ["DEMO-2"] }),
        pr({ ref: "repo#33", hc: "2026-11-12T09:00:00Z", hm: "not-a-time", keys: ["DEMO-2"] }),
        pr({ ref: "repo#34", hc: "2026-11-12T09:00:00Z", hm: "2026-11-12T08:59:59Z", keys: ["DEMO-2"] }),
        pr({ ref: "repo#35", hc: "2026-11-11", hm: "2026-11-12", keys: ["DEMO-2"] }),
        pr({ ref: "repo#36", hc: "2026-11-12T09:00:00Z", hm: "2026-02-30T10:00:00Z", keys: ["DEMO-2"] }),
        pr({ ref: "repo#37", hc: "2026-11-12T09:00:00Z", hm: null, keys: ["DEMO-2"] }),
        pr({ ref: "repo#38", hc: "", hm: null, st: "open", keys: ["DEMO-2"] }),
      ];
      await writeFile(join(root, "_stats/live.js"), `window.ASMA_LIVE=${JSON.stringify(live)};`);
      const query = tokenomicsQuerySchema.parse({ page: "ledger", usage: { period: "30", measure: "act", split: "role", by: "ticket" } });
      const view = usageViewSchema.parse(await readUsageView(root, query));
      const prs = Object.fromEntries(view.timelines!.rows.find((row) => row.key === "DEMO-2")!.delivery.prs.map((item) => [item.ref, item]));
      expect(prs["repo#30"]).toMatchObject({ openedAt: "2026-11-11T08:30:00Z", mergedAt: "2026-11-11T12:00:00Z", state: "merged" });
      expect(formatElapsedSeconds(livePrOpenToMergeSeconds(prs["repo#30"]!))).toBe("3 h 30 m");
      expect(livePrOpenToMergeSeconds(prs["repo#31"]!)).toBe(30);
      expect(formatElapsedSeconds(livePrOpenToMergeSeconds(prs["repo#31"]!))).toBe("30 s");
      expect(formatElapsedSeconds(livePrOpenToMergeSeconds(prs["repo#32"]!))).toBe("1 s");
      expect(prs["repo#33"]).toMatchObject({ openedAt: "2026-11-12T09:00:00Z", mergedAt: null });
      expect(prs["repo#34"]).toMatchObject({ openedAt: "2026-11-12T09:00:00Z", mergedAt: null });
      expect(prs["repo#35"]).toMatchObject({ openedAt: null, mergedAt: null });
      expect(prs["repo#36"]).toMatchObject({ openedAt: "2026-11-12T09:00:00Z", mergedAt: null });
      expect(prs["repo#37"]).toMatchObject({ openedAt: "2026-11-12T09:00:00Z", mergedAt: null });
      expect(prs["repo#38"]).toMatchObject({ openedAt: null, mergedAt: null, state: "open" });
      for (const ref of ["repo#33", "repo#34", "repo#35", "repo#36", "repo#37", "repo#38"]) expect(livePrOpenToMergeSeconds(prs[ref]!)).toBeNull();
      for (const badAsOf of ["2026-11-30", "2026-02-30T10:00:00Z"]) {
        const badObserved = liveDeliveryFixture(); badObserved.delivery!.asOf = badAsOf;
        await writeFile(join(root, "_stats/live.js"), `window.ASMA_LIVE=${JSON.stringify(badObserved)};`);
        const badView = usageViewSchema.parse(await readUsageView(root, query));
        expect(badView.timelines!.rows.find((row) => row.key === "DEMO-2")!.delivery, badAsOf).toMatchObject({ asOf: null, incomplete: true });
      }
    } finally { await rm(root, { recursive: true, force: true }); }
  });

  it("handles a ledger above 10,000 facts with bounded aggregates and an empty period", async () => {
    const root = await mkdtemp(join(tmpdir(), "usage-large-"));
    try {
      await mkdir(join(root, "_stats"));
      const ledger = largeUsageLedger();
      expect(ledger.facts.length).toBeGreaterThan(10_000);
      await writeFile(join(root, "_stats/usage.json"), JSON.stringify(ledger));
      const expectedSeconds = ledger.active!.reduce((total, seconds) => total + seconds, 0);
      const byWs = new Map<string, number>();
      for (const [i, fact] of ledger.facts.entries()) {
        const ws = ledger.sessions[fact[1]]![5]!;
        byWs.set(ws, (byWs.get(ws) ?? 0) + ledger.active![i]!);
      }
      const view = usageViewSchema.parse(await readUsageView(root, tokenomicsQuerySchema.parse({ page: "ledger", usage: { period: "30", measure: "act", split: "role", by: "ws" } })));
      expect(view.stages).toBeUndefined();
      expect(view.roleTime!.scope.totalSeconds).toBe(expectedSeconds);
      expect(Math.round(view.totals.hours * 3600)).toBe(expectedSeconds);
      expect(view.roleTime!.rows).toHaveLength(3);
      for (const row of view.rows) expect(view.roleTime!.rows.find((entry) => entry.key === row.key)!.totalSeconds).toBe(byWs.get(row.key));
      expect(JSON.stringify(view)).not.toContain('"facts"');
      expect(JSON.stringify(view)).not.toContain('"s-0"');
      expect(JSON.stringify(view).length).toBeLessThan(500_000);
      const tickets = usageViewSchema.parse(await readUsageView(root, tokenomicsQuerySchema.parse({ page: "ledger", usage: { period: "30", measure: "act", split: "role", by: "ticket", rows: 100 } })));
      expect(tickets.rows).toHaveLength(100);
      expect(tickets.roleTime!.rows).toHaveLength(100);
      expect(tickets.timelines!.rows).toHaveLength(50);
      expect(tickets.timelines!.omitted).toBe(50);
      expect(tickets.timelines!.rows.every((row) => row.delivery.status === "unavailable" && row.days.length > 0 && Math.abs(Object.values(row.roleSeconds).reduce((a, b) => a + b, 0) - row.totalSeconds) < 1e-6)).toBe(true);
      expect(tickets.timelines!.rows.map((row) => row.key).every((key) => tickets.rows.some((row) => row.key === key))).toBe(true);
      expect(JSON.stringify(tickets).length).toBeLessThan(1_000_000);
      const empty = usageViewSchema.parse(await readUsageView(root, tokenomicsQuerySchema.parse({ page: "ledger", usage: { period: "1", measure: "act", split: "role", by: "ws" } })));
      expect(empty.period).toMatchObject({ from: "2026-11-30", to: "2026-11-30" });
      expect(empty.totals.hours).toBe(0);
      expect(empty.rows).toEqual([]);
      expect(empty.roleTime).toMatchObject({ hasRoleTime: true, scaleMaxSeconds: 0, scope: { totalSeconds: 0, roleSeconds: {}, epicOnlySeconds: 0, unattributedSeconds: 0 }, rows: [] });
      expect(empty).not.toHaveProperty("timelines");
    } finally { await rm(root, { recursive: true, force: true }); }
  });

  it("keeps selected-period role detail bounded with 513 roles globally across measures, calendar filters and the real reader", async () => {
    const ledger = roleLedger(Array.from({ length: 513 }, (_, i) => ({
      role: `role-${String(i).padStart(3, "0")}`,
      at: i === 0 ? "2026-11-29T10:00:00Z" : "2026-10-15T10:00:00Z",
      active: i === 0 ? 1800 : 60,
      ticket: "DEMO-2",
    })));
    const parsed = usageLedgerSchema.parse(ledger);
    const query = (usage: Partial<TokenomicsQuery["usage"]>) => tokenomicsQuerySchema.parse({ page: "ledger", usage });
    const november = usageViewSchema.parse(usageView(parsed, query({ period: "m:2026-11", measure: "act", split: "role", by: "ws" }), "rev", undefined, NOW));
    expect(november.roleTime!.roleOrder).toEqual(["role-000"]);
    expect(november.roleTime!.roleOverflow).toBe(0);
    expect(november.roleTime!.scope).toMatchObject({ totalSeconds: 1800, roleSeconds: { "role-000": 1800 } });
    for (const measure of ["tok", "cost", "act"] as const) {
      const view = usageViewSchema.parse(usageView(parsed, query({ period: "m:2026-11", measure, split: "role", by: "ws" }), "rev", undefined, NOW));
      expect(view.totals).toMatchObject({ tokens: 100, cost: 1 });
      expect(view.totals.hours).toBeCloseTo(0.5);
      expect(view.roleTime!.scope).toEqual(november.roleTime!.scope);
      expect(view.roleTime!.roleOrder).toEqual(november.roleTime!.roleOrder);
    }
    const october = usageViewSchema.parse(usageView(parsed, query({ period: "m:2026-10", measure: "act", split: "role", by: "ws" }), "rev", undefined, NOW));
    expect(october.roleTime!.roleOrder).toHaveLength(512);
    expect(october.roleTime!.roleOverflow).toBe(0);
    expect(Object.keys(october.roleTime!.scope.roleSeconds)).toHaveLength(512);
    expect(october.roleTime!.scope.totalSeconds).toBe(512 * 60);
    const all = usageViewSchema.parse(usageView(parsed, query({ period: "all", measure: "act", split: "role", by: "ws" }), "rev", undefined, NOW));
    expect(all.roleTime!.roleOrder).toHaveLength(512);
    expect(all.roleTime!.roleOverflow).toBe(2);
    const overflowKey = all.roleTime!.roleOrder.find((role) => roleTimeLabel(role, all.roleTime!.roleLabels) === "Other roles (2)");
    expect(overflowKey).toBeDefined();
    expect(all.roleTime!.scope.roleSeconds[overflowKey!]).toBe(120);
    expect(Object.values(all.roleTime!.scope.roleSeconds).reduce((sum, seconds) => sum + seconds, 0)).toBe(1800 + 512 * 60);
    expect(all.roleTime!.scope.totalSeconds).toBe(1800 + 512 * 60);
    const today = usageViewSchema.parse(usageView(parsed, query({ period: "1", measure: "act", split: "role", by: "ws" }), "rev", undefined, NOW));
    expect(today.roleTime!.roleOrder).toEqual([]);
    expect(today.roleTime!.scope.totalSeconds).toBe(0);
    const root = await mkdtemp(join(tmpdir(), "usage-role-513-"));
    try {
      await mkdir(join(root, "_stats"));
      await writeFile(join(root, "_stats/usage.json"), JSON.stringify(ledger));
      const read = usageViewSchema.parse(await readUsageView(root, query({ period: "m:2026-11", measure: "act", split: "role", by: "ws" })));
      expect(read.roleTime!.roleOrder).toEqual(["role-000"]);
      expect(read.roleTime!.scope).toMatchObject({ totalSeconds: 1800, roleSeconds: { "role-000": 1800 } });
      const allRead = usageViewSchema.parse(await readUsageView(root, query({ period: "all", measure: "act", split: "role", by: "ws" })));
      expect(allRead.roleTime!.roleOverflow).toBe(2);
      expect(allRead.roleTime!.roleOrder).toHaveLength(512);
    } finally { await rm(root, { recursive: true, force: true }); }
  });

  it("preserves __proto__ and prototype-named roles through schema, JSON round trips and safe label reads", () => {
    const ledger = roleLedger([
      { role: "__proto__", at: "2026-11-20T10:00:00Z", active: 1800, ticket: "DEMO-2" },
      { role: "constructor", at: "2026-11-20T11:00:00Z", active: 600, ticket: "DEMO-2" },
      { role: "toString", at: "2026-11-20T12:00:00Z", active: 300, ticket: "DEMO-2" },
      { role: "", at: "2026-11-20T13:00:00Z", active: 120, ticket: "DEMO-2" },
    ]);
    const query = tokenomicsQuerySchema.parse({ page: "ledger", usage: { period: "30", measure: "act", split: "role", by: "ticket" } });
    const view = usageViewSchema.parse(usageView(usageLedgerSchema.parse(ledger), query, "rev", undefined, NOW));
    const scope = view.roleTime!.scope, labels = view.roleTime!.roleLabels!;
    expect(scope.totalSeconds).toBe(2820);
    expect(Object.values(scope.roleSeconds).reduce((sum, seconds) => sum + seconds, 0)).toBe(2820);
    const byLabel = new Map(Object.entries(scope.roleSeconds).map(([role, seconds]) => [roleTimeLabel(role, labels), seconds] as const));
    expect(byLabel.get("__proto__")).toBe(1800);
    expect(byLabel.get("constructor")).toBe(600);
    expect(byLabel.get("toString")).toBe(300);
    expect(byLabel.get("No role")).toBe(120);
    expect([...byLabel.keys()].every((label) => typeof label === "string")).toBe(true);
    expect(roleTimeLabel("__proto__")).toBe("__proto__");
    expect(roleTimeLabel("constructor")).toBe("constructor");
    expect(roleTimeLabel("OTHER")).toBe("No role");
    for (const key of ["__proto__", "constructor", "toString", "hasOwnProperty"]) expect(splitName("role", key)).toBe(key);
    const round = usageViewSchema.parse(JSON.parse(JSON.stringify(view)));
    expect(round.roleTime!.roleOrder).toEqual(view.roleTime!.roleOrder);
    expect(round.roleTime!.roleLabels).toEqual(view.roleTime!.roleLabels);
    expect(round.roleTime!.scope).toEqual(view.roleTime!.scope);
    expect(Object.values(round.roleTime!.scope.roleSeconds).reduce((sum, seconds) => sum + seconds, 0)).toBe(2820);
    expect(view.timelines!.rows).toHaveLength(1);
    const timeline = view.timelines!.rows[0]!;
    expect(timeline.totalSeconds).toBe(2820);
    expect(Object.values(timeline.roleSeconds).reduce((sum, seconds) => sum + seconds, 0)).toBe(2820);
    for (const day of timeline.days) expect(Object.values(day.roleSeconds).reduce((sum, seconds) => sum + seconds, 0)).toBe(day.totalSeconds);
  });

  it("keeps long role names sharing a 120-character prefix distinct with bounded distinct display labels", () => {
    const prefix = "L".repeat(120), first = `${prefix}-alpha`, second = `${prefix}-beta`;
    const ledger = roleLedger([
      { role: first, at: "2026-11-20T10:00:00Z", active: 1800 },
      { role: second, at: "2026-11-20T11:00:00Z", active: 3600 },
    ]);
    const parsed = usageLedgerSchema.parse(ledger), query = tokenomicsQuerySchema.parse({ page: "ledger", usage: { period: "30", measure: "act", split: "role", by: "ws" } });
    const view = usageViewSchema.parse(usageView(parsed, query, "rev", undefined, NOW));
    const roleOrder = view.roleTime!.roleOrder, labels = view.roleTime!.roleLabels!;
    expect(roleOrder).toHaveLength(2);
    expect(new Set(roleOrder).size).toBe(2);
    expect(roleOrder.every((role) => role.length <= 120)).toBe(true);
    expect(roleOrder).not.toContain(first.slice(0, 120));
    const labelSet = new Set(roleOrder.map((role) => roleTimeLabel(role, labels)));
    expect(labelSet).toEqual(new Set([roleIdentityLabel(first), roleIdentityLabel(second)]));
    expect(labelSet.size).toBe(2);
    for (const label of labelSet) {
      expect(label.length).toBeLessThanOrEqual(120);
      expect(label).not.toBe(first.slice(0, 120));
      expect(label).toContain(first.slice(0, 20));
    }
    expect(Object.values(view.roleTime!.scope.roleSeconds).sort((a, b) => a - b)).toEqual([1800, 3600]);
    const again = usageViewSchema.parse(usageView(parsed, query, "rev", undefined, NOW));
    expect(again.roleTime!.roleOrder).toEqual(roleOrder);
    expect(again.roleTime!.roleLabels).toEqual(view.roleTime!.roleLabels);
    const round = usageViewSchema.parse(JSON.parse(JSON.stringify(view)));
    expect(round.roleTime!.roleOrder).toEqual(roleOrder);
    expect(round.roleTime!.roleLabels).toEqual(view.roleTime!.roleLabels);
    expect(round.roleTime!.scope).toEqual(view.roleTime!.scope);
  });

  it("groups selected-scope roles beyond the detail cap into an exact labelled overflow bucket across rows and timelines", () => {
    const entries = Array.from({ length: 513 }, (_, i) => ({ role: `bulk-${String(i).padStart(3, "0")}`, at: "2026-11-20T10:00:00Z", active: 60 + (i % 3), ws: "build", ticket: "DEMO-2" }));
    const total = entries.reduce((sum, entry) => sum + entry.active, 0), ledger = roleLedger(entries);
    const query = tokenomicsQuerySchema.parse({ page: "ledger", usage: { period: "30", measure: "act", split: "role", by: "ticket" } });
    const view = usageViewSchema.parse(usageView(usageLedgerSchema.parse(ledger), query, "rev", undefined, NOW));
    const roleTime = view.roleTime!;
    expect(roleTime.roleOrder).toHaveLength(512);
    expect(roleTime.roleOverflow).toBe(2);
    expect(roleTime.roleOrder.at(-1)).toBe(ROLE_TIME_OVERFLOW_KEY);
    expect(roleTimeLabel(ROLE_TIME_OVERFLOW_KEY, roleTime.roleLabels)).toBe("Other roles (2)");
    expect(roleTime.scope.totalSeconds).toBe(total);
    expect(Object.values(roleTime.scope.roleSeconds).reduce((sum, seconds) => sum + seconds, 0)).toBe(total);
    expect(roleTime.scope.roleSeconds[ROLE_TIME_OVERFLOW_KEY]).toBeGreaterThan(0);
    const row = roleTime.rows.find((entry) => entry.key === "DEMO-2")!;
    expect(row.totalSeconds).toBe(total);
    expect(Object.values(row.roleSeconds).reduce((sum, seconds) => sum + seconds, 0)).toBe(total);
    expect(row.roleSeconds[ROLE_TIME_OVERFLOW_KEY]).toBe(roleTime.scope.roleSeconds[ROLE_TIME_OVERFLOW_KEY]);
    expect(view.timelines!.rows).toHaveLength(1);
    const timeline = view.timelines!.rows[0]!;
    expect(timeline.totalSeconds).toBe(total);
    expect(Object.values(timeline.roleSeconds).reduce((sum, seconds) => sum + seconds, 0)).toBe(total);
    expect(timeline.roleSeconds[ROLE_TIME_OVERFLOW_KEY]).toBeGreaterThan(0);
    for (const day of timeline.days) expect(Object.values(day.roleSeconds).reduce((sum, seconds) => sum + seconds, 0)).toBe(day.totalSeconds);
    expect(usageViewSchema.safeParse(JSON.parse(JSON.stringify(view))).success).toBe(true);
  });

  it("keeps one visible row's role detailed even when many unrelated roles exist elsewhere", () => {
    const ledger = roleLedger([
      { role: "SWE", at: "2026-11-20T10:00:00Z", active: 3600, ws: "build", ticket: "DEMO-2" },
      ...Array.from({ length: 513 }, (_, i) => ({ role: `other-${i}`, at: "2026-11-20T11:00:00Z", active: 60, ws: "review", ticket: `OTHER-${i}` })),
    ]);
    const query = tokenomicsQuerySchema.parse({ page: "ledger", usage: { period: "30", measure: "act", split: "role", by: "ticket", path: [{ by: "ticket", value: "DEMO-2" }] } });
    const view = usageViewSchema.parse(usageView(usageLedgerSchema.parse(ledger), query, "rev", undefined, NOW));
    expect(view.roleTime!.roleOrder).toEqual(["SWE"]);
    expect(view.roleTime!.roleOverflow).toBe(0);
    expect(view.roleTime!.scope).toMatchObject({ totalSeconds: 3600, roleSeconds: { SWE: 3600 } });
    expect(view.timelines!.rows.map((row) => row.key)).toEqual(["DEMO-2"]);
    expect(view.timelines!.rows[0]!.roleSeconds).toEqual({ SWE: 3600 });
  });

  it("deduplicates long PR references by their complete source while keeping distinct displays and PR numbers", () => {
    const fixture = usageLedgerFixture();
    const live = liveDeliveryFixture(), base = live.delivery!.prs[0]!;
    const prefix = "r".repeat(120);
    const first = `${prefix}a#101`, second = `${prefix}b#102`, query = tokenomicsQuerySchema.parse({ page: "ledger", usage: { period: "30", measure: "act", split: "role", by: "ticket" } });
    live.delivery!.prs = [
      { ...base, ref: first, t: "Long first", keys: ["DEMO-2"], hc: "2026-11-11T08:30:00Z", hm: "2026-11-11T12:00:00Z" },
      { ...base, ref: first, t: "Duplicate source", keys: ["DEMO-2"], hc: "2026-11-11T08:35:00Z", hm: "2026-11-11T12:00:00Z" },
      { ...base, ref: second, t: "Long second", keys: ["DEMO-2"], hc: "2026-11-11T09:00:00Z", hm: "2026-11-11T10:00:00Z" },
    ];
    const view = usageViewSchema.parse(usageView(usageLedgerSchema.parse(fixture), query, "fixture", undefined, NOW, live.delivery));
    const timeline = view.timelines!.rows.find((row) => row.key === "DEMO-2")!;
    expect(timeline.delivery.prs).toHaveLength(2);
    expect(timeline.delivery.prsTruncated).toBe(false);
    const refs = timeline.delivery.prs.map((pr) => pr.ref);
    expect(new Set(refs).size).toBe(2);
    expect(refs.every((ref) => ref.length <= 120 && ref.startsWith("r".repeat(20)))).toBe(true);
    expect(timeline.delivery.prs.map((pr) => [pr.title, pr.ref.endsWith("#101"), pr.ref.endsWith("#102")])).toEqual([
      ["Long first", true, false], ["Long second", false, true],
    ]);
    expect(refs[0]).not.toBe(first.slice(0, 120));
    expect(refs[1]).not.toBe(first.slice(0, 120));
    expect(refs.every((ref) => !/[0-9a-f]{16}/.test(ref))).toBe(true);
    const collidingA = `${prefix}c${"x".repeat(160)}#303`, collidingB = `${prefix}d${"x".repeat(160)}#303`;
    live.delivery!.prs = [
      { ...base, ref: collidingA, t: "Collision first", keys: ["DEMO-2"], hc: "2026-11-11T08:30:00Z", hm: "2026-11-11T12:00:00Z" },
      { ...base, ref: collidingB, t: "Collision second", keys: ["DEMO-2"], hc: "2026-11-11T09:00:00Z", hm: "2026-11-11T10:00:00Z" },
    ];
    const collisionRefs = usageViewSchema.parse(usageView(usageLedgerSchema.parse(fixture), query, "fixture", undefined, NOW, live.delivery)).timelines!.rows[0]!.delivery.prs.map((pr) => pr.ref);
    expect(collisionRefs).toHaveLength(2);
    expect(new Set(collisionRefs).size).toBe(2);
    expect(collisionRefs.every((ref) => ref.length <= 120 && ref.endsWith("#303") && ref.includes("~"))).toBe(true);
    const many = Array.from({ length: LIVE_TIMELINE_PRS + 1 }, (_, index) => ({
      ...base, ref: `${prefix}${String(index).padStart(2, "0")}#${String(200 + index)}`, keys: ["DEMO-2"],
      hc: `2026-11-11T${String(8 + (index % 10)).padStart(2, "0")}:${String(index % 60).padStart(2, "0")}:00Z`,
      hm: `2026-11-11T${String(18 + (index % 3)).padStart(2, "0")}:${String(index % 60).padStart(2, "0")}:00Z`,
    }));
    live.delivery!.prs = many;
    const capped = usageViewSchema.parse(usageView(usageLedgerSchema.parse(fixture), query, "fixture", undefined, NOW, live.delivery)).timelines!.rows[0]!;
    expect(capped.delivery.prs).toHaveLength(LIVE_TIMELINE_PRS);
    expect(capped.delivery.prsTruncated).toBe(true);
    expect(new Set(capped.delivery.prs.map((pr) => pr.ref)).size).toBe(LIVE_TIMELINE_PRS);
    expect(capped.delivery.prs.every((pr) => pr.ref.length <= 120 && /#2\d\d$/.test(pr.ref))).toBe(true);
  });

  it("keeps a short PR label unchanged when a colliding long variant matches it, in either order", () => {
    const fixture = usageLedgerSchema.parse(usageLedgerFixture());
    const live = liveDeliveryFixture(), base = live.delivery!.prs[0]!;
    const query = tokenomicsQuerySchema.parse({ page: "ledger", usage: { period: "30", measure: "act", split: "role", by: "ticket" } });
    const digits = "1234567890".repeat(12).slice(0, 118), tail = digits.slice(-116);
    const shortRef = `r…~1${tail}`, longA = `ra${"x".repeat(8)}#${digits}`, longB = `rb${"x".repeat(8)}#${digits}`, longC = `rx#~1${tail}`;
    expect(shortRef).toHaveLength(120);
    expect([longA, longB, longC].every((ref) => ref.length > 120)).toBe(true);
    const entry = (ref: string, title: string, hourOfDay: number) => ({ ...base, ref, t: title, keys: ["DEMO-2"],
      hc: `2026-11-11T${String(hourOfDay).padStart(2, "0")}:00:00Z`, hm: `2026-11-11T${String(hourOfDay + 1).padStart(2, "0")}:00:00Z` });
    const entries = [entry(longA, "Long A", 8), entry(longB, "Long B", 9), entry(longC, "Long C", 10), entry(shortRef, "Short", 11)];
    const run = (prs: typeof entries) => {
      live.delivery!.prs = prs;
      const started = Date.now();
      const view = usageViewSchema.parse(JSON.parse(JSON.stringify(usageView(fixture, query, "fixture", undefined, NOW, live.delivery))));
      return { elapsed: Date.now() - started, timeline: view.timelines!.rows.find((row) => row.key === "DEMO-2")! };
    };
    const forward = run(entries);
    expect(forward.elapsed).toBeLessThan(1_000);
    const reversed = run([...entries].reverse());
    expect(reversed.elapsed).toBeLessThan(1_000);
    const labels = (timeline: typeof forward.timeline) => Object.fromEntries(timeline.delivery.prs.map((pr) => [pr.title, pr.ref]));
    const expected = { "Long A": `r…~2${tail}`, "Long B": `r…~3${tail}`, "Long C": `r…~4${tail}`, Short: shortRef };
    expect(labels(forward.timeline)).toEqual(expected);
    expect(labels(reversed.timeline)).toEqual(expected);
    expect(forward.timeline.delivery.prsTruncated).toBe(false);
    expect(new Set(Object.values(expected)).size).toBe(4);
    expect(Object.values(expected).every((ref) => ref.length <= 120 && ref.endsWith(tail))).toBe(true);
  }, 5_000);

  it("exports all 40,000 tickets without projection work and keeps interactive timelines bounded in one pass", () => {
    const count = 40_000, base = usageLedgerFixture(), sessions: UsageLedger["sessions"] = [], issues: UsageLedger["issues"] = {}, facts: UsageLedger["facts"] = [], active: number[] = [];
    const at = hour("2026-11-20T10:00:00Z");
    for (let index = 0; index < count; index += 1) {
      const ticket = `T-${String(index).padStart(5, "0")}`;
      sessions.push([`s-${index}`, `Ticket ${index}`, "Workspace", "Codex", "work", "build", "DEMO-1", ticket, "SWE"]);
      issues[ticket] = [`Ticket ${index}`, "In Progress"];
      facts.push([at, index, 0, 100, 0, 0, 0, 1, 1, 0]);
      active.push(60);
    }
    const ledger = usageLedgerSchema.parse({ ...base, issues, sessions, facts, active });
    const query = tokenomicsQuerySchema.parse({ page: "ledger", usage: { period: "30", measure: "act", split: "role", by: "ticket", rows: 10 } });
    const started = Date.now(), csv = usageCsv(ledger, query, "rev");
    expect(Date.now() - started).toBeLessThan(3_000);
    expect(csv.match(/^"T-\d{5}"/gm)).toHaveLength(count);
    expect(csv).toContain('"T-00000","Ticket 0"');
    expect(csv).toContain('"T-39999","Ticket 39999"');
    const interactive = tokenomicsQuerySchema.parse({ page: "ledger", usage: { period: "30", measure: "act", split: "role", by: "ticket", rows: count } });
    let largeScans = 0;
    const originalIncludes = Array.prototype.includes;
    Array.prototype.includes = function (this: unknown[], value: unknown, fromIndex?: number) {
      if (this.length > LIVE_TIMELINE_LIMIT && typeof value === "string" && value.startsWith("T-")) largeScans += 1;
      return originalIncludes.call(this, value, fromIndex);
    } as typeof Array.prototype.includes;
    const viewStarted = Date.now();
    let rawView: ReturnType<typeof usageView>;
    try { rawView = usageView(ledger, interactive, "rev", undefined, NOW); }
    finally { Array.prototype.includes = originalIncludes; }
    expect(Date.now() - viewStarted).toBeLessThan(3_000);
    expect(largeScans).toBe(0);
    const view = usageViewSchema.parse(rawView!);
    expect(view.rows).toHaveLength(count);
    expect(view.timelines!.rows.map((row) => row.key)).toEqual(view.rows.slice(0, LIVE_TIMELINE_LIMIT).map((row) => row.key));
    expect(view.timelines!.omitted).toBe(count - LIVE_TIMELINE_LIMIT);
  }, 15_000);

  it("skips role and timeline projection for CSV while interactive views keep it", () => {
    const ledger = usageLedgerFixture();
    let roleReads = 0;
    for (const session of ledger.sessions) {
      const role = session[8];
      Object.defineProperty(session, 8, { configurable: true, enumerable: true, get() { roleReads += 1; return role; } });
    }
    const query = tokenomicsQuerySchema.parse({ page: "ledger", usage: { period: "30", measure: "act", split: "tool", by: "ticket", rows: 10 } });
    expect(usageCsv(ledger, query, "rev")).toContain('"DEMO-2","Cache the compiler"');
    expect(roleReads).toBe(0);
    const view = usageViewSchema.parse(usageView(ledger, query, "rev", undefined, NOW));
    expect(roleReads).toBeGreaterThan(0);
    expect(view.roleTime?.supported).toBe(true);
    expect(view.timelines?.rows.length).toBeGreaterThan(0);
  });

  it("bounds interactive timeline rows and counts omitted ticket rows exactly", () => {
    const entries = Array.from({ length: 60 }, (_, index) => ({ role: "SWE", at: "2026-11-20T10:00:00Z", active: 60, ticket: `T-${String(index).padStart(2, "0")}`, tokens: 1000 - index }));
    const query = tokenomicsQuerySchema.parse({ page: "ledger", usage: { period: "30", measure: "act", split: "role", by: "ticket", rows: 100 } });
    const view = usageViewSchema.parse(usageView(usageLedgerSchema.parse(roleLedger(entries)), query, "fixture", undefined, NOW));
    expect(view.rows).toHaveLength(60);
    expect(view.timelines!.rows.map((row) => row.key)).toEqual(view.rows.slice(0, LIVE_TIMELINE_LIMIT).map((row) => row.key));
    expect(view.timelines!.omitted).toBe(60 - LIVE_TIMELINE_LIMIT);
  });

  it("bounds PR evidence and active-day lists while keeping exact verified timestamps", () => {
    const fixture = usageLedgerFixture();
    const live = liveDeliveryFixture(), base = live.delivery!.prs[0]!;
    live.delivery!.prs = Array.from({ length: 15 }, (_, i) => ({ ...base, ref: `repo#${20 + i}`, keys: ["DEMO-2"], hc: `2026-11-11T${String(8 + (i % 10)).padStart(2, "0")}:00:00Z`, hm: `2026-11-11T${String(18 + (i % 3)).padStart(2, "0")}:00:00Z` }));
    const days: UsageLedger["facts"] = [], active: number[] = [];
    for (let i = 0; i < 130; i += 1) {
      const at = Math.floor(Date.parse(`2026-01-${String(1 + (i % 28)).padStart(2, "0")}T10:00:00Z`) / 3600000) + Math.floor(i / 28) * 28 * 24;
      days.push([at, 0, 0, 100, 0, 0, 0, 1, 0, 0]); active.push(60);
    }
    const long = { ...fixture, generated: "2026-05-20T16:00:00+00:00", newest: "2026-05-20T15:00:00+00:00", facts: days, active };
    const view = usageViewSchema.parse(usageView(usageLedgerSchema.parse(long), tokenomicsQuerySchema.parse({ page: "ledger", usage: { period: "all", measure: "act", split: "role", by: "ticket" } }), "fixture", undefined, NOW, live.delivery));
    expect(view.timelines!.rows).toHaveLength(1);
    const timeline = view.timelines!.rows[0]!;
    expect(timeline.delivery.prs).toHaveLength(12);
    expect(timeline.delivery.prsTruncated).toBe(true);
    expect(timeline.days).toHaveLength(120);
    expect(timeline.daysTruncated).toBe(true);
    expect(Date.parse(timeline.days[0]!.day)).toBeLessThan(Date.parse(timeline.days.at(-1)!.day));
    for (const pr of timeline.delivery.prs) { expect(pr.openedAt).not.toBeNull(); expect(pr.mergedAt).not.toBeNull(); }
  });
});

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
import { tokenomicsQuerySchema, type TokenomicsQuery } from "../shared/tokenomics";
import { nextGroup, usageCsv, usageLedgerSchema, usageView, usageViewSchema, type UsageLedger } from "../shared/usage-ledger";
import { usageLedgerFixture } from "./fixtures/usage-ledger";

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
    expect(labels(v)).toEqual([["Build", 1500], ["No workstream", 250], ["Review desk", 250]]);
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
    expect(tickets.rows[0]).toMatchObject({ title: "Cache the compiler", parts: [["SWE", 1000]] }); expect(tickets.totals.tokens).toBe(1500);
    expect(labels(view({ by: "session", path: [{ by: "ws", value: "" }] }))).toEqual([["Quick question", 250]]);
    expect(nextGroup("ws", "build", [])).toBe("epic"); expect(nextGroup("ws", "", [])).toBe("session");
    expect(nextGroup("role", "SWE", [{ by: "ws" }, { by: "epic" }])).toBe("session");
  });
  it("splits every row by role, provider or tool without losing a token", () => {
    for (const split of ["role", "vendor", "tool"] as const) for (const by of ["ws", "epic", "ticket", "role", "model", "tool", "session"] as const)
      for (const r of view({ by, split }).rows) expect(r.parts.reduce((a, p) => a + p[1], 0), `${by}/${split}/${r.label}`).toBe(r.totals.tokens);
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
    const v = view({ rows: 1 }); expect(v.rows).toHaveLength(1); expect(v.rowCount).toBe(3); expect(v.rest).toBe(500);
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

import { mkdir, mkdtemp, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it, vi } from "vitest";
vi.mock("react-native", () => ({ Pressable: "Pressable", ScrollView: "ScrollView", Text: "Text", View: "View", useWindowDimensions: () => ({ width: 390, fontScale: 1 }) }));
vi.mock("@getpaseo/plugin/client/ui", () => ({ Icon: "Icon", ScrollView: "ScrollView", TextInput: "TextInput", Modal: "Modal" }));
vi.mock("@getpaseo/plugin/client/react-native", () => ({ Icon: "Icon" }));
import { usageChange, usageWarning } from "../client/usage-overview";
import { readUsageView } from "../server/usage-ledger";
import { tokenomicsQuerySchema, type TokenomicsQuery } from "../shared/tokenomics";
import { nextGroup, usageCsv, usageLedgerSchema, usageView, usageViewSchema } from "../shared/usage-ledger";
import { usageLedgerFixture } from "./fixtures/usage-ledger";

const view = (usage: Partial<TokenomicsQuery["usage"]> = {}, rest: Partial<TokenomicsQuery> = {}) => usageViewSchema.parse(usageView(usageLedgerSchema.parse(usageLedgerFixture()), tokenomicsQuerySchema.parse({ period: "30", ...rest, usage }), "fixture"));
const labels = (v: ReturnType<typeof view>) => v.rows.map((r) => [r.label, r.totals.tokens]);

describe("Tokenomics usage overview", () => {
  it("shows all recorded work, including work outside every workstream, and compares equal periods", () => {
    const v = view();
    expect(v.period).toMatchObject({ from: "2026-11-01", to: "2026-11-30" });
    expect(labels(v)).toEqual([["Build", 1500], ["No workstream", 250], ["Review desk", 250]]);
    expect(v.totals).toMatchObject({ tokens: 2000, cost: 13, requests: 10, sessions: 4, unpriced: 250 });
    expect(v.series).toHaveLength(30); expect(v.series.reduce((a, s) => a + s.tokens, 0)).toBe(v.totals.tokens);
    // Daily checks began on 25 October; comparing with incomplete records before that would invent growth.
    expect(v.prior).toBeNull(); expect(v.coverage).toMatchObject({ since: "25 Oct", partialBefore: false }); expect(view({}, { period: "14" }).prior).toMatchObject({ tokens: 1000 });
    expect(usageWarning(view({}, { period: "90" }))).toBe("Records before 25 Oct are incomplete, checks were missed 10 Nov – 12 Nov and 250 tokens have no price; totals are a lower bound.");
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
  it("counts a day by Oslo time and marks days with a missed check", () => {
    const v = view(); expect(v.series.filter((s) => s.incomplete).map((s) => s.at)).toEqual(["2026-11-10", "2026-11-11", "2026-11-12"]);
    const late = usageLedgerFixture(); late.facts = [[Date.parse("2026-11-29T23:00:00Z") / 3600000, 0, 0, 1, 0, 0, 0, 1, 0, 0]];
    expect(usageView(late, tokenomicsQuerySchema.parse({ period: "7" }), "x").series.at(-1)).toMatchObject({ at: "2026-11-30", tokens: 1 });
    // The clock changed on 25 October; each day still owns exactly its own hours.
    const autumn = usageLedgerFixture(); autumn.facts = ["2026-10-24T21:59:00Z", "2026-10-24T22:00:00Z", "2026-10-25T22:59:00Z", "2026-10-25T23:00:00Z"].map((t) => [Math.floor(Date.parse(t) / 3600000), 0, 0, 1, 0, 0, 0, 1, 0, 0]);
    expect(usageView(autumn, tokenomicsQuerySchema.parse({ period: "custom", from: "2026-10-23", to: "2026-10-27" }), "x").series.map((s) => s.tokens)).toEqual([0, 1, 2, 1, 0]);
  });
  it("says why a total is too low and never shows a missing price as free", () => {
    expect(usageWarning(view())).toBe("Checks were missed 10 Nov – 12 Nov and 250 tokens have no price; totals are a lower bound.");
    expect(usageWarning(view({}, { period: "14" }))).toBe("250 tokens have no price; cost is a lower bound."); expect(usageWarning(view({}, { period: "1" }))).toBe("");
    expect(view().coverage.unpricedModels).toEqual(["demo-unpriced"]);
    expect([usageChange(150, 100), usageChange(50, 100), usageChange(5, 0), usageChange(5, null), usageChange(5000, 1)]).toEqual(["▲ 50%", "▼ 50%", "new", "", "▲ >10×"]);
  });
  it("limits rows on screen, states the rest, and exports all of them", () => {
    const v = view({ rows: 1 }); expect(v.rows).toHaveLength(1); expect(v.rowCount).toBe(3); expect(v.rest).toBe(500);
    const csv = usageCsv(usageLedgerFixture(), tokenomicsQuerySchema.parse({ period: "30", usage: { rows: 1 } }), "rev");
    expect(csv).toContain('"build","Build","1500"'); expect(csv).toContain('"","No workstream","250"'); expect(csv).toContain("Checks missed");
  });
  it("reads only a valid ledger inside the configured root", async () => {
    const root = await mkdtemp(join(tmpdir(), "usage-ledger-")), outside = await mkdtemp(join(tmpdir(), "usage-outside-")), query = tokenomicsQuerySchema.parse({ period: "30" });
    try {
      expect((await readUsageView(null, query)).status).toBe("unavailable");
      await mkdir(join(root, "_stats")); expect((await readUsageView(root, query)).message).toContain("no usage ledger yet");
      await writeFile(join(root, "_stats/usage.json"), JSON.stringify(usageLedgerFixture())); expect((await readUsageView(root, query)).totals.tokens).toBe(2000);
      const wrong = usageLedgerFixture(); wrong.facts[0]![1] = 99; await writeFile(join(root, "_stats/usage.json"), JSON.stringify(wrong));
      expect(await readUsageView(root, query)).toMatchObject({ status: "unavailable", message: expect.stringContaining("malformed") });
      await writeFile(join(outside, "usage.json"), JSON.stringify(usageLedgerFixture())); await rm(join(root, "_stats"), { recursive: true }); await symlink(outside, join(root, "_stats"));
      expect((await readUsageView(root, query)).status).toBe("unavailable");
    } finally { await rm(root, { recursive: true, force: true }); await rm(outside, { recursive: true, force: true }); }
  });
});

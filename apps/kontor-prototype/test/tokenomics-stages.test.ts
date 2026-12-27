import { describe, expect, it } from "vitest";
import { tokenomicsRpc } from "../src/fixtures/tokenomics";
import { SCENARIOS } from "../src/scenarios";
import { deriveRoleTiming, stageTimingSchema } from "../../paseo-plugin/shared/tokenomics-stages";
import { usageViewSchema } from "../../paseo-plugin/shared/usage-ledger";

describe("tokenomics-stages synthetic scenario gate", () => {
  it("attaches stage timing and its reconciling role ledger only when the tokenomics-stages scenario asks for it", () => {
    const plain = usageViewSchema.parse(tokenomicsRpc("tokenomics.usage", { page: "ledger" }, false));
    expect(plain.stages).toBeUndefined();
    expect(plain.totals.tokens).toBe(2000);
    expect(plain.totals.hours).toBeCloseTo(13200 / 3600, 5);
    expect(plain.timed).toBe(true);
    expect(plain.roleTime).toMatchObject({ supported: true, rowsSupported: true, hasRoleTime: true, scope: { totalSeconds: 13200 } });
    expect(plain.roleTime!.scope.roleSeconds).toEqual({ SWE: 7200, QA: 3600, REV: 1800, DIRECT: 600 });
    const plainTickets = usageViewSchema.parse(tokenomicsRpc("tokenomics.usage", { page: "ledger", usage: { period: "30", by: "ticket", measure: "act", split: "role" } }, false));
    expect(plainTickets.stages).toBeUndefined();
    expect(plainTickets.timelines!.rows.map((row) => row.key)).toEqual(["DEMO-2", "DEMO-3"]);
    expect(plainTickets.timelines!.rows[0]).toMatchObject({ key: "DEMO-2", totalSeconds: 7200, roleSeconds: { SWE: 7200 }, days: [{ day: "2026-11-11", totalSeconds: 7200, roleSeconds: { SWE: 7200 } }] });
    expect(plainTickets.timelines!.rows[0]!.delivery).toMatchObject({ status: "available", incomplete: false, issueFound: false, prs: [], prsTruncated: false });
    const staged = usageViewSchema.parse(tokenomicsRpc("tokenomics.usage", { page: "ledger", usage: { period: "30", measure: "act", split: "role" } }, false, true));
    expect(staged.stages).toBeDefined();
    expect(staged.roleTime).toMatchObject({ scope: { totalSeconds: Math.round(staged.totals.hours * 3600) } });
    const timing = stageTimingSchema.parse(staged.stages);
    expect(timing.tickets.map((ticket) => ticket.key)).toEqual(["DEMO-2", "DEMO-3", "DEMO-4", "DEMO-5", "DEMO-6"]);
    expect(timing.roleTime).toHaveLength(24);
    expect(staged.totals.tokens).toBe(259200);
    expect(staged.totals.hours).toBe(39.5);
    expect(staged.rows.map((row) => [row.key, row.label])).toEqual([["build", "Build"], ["review", "Review desk"], ["", "No workstream"]]);
    const summary = deriveRoleTiming(timing, { path: [], period: { from: staged.period.from, to: staged.period.to }, group: "ws" });
    expect(summary.supported).toBe(true);
    expect(summary.scope.totalSeconds).toBe(Math.round(staged.totals.hours * 3600));
    for (const row of staged.rows) expect(summary.rows[row.key]!.totalSeconds).toBe(Math.round(row.totals.hours * 3600));
    expect(staged.totals.tokens).not.toBe(plain.totals.tokens);
  });

  it("keeps the scenario deterministic and defaults to Hours and Role with synthetic data", () => {
    const scenario = SCENARIOS.find((entry) => entry.id === "tokenomics-stages"), plainScenario = SCENARIOS.find((entry) => entry.id === "tokenomics");
    expect(scenario).toBeDefined(); expect(plainScenario).toBeDefined();
    expect(scenario!.start).toMatchObject({ tab: "Tokenomics", tokenomicsUsage: { measure: "act", split: "role" } });
    expect(scenario!.tokenomicsSource).toBeUndefined();
    expect(plainScenario!.summary).toContain("no synthetic stage spans or releases");
    expect(scenario!.summary).toContain("this scenario alone attaches the rich synthetic stage fixture");
    expect(tokenomicsRpc("tokenomics.usage", { page: "ledger" }, false, true)).toEqual(tokenomicsRpc("tokenomics.usage", { page: "ledger" }, false, true));
    expect(tokenomicsRpc("tokenomics.usage", { page: "ledger" }, false, false)).toEqual(tokenomicsRpc("tokenomics.usage", { page: "ledger" }, false, false));
  });
});

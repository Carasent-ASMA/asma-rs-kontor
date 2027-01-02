import { describe, expect, it } from "vitest";
import { accountLimits, formatObservedTime, historyWindow, elapsedHistory } from "../client/account-limits";
import { capacityHistorySchema, type CapacityHistory, type HistorySeries } from "../shared/capacity-history";

const at = (minute: number) => new Date(Date.UTC(2026, 11, 1, 0, minute)).toISOString();
function series(key: string): HistorySeries {
  return { accountKey: key, key, accountTag: key, provider: "vendor", source: "zerosub", window: "Weekly",
    points: [0, 5, 10, 15, 20, 25, 30].map(m => ({ at: at(m), collectedAt: at(m), reset: null, used: m * 3, quality: "observed" })) };
}
const A = "accountA", B = "accountB";
function fixture(): CapacityHistory {
  return capacityHistorySchema.parse({ from: at(0), to: at(30), sampleIntervalMs: 300000, partial: false, truncated: false, reduced: false,
    coverage: [], series: [series(A), series(B), { ...series(A), key: "accountZ", window: "5 hours" }],
    limits: [{ accountKey:A, state:"limited", at:at(1), until:at(12) }, { accountKey:A, state:"limited", at:at(5), until:at(28) },
      { accountKey:A, state:"ready", at:at(21), until:null }, { accountKey:B, state:"limited", at:at(16), until:at(25) },
      { accountKey:B, state:"ready", at:at(26), until:null }] });
}
describe("Account-level routing evidence", () => {
  it("counts entries once across windows and distinguishes summed, elapsed and simultaneous minutes", () => {
    const report = accountLimits(fixture(), [], []);
    expect(report).toMatchObject({ count: 2, accountMs: 30*60000, elapsedMs: 25*60000, overlapMs: 5*60000, partial: false });
    // The 90% reading is exactly at the exclusive upper edge.
    expect(report.rows[0]?.peak).toBe(75);
    expect(accountLimits(fixture(), ["vendor"], [B])).toMatchObject({ count:1, accountMs:600000, overlapMs:null });
  });
  it("refuses overlap when a series is missing and ignores a parallel native identity", () => {
    const data = fixture();
    data.series[1]!.source = "paseo";
    expect(accountLimits(data, [], [])).toMatchObject({ count:2, partial:true, accountMs:1200000, overlapMs:null });
  });
  it("does not use reset estimates as ends or put entries at the exclusive boundary in this period", () => {
    const data = fixture();
    data.limits.at(-1)!.at = data.to;
    expect(accountLimits(data, [], [B])).toMatchObject({ count:1, accountMs:0, partial:true });
    expect(formatObservedTime(0,true)).toBe("Unknown");
  });
  it("refuses contradictions, truncation, and observation gaps", () => {
    const data = fixture();
    data.limits.push({ accountKey:A, state:"ready", at:at(1), until:null });
    data.series[1]!.points.splice(1,5);
    expect(accountLimits(data, [], [])).toMatchObject({ count:1, accountMs:0, partial:true, overlapMs:null });
    expect(accountLimits({ ...fixture(), truncated:true }, [], []).accountMs).toBe(0);
  });
});

describe("filtered evidence", () => {
  it("keeps missing or conflicting provider attribution visible without claiming an overlap", () => {
    const data = fixture();
    data.limits.push({ accountKey:"accountC", state:"limited", at: at(3), until:null });
    for (const variant of [data, { ...data, series: [...data.series, series("accountC"),
      { ...series("accountC"), key:"accountD", provider:"another" }] }]) {
      const result = accountLimits(variant, ["vendor"], []);
      expect(result).toMatchObject({ partial:true, overlapMs:null, count:2, unattributed:1 });
      expect(result.rows.map(row => row.key)).toEqual([A,B]);
      expect(accountLimits(variant, ["vendor"], [A,B]).overlapMs).toBe(300000);
    }
  });
  it("withholds overlap for a missing selected account or an invalid period", () => {
    expect(accountLimits(fixture(),[],[A,B,"accountC"])).toMatchObject({ partial:true, overlapMs:null });
    expect(accountLimits({ ...fixture(), to:at(0) },[],[])).toMatchObject({ partial:true, overlapMs:null });
  });
});

it("clips limits, observations and coverage to the same exact period without losing unknowns", () => {
  const data = fixture();
  data.coverage.push({ from:at(0), to:at(30), source:"zerosub", status:"ok" });
  const result = historyWindow(data, Date.parse(at(5)), Date.parse(at(21)));
  expect(result.series[0]!.points.map(p => p.at)).toEqual([5,10,15,20].map(at));
  expect(result.coverage).toMatchObject([{from:at(5),to:at(21)}]);
  expect(result.limits.map(l => l.at)).toEqual([1,5,16].map(at));
  expect(historyWindow(data, Date.parse(at(0)), Date.parse(at(40))).partial).toBe(true);
});

it("excludes future time from calendar gaps and never reports a future range as observed", () => {
  const data = fixture();
  expect(elapsedHistory(data, Date.parse(at(21)))?.to).toBe(at(21));
  expect(elapsedHistory(data, Date.parse(at(0)))).toBeNull();
  expect(elapsedHistory(data, Date.parse(at(31)))).toBe(data);
});

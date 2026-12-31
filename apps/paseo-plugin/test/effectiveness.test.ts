import { describe, expect, it, vi } from "vitest";
import type { PilotTask } from "../shared/fleet";
import { effectiveness } from "../client/effectiveness";

vi.mock("react-native", () => ({ Text: "Text", View: "View" }));
vi.mock("../client/page-controls", () => ({}));
vi.mock("@getpaseo/plugin/client", () => ({}));

describe("pilot effectiveness", () => {
  const task: PilotTask = { epic: "E-1", task: "E-2", firstPass: null, rounds: 0, recurring: null, regressions: null,
    repeats: null, seconds: null, costUsd: null, confirmed: null, findings: null };
  const zero = { ...task, task: "E-3", firstPass: true, recurring: 0, regressions: 0, repeats: 0, seconds: 0, costUsd: 0, confirmed: 0, findings: 0 };

  it("distinguishes a measured zero, no findings and missing reports", () => {
    expect(effectiveness([task]).map(row => row.value)).toEqual([
      "Unknown", "0.0", "Unknown", "Unknown", "Unknown", "Unknown", "Unknown", "Unknown",
    ]);
    expect(effectiveness([zero]).map(row => row.value)).toEqual([
      "1 of 1", "0.0", "0", "0", "0", "0s", "$0.00", "No findings",
    ]);
  });

  it("uses only known measurements and flags partial totals independently", () => {
    const measures = effectiveness([task, zero, { ...task, task: "E-4", firstPass: false, rounds: 2, recurring: 1, regressions: 2,
      repeats: 3, seconds: 3661, costUsd: 0.001, confirmed: 1, findings: 2 }]);
    expect(measures.map(row => row.value)).toEqual(["1 of 2", "0.7", "1", "2", "3", "1h 1m 1s", "<$0.01", "1 of 2"]);
    expect(measures.map(row => row.coverage)).toEqual(measures.map(row => row.label === "Rounds per task" ? null : "2 of 3 tasks"));
  });
});

import { describe, expect, it } from "vitest";
import { SCENARIOS } from "../src/scenarios";
import { goalSchema } from "../../paseo-plugin/shared/goal";
import { GOAL_STATES, goalIn } from "../src/fixtures/goal";

describe("goal prototype scenario", () => {
  it("is listed and shows every status a person can meet", () => {
    expect(SCENARIOS.find(({ id }) => id === "goal")).toMatchObject({ inventory: "none", sources: false });
    expect(new Set(GOAL_STATES.map(({ id }) => goalIn(id)?.status))).toEqual(new Set([undefined, ...goalSchema.shape.status.options]));
  });
  it("exercises a valid phone proposal longer than one screen", () => {
    const goal = goalSchema.parse(goalIn("long"));
    expect(goal.suggested!.draft.result.length).toBeGreaterThan(500);
    expect(goal.result.length + goal.suggested!.why.length).toBeGreaterThan(500);
  });
  it("has no limit by default and no agent runs before the start", () => {
    for (const { id } of GOAL_STATES) expect(goalIn(id)?.limit ?? null).toBeNull();
    expect(goalIn("start")).toMatchObject({ runs: 0, started: null, history: [] });
    expect(goalIn("change")!.suggested!.draft.result).not.toBe(goalIn("change")!.result);
  });
});

import { describe, expect, it } from "vitest";
import { snapshotSchema } from "../../paseo-plugin/shared/team-runs";
import { afterDecision, teamSnapshot } from "../src/fixtures/team-runs";
import { SCENARIOS } from "../src/scenarios";

describe("Teams in a lead chat", () => {
  it("keeps all 19 specialists and one decision in valid synthetic data", () => {
    expect(SCENARIOS.find(item => item.id === "teams")).toMatchObject({ sources: false, inventory: "none" });
    const { runs } = snapshotSchema.parse(teamSnapshot());
    expect(runs.map(run => run.slots.length)).toEqual([4, 4, 4, 5, 2]);
    expect(new Set(runs.flatMap(run => run.slots.map(slot => slot.agentId))).size).toBe(19);
    expect(runs.filter(run => run.decision)).toHaveLength(1);
    expect(runs.filter(run => run.slots.every(slot => slot.state === "done"))).toHaveLength(1);
  });
  it("changes the exact question or applies a new observation without altering the original run", () => {
    const source = teamSnapshot();
    const changed = snapshotSchema.parse(afterDecision(source, "drafts", true));
    const answered = snapshotSchema.parse(afterDecision(source, "drafts", false));
    expect(changed.runs[0]!.decision!.version).toBe(8);
    expect(answered.runs[0]!.decision).toBeNull();
    expect(answered.runs[0]!.slots.map(slot => slot.state)).toEqual(["done", "working", "idle", "idle"]);
    expect(source.runs[0]!.decision!.version).toBe(7);
    expect(answered.runs.slice(1)).toEqual(source.runs.slice(1));
  });
  it("exercises incomplete membership and distinct runs with the same ticket", () => {
    const { runs, ungrouped } = snapshotSchema.parse(teamSnapshot("partial"));
    expect(runs[0]!.slots.filter(slot => slot.agentId)).toHaveLength(3);
    expect(ungrouped).toHaveLength(1);
    const repeated = snapshotSchema.parse(teamSnapshot("long")).runs.filter(run => run.ticket === "DEMO-9938");
    expect(new Set(repeated.map(run => run.id)).size).toBe(2);
    expect(repeated[1]!.slots.filter(slot => slot.role === "QA")).toHaveLength(2);
    expect(teamSnapshot("empty").runs).toEqual([]);
  });
});

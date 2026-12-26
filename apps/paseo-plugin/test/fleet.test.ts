import { describe, expect, it } from "vitest";
import { changedRoles, draftOf, editSteps, firstOpen, isChanged, stepRoom, stepsOf, type FleetView } from "../shared/fleet";

const role = (ref: string, name: string, chain: string) => ({ ref, team: "Team", name, chain, avoids: null });
const VIEW: FleetView = {
  revision: "r1", active: true, activeSince: null, folder: "fleet.yml",
  models: [{ alias: "a", id: "a-1", vendor: "one", efforts: ["high"], free: false, usable: true },
    { alias: "b", id: "b-1", vendor: "two", efforts: [], free: false, usable: true },
    { alias: "c", id: "c-1", vendor: "three", efforts: [], free: true, usable: true }],
  chains: { check: [["a@high"], ["b"], ["c"]], build: [["b"]] },
  roles: [role("x/verify", "Verify", "check"), role("y/verify", "Verify", "check"), role("x/build", "Build", "build")],
  room: [{ vendor: "one", label: "One", state: "limited", until: null }, { vendor: "two", label: "Two", state: "ready", until: null }],
};

describe("fleet draft", () => {
  it("changes every role that shares the steps, or gives one role its own", () => {
    const start = draftOf(VIEW), all = editSteps(VIEW, start, VIEW.roles[0]!, [["b"]], false);
    expect(changedRoles(VIEW, all).map(({ ref }) => ref)).toEqual(["x/verify", "y/verify"]);
    const one = editSteps(VIEW, start, VIEW.roles[0]!, [["b"]], true);
    expect(changedRoles(VIEW, one).map(({ ref }) => ref)).toEqual(["x/verify"]);
    expect(one.bindings["x/verify"]).toBe("check-verify");
    expect(stepsOf(one, "y/verify")).toEqual(VIEW.chains.check);
    // Its second edit stays in its own chain, and a second role never lands in the first one's.
    expect(editSteps(VIEW, one, VIEW.roles[0]!, [["c"]], true).bindings["x/verify"]).toBe("check-verify");
    const both = editSteps(VIEW, { ...one, bindings: { ...one.bindings, "x/build": "check" } }, VIEW.roles[1]!, [["c"]], true);
    expect(both.bindings["y/verify"]).toBe("check-verify-2");
  });
  it("counts an edit that was taken back as no change", () => {
    const changed = editSteps(VIEW, draftOf(VIEW), VIEW.roles[2]!, [["c"]], false);
    expect(isChanged(VIEW, changed)).toBe(true);
    expect(isChanged(VIEW, editSteps(VIEW, changed, VIEW.roles[2]!, [["b"]], false))).toBe(false);
    expect(draftOf(VIEW)).not.toHaveProperty("atLimit");
  });
  it("skips a step at its limit and never calls an unreported vendor ready", () => {
    expect(firstOpen(VIEW, VIEW.chains.check!)).toBe(1);
    expect(stepRoom(VIEW, ["c"])).toBe("unknown");
    expect(stepRoom(VIEW, ["a@high", "c"])).toBe("unknown");
    expect(firstOpen(VIEW, [["a@high"]])).toBe(-1);
  });
});

it("names vendors from the shared maps and leaves unknown vendors as written", async () => {
  const { vendorLabel } = await import("../shared/fleet");
  expect([vendorLabel("anthropic"), vendorLabel("claude"), vendorLabel("openai"), vendorLabel("codex"), vendorLabel("deepseek"), vendorLabel("xai"), vendorLabel("acme")])
    .toEqual(["Claude", "Claude", "ChatGPT", "ChatGPT", "DeepSeek", "xAI", "acme"]);
});

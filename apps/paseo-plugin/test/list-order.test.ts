import { describe, expect, it } from "vitest";
import { heldOrder, ORDER_HOLD_MS } from "../client/list-order";

const T = 1_000_000;
const held = (ids: string[], key = "k", at = T) => ({ ids, key, at });

describe("held list order", () => {
  it("takes the next order as it is, stamped now, with nothing held or for a new view", () => {
    expect(heldOrder(null, ["a", "b"], "k", T)).toEqual(held(["a", "b"]));
    expect(heldOrder(held(["a", "b", "c"]), ["c", "b", "a"], "other", T + 1)).toEqual(held(["c", "b", "a"], "other", T + 1));
  });

  it("keeps shown rows where they are within the hold and keeps the stamp", () => {
    expect(heldOrder(held(["a", "b", "c"]), ["c", "a", "b"], "k", T + ORDER_HOLD_MS - 1)).toEqual(held(["a", "b", "c"]));
  });

  it("re-sorts once the hold has run out, stamped now", () => {
    expect(heldOrder(held(["a", "b", "c"]), ["c", "a", "b"], "k", T + ORDER_HOLD_MS)).toEqual(held(["c", "a", "b"], "k", T + ORDER_HOLD_MS));
  });

  it("puts arrivals on top in their next order and drops departures at once, within the hold", () => {
    expect(heldOrder(held(["a", "b", "c"]), ["x", "c", "y", "a"], "k", T + 1)).toEqual(held(["x", "y", "a", "c"]));
  });

  it("ends the hold when the clock went back", () => {
    expect(heldOrder(held(["a", "b"]), ["b", "a"], "k", T - 1)).toEqual(held(["b", "a"], "k", T - 1));
  });
});

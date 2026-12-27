import { describe, expect, it } from "vitest";
import { embedOf, queryOf, readState } from "../src/studio";

describe("studio servers", () => {
  it("connects two servers, each with its own Kontor, unless one is asked for", () => {
    const two = readState("?sidebar=kontor"), one = readState("?sidebar=kontor&hosts=1");
    expect(embedOf(two, "fine", 0)).toContain("&sidebar=kontor&hosts=2&kontor=2");
    expect(embedOf(one, "fine", 0)).not.toContain("hosts=");
  });
  it("keeps the choice in the address", () => {
    for (const hosts of ["1", "2"] as const) expect(readState(queryOf({ ...readState(""), hosts })).hosts).toBe(hosts);
  });
});

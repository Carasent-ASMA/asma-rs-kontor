import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { embedOf, queryOf, readState, SizeBar } from "../src/studio";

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

describe("studio custom size", () => {
  const size = (search: string) => { const { layout, width, height, pointer } = readState(search); return [layout, width, height, pointer]; };
  it("reads a size and pointer", () => {
    expect(size("?layout=custom&width=1265&height=700&pointer=touch")).toEqual(["custom", 1265, 700, "touch"]);
  });
  it("falls back for missing or unreadable values, each on its own", () => {
    for (const search of ["", "&width=&height=abc&pointer=pen", "&width=Infinity&height=%20"]) expect(size(`?layout=custom${search}`)).toEqual(["custom", 1280, 800, "mouse"]);
    expect(size("?layout=custom&width=900&height=tall")).toEqual(["custom", 900, 800, "mouse"]);
  });
  it("keeps whole pixels inside the limits", () => {
    expect(size("?layout=custom&width=1&height=-5")).toEqual(["custom", 320, 320, "mouse"]);
    expect(size("?layout=custom&width=99999&height=99999")).toEqual(["custom", 3840, 3840, "mouse"]);
    expect(size("?layout=custom&width=1264.6&height=700.2")).toEqual(["custom", 1265, 700, "mouse"]);
  });
  it("keeps the size in the address and leaves a mouse out", () => {
    const mouse = "?scenario=integrated-review&theme=dark&layout=custom&width=1265&height=700";
    expect(queryOf(readState(mouse))).toBe(mouse);
    expect(queryOf(readState(`${mouse}&pointer=touch&sidebar=kontor&hosts=1`))).toBe(`${mouse}&pointer=touch&sidebar=kontor&hosts=1`);
  });
  it("leaves the other layouts' addresses as they were", () => {
    for (const layout of ["both", "phone", "desktop"] as const) {
      const address = `?scenario=integrated-review&theme=dark&layout=${layout}`;
      expect(queryOf(readState(`${address}&width=900&height=700&pointer=touch`))).toBe(address);
      expect(queryOf({ ...readState(address), width: 900, height: 700, pointer: "touch" })).toBe(address);
    }
  });
  it("offers sizes and zoom but no pointer choice, which comes from a preset or the address", () => {
    const bar = renderToStaticMarkup(createElement(SizeBar, { state: readState("?layout=custom&width=390&height=844&pointer=touch"), fit: false, onFit() {}, onSize() {}, onChoose() {} }));
    expect([...bar.matchAll(/aria-label="([^"]+)"/g)].map(([, label]) => label)).toEqual(["Custom size", "Size preset", "Zoom"]);
    expect(bar).not.toMatch(/Mouse|Touch/);
  });
  it("frames the same address at every size, so resizing never reloads it", () => {
    const small = readState("?layout=custom&width=400&height=500"), large = readState("?layout=custom&width=2000&height=1000");
    expect(embedOf(small, "fine", 0)).toBe(embedOf(large, "fine", 0));
    expect(embedOf(large, "fine", 0)).not.toMatch(/width|height|2000|1000/);
  });
});

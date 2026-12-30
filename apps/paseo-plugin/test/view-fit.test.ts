import { describe, expect, it } from "vitest";
import { fitViews, VIEW_GAP, VIEWS_INSET } from "../client/view-fit";

/** Eight 50 px views and a 60 px More. */
const header = { tabs: Array<number>(8).fill(50), more: 60, usual: 6 };
/** The exact width of `tabs` views after the inset, with More after them when given. */
const line = (tabs: number, more = 0) => VIEWS_INSET + tabs * 50 + (tabs - 1) * VIEW_GAP + (more ? VIEW_GAP + more : 0);

describe("desktop views that fit the tab line", () => {
  it("shows every view, and leaves no room for More, while all fit", () => {
    expect(fitViews({ ...header, row: 3000 })).toBe(8);
    expect(fitViews({ ...header, row: line(8) })).toBe(8);
  });
  it("makes room for More as soon as one pixel is missing", () => {
    // 60 px of More displaces two 50 px views, not just the last one.
    expect(fitViews({ ...header, row: line(8) - 1 })).toBe(6);
  });
  it("keeps the last view that fits only because More is not needed", () => {
    // Seven views and More would not fit here either, but all eight views alone do.
    expect(line(8)).toBeLessThan(line(7, 60));
    expect(fitViews({ ...header, row: line(8) })).toBe(8);
    // With a More narrower than a view, dropping the last view is enough.
    expect(fitViews({ ...header, more: 30, row: line(8) - 1 })).toBe(7);
  });
  it("fills the line to an exact fit beside More, below the usual number too", () => {
    expect(fitViews({ ...header, row: line(4, 60) })).toBe(4);
    expect(fitViews({ ...header, row: line(4, 60) - 1 })).toBe(3);
  });
  it("never shows fewer views on a wider line", () => {
    const tabs = [72, 71, 43, 51, 53, 62, 83, 70, 126, 45, 59, 49, 55, 63];
    const counts = Array.from({ length: 1200 }, (_, row) => fitViews({ tabs, more: 64, usual: 6, row: row + 1 }));
    expect(counts.every((count, at) => at === 0 || count >= counts[at - 1]!)).toBe(true);
    expect([counts[0], counts.at(-1)]).toEqual([1, 14]);
  });
  it("always keeps one view, however narrow the line", () => {
    expect(fitViews({ ...header, row: 90 })).toBe(1);
    expect(fitViews({ ...header, row: 1 })).toBe(1);
  });
  it("shows the usual views until everything is measured", () => {
    const row = 3000;
    expect(fitViews(header)).toBe(6);
    expect(fitViews({ ...header, row: 0 })).toBe(6);
    expect(fitViews({ ...header, row, more: undefined })).toBe(6);
    expect(fitViews({ ...header, row, tabs: [...header.tabs.slice(1), undefined] })).toBe(6);
  });
});

import { describe, expect, it } from "vitest";
import { GROUP_GRID_GAP, groupCellPosition, groupGridHeight, groupRowHeights, groupRowTops, nearestGroupCell } from "../client/group-grid-layout";

describe("ASMA-10001 group grid layout", () => {
  it("gives each row its own height from its two tiles, never under the control height", () => {
    expect(groupRowHeights([52, 52, 40, 40, undefined, 50, 74, 74, 66], 40)).toEqual([52, 40, 50, 74, 66]);
    expect(groupRowHeights([52], 40)).toEqual([52]);
    expect(groupRowHeights([], 40)).toEqual([]);
    expect(groupRowHeights([31, 39], 40)).toEqual([40]);
  });

  it("places cells by cumulative uneven rows and keeps one grid height for all rows", () => {
    const rows = [52, 40, 50, 74];
    expect(groupRowTops(rows)).toEqual([0, 56, 100, 154]);
    expect(groupGridHeight(rows)).toBe(52 + 40 + 50 + 74 + 3 * GROUP_GRID_GAP);
    expect(groupGridHeight([])).toBe(0);
    expect(groupCellPosition(0, 100, rows)).toEqual({ x: 0, y: 0 });
    expect(groupCellPosition(1, 100, rows)).toEqual({ x: 104, y: 0 });
    expect(groupCellPosition(2, 100, rows)).toEqual({ x: 0, y: 56 });
    expect(groupCellPosition(5, 100, rows)).toEqual({ x: 104, y: 100 });
    expect(groupCellPosition(6, 100, rows)).toEqual({ x: 0, y: 154 });
    expect(groupCellPosition(7, 100, rows)).toEqual({ x: 104, y: 154 });
  });

  it("finds the nearest cell using the real uneven row centres", () => {
    const rows = [40, 100, 40];
    // Uneven centres are (50, 20), (154, 20), (50, 94), (154, 94), (50, 168), (154, 168).
    expect(nearestGroupCell(50, 94, 6, 100, rows)).toBe(2);
    expect(nearestGroupCell(154, 94, 6, 100, rows)).toBe(3);
    expect(nearestGroupCell(50, 168, 6, 100, rows)).toBe(4);
    // At y 115 the tall middle row still owns the point; uniform 40-point rows would pick the third row.
    expect(nearestGroupCell(50, 115, 6, 100, rows)).toBe(2);
    expect(nearestGroupCell(50, 115, 6, 100, [40, 40, 40])).toBe(4);
    // Outside the grid clamps to the nearest edge cell.
    expect(nearestGroupCell(-200, -200, 6, 100, rows)).toBe(0);
    expect(nearestGroupCell(400, 400, 6, 100, rows)).toBe(5);
    expect(nearestGroupCell(50, 20, 5, 100, rows)).toBe(0);
  });
});

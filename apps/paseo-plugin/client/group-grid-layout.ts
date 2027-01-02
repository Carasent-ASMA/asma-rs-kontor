/** The gap between cells in the Filter grid's two columns and between its rows. */
export const GROUP_GRID_GAP = 4;

export type GroupGridPoint = { readonly x: number; readonly y: number };

/**
 * Each row is as tall as its tallest measured tile, never below the control height. The cells in a row are stretched
 * together, as the old flex-wrap grid did, so a long label makes only its own row taller.
 */
export function groupRowHeights(tileHeights: readonly (number | undefined)[], minHeight: number): readonly number[] {
  const rows = Math.ceil(tileHeights.length / 2);
  const heights: number[] = [];
  for (let row = 0; row < rows; row++) {
    let height = minHeight;
    for (const value of [tileHeights[row * 2], tileHeights[row * 2 + 1]]) {
      if (typeof value === "number" && Number.isFinite(value) && value > height) height = value;
    }
    heights.push(height);
  }
  return heights;
}

/** The top of each row, cumulatively adding the row heights and the gap between rows. */
export function groupRowTops(rowHeights: readonly number[], gap = GROUP_GRID_GAP): readonly number[] {
  const tops: number[] = [];
  let top = 0;
  for (const height of rowHeights) {
    tops.push(top);
    top += height + gap;
  }
  return tops;
}

export function groupGridHeight(rowHeights: readonly number[], gap = GROUP_GRID_GAP): number {
  if (rowHeights.length === 0) return 0;
  return rowHeights.reduce((sum, height) => sum + height, 0) + (rowHeights.length - 1) * gap;
}

export function groupCellPosition(index: number, cellWidth: number, rowHeights: readonly number[], gap = GROUP_GRID_GAP): GroupGridPoint {
  const row = Math.floor(index / 2);
  return { x: (index % 2) * (cellWidth + gap), y: groupRowTops(rowHeights, gap)[row] ?? 0 };
}

/** The cell whose centre is nearest to the lifted tile's centre; outside the grid this is the nearest edge cell. */
export function nearestGroupCell(centerX: number, centerY: number, count: number, cellWidth: number, rowHeights: readonly number[], gap = GROUP_GRID_GAP): number {
  const tops = groupRowTops(rowHeights, gap);
  let best = 0, bestDistance = Number.POSITIVE_INFINITY;
  for (let index = 0; index < count; index++) {
    const row = Math.floor(index / 2);
    const x = (index % 2) * (cellWidth + gap) + cellWidth / 2;
    const y = (tops[row] ?? 0) + (rowHeights[row] ?? 0) / 2;
    const distance = (centerX - x) ** 2 + (centerY - y) ** 2;
    if (distance < bestDistance) { bestDistance = distance; best = index; }
  }
  return best;
}

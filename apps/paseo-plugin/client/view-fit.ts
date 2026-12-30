/** Space before the first desktop tab and between two of them, shared by the count below and the row that draws them. */
export const VIEWS_INSET = 16;
export const VIEW_GAP = 3;

/** Header widths by name. A screen opened again starts from the last ones drawn, so its tabs do not jump. */
export type HeaderWidths = Readonly<Record<string, number>>;
export const lastHeaderWidths: { current: HeaderWidths } = { current: {} };

/**
 * How many views the desktop tabs show, in order, on their one line. More is counted only when a view is left over for it.
 * Until everything is measured, the `usual` number shows.
 */
export function fitViews({ row, tabs, more, usual }: { row?: number; tabs: readonly (number | undefined)[]; more?: number; usual: number }): number {
  if (![row, more, ...tabs].every((width) => width !== undefined && width > 0)) return usual;
  let used = VIEWS_INSET - VIEW_GAP, count = 0;
  for (const width of tabs as readonly number[]) {
    used += VIEW_GAP + width;
    if (used + VIEW_GAP + more! <= row!) count++;
  }
  return used <= row! ? tabs.length : Math.max(1, count);
}

/**
 * The least time a list keeps its rows where they are before it re-sorts them. A list judged on a clock that moves
 * once a minute re-sorts at the first tick past it, so 30–90 s after the order was taken.
 */
export const ORDER_HOLD_MS = 30_000;

/** The order a list last showed, the view it showed it for, and when that order was last taken fresh. */
export type HeldOrder = { readonly ids: readonly string[]; readonly key: string; readonly at: number };

/**
 * The order to show now. A new view (`key`), or a hold that has run out, takes `next` as it is. Inside the hold, rows
 * already shown keep their relative places; rows that left are dropped and new rows go on top in `next`'s order at
 * once, so only movement waits. A clock that went back ends the hold rather than stretching it.
 */
export function heldOrder(previous: HeldOrder | null, next: readonly string[], key: string, now: number): HeldOrder {
  const age = previous ? now - previous.at : -1;
  if (!previous || previous.key !== key || age < 0 || age >= ORDER_HOLD_MS) return { ids: [...next], key, at: now };
  const present = new Set(next), shown = new Set(previous.ids);
  return { ids: [...next.filter((id) => !shown.has(id)), ...previous.ids.filter((id) => present.has(id))], key, at: previous.at };
}

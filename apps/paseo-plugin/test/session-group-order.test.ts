import { beforeEach, describe, expect, it, vi } from "vitest";
import { MORE_STATUS_FILTERS, QUICK_STATUS_FILTERS, type StatusFilter } from "../client/session-view";
import type { ProfileStorage } from "../client/viewer-profile";
import {
  applyVisibleGroupOrder, configureSessionGroupOrderStorage, GROUP_ORDER_STORAGE_KEY, moveGroup, readGroupOrder,
  readSessionGroupOrder, saveSessionGroupOrder, STANDARD_GROUP_ORDER, subscribeSessionGroupOrder,
} from "../client/session-group-order";
import { groupStatusInk, sessionStatusInk } from "../client/session-status-ink";
import type { Colors } from "../client/page-controls";
import { visibleQuickFilters } from "../client/mobile-quick-filter-options";

const SIXTEEN = [...QUICK_STATUS_FILTERS, ...MORE_STATUS_FILTERS];

function memory(initial: Record<string, unknown> = {}) {
  const values = new Map<string, unknown>(Object.entries(initial));
  const storage: ProfileStorage = { read: (key) => values.get(key), write: (key, value) => { values.set(key, value); } };
  return { values, storage };
}

beforeEach(() => configureSessionGroupOrderStorage(null));

describe("ASMA-10001 session group order", () => {
  it("keeps the standard order equal to the ten quick groups followed by the six more groups today", () => {
    expect(STANDARD_GROUP_ORDER).toEqual(SIXTEEN);
    expect(STANDARD_GROUP_ORDER).toEqual(["recent", "activity", "running", "needs_input", "error", "all", "idle", "attention", "favorites", "archived",
      "current", "background", "initializing", "closed", "earlier_error", "provider_blocked"]);
    expect(new Set(STANDARD_GROUP_ORDER).size).toBe(16);
    expect(QUICK_STATUS_FILTERS).toHaveLength(10);
    expect(MORE_STATUS_FILTERS).toHaveLength(6);
  });

  it("moves first to last and last to first by insertion, never swapping", () => {
    const firstToLast = moveGroup(STANDARD_GROUP_ORDER, 0, 15);
    expect(firstToLast.slice(0, 15)).toEqual(STANDARD_GROUP_ORDER.slice(1));
    expect(firstToLast[15]).toBe("recent");
    const lastToFirst = moveGroup(STANDARD_GROUP_ORDER, 15, 0);
    expect(lastToFirst[0]).toBe("provider_blocked");
    expect(lastToFirst.slice(1)).toEqual(STANDARD_GROUP_ORDER.slice(0, 15));
    expect(STANDARD_GROUP_ORDER[0]).toBe("recent");
  });

  it("inserts across columns and in the two directions of the example, leaving the same place unchanged", () => {
    // Index 1 is the right column, index 8 is the left column four rows down.
    const across = moveGroup(STANDARD_GROUP_ORDER, 1, 8);
    expect(across.slice(0, 9)).toEqual(["recent", "running", "needs_input", "error", "all", "idle", "attention", "favorites", "activity"]);
    expect(across[9]).toBe("archived");
    const from9to1 = moveGroup(STANDARD_GROUP_ORDER, 8, 0);
    expect(from9to1.slice(0, 9)).toEqual(["favorites", ...STANDARD_GROUP_ORDER.slice(0, 8)]);
    const from1to9 = moveGroup(STANDARD_GROUP_ORDER, 0, 8);
    expect(from1to9.slice(0, 9)).toEqual([...STANDARD_GROUP_ORDER.slice(1, 9), "recent"]);
    expect(from1to9[9]).toBe("archived");
    const same = moveGroup(STANDARD_GROUP_ORDER, 4, 4);
    expect(same).toEqual(STANDARD_GROUP_ORDER);
    expect(same).not.toBe(STANDARD_GROUP_ORDER);
    expect(moveGroup(STANDARD_GROUP_ORDER, -1, 2)).toEqual(STANDARD_GROUP_ORDER);
    expect(moveGroup(STANDARD_GROUP_ORDER, 2, 16)).toEqual(STANDARD_GROUP_ORDER);
  });

  it("reads empty, damaged, repeated, unknown and older saved values safely", () => {
    for (const empty of [undefined, null, "", "[]", [], "null"]) expect(readGroupOrder(empty)).toEqual(STANDARD_GROUP_ORDER);
    for (const damaged of ["{", "not json", "42", "{}", new Error("broken")]) expect(readGroupOrder(damaged)).toEqual(STANDARD_GROUP_ORDER);
    expect(readGroupOrder(JSON.stringify(["favorites", "favorites", "recent", "favorites"]))).toEqual(["favorites", "recent", ...STANDARD_GROUP_ORDER.filter((group) => group !== "favorites" && group !== "recent")]);
    expect(readGroupOrder(JSON.stringify(["unknown", "recent", "another-version", "recent", 7]))).toEqual(STANDARD_GROUP_ORDER);
    // An older value with only two groups keeps their order and appends the missing groups in standard order.
    expect(readGroupOrder(JSON.stringify(["favorites", "archived"]))).toEqual(["favorites", "archived", ...STANDARD_GROUP_ORDER.filter((group) => group !== "favorites" && group !== "archived")]);
    // An empty older value still yields every group.
    expect(readGroupOrder(JSON.stringify([]))).toEqual(STANDARD_GROUP_ORDER);
    // A value already stored as a JSON string is accepted, like the device store returns.
    expect(readGroupOrder('["closed","recent"]')).toEqual(["closed", "recent", ...STANDARD_GROUP_ORDER.filter((group) => group !== "closed" && group !== "recent")]);
  });

  it("keeps hidden groups where they are when a server without them saves a reorder", () => {
    const hidden: readonly StatusFilter[] = ["favorites", "archived", "provider_blocked"];
    const visible = STANDARD_GROUP_ORDER.filter((group) => !hidden.includes(group));
    const nextVisible = moveGroup(visible, visible.length - 1, 0);
    const full = applyVisibleGroupOrder(STANDARD_GROUP_ORDER, visible, nextVisible);
    expect(full).toHaveLength(16);
    expect(full.filter((group) => hidden.includes(group))).toEqual(hidden);
    expect(full.filter((group) => !hidden.includes(group))).toEqual(nextVisible);
    // The three hidden positions do not move.
    for (const group of hidden) expect(full.indexOf(group)).toBe(STANDARD_GROUP_ORDER.indexOf(group));
  });

  it("reads standard order without a device store, writes the device key, and keeps a failed write for this app session", () => {
    expect(readSessionGroupOrder()).toEqual({ order: STANDARD_GROUP_ORDER, persistence: "session" });
    const reordered = moveGroup(STANDARD_GROUP_ORDER, 8, 0);
    const sessionSave = saveSessionGroupOrder(reordered);
    expect(sessionSave).toEqual({ order: reordered, persistence: "session" });
    expect(readSessionGroupOrder().order).toEqual(reordered);

    const { values, storage } = memory();
    configureSessionGroupOrderStorage(storage);
    expect(readSessionGroupOrder()).toEqual({ order: STANDARD_GROUP_ORDER, persistence: "device" });
    expect(saveSessionGroupOrder(reordered)).toEqual({ order: reordered, persistence: "device" });
    expect(JSON.parse(String(values.get(GROUP_ORDER_STORAGE_KEY)))).toEqual(reordered);
    // A new module-state load, as after a reload, reads the device value back.
    configureSessionGroupOrderStorage(storage);
    expect(readSessionGroupOrder()).toEqual({ order: reordered, persistence: "device" });

    const failing: ProfileStorage = { read: () => null, write: () => { throw new Error("quota"); } };
    configureSessionGroupOrderStorage(failing);
    expect(saveSessionGroupOrder(STANDARD_GROUP_ORDER)).toEqual({ order: STANDARD_GROUP_ORDER, persistence: "failed" });
    expect(readSessionGroupOrder().order).toEqual(STANDARD_GROUP_ORDER);
    const unreadable: ProfileStorage = { read: () => { throw new Error("denied"); }, write: () => undefined };
    configureSessionGroupOrderStorage(unreadable);
    expect(readSessionGroupOrder()).toEqual({ order: STANDARD_GROUP_ORDER, persistence: "unreadable" });
    const damaged = memory({ [GROUP_ORDER_STORAGE_KEY]: "{bad" });
    configureSessionGroupOrderStorage(damaged.storage);
    expect(readSessionGroupOrder()).toEqual({ order: STANDARD_GROUP_ORDER, persistence: "device" });
  });

  it("notifies subscribers on configure and save", () => {
    const listener = vi.fn();
    const unsubscribe = subscribeSessionGroupOrder(listener);
    configureSessionGroupOrderStorage(null);
    expect(listener).toHaveBeenCalledTimes(1);
    const next = moveGroup(STANDARD_GROUP_ORDER, 15, 0);
    saveSessionGroupOrder(next);
    expect(listener).toHaveBeenCalledTimes(2);
    expect(readSessionGroupOrder()).toEqual({ order: next, persistence: "session" });
    unsubscribe();
  });

  it("keeps a group's icon color with the group, and lets the quick row take a custom order", () => {
    const colors = { foreground: "#111111", foregroundMuted: "#555555", surface0: "#ffffff", surface1: "#f8f8f8", surface2: "#eeeeee", accent: "#0060c0",
      accentForeground: "#ffffff", border: "#cccccc", statusDanger: "#b00020", statusWarning: "#805000", statusSuccess: "#006b3c" } as unknown as Colors;
    expect(groupStatusInk("error", colors)).toBe(sessionStatusInk("error", colors));
    expect(groupStatusInk("favorites", colors)).toBe(sessionStatusInk("favorites", colors));
    expect(groupStatusInk("closed", colors)).toBe(colors.foreground);
    const quick: StatusFilter[] = ["favorites", "closed", "recent", "activity", "running", "needs_input", "error", "all", "idle", "attention"];
    expect(visibleQuickFilters(296, "recent", 40)).toEqual(["recent", "activity", "running", "needs_input"]);
    expect(visibleQuickFilters(296, "recent", 40, 4, quick)).toEqual(["favorites", "closed", "recent", "activity"]);
    // A chosen group in the custom ten that does not fit keeps the last slot, while one outside it does not.
    expect(visibleQuickFilters(296, "attention", 40, 4, quick)).toEqual(["favorites", "closed", "recent", "attention"]);
    expect(visibleQuickFilters(296, "archived", 40, 4, quick)).toEqual(["favorites", "closed", "recent", "activity"]);
  });
});

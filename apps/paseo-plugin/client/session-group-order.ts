import { useSyncExternalStore } from "react";
import type { ProfileStorage } from "./viewer-profile";
import { MORE_STATUS_FILTERS, QUICK_STATUS_FILTERS, type StatusFilter } from "./session-view";

/**
 * The Filter grid's session-group order, remembered on this device and shared by every server on it.
 * Standard order is the ten quick groups followed by the six more groups, exactly as before sorting existed.
 * Kept as names, so a later version may add or remove a group without losing the rest of the order.
 */
export const STANDARD_GROUP_ORDER: readonly StatusFilter[] = [...QUICK_STATUS_FILTERS, ...MORE_STATUS_FILTERS];
export const GROUP_ORDER_STORAGE_KEY = "kontor.session-groups@1";

export type GroupOrderPersistence = "device" | "session" | "failed" | "unreadable";
export type GroupOrderState = { readonly order: readonly StatusFilter[]; readonly persistence: GroupOrderPersistence };

/**
 * Read one device's saved order. A damaged value (not JSON, not an array) falls back to standard order; unknown and
 * repeated names are dropped; groups missing from an older value are added at the end in standard order.
 */
export function readGroupOrder(value: unknown): StatusFilter[] {
  let parsed: unknown = value;
  if (typeof value === "string") {
    try {
      parsed = JSON.parse(value);
    } catch {
      return [...STANDARD_GROUP_ORDER];
    }
  }
  if (!Array.isArray(parsed)) return [...STANDARD_GROUP_ORDER];
  const known = new Set<StatusFilter>(STANDARD_GROUP_ORDER);
  const seen = new Set<StatusFilter>();
  const kept: StatusFilter[] = [];
  for (const item of parsed) {
    if (typeof item !== "string") continue;
    const name = item as StatusFilter;
    if (!known.has(name) || seen.has(name)) continue;
    seen.add(name);
    kept.push(name);
  }
  for (const name of STANDARD_GROUP_ORDER) if (!seen.has(name)) kept.push(name);
  return kept;
}

/** Take `group` out of its place and insert it at `to`; the groups between each move by one position. */
export function moveGroup(order: readonly StatusFilter[], from: number, to: number): StatusFilter[] {
  if (from < 0 || from >= order.length || to < 0 || to >= order.length || from === to) return [...order];
  const next = order.slice();
  const [group] = next.splice(from, 1);
  next.splice(to, 0, group!);
  return next;
}

/** Keep hidden groups where they are (another server's groups) while applying a new order for the visible ones. */
export function applyVisibleGroupOrder(fullOrder: readonly StatusFilter[], visible: readonly StatusFilter[], nextVisible: readonly StatusFilter[]): StatusFilter[] {
  const shown = new Set(visible);
  let index = 0;
  return fullOrder.map((group) => shown.has(group) ? nextVisible[index++] ?? group : group);
}

let storage: ProfileStorage | null = null;
let state: GroupOrderState | null = null;
const listeners = new Set<() => void>();

export function subscribeSessionGroupOrder(listener: () => void): () => void {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}

function notify(): void {
  for (const listener of [...listeners]) listener();
}

/** The Kontor screen module sets the device store when the plugin loads; null keeps the order for this app session. */
export function configureSessionGroupOrderStorage(next: ProfileStorage | null): void {
  storage = next;
  state = null;
  notify();
}

function load(): GroupOrderState {
  if (state) return state;
  const device = storage;
  if (!device) return (state = { order: [...STANDARD_GROUP_ORDER], persistence: "session" });
  try {
    const value = device.read(GROUP_ORDER_STORAGE_KEY);
    if (value === null || value === undefined) return (state = { order: [...STANDARD_GROUP_ORDER], persistence: "device" });
    return (state = { order: readGroupOrder(value), persistence: "device" });
  } catch {
    return (state = { order: [...STANDARD_GROUP_ORDER], persistence: "unreadable" });
  }
}

export function readSessionGroupOrder(): GroupOrderState {
  return load();
}

export function useSessionGroupOrder(): GroupOrderState {
  return useSyncExternalStore(subscribeSessionGroupOrder, readSessionGroupOrder);
}

/** A failed or missing device store still keeps the saved order for this app session; the caller says so once. */
export function saveSessionGroupOrder(order: readonly StatusFilter[]): GroupOrderState {
  const next = readGroupOrder(JSON.stringify(order));
  const device = storage;
  if (!device) {
    state = { order: next, persistence: "session" };
    notify();
    return state;
  }
  try {
    device.write(GROUP_ORDER_STORAGE_KEY, JSON.stringify(next));
    state = { order: next, persistence: "device" };
  } catch {
    state = { order: next, persistence: "failed" };
  }
  notify();
  return state;
}

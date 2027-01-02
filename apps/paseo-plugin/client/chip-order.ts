import { createElement, useLayoutEffect } from "react";
import type { PluginButtonContentProps, PluginClientContext } from "@getpaseo/plugin/client";

export const defaultOrder = ["Teams", "Goal", "Plan", "Kontor"] as const;
export type Chip = typeof defaultOrder[number];
type Add = PluginClientContext["addComposerPill"];
type Entry = { input: Parameters<Add>[0]; mounted?: ReturnType<Add> };
type Group = { chips: Map<Chip, Entry>; shown: Entry[]; open: number };

// Paseo appends registrations. Keep the longest prefix already in relative
// order, then append the remaining chips using their latest buttons.
export function composerOrder(client: PluginClientContext) {
  const groups = new Map<string, Group>();
  let order: readonly Chip[] = defaultOrder;
  let plan = true;

  function reconcile(group: Group) {
    const sorted = order.flatMap(name => {
      const entry = group.chips.get(name);
      return entry && (name !== "Plan" || plan) ? [entry] : [];
    });
    // Re-registering a pill closes its popover, discarding any unsaved form.
    // While open, append late arrivals and still honor explicit removals.
    const wanted = group.open
      ? [...group.shown.filter(entry => sorted.includes(entry)), ...sorted.filter(entry => !entry.mounted)]
      : sorted;
    let keep = 0;
    for (const entry of [...group.shown]) {
      if (entry === wanted[keep]) { keep++; continue; }
      entry.mounted?.remove();
      entry.mounted = undefined;
      group.shown.splice(group.shown.indexOf(entry), 1);
    }
    for (const entry of wanted.slice(keep)) {
      entry.mounted = client.addComposerPill(entry.input);
      group.shown.push(entry);
    }
  }

  function refresh(group: Group) {
    try { reconcile(group); }
    catch (error) { console.error("Kontor could not reorder composer chips", error); }
  }

  function add(name: Chip, input: Entry["input"]): ReturnType<Add> {
    const key = JSON.stringify([input.workspaceId, input.agentId]);
    const group: Group = groups.get(key) ?? { chips: new Map(), shown: [], open: 0 };
    if (group.chips.has(name)) throw new Error("Duplicate Kontor chip " + name);
    groups.set(key, group);
    const entry: Entry = { input };
    if (input.button.behavior.kind === "popover") {
      const { Content } = input.button.behavior;
      function TrackedContent(props: PluginButtonContentProps) {
        useLayoutEffect(() => {
          group.open++;
          return () => {
            group.open--;
            // Let the current close or teardown finish before changing the host store.
            if (!group.open) void Promise.resolve().then(() => refresh(group));
          };
        }, []);
        return createElement(Content, props);
      }
      entry.input = { ...input, button: { ...input.button, behavior: { kind: "popover", Content: TrackedContent } } };
    }
    group.chips.set(name, entry);
    function remove() {
      if (group.chips.get(name) !== entry) return;
      entry.mounted?.remove();
      if (entry.mounted) group.shown.splice(group.shown.indexOf(entry), 1);
      group.chips.delete(name);
      if (!group.chips.size) groups.delete(key);
    }
    try { reconcile(group); }
    catch (error) {
      remove();
      reconcile(group);
      throw error;
    }
    return {
      remove,
      update(patch) {
        if (group.chips.get(name) !== entry) return;
        entry.mounted?.update(patch);
        entry.input = { ...entry.input, button: { ...entry.input.button, ...patch } };
        if (!entry.mounted && (name !== "Plan" || plan)) reconcile(group);
      },
    };
  }

  return {
    // Scope ordering to these four producers, without modifying the host.
    forChip(name: Chip): PluginClientContext {
      const addComposerPill: Add = input => add(name, input);
      return Object.create(client, { addComposerPill: { value: addComposerPill } });
    },
    apply(next: readonly Chip[], showPlan: boolean) {
      if (plan === showPlan && next.every((name, i) => order[i] === name)) return;
      order = next;
      plan = showPlan;
      for (const group of groups.values()) refresh(group);
    },
  };
}

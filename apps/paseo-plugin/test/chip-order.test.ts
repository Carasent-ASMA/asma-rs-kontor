import { expect, it, vi } from "vitest";
import type { PluginClientContext } from "@getpaseo/plugin/client";
import { composerOrder, defaultOrder, type Chip } from "../client/chip-order";

type Pill = Parameters<PluginClientContext["addComposerPill"]>[0];

function host() {
  const pills: Pill[] = [];
  const register = vi.fn((input: Pill) => {
    const pill = { ...input };
    pills.push(pill);
    return {
      update(patch: Partial<Pill["button"]>) { Object.assign(pill.button, patch); },
      remove() { pills.splice(pills.indexOf(pill), 1); },
    };
  });
  const order = composerOrder(Object.freeze({ addComposerPill: register }) as unknown as PluginClientContext);
  const add = (name: Chip, agentId = "a", workspaceId = "w") => order.forChip(name).addComposerPill({
    agentId, workspaceId, id: name, button: { title: name, icon: "Home", behavior: { kind: "action", onPress: vi.fn() } },
  });
  const names = (agent = "a", workspace = "w") => pills.filter(p => p.agentId === agent && p.workspaceId === workspace).map(p => p.id);
  return { pills, register, add, names, apply: order.apply };
}

it("sorts late chips and preserves partial presentation and full handler updates", () => {
  const { add, pills, names, apply, register } = host();
  const k = add("Kontor");
  const p = add("Plan");
  const onPress = vi.fn();
  p.update({ behavior: { kind: "action", onPress } });
  k.update({ label: "Switch" });
  const original = pills[1]!.button.behavior;
  add("Goal");
  add("Teams");
  expect(names()).toEqual(defaultOrder);
  expect(pills[3]!.button).toMatchObject({ label: "Switch", behavior: original });
  expect(pills[2]!.button.behavior).toMatchObject({ onPress });
  register.mockClear();
  p.update({ label: "Edited" });
  apply([...defaultOrder], true);
  expect(register).not.toHaveBeenCalled();
  apply(["Kontor", "Goal", "Plan", "Teams"], true);
  expect(names()).toEqual(["Kontor", "Goal", "Plan", "Teams"]);
  expect(pills[2]!.button).toMatchObject({ label: "Edited", behavior: { onPress } });
});

it("retains hidden positions, ignores obsolete handles and restores only linked Plan chips", () => {
  const { add, apply, names, pills, register } = host();
  const order = ["Plan", "Goal", "Kontor", "Teams"] as const;
  apply(order, false);
  const plan = add("Plan");
  const goal = add("Goal");
  const teams = add("Teams");
  register.mockClear();
  plan.update({ label: "New plan" });
  goal.remove();
  expect(register).not.toHaveBeenCalled();
  expect(names()).toEqual(["Teams"]);
  const next = add("Goal");
  goal.remove();
  goal.update({ title: "Stale" });
  apply(order, true);
  expect(names()).toEqual(["Plan", "Goal", "Teams"]);
  expect(pills[0]!.button.label).toBe("New plan");
  expect(pills[1]!.button.title).toBe("Goal");
  apply(order, false);
  plan.remove();
  apply(order, true);
  expect(names()).toEqual(["Goal", "Teams"]);
  next.remove();
  teams.remove();
  expect(pills).toEqual([]);
});

it("keeps installations, workspaces and chats separate even when IDs repeat", () => {
  const a = host(), b = host();
  for (const h of [a, b]) for (const name of defaultOrder) {
    h.add(name);
    h.add(name, "b");
    h.add(name, "a", "other");
  }
  a.apply(["Goal", "Teams", "Plan", "Kontor"], false);
  for (const names of [a.names(), a.names("b"), a.names("a", "other")]) expect(names).toEqual(["Goal", "Teams", "Kontor"]);
  expect(b.names()).toEqual(defaultOrder);
});

it("recovers the original controls after a failed addition and permits a retry", () => {
  const h = host();
  h.add("Plan");
  h.register.mockImplementationOnce(() => { throw new Error("Unavailable"); });
  expect(() => h.add("Teams")).toThrow("Unavailable");
  expect(h.names()).toEqual(["Plan"]);
  h.add("Teams");
  expect(h.names()).toEqual(["Teams", "Plan"]);
});

const effects = vi.hoisted(() => ({ close: [] as Array<() => void> }));
vi.mock("react", async original => ({
  ...await original<typeof import("react")>(),
  useLayoutEffect: (run: () => () => void) => effects.close.push(run()),
}));

it.each([["Goal", "Teams"], ["Kontor", "Plan"]] as const)(
  "keeps %s mounted until its form closes when %s arrives late", async (name, late) => {
    const pills: Pill[] = [];
    const chips = composerOrder({
      addComposerPill(input: Pill) {
        pills.push(input);
        return { update: vi.fn(), remove: () => pills.splice(pills.indexOf(input), 1) };
      },
    } as unknown as PluginClientContext);
    const add = (id: Chip, behavior: Pill["button"]["behavior"]) => chips.forChip(id).addComposerPill({
      id, workspaceId: "desk", agentId: "lead", button: { title: id, icon: "Home", behavior },
    });
    const Content = () => null;
    const mounted = add(name, { kind: "popover", Content });
    const original = pills[0]!;
    const popover = original.button.behavior;
    if (popover.kind !== "popover" || typeof popover.Content !== "function") throw new Error("Expected a popover");
    const render = popover.Content as (props: unknown) => { type: unknown };
    expect(render({}).type).toBe(Content);
    const arrival = add(late, { kind: "action", onPress: vi.fn() });
    mounted.update({ label: "Working" });
    expect(pills[0]).toBe(original);
    expect(pills.map(p => p.id)).toEqual([name, late]);
    effects.close.pop()!();
    await Promise.resolve();
    expect(pills.map(p => p.id)).toEqual([late, name]);
    expect(pills[1]!.button.label).toBe("Working");
    arrival.remove();
    mounted.remove();
    expect(pills).toEqual([]);
  });

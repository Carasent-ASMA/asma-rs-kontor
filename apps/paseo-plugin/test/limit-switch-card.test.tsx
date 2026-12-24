import { isValidElement, type ReactElement, type ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

const harness = await vi.hoisted(async () => {
  const { deferredReact } = await import("./hermes-scoping");
  const box = { current: deferredReact(), fresh: () => { box.current = deferredReact(); } };
  return box;
});
const host = vi.hoisted(() => ({ state: {} as Record<string, unknown>, options: vi.fn() }));
vi.mock("react", async (original) => ({ ...await original<typeof import("react")>(),
  useState: (...args: unknown[]) => (harness.current.react.useState as (...values: unknown[]) => unknown)(...args) }));
vi.mock("react-native", () => ({ View: "View", Text: "Text" }));
vi.mock("@getpaseo/plugin/client", () => ({ useRpc: () => host.options, useSettings: () => host.state }));
vi.mock("../client/page-controls", () => ({ Action: "Action", Card: "Card", Copy: "Copy" }));
vi.mock("../client/model-picker", () => ({ ModelPicker: "ModelPicker" }));
vi.mock("../client/session-usage", () => ({ modelAlias: (model: string) => model }));

import { LimitSwitchSettingsCard } from "../client/limit-switch";

type Element = ReactElement<Record<string, unknown>>;
const elements = (value: ReactNode): Element[] => Array.isArray(value) ? value.flatMap(elements)
  : isValidElement<Record<string, unknown>>(value) ? [value as Element, ...elements(value.props.children as ReactNode)] : [];
const render = () => harness.current.render(() => elements(LimitSwitchSettingsCard({ colors: {} as never, compact: true })));
const press = async (label: string) => { await (render().find(({ props }) => (props.accessibilityLabel ?? props.label) === label)!.props.onPress as () => unknown)(); };
const text = () => render().filter(({ type }) => type === "Copy").map(({ props }) => String(props.children)).join("\n");
const GPT = { provider: "codex", model: "gpt", effort: "high", mode: "auto-review" }, FLASH = { provider: "opencode", model: "flash", effort: null, mode: "build" };

describe("LimitSwitchSettingsCard", () => {
  const save = vi.fn(async (_values: unknown, _revision: unknown) => true);
  beforeEach(() => { harness.fresh(); save.mockClear(); host.options.mockReset(); host.state = { status: "ready", values: { next: [] }, revision: "r1", saving: false, save }; });

  it("says it is off while the list is empty, and adds the picked vendor with the mode chosen for it", async () => {
    expect(text()).toContain("Off. A chat stops");
    host.options.mockResolvedValue({ providers: [{ id: "codex", modes: [{ id: "auto-review", colorTier: "moderate" }, { id: "own", colorTier: null }] }] });
    await press("Add vendor");
    const picker = render().find(({ type }) => type === "ModelPicker")!;
    (picker.props.onUse as (choice: unknown) => void)({ provider: "codex", model: "gpt", effort: "high", modeId: "auto-review", featureValues: {} });
    expect(save).toHaveBeenCalledExactlyOnceWith({ next: [GPT] }, "r1");
    // A mode Paseo does not rank would never receive a chat, so it is refused here and not at the next limit.
    await press("Add vendor");
    (render().find(({ type }) => type === "ModelPicker")!.props.onUse as (choice: unknown) => void)({ provider: "codex", model: "gpt", effort: "high", modeId: "own", featureValues: {} });
    expect(save).toHaveBeenCalledOnce();
    expect(text()).toContain("Not added.");
  });

  it("shows the order, moves a vendor up and removes one", async () => {
    host.state.values = { next: [GPT, FLASH] };
    expect(text()).toMatch(/1\. gpt · codex · high · auto-review mode\n2\. flash · opencode · build mode/);
    await press("Move flash up");
    expect(save).toHaveBeenLastCalledWith({ next: [FLASH, GPT] }, "r1");
    await press("Remove gpt");
    expect(save).toHaveBeenLastCalledWith({ next: [FLASH] }, "r1");
  });

  it("reports a failed save and unreadable models", async () => {
    host.state.values = { next: [GPT] };
    save.mockResolvedValueOnce(false);
    await press("Remove gpt");
    expect(text()).toContain("was not saved");
    host.options.mockRejectedValue(new Error("private"));
    await press("Add vendor");
    expect(text()).toContain("models could not be read");
    expect(text()).not.toContain("private");
  });
});

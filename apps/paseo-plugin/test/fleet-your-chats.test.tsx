import { isValidElement, type ReactElement, type ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

const harness = await vi.hoisted(async () => {
  const { deferredReact } = await import("./hermes-scoping");
  const box = { current: deferredReact(), fresh: () => { box.current = deferredReact(); } };
  return box;
});
const host = vi.hoisted(() => ({ settings: {} as Record<string, unknown>, options: vi.fn() }));
vi.mock("react", async (original) => ({ ...await original<typeof import("react")>(),
  useState: (...args: unknown[]) => (harness.current.react.useState as (...values: unknown[]) => unknown)(...args),
  useRef: (...args: unknown[]) => (harness.current.react.useRef as (...values: unknown[]) => unknown)(...args),
  useEffect: (...args: unknown[]) => (harness.current.react.useEffect as (...values: unknown[]) => unknown)(...args) }));
vi.mock("react-native", () => ({ View: "View", Text: "Text", Pressable: "Pressable" }));
vi.mock("@getpaseo/plugin/client", () => ({ useRpc: () => host.options, useSettings: () => host.settings }));
vi.mock("../client/page-controls", () => ({ Action: "Action", Card: "Card", CONTROL_HEIGHT: 40, Copy: "Copy", IconButton: "IconButton", pressFeedback: () => ({}) }));
vi.mock("../client/model-picker", () => ({ Choices: "Choices", modeLabel: (mode: { label: string }) => mode.label }));
vi.mock("../client/session-usage", () => ({ modelAlias: (model: string) => model, modelVendor: () => "unknown" }));
vi.mock("../client/vendor-mark", () => ({ VendorMark: "VendorMark" }));

import { YourChatsCard } from "../client/fleet-page";
import type { FleetView } from "../shared/fleet";

type Element = ReactElement<Record<string, unknown>>;
const elements = (value: ReactNode): Element[] => Array.isArray(value) ? value.flatMap(elements)
  : isValidElement<Record<string, unknown>>(value) ? (() => { const element = value as Element;
    return typeof element.type === "function"
      ? elements((element.type as (props: Record<string, unknown>) => ReactNode)(element.props))
      : [element, ...elements(element.props.children as ReactNode)]; })() : [];
const text = () => elements(harness.current.render(() => YourChatsCard({ view: VIEW, compact: false, colors: {} as never })))
  .flatMap(({ type, props }) => type === "Copy" ? [String(props.children)] : type === "Action" ? [String(props.label)] : []).join("\n");
const choice = (label: string) => elements(harness.current.render(() => YourChatsCard({ view: VIEW, compact: false, colors: {} as never })))
  .find(({ type, props }) => type === "Choices" && props.label === label)!;
const action = (label: string) => elements(harness.current.render(() => YourChatsCard({ view: VIEW, compact: false, colors: {} as never })))
  .find(({ type, props }) => type === "Action" && props.label === label)!;
const flush = async () => { for (let i = 0; i < 12; i += 1) await Promise.resolve(); };

const VIEW: FleetView = {
  revision: "r1", active: true, activeSince: null, folder: "fleet.yml",
  models: [
    { alias: "opus", id: "claude-opus", vendor: "anthropic", domain: "claude", provider: "claude", efforts: ["high"], free: false, usable: true },
    { alias: "sol", id: "gpt", vendor: "openai", domain: "codex", provider: "codex", efforts: ["high"], free: false, usable: true },
    { alias: "tiny", id: "tiny:free", vendor: "example", domain: "opencode", provider: "opencode", efforts: [], free: true, usable: true },
    { alias: "old", id: "old", vendor: "xai", domain: "retired", provider: "cursor", efforts: [], free: false, usable: false },
  ],
  chains: { lead: [["opus@high"], ["sol@high"]] },
  roles: [{ ref: "leadership/core/lsa", team: "Leadership", name: "LSA", chain: "lead", avoids: null }],
  room: [{ vendor: "anthropic", label: "Claude", state: "ready", until: null }],
};

describe("Fleet page Your chats card", () => {
  const save = vi.fn(async (_values: unknown, _revision: unknown) => true);
  beforeEach(() => {
    harness.fresh();
    save.mockClear();
    host.options.mockReset();
    host.settings = { status: "ready", values: { atLimit: "wait", modes: { claude: "auto" } }, revision: "r1", saving: false, save };
  });

  it("shows the three approved choices and saves a choice directly in the host setting", async () => {
    const choices = choice("When every account is used up");
    expect((choices.props.options as Array<{ label: string; note: string }>).map((option) => [option.label, option.note])).toEqual([
      ["Wait 30 min, then move", "Stays on its vendor when an account frees up within 30 minutes."],
      ["Move at once", "Continues on the next step right away."],
      ["Ask me", "Stops and shows a button for the next step."],
    ]);
    expect(choices.props.selected).toBe("wait");
    expect(text()).toContain("Stays on its vendor when an account frees up within 30 minutes.");
    (choices.props.onSelect as (id: string) => void)("move");
    await flush();
    expect(save).toHaveBeenCalledExactlyOnceWith({ atLimit: "move", modes: { claude: "auto" } }, "r1");
  });

  it("names every provider without a saved mode and offers its modes from the host", async () => {
    expect(text()).toContain("Choose a permission mode for ChatGPT");
    expect(text()).not.toContain("Choose a permission mode for OpenCode");
    expect(text()).not.toContain("Choose a permission mode for Cursor");
    host.options.mockResolvedValue({ providers: [
      { id: "codex", label: "Codex", modes: [{ id: "auto-review", label: "Auto review", colorTier: "moderate" }, { id: "own", label: "Own", colorTier: null }] },
    ] });
    (action("Choose a permission mode for ChatGPT").props.onPress as () => void)();
    await flush();
    const modes = elements(harness.current.render(() => YourChatsCard({ view: VIEW, compact: false, colors: {} as never })))
      .find(({ type, props }) => type === "Choices" && props.label === "Permission mode for ChatGPT")!;
    expect(modes).toBeTruthy();
    (modes.props.onSelect as (id: string) => void)("auto-review");
    await flush();
    expect(save).toHaveBeenCalledExactlyOnceWith({ atLimit: "wait", modes: { claude: "auto", codex: "auto-review" } }, "r1");

    // A mode Paseo does not rank is refused here and never saved.
    (action("Choose a permission mode for ChatGPT").props.onPress as () => void)();
    await flush();
    const unranked = elements(harness.current.render(() => YourChatsCard({ view: VIEW, compact: false, colors: {} as never })))
      .find(({ type, props }) => type === "Choices" && props.label === "Permission mode for ChatGPT")!;
    (unranked.props.onSelect as (id: string) => void)("own");
    await flush();
    expect(save).toHaveBeenCalledOnce();
    expect(text()).toContain("does not rank this mode's permissions");
  });

  it("is compact on a phone and reports a failed save", async () => {
    const phone = elements(harness.current.render(() => YourChatsCard({ view: VIEW, compact: true, colors: {} as never })));
    expect(phone.some(({ type, props }) => type === "Copy" && String(props.children).includes("Stays on its vendor"))).toBe(false);
    save.mockResolvedValueOnce(false);
    const choices = choice("When every account is used up");
    (choices.props.onSelect as (id: string) => void)("ask");
    await flush();
    expect(save).toHaveBeenCalledOnce();
    expect(text()).toContain("was not saved");
  });
});

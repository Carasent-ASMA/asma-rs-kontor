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
const visible = (value: ReactNode): string => {
  if (typeof value === "string" || typeof value === "number") return String(value);
  if (Array.isArray(value)) return value.map(visible).join("");
  if (!isValidElement<Record<string, unknown>>(value)) return "";
  return visible((value as Element).props.children as ReactNode);
};
const COLORS = { foreground: "#111", foregroundMuted: "#555", border: "#ddd", statusWarning: "#850", surface2: "#eee", accent: "#080" } as never;
const tree = (compact = false, view = VIEW) => elements(harness.current.render(() => YourChatsCard({ view, compact, colors: COLORS })));
const text = (nodes = tree()) => nodes.flatMap(({ type, props }) => type === "Copy" || type === "Text" ? [visible(props.children as ReactNode)]
  : type === "Card" ? [String(props.title)] : []).join("\n");
const choice = (label: string, nodes = tree()) => nodes.find(({ type, props }) => type === "Choices" && props.label === label);
const chip = (label: string, nodes = tree()) => nodes.find(({ type, props }) => type === "Pressable" && props.accessibilityLabel === label);
const flush = async () => { for (let i = 0; i < 12; i += 1) await Promise.resolve(); };
const load = async (compact = false, view = VIEW) => { tree(compact, view); await flush(); return tree(compact, view); };

const PROVIDERS = [
  { id: "codex", label: "Codex", modes: [
    { id: "auto-review", label: "Auto review", colorTier: "moderate" }, { id: "own", label: "Own", colorTier: null },
    { id: "full-access", label: "Full access", colorTier: "dangerous" },
  ] },
  { id: "claude", label: "Claude Code", modes: [{ id: "auto", label: "Auto", colorTier: "moderate" }, { id: "bypassPermissions", label: "Bypass permissions", colorTier: "dangerous" }] },
  { id: "opencode", label: "OpenCode", modes: [{ id: "build", label: "Build", colorTier: "safe" }] },
  { id: "cursor", label: "Cursor", modes: [{ id: "composer", label: "Composer", colorTier: null }] },
  { id: "meta", label: "Meta", modes: [{ id: "auto", label: "Auto", colorTier: "moderate" }] },
  { id: "xai", label: "xAI", modes: [{ id: "auto", label: "Auto", colorTier: "moderate" }] },
];
const VIEW: FleetView = {
  revision: "r1", active: true, activeSince: null, folder: "fleet.yml",
  models: [
    { alias: "opus", id: "claude-opus", vendor: "anthropic", domain: "claude", provider: "claude", efforts: ["high"], free: false, usable: true },
    { alias: "sol", id: "gpt", vendor: "openai", domain: "codex", provider: "codex", efforts: ["high"], free: false, usable: true },
    { alias: "flash", id: "deepseek-flash", vendor: "deepseek", domain: "opencode", provider: "opencode", efforts: [], free: false, usable: true },
    { alias: "composer", id: "composer-2", vendor: "cursor", domain: "cursor", provider: "cursor", efforts: ["high"], free: false, usable: true },
    { alias: "tiny", id: "tiny:free", vendor: "meta", domain: "other", provider: "meta", efforts: [], free: true, usable: true },
    { alias: "old", id: "old", vendor: "xai", domain: "retired", provider: "xai", efforts: [], free: false, usable: false },
  ],
  chains: {
    lead: [["opus@high"], ["sol@high"], ["tiny"]],
    tpm: [["flash@high"], ["old"], ["composer@high"]],
    other: [["tiny"]],
  },
  activeProviders: ["claude", "codex", "opencode", "cursor"],
  roles: [
    { ref: "leadership/core/lsa", team: "Leadership", name: "LSA", chain: "lead", avoids: null },
    { ref: "leadership/core/tpm", team: "Leadership", name: "TPM", chain: "tpm", avoids: null },
    { ref: "team/core/implement", team: "Standard work", name: "Implement", chain: "other", avoids: null },
  ],
  room: [{ vendor: "anthropic", label: "Claude", state: "ready", until: null }],
};

describe("Fleet page Your chats card", () => {
  const save = vi.fn(async (_values: unknown, _revision: unknown) => true);
  beforeEach(() => {
    harness.fresh();
    save.mockReset();
    save.mockImplementation(async (values) => { host.settings = { ...host.settings, values }; return true; });
    host.options.mockReset();
    host.options.mockResolvedValue({ providers: PROVIDERS });
    host.settings = { status: "ready", values: { atLimit: "wait", modes: { claude: "auto" } }, revision: "r1", saving: false, save };
  });

  it("says what the choices are about and shows the chosen sentence on a phone too", async () => {
    let nodes = await load();
    expect(nodes.find(({ type }) => type === "Card")!.props.title).toBe("When a vendor is used up");
    expect(text(nodes)).toContain("Your own chats, not Kontor's workers.");
    const choices = choice("When every account is used up", nodes)!;
    expect((choices.props.options as Array<{ label: string; note: string }>).map((option) => [option.label, option.note])).toEqual([
      ["Wait 30 min, then move", "Stays on its vendor when an account frees up within 30 minutes."],
      ["Move at once", "Continues on the next step right away."],
      ["Ask me", "Stops and shows a button for the next step."],
    ]);
    expect(choices.props.selected).toBe("wait");
    const listed = nodes.map(({ type, props }) => type).filter((type) => type === "Choices" || type === "Copy");
    expect(nodes.findIndex(({ type, props }) => type === "Choices" && props.label === "When every account is used up")).toBeLessThan(
      nodes.findIndex(({ type, props }) => type === "Copy" && text([{ type, props } as Element]).includes("Stays on its vendor")));
    expect(listed).toContain("Copy");
    const phone = await load(true);
    expect(text(phone)).toContain("Stays on its vendor when an account frees up within 30 minutes.");
    (choice("When every account is used up", phone)!.props.onSelect as (id: string) => void)("move");
    await flush();
    expect(save).toHaveBeenCalledExactlyOnceWith({ atLimit: "move", modes: { claude: "auto" } }, "r1");
  });

  it("shows one wrapping chip row for the lead chains, leaves out free and unavailable models, and names an unranked vendor", async () => {
    const nodes = await load();
    const shown = text(nodes);
    expect(shown).toContain("Moves to");
    expect(chip("Claude: auto", nodes)).toBeTruthy();
    expect(chip("ChatGPT: choose mode", nodes)).toBeTruthy();
    expect(chip("OpenCode: choose mode", nodes)).toBeTruthy();
    expect(chip("Cursor: choose mode", nodes)).toBeUndefined();
    expect(shown).toContain("Cursor cannot be used: Paseo does not say how strict its modes are.");
    expect(shown).not.toContain("Meta");
    expect(shown).not.toContain("xAI");
    const saved = (chip("Claude: auto", nodes)!.props.style as (state: { pressed: boolean }) => Record<string, unknown>)({ pressed: false });
    const missing = (chip("ChatGPT: choose mode", nodes)!.props.style as (state: { pressed: boolean }) => Record<string, unknown>)({ pressed: false });
    expect(saved.borderColor).toBe((COLORS as Record<string, unknown>).border);
    expect(missing.borderColor).toBe((COLORS as Record<string, unknown>).statusWarning);
  });

  it("opens the picker for a chip below the line, offers only ranked modes, and changes a saved mode", async () => {
    let nodes = await load();
    (chip("ChatGPT: choose mode", nodes)!.props.onPress as () => void)();
    nodes = tree();
    expect(text(nodes)).toContain("Choose a permission mode for ChatGPT");
    const picker = choice("Permission mode for ChatGPT", nodes)!;
    expect((picker.props.options as Array<{ id: string; label: string }>).map((option) => [option.id, option.label])).toEqual([
      ["auto-review", "Auto review"], ["full-access", "Full access"],
    ]);
    (picker.props.onSelect as (id: string) => void)("auto-review");
    await flush();
    expect(save).toHaveBeenCalledExactlyOnceWith({ atLimit: "wait", modes: { claude: "auto", codex: "auto-review" } }, "r1");
    nodes = tree();
    expect(chip("ChatGPT: auto-review", nodes)).toBeTruthy();
    expect(choice("Permission mode for ChatGPT", nodes)).toBeUndefined();

    (chip("Claude: auto", nodes)!.props.onPress as () => void)();
    nodes = tree();
    const change = choice("Permission mode for Claude", nodes)!;
    expect(change.props.selected).toBe("auto");
    (change.props.onSelect as (id: string) => void)("bypassPermissions");
    await flush();
    expect(save).toHaveBeenLastCalledWith({ atLimit: "wait", modes: { claude: "bypassPermissions", codex: "auto-review" } }, "r1");
    expect(chip("Claude: bypassPermissions", tree())).toBeTruthy();
  });

  it("builds the Moves to chips from the active fleet policy, not an unapplied file edit", async () => {
    const edited: FleetView = {
      ...VIEW,
      chains: { ...VIEW.chains, lead: [["opus@high"], ["flash@high"]], tpm: [["flash@high"]] },
      activeProviders: ["claude", "codex"],
    };
    const nodes = await load(false, edited);
    expect(chip("Claude: auto", nodes)).toBeTruthy();
    expect(chip("ChatGPT: choose mode", nodes)).toBeTruthy();
    expect(chip("OpenCode: choose mode", nodes)).toBeUndefined();
  });

  it("reports a failed save and an unreadable host mode list", async () => {
    let nodes = await load(true);
    save.mockResolvedValueOnce(false);
    (choice("When every account is used up", nodes)!.props.onSelect as (id: string) => void)("ask");
    await flush();
    expect(save).toHaveBeenCalledOnce();
    expect(text(tree(true))).toContain("was not saved");

    harness.fresh();
    host.options.mockRejectedValueOnce(new Error("refused"));
    nodes = await load();
    expect(text(nodes)).toContain("This host's permission modes could not be read. Try again.");
  });
});

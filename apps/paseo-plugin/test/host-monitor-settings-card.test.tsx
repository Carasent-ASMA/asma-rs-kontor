import { isValidElement, type ReactElement, type ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { HostMonitorSettingsState } from "../client/use-host-monitor-settings";
import type { HostMonitorSettings } from "../shared/host-monitor-settings";

const harness = await vi.hoisted(async () => {
  const { deferredReact } = await import("./hermes-scoping");
  const box = { current: deferredReact(), fresh: () => { box.current = deferredReact(); } };
  return box;
});

const rpc = vi.hoisted(() => ({
  list: vi.fn(),
  validate: vi.fn(),
}));

vi.mock("react", async (original) => ({
  ...await original<typeof import("react")>(),
  ...Object.fromEntries((["useState", "useRef", "useMemo", "useCallback", "useEffect"] as const)
    .map((name) => [name, (...args: unknown[]) => (harness.current.react[name] as (...values: unknown[]) => unknown)(...args)])),
  useContext: () => undefined,
  useId: () => "help",
}));
vi.mock("react-native", () => ({ Easing: { linear: (t: number) => t }, View: "View", Text: "Text", Pressable: "Pressable" }));
vi.mock("@getpaseo/plugin/client/react-native", () => ({ TextInput: "TextInput" }));
vi.mock("@getpaseo/plugin/client", () => ({
  useRpc: (contract: { readonly name: string }) => async (input: unknown) =>
    contract.name === "host-monitor.external-volumes" ? rpc.list(input) : rpc.validate(input),
}));
vi.mock("../client/page-controls", () => ({
  Action: "Action",
  CONTROL_HEIGHT: 40,
  Card: "Card",
  Copy: "Copy",
}));

import { HostMonitorSettingsCard } from "../client/host-monitor-settings-card";
import { DEFAULT_HOST_MONITOR_SETTINGS } from "../shared/host-monitor-settings";

const UUID_A = "AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE";
const UUID_B = "11111111-2222-3333-4444-555555555555";
const COLORS = { foreground: "#fff", foregroundMuted: "#aaa", border: "#333", surface1: "#111", surface2: "#222" } as never;
type Element = ReactElement<Record<string, unknown>>;

function elements(value: ReactNode): Element[] {
  if (Array.isArray(value)) return value.flatMap(elements);
  if (!isValidElement<Record<string, unknown>>(value)) return [];
  const element = value as Element;
  if (typeof element.type === "function") {
    return elements((element.type as (props: Record<string, unknown>) => ReactNode)(element.props));
  }
  return [element, ...elements(element.props.children as ReactNode)];
}
function visible(value: ReactNode): string {
  if (typeof value === "string" || typeof value === "number") return String(value);
  if (Array.isArray(value)) return value.map(visible).join("");
  if (!isValidElement<Record<string, unknown>>(value)) return "";
  const element = value as Element;
  if (typeof element.type === "function") {
    return visible((element.type as (props: Record<string, unknown>) => ReactNode)(element.props));
  }
  if (element.type === "Action") return String(element.props.label ?? "");
  if (element.type === "Card") return `${String(element.props.title ?? "")} ${visible(element.props.children as ReactNode)}`;
  return visible(element.props.children as ReactNode);
}
const action = (nodes: Element[], label: string) =>
  nodes.find((node) => node.type === "Action" && node.props.label === label);
const input = (nodes: Element[], label: string) =>
  nodes.find((node) => node.type === "TextInput" && node.props.accessibilityLabel === label);
async function flush() {
  for (let i = 0; i < 12; i += 1) await Promise.resolve();
}

function readyState(values: Partial<HostMonitorSettings>, save = vi.fn(async () => true)): HostMonitorSettingsState {
  return {
    status: "ready",
    values: { ...DEFAULT_HOST_MONITOR_SETTINGS, ...values },
    revision: "rev-1",
    saving: false,
    saveError: null,
    save,
    reset: vi.fn(async () => true),
    reload: vi.fn(async () => {}),
  } as unknown as HostMonitorSettingsState;
}

beforeEach(() => {
  harness.fresh();
  rpc.list.mockReset();
  rpc.validate.mockReset();
});

describe("host monitor settings card", () => {
  it("discovers drives only when Add drive is pressed, hides UUIDs and clears the list after selection", async () => {
    const save = vi.fn(async () => true);
    rpc.list.mockResolvedValue({
      platformSupported: true,
      ok: true,
      volumes: [{ volumeUuid: UUID_A, volumeName: "External A", mountPoint: "/Volumes/Example" }],
    });
    const draw = (state: HostMonitorSettingsState) => harness.current.render(() =>
      HostMonitorSettingsCard({ state, save, colors: COLORS }));
    let tree = draw(readyState({ enabled: true }));
    let nodes = elements(tree);
    expect(rpc.list).not.toHaveBeenCalled();
    expect(visible(tree)).toContain("No external drive selected.");
    expect(action(nodes, "Add drive")).toBeTruthy();

    (action(nodes, "Add drive")!.props.onPress as () => void)();
    await flush();
    tree = draw(readyState({ enabled: true }));
    nodes = elements(tree);
    expect(rpc.list).toHaveBeenCalledTimes(1);
    expect(action(nodes, "External A · mounted")).toBeTruthy();
    expect(visible(tree)).not.toContain(UUID_A);

    (action(nodes, "External A · mounted")!.props.onPress as () => void)();
    await flush();
    expect(save).toHaveBeenCalledWith({ externalVolumeUuid: UUID_A, externalLabel: null });
    tree = draw(readyState({ enabled: true }));
    nodes = elements(tree);
    expect(action(nodes, "External A · mounted")).toBeFalsy();
    expect(visible(tree)).toContain("External drive set to External A.");
    expect(visible(tree)).not.toContain(UUID_A);
  });

  it("shows a discovered volume without its UUID and saves an optional short label", async () => {
    const save = vi.fn(async () => true);
    const state = readyState({ enabled: true, externalVolumeUuid: UUID_A, externalLabel: null });
    const draw = (current = state) => harness.current.render(() =>
      HostMonitorSettingsCard({ state: current, save, colors: COLORS }));
    let tree = draw();
    let nodes = elements(tree);
    expect(rpc.list).not.toHaveBeenCalled();
    expect(visible(tree)).toContain("External drive selected.");
    expect(visible(tree)).not.toContain(UUID_A);
    expect(input(nodes, "External drive label")).toBeTruthy();

    (input(nodes, "External drive label")!.props.onChangeText as (value: string) => void)("Drive A");
    tree = draw();
    nodes = elements(tree);
    expect(action(nodes, "Save label")!.props.disabled).toBe(false);
    (action(nodes, "Save label")!.props.onPress as () => void)();
    await flush();
    expect(save).toHaveBeenCalledWith({ externalLabel: "Drive A" });
    tree = draw();
    expect(visible(tree)).toContain("Short label saved.");
    expect(visible(tree)).not.toContain(UUID_A);
  });

  it("validates an entered mount path on the host without listing drives", async () => {
    const save = vi.fn(async () => true);
    rpc.validate.mockResolvedValue({
      ok: true,
      volume: { volumeUuid: UUID_B, volumeName: "External B", mountPoint: "/Volumes/Example B" },
      message: "Mounted external volume recognized.",
    });
    const draw = (state: HostMonitorSettingsState) => harness.current.render(() =>
      HostMonitorSettingsCard({ state, save, colors: COLORS }));
    let tree = draw(readyState({ enabled: true }));
    let nodes = elements(tree);
    (input(nodes, "External volume mount path")!.props.onChangeText as (value: string) => void)("/Volumes/Example B/");
    tree = draw(readyState({ enabled: true }));
    nodes = elements(tree);
    (action(nodes, "Add by mount path")!.props.onPress as () => void)();
    await flush();
    expect(rpc.list).not.toHaveBeenCalled();
    expect(rpc.validate).toHaveBeenCalledWith({ mountPath: "/Volumes/Example B/" });
    expect(save).toHaveBeenCalledWith({ externalVolumeUuid: UUID_B, externalLabel: null });
  });

  it("reports discovery and validation failures and still toggles the monitor", async () => {
    const save = vi.fn(async () => true);
    rpc.list.mockResolvedValue({ platformSupported: true, ok: false, volumes: [] });
    rpc.validate.mockResolvedValue({ ok: false, volume: null, message: "That path is not a mounted external volume on this host." });
    const draw = (state: HostMonitorSettingsState) => harness.current.render(() =>
      HostMonitorSettingsCard({ state, save, colors: COLORS }));
    let tree = draw(readyState({ enabled: true }));
    let nodes = elements(tree);
    (action(nodes, "Add drive")!.props.onPress as () => void)();
    await flush();
    tree = draw(readyState({ enabled: true }));
    nodes = elements(tree);
    expect(visible(tree)).toContain("External discovery failed on this host. Try again.");

    (input(nodes, "External volume mount path")!.props.onChangeText as (value: string) => void)("/Volumes/Missing");
    tree = draw(readyState({ enabled: true }));
    nodes = elements(tree);
    (action(nodes, "Add by mount path")!.props.onPress as () => void)();
    await flush();
    tree = draw(readyState({ enabled: true }));
    nodes = elements(tree);
    expect(visible(tree)).toContain("That path is not a mounted external volume on this host.");

    (action(nodes, "Off")!.props.onPress as () => void)();
    await flush();
    expect(save).toHaveBeenCalledWith({ enabled: false });
    tree = draw(readyState({ enabled: false }));
    expect(visible(tree)).not.toContain("No external drive selected.");
    (action(elements(tree), "On")!.props.onPress as () => void)();
    await flush();
    expect(save).toHaveBeenCalledWith({ enabled: true });
  });

  it("removes the selected drive without clearing its saved label separately", async () => {
    const save = vi.fn(async () => true);
    const draw = () => harness.current.render(() =>
      HostMonitorSettingsCard({
        state: readyState({ enabled: true, externalVolumeUuid: UUID_A, externalLabel: "Drive A" }),
        save,
        colors: COLORS,
      }));
    const tree = draw();
    const nodes = elements(tree);
    (action(nodes, "Remove drive")!.props.onPress as () => void)();
    await flush();
    expect(save).toHaveBeenCalledWith({ externalVolumeUuid: null, externalLabel: null });
    expect(visible(tree)).toContain("Selected: Drive A");
  });

  it("offers a reset action when the saved host monitor document is invalid", async () => {
    const reset = vi.fn(async () => true);
    const invalid = {
      status: "invalid",
      error: "Unknown field",
      saving: false,
      saveError: null,
      save: vi.fn(async () => true),
      reset,
      reload: vi.fn(async () => {}),
    } as unknown as HostMonitorSettingsState;
    const tree = harness.current.render(() =>
      HostMonitorSettingsCard({ state: invalid, save: vi.fn(async () => true), colors: COLORS }));
    const nodes = elements(tree);
    expect(visible(tree)).toContain("Saved host monitor settings are invalid: Unknown field");
    expect(action(nodes, "Off")!.props.disabled).toBe(true);
    expect(action(nodes, "On")!.props.disabled).toBe(true);
    const resetAction = action(nodes, "Reset invalid host monitor settings to defaults");
    expect(resetAction).toBeTruthy();
    (resetAction!.props.onPress as () => void)();
    await flush();
    expect(reset).toHaveBeenCalledTimes(1);
  });
});

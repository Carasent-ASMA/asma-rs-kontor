import { isValidElement, type ReactElement, type ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

const harness = await vi.hoisted(async () => {
  const { deferredReact } = await import("./hermes-scoping");
  const box = { current: deferredReact(), fresh: () => { box.current = deferredReact(); } };
  return box;
});
const host = vi.hoisted(() => ({ state: {} as Record<string, unknown> }));
vi.mock("react", async (original) => ({ ...await original<typeof import("react")>(),
  useState: (...args: unknown[]) => (harness.current.react.useState as (...values: unknown[]) => unknown)(...args),
  useEffect: (...args: unknown[]) => (harness.current.react.useEffect as (...values: unknown[]) => unknown)(...args) }));
vi.mock("react-native", () => ({ View: "View", Text: "Text" }));
vi.mock("@getpaseo/plugin/client/react-native", () => ({ TextInput: "TextInput" }));
vi.mock("@getpaseo/plugin/client", () => ({ useSettings: () => host.state }));
vi.mock("../client/page-controls", () => ({ Action: "Action", Card: "Card", Copy: "Copy", CONTROL_HEIGHT: 40 }));

import { TopicOfferSettingsCard } from "../client/topic-offer-settings";
import { topicOfferSettings } from "../shared/session-create";

type Element = ReactElement<Record<string, unknown>>;
const elements = (value: ReactNode): Element[] => Array.isArray(value) ? value.flatMap(elements)
  : isValidElement<Record<string, unknown>>(value) ? [value as Element, ...elements(value.props.children as ReactNode)] : [];
const render = () => harness.current.render(() => elements(TopicOfferSettingsCard({ colors: {} as never })));
const press = async (label: string) => { await (render().find(({ props }) => props.label === label)!.props.onPress as () => unknown)(); };
const text = () => render().filter(({ type }) => type === "Copy").map(({ props }) => String(props.children)).join("\n");
const field = () => render().find(({ type }) => type === "TextInput")!;
const type = (value: string) => { (field().props.onChangeText as (next: string) => void)(value); render(); };

describe("TopicOfferSettingsCard", () => {
  const save = vi.fn(async (_values: unknown, _revision: unknown) => true);
  beforeEach(() => { harness.fresh(); save.mockClear(); host.state = { status: "ready", values: { waitMinutes: 10 }, revision: "r1", saving: false, save }; });

  it("uses the topic-offer host settings document and explains the default wait", () => {
    expect(topicOfferSettings.id).toBe("topic-offer");
    expect(field().props.accessibilityLabel).toBe("Minutes before a separate-work card opens a new chat");
    expect(text()).toContain("opens a new chat by itself after 10 minutes");
    expect(text()).toContain("0 means only by click");
  });

  it("saves zero and a custom number of minutes with the current revision", async () => {
    type("0");
    await press("Save separate-work time");
    expect(save).toHaveBeenLastCalledWith({ waitMinutes: 0 }, "r1");
    type("25");
    await press("Save separate-work time");
    expect(save).toHaveBeenLastCalledWith({ waitMinutes: 25 }, "r1");
    host.state = { ...host.state, values: { waitMinutes: 0 } }; harness.fresh();
    expect(text()).toContain("Off. A separate-work card opens a chat only when someone chooses Open now.");
    host.state = { ...host.state, values: { waitMinutes: 1 } }; harness.fresh();
    expect(text()).toContain("after 1 minute.");
  });

  it("refuses a value that is not whole minutes between 0 and 1440", async () => {
    for (const draft of ["", "-1", "1441", "ten", "1.5"]) {
      type(draft);
      await press("Save separate-work time");
    }
    expect(save).not.toHaveBeenCalled();
    expect(text()).toContain("Enter 0 to 1440 minutes.");
  });

  it("reports an unsaved setting and unreadable or invalid stored settings", async () => {
    save.mockResolvedValueOnce(false);
    await press("Save separate-work time");
    expect(text()).toContain("The setting was not saved");
    host.state = { status: "loading" }; harness.fresh();
    expect(text()).toContain("Reading the setting");
    expect(field().props.editable).toBe(false);
    host.state = { status: "error", error: "host offline" }; harness.fresh();
    expect(text()).toContain("could not be read: host offline");
    host.state = { status: "invalid", error: "bad minutes" }; harness.fresh();
    expect(text()).toContain("Saved setting is invalid: bad minutes");
  });
});

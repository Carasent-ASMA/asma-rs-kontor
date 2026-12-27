import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("react", async (original) => ({
  ...await original<typeof import("react")>(),
  useCallback: (fn: unknown) => fn,
  useContext: () => null,
  useSyncExternalStore: (_subscribe: unknown, snapshot: () => unknown) => snapshot(),
}));

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("prototype host monitor settings document", () => {
  it("opens host monitor settings with the safe disabled fixture default", async () => {
    vi.stubGlobal("window", { location: { search: "?scenario=base" } });
    const { hostMonitorSettingsSchema } = await import("../../paseo-plugin/shared/host-monitor-settings");
    const { useHostMonitorSettings } = await import("../../paseo-plugin/client/use-host-monitor-settings");
    const hostMonitor = useHostMonitorSettings();
    expect(hostMonitor.state).toMatchObject({
      status: "ready",
      values: { enabled: false, externalVolumeUuid: null, externalLabel: null },
      saving: false,
      saveError: null,
    });
    if (hostMonitor.state.status !== "ready") throw new Error("Expected ready host monitor settings");
    expect(hostMonitorSettingsSchema.parse(hostMonitor.state.values)).toEqual(hostMonitor.state.values);
    await expect(hostMonitor.save({ enabled: true })).resolves.toBe(true);
    const saved = useHostMonitorSettings();
    if (saved.state.status !== "ready") throw new Error("Expected ready saved host monitor settings");
    expect(saved.state.values.enabled).toBe(true);
  });

  it("opens the separate-work wait setting with its default and saves zero", async () => {
    vi.stubGlobal("window", { location: { search: "?scenario=base" } });
    const { topicOfferSettings } = await import("../../paseo-plugin/shared/session-create");
    const { useSettings } = await import("../src/host/sdk-client");
    const first = useSettings(topicOfferSettings);
    expect(first.values).toEqual({ waitMinutes: 10 });
    await expect(first.save({ waitMinutes: 0 }, first.revision)).resolves.toBe(true);
    expect(useSettings(topicOfferSettings).values).toEqual({ waitMinutes: 0 });
  });

  it("preserves strict rejection for unknown settings documents", async () => {
    vi.stubGlobal("window", { location: { search: "?scenario=base" } });
    const { hostMonitorSettingsSchema } = await import("../../paseo-plugin/shared/host-monitor-settings");
    const { useSettings } = await import("../src/host/sdk-client");
    expect(() => useSettings({ id: "unknown-document", schema: hostMonitorSettingsSchema })).toThrow("Unknown settings unknown-document");
  });
});

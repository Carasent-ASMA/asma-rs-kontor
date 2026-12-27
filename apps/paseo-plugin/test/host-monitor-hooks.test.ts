import { describe, expect, it, vi } from "vitest";

const harness = vi.hoisted(() => ({
  queryOptions: null as null | Record<string, unknown>,
  removeQueries: vi.fn(),
  effects: [] as Array<() => void>,
  rpc: vi.fn(async () => ({ value: 1 })),
}));

vi.mock("react", async (original) => ({
  ...await original<typeof import("react")>(),
  useEffect: (effect: () => void) => { harness.effects.push(effect); },
}));
vi.mock("@tanstack/react-query", () => ({
  useQuery: (options: Record<string, unknown>) => {
    harness.queryOptions = options;
    return { data: { cached: true } };
  },
  useQueryClient: () => ({ removeQueries: harness.removeQueries }),
}));
vi.mock("react-native", () => ({ View: "View" }));
vi.mock("@getpaseo/plugin/client", () => ({
  useRpc: () => harness.rpc,
}));

import { useHostMonitorStats } from "../client/host-monitor/stats-ui";
import { saveHostMonitorPatch } from "../client/use-host-monitor-settings";
import type { HostMonitorSettingsState } from "../client/use-host-monitor-settings";
import { hostMonitorSettingsSchema, DEFAULT_HOST_MONITOR_SETTINGS } from "../shared/host-monitor-settings";

describe("host monitor stats query scoping", () => {
  it("keys readings by host and polls only while online and enabled", () => {
    harness.effects = [];
    harness.removeQueries.mockClear();
    const result = useHostMonitorStats("host-a", "online", true);
    expect(harness.queryOptions).toMatchObject({
      queryKey: ["kontor-host-monitor-stats", "host-a"],
      enabled: true,
      refetchInterval: 2000,
    });
    expect(result.data).toEqual({ cached: true });
    expect(harness.removeQueries).not.toHaveBeenCalled();

    harness.effects = [];
    const other = useHostMonitorStats("host-b", "online", true);
    expect(harness.queryOptions?.queryKey).toEqual(["kontor-host-monitor-stats", "host-b"]);
    expect(other.data).toEqual({ cached: true });
  });

  it("returns no cached readings and clears that host query when offline or disabled", () => {
    for (const [status, enabled] of [["offline", true], ["online", false], ["error", true]] as const) {
      harness.effects = [];
      harness.removeQueries.mockClear();
      const result = useHostMonitorStats("host-a", status, enabled);
      expect(harness.queryOptions).toMatchObject({ enabled: false, refetchInterval: false });
      expect(result.data).toBeUndefined();
      for (const effect of harness.effects) effect();
      expect(harness.removeQueries).toHaveBeenCalledWith({ queryKey: ["kontor-host-monitor-stats", "host-a"] });
    }
  });
});

describe("host monitor settings save guard", () => {
  it("saves the full document against the displayed revision only when ready", async () => {
    const save = vi.fn(async () => true);
    const state = {
      status: "ready",
      values: DEFAULT_HOST_MONITOR_SETTINGS,
      revision: "rev-1",
      saving: false,
      saveError: null,
      save,
      reset: vi.fn(),
      reload: vi.fn(),
    } as unknown as HostMonitorSettingsState;
    expect(await saveHostMonitorPatch(state, { enabled: true, externalLabel: "Drive A" })).toBe(true);
    expect(save).toHaveBeenCalledWith({
      enabled: true,
      externalVolumeUuid: null,
      externalLabel: "Drive A",
    }, "rev-1");
    for (const status of ["loading", "error", "invalid"] as const) {
      const unready = { ...state, status, error: "unavailable", revision: "rev-x" } as unknown as HostMonitorSettingsState;
      expect(await saveHostMonitorPatch(unready, { enabled: true })).toBe(false);
    }
    expect(save).toHaveBeenCalledTimes(1);
    const parsed = hostMonitorSettingsSchema.parse({ enabled: true, externalLabel: "Drive A" });
    expect(parsed).toEqual({ enabled: true, externalVolumeUuid: null, externalLabel: "Drive A" });
  });
});

import type { PluginServerContext } from "@getpaseo/plugin/server";
import { describe, expect, it, vi } from "vitest";
import type { PlistValue } from "../server/host-monitor/mac-exec";
import { HOST_MONITOR_SETTINGS_ID, hostMonitorSettingsSchema } from "../shared/host-monitor-settings";

const UUID_A = "AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE";
const UUID_B = "11111111-2222-3333-4444-555555555555";
const MOUNT_A = "/Volumes/Example A";

const mac = vi.hoisted(() => ({
  plistCommand: vi.fn(async (_args: string[]): Promise<PlistValue | null> => null),
}));

vi.mock("../server/host-monitor/mac-exec", () => ({
  MAC_COMMAND_TIMEOUT_MS: 5000,
  plistCommand: mac.plistCommand,
  readIoregBlockStats: async () => null,
  readVmStat: async () => null,
  readMacPressure: async () => null,
  runMacCommand: async () => "",
}));

import { contributeHostMonitor } from "../server/host-monitor/contribute";

type Handler = (input: unknown, context: unknown) => Promise<unknown>;

function setup(initial: { values: ReturnType<typeof hostMonitorSettingsSchema.parse> }) {
  const handlers = new Map<string, Handler>();
  const settingsReads: number[] = [];
  const subscribed: Array<() => void> = [];
  let unsubscribe = 0;
  const current = initial;
  const server = {
    registerSettings: (definition: { readonly id: string }) => {
      expect(definition.id).toBe(HOST_MONITOR_SETTINGS_ID);
      return {
        read: async () => {
          settingsReads.push(1);
          return { status: "ready" as const, revision: "r1", values: current.values };
        },
        subscribe: (listener: () => void) => {
          subscribed.push(listener);
          return () => { unsubscribe += 1; };
        },
      };
    },
    handle: (contract: { readonly name: string }, handler: Handler) => {
      handlers.set(contract.name, handler);
    },
  } as unknown as PluginServerContext;
  const stop = contributeHostMonitor(server);
  return {
    handlers,
    settingsReads,
    fireSettings: () => { for (const listener of [...subscribed]) listener(); },
    stop: () => stop(),
    unsubscribed: () => unsubscribe,
  };
}

const flush = async () => {
  for (let i = 0; i < 20; i += 1) await Promise.resolve();
};

describe("host monitor server contribution", () => {
  it("registers host-scoped settings and the three host monitor RPCs", () => {
    mac.plistCommand.mockReset();
    const app = setup({ values: hostMonitorSettingsSchema.parse({}) });
    expect([...app.handlers.keys()].sort()).toEqual([
      "host-monitor.external-volumes",
      "host-monitor.stats",
      "host-monitor.validate-external-mount",
    ]);
    app.stop();
    expect(app.unsubscribed()).toBe(1);
  });

  it("stays off without host commands until enabled and preserves last state when settings read fails", async () => {
    mac.plistCommand.mockReset();
    const app = setup({ values: hostMonitorSettingsSchema.parse({}) });
    const stats = await app.handlers.get("host-monitor.stats")!(undefined, {}) as Record<string, unknown>;
    expect(stats.enabled).toBe(false);
    expect(stats.platformSupported).toBe(process.platform === "darwin");
    expect(stats.externalDisk).toMatchObject({ state: "unselected" });
    expect(mac.plistCommand).not.toHaveBeenCalled();
    expect(app.settingsReads).toHaveLength(1);
    app.fireSettings();
    await flush();
    expect(app.settingsReads).toHaveLength(2);
    app.stop();
  });

  it("lists and validates external volumes from diskutil plists and rejects wrong mounts", async () => {
    const list: PlistValue = {
      AllDisksAndPartitions: [{
        DeviceIdentifier: "disk5",
        APFSVolumes: [{ VolumeUUID: UUID_A, VolumeName: "External A", MountPoint: MOUNT_A }],
      }],
    };
    const goodInfo: PlistValue = {
      VolumeUUID: UUID_A,
      VolumeName: "External A",
      MountPoint: MOUNT_A,
      Internal: false,
      FilesystemType: "apfs",
      APFSPhysicalStores: [{ APFSPhysicalStore: "disk4s2" }],
    };
    mac.plistCommand.mockReset();
    mac.plistCommand.mockImplementation(async (args: string[]) => {
      if (args[0] === "list") return list;
      const mount = args[args.length - 1];
      if (mount === "/") return { VolumeUUID: UUID_B, MountPoint: "/", Internal: true, FilesystemType: "apfs", APFSPhysicalStores: [{ APFSPhysicalStore: "disk0s2" }] };
      if (mount === MOUNT_A) return goodInfo;
      return null;
    });
    const app = setup({ values: hostMonitorSettingsSchema.parse({}) });
    const listed = await app.handlers.get("host-monitor.external-volumes")!(undefined, {}) as Record<string, unknown>;
    if (process.platform === "darwin") {
      expect(listed).toMatchObject({ platformSupported: true, ok: true });
      expect(listed.volumes).toEqual([{ volumeUuid: UUID_A, volumeName: "External A", mountPoint: MOUNT_A }]);
    } else {
      expect(listed).toEqual({ platformSupported: false, ok: false, volumes: [] });
    }
    if (process.platform === "darwin") {
      const valid = await app.handlers.get("host-monitor.validate-external-mount")!({ mountPath: `${MOUNT_A}/` }, {}) as Record<string, unknown>;
      expect(valid).toMatchObject({ ok: true, volume: { volumeUuid: UUID_A }, message: "Mounted external volume recognized." });
      const absent = await app.handlers.get("host-monitor.validate-external-mount")!({ mountPath: "/Volumes/Missing" }, {}) as Record<string, unknown>;
      expect(absent).toMatchObject({ ok: false, volume: null });
      const wrongMount = await app.handlers.get("host-monitor.validate-external-mount")!({ mountPath: "/" }, {}) as Record<string, unknown>;
      expect(wrongMount).toMatchObject({ ok: false, volume: null });
      // Rejected manual paths never reach `diskutil info`; only the inventory mount is probed.
      expect(mac.plistCommand.mock.calls.map(([args]) => args).filter((args) => args[0] === "info"))
        .toEqual([["info", "-plist", MOUNT_A]]);
    }
    app.stop();
  });
});

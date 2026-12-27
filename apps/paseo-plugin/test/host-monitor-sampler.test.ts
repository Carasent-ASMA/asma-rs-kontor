import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HostMonitorSettings } from "../shared/host-monitor-settings";
import type { HostMonitorStats } from "../shared/host-monitor";
import type { PlistValue } from "../server/host-monitor/mac-exec";
import { startHostMonitorSampler, type HostMonitorSamplerCommands } from "../server/host-monitor/sampler";

const UUID_A = "AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE";
const UUID_B = "11111111-2222-3333-4444-555555555555";
const EXT_A_MOUNT = "/Volumes/Example A";
const EXT_B_MOUNT = "/Volumes/Example B";
const VM_STAT = [
  "Mach Virtual Memory Statistics: (page size of 16384 bytes)",
  "Pages free: 300000.",
  "Pages active: 1000000.",
  "Pages inactive: 500000.",
  "Pages speculative: 100000.",
  "Pages wired down: 200000.",
  "Pages purgeable: 20000.",
  "File-backed pages: 600000.",
  "Anonymous pages: 1500000.",
  "Pages occupied by compressor: 100000.",
].join("\n");

interface Scenario {
  settings: HostMonitorSettings | null;
  settingsThrows?: boolean;
  list: PlistValue | null;
  systemInfo: PlistValue | null;
  externalInfo: PlistValue | null;
  externalInfoByMount?: Record<string, PlistValue | null>;
  capacity: Record<string, ReturnType<typeof capacityValue> | null>;
  systemRead: number;
  systemWrite: number;
  externalRead: number;
  externalWrite: number;
  externalBsd?: string;
  systemBsd?: string;
  ioregThrows?: boolean;
  readIoregGate?: Promise<void>;
  infoGate?: Promise<void>;
  systemInfoGate?: Promise<void>;
  vmStatGate?: Promise<void>;
}

function capacityValue(total: number, used: number, available: number, label: string, apfsContainer: boolean) {
  return { label, totalBytes: total, usedBytes: used, availableBytes: available, percent: (used / (used + available)) * 100, apfsContainer };
}

function info(overrides: Record<string, PlistValue> = {}): PlistValue {
  return {
    VolumeUUID: UUID_A,
    VolumeName: "External A",
    MountPoint: EXT_A_MOUNT,
    Internal: false,
    FilesystemType: "apfs",
    APFSPhysicalStores: [{ APFSPhysicalStore: "disk4s2" }],
    ...overrides,
  };
}

function externalList(entries: Array<{ uuid: string; name: string; mount: string }> = [
  { uuid: UUID_A, name: "External A", mount: EXT_A_MOUNT },
]): PlistValue {
  return {
    AllDisksAndPartitions: [{
      DeviceIdentifier: "disk5",
      APFSVolumes: entries.map((entry, index) => ({
        VolumeUUID: entry.uuid,
        VolumeName: entry.name,
        MountPoint: entry.mount,
        DeviceIdentifier: `disk5s${index + 1}`,
      })),
    }],
  };
}

function ioreg(scenario: Scenario): PlistValue {
  const systemBsd = scenario.systemBsd ?? "disk0";
  const externalBsd = scenario.externalBsd ?? "disk4";
  return [
    {
      IOClass: "IOBlockStorageDriver",
      Statistics: { "Bytes (Read)": scenario.systemRead, "Bytes (Write)": scenario.systemWrite },
      IORegistryEntryChildren: [{ IOClass: "IOMedia", "BSD Name": systemBsd, Whole: true }],
    },
    {
      IOClass: "IOBlockStorageDriver",
      Statistics: { "Bytes (Read)": scenario.externalRead, "Bytes (Write)": scenario.externalWrite },
      IORegistryEntryChildren: [{ IOClass: "IOMedia", "BSD Name": externalBsd, Whole: true }],
    },
  ];
}

function scenario(overrides: Partial<Scenario> = {}): Scenario {
  return {
    settings: { enabled: true, externalVolumeUuid: UUID_A, externalLabel: null },
    list: externalList(),
    systemInfo: {
      VolumeUUID: "99999999-8888-7777-6666-555555555555",
      VolumeName: "Internal",
      MountPoint: "/",
      Internal: true,
      FilesystemType: "apfs",
      APFSPhysicalStores: [{ APFSPhysicalStore: "disk0s2" }],
    },
    externalInfo: info(),
    capacity: {
      "/": capacityValue(1_000_000_000, 400_000_000, 600_000_000, "Internal SSD", true),
      [EXT_A_MOUNT]: capacityValue(4_000_000_000, 1_000_000_000, 3_000_000_000, "External A", true),
      [EXT_B_MOUNT]: capacityValue(8_000_000_000, 2_000_000_000, 6_000_000_000, "External B", true),
    },
    systemRead: 0,
    systemWrite: 0,
    externalRead: 0,
    externalWrite: 0,
    ...overrides,
  };
}

function setup(state: Scenario) {
  const calls = { list: 0, info: [] as string[], ioreg: 0, vmStat: 0, capacity: [] as string[] };
  const commands: Partial<HostMonitorSamplerCommands> = {
    plistCommand: vi.fn(async (args: string[]) => {
      if (args[0] === "list") {
        calls.list += 1;
        return state.list;
      }
      const mount = args[args.length - 1]!;
      calls.info.push(mount);
      if (mount === "/") {
        if (state.systemInfoGate) await state.systemInfoGate;
        return state.systemInfo;
      }
      if (state.externalInfoByMount && mount in state.externalInfoByMount) return state.externalInfoByMount[mount]!;
      if (mount === EXT_A_MOUNT) {
        if (state.infoGate) await state.infoGate;
        return state.externalInfo;
      }
      if (mount === EXT_B_MOUNT) {
        return info({ VolumeUUID: UUID_B, VolumeName: "External B", MountPoint: EXT_B_MOUNT, APFSPhysicalStores: [{ APFSPhysicalStore: "disk6s2" }] });
      }
      return null;
    }),
    readIoregBlockStats: vi.fn(async () => {
      calls.ioreg += 1;
      if (state.readIoregGate) await state.readIoregGate;
      if (state.ioregThrows) throw new Error("ioreg failed");
      return ioreg(state);
    }),
    readVmStat: vi.fn(async () => {
      calls.vmStat += 1;
      if (state.vmStatGate) await state.vmStatGate;
      return VM_STAT;
    }),
    readMacPressure: vi.fn(async () => "normal" as const),
    readMountCapacity: vi.fn(async (mount: string, label: string, apfsContainer: boolean) => {
      calls.capacity.push(mount);
      const value = state.capacity[mount];
      return value ? { ...value, label, apfsContainer } : null;
    }),
  };
  const sampler = startHostMonitorSampler({
    readSettings: async () => {
      if (state.settingsThrows) throw new Error("settings unavailable");
      return state.settings;
    },
    isMac: true,
    commands,
  });
  return { sampler, commands, calls };
}

async function settle(times = 20) {
  for (let i = 0; i < times; i += 1) await Promise.resolve();
}

async function flush() {
  await vi.advanceTimersByTimeAsync(0);
  await settle(30);
}

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(new Date("2026-12-17T00:00:00.000Z"));
});

afterEach(() => {
  vi.useRealTimers();
});

describe("host monitor sampler lifecycle", () => {
  it("stays disabled by default: no timers and no host commands until enabled", async () => {
    const state = scenario({ settings: { enabled: false, externalVolumeUuid: null, externalLabel: null } });
    const { sampler, calls } = setup(state);
    const stats = await sampler.read();
    expect(stats.enabled).toBe(false);
    expect(stats.externalDisk.state).toBe("unselected");
    expect(calls.list).toBe(0);
    expect(calls.ioreg).toBe(0);
    expect(vi.getTimerCount()).toBe(0);
    sampler.stop();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("keeps last applied state when settings cannot be read", async () => {
    const state = scenario();
    const { sampler } = setup(state);
    await sampler.read();
    await flush();
    state.settingsThrows = true;
    await sampler.refresh();
    const stats = await sampler.read();
    expect(stats.enabled).toBe(true);
    expect(stats.externalDisk.state).toBe("online");
    sampler.stop();
  });

  it("does not expose unrendered host metadata or the internal sample interval", async () => {
    const { sampler } = setup(scenario({ settings: { enabled: false, externalVolumeUuid: null, externalLabel: null } }));
    const stats = await sampler.read();
    expect(stats).not.toHaveProperty("platform");
    expect(stats).not.toHaveProperty("cpuModel");
    expect(stats).not.toHaveProperty("sampleIntervalMs");
    expect(stats.current).toBeNull();
    sampler.stop();
  });

  it("reports no current CPU sample until the first sample completes", async () => {
    let releaseMemory!: () => void;
    const state = scenario({
      settings: { enabled: true, externalVolumeUuid: null, externalLabel: null },
      vmStatGate: new Promise<void>((resolve) => { releaseMemory = resolve; }),
    });
    const { sampler } = setup(state);
    const first = await sampler.read();
    expect(first.enabled).toBe(true);
    expect(first.current).toBeNull();
    expect(first.cpuHistory).toEqual([]);
    releaseMemory();
    await flush();
    const measured = await sampler.read();
    expect(measured.current).not.toBeNull();
    expect(measured.cpuHistory).toHaveLength(1);
    sampler.stop();
  });
});

describe("host monitor sampler on non-macOS hosts", () => {
  it("still reports CPU, memory and internal disk capacity, with no external or ioreg reads", async () => {
    const calls = { ioreg: 0, vmStat: 0, capacity: [] as string[] };
    const sampler = startHostMonitorSampler({
      readSettings: async () => ({ enabled: true, externalVolumeUuid: null, externalLabel: null }),
      isMac: false,
      commands: {
        plistCommand: vi.fn(async () => null),
        readIoregBlockStats: vi.fn(async () => { calls.ioreg += 1; return null; }),
        readVmStat: vi.fn(async () => { calls.vmStat += 1; return null; }),
        readMacPressure: vi.fn(async () => null),
        readMountCapacity: vi.fn(async (mount: string, label: string, apfsContainer: boolean) => {
          calls.capacity.push(mount);
          return { label, totalBytes: 1000, usedBytes: 250, availableBytes: 750, percent: 25, apfsContainer };
        }),
      },
    });
    await sampler.read();
    await flush();
    const stats = await sampler.read();
    expect(stats.platformSupported).toBe(false);
    expect(stats.systemDisk).toMatchObject({ label: "Internal disk", totalBytes: 1000, availableBytes: 750, apfsContainer: false });
    expect(stats.externalDisk.state).toBe("unselected");
    expect(stats.diskIoHistory.at(-1)).toMatchObject({
      systemReadMibPerSec: null,
      systemWriteMibPerSec: null,
      externalReadMibPerSec: null,
      externalWriteMibPerSec: null,
    });
    expect(calls.ioreg).toBe(0);
    expect(calls.vmStat).toBe(0);
    expect(calls.capacity).toContain("/");
    sampler.stop();
  });
});

describe("host monitor sampler disks and rates", () => {
  it("measures system and external capacity, validates fresh mount info and computes byte rates", async () => {
    const state = scenario();
    const { sampler, calls } = setup(state);
    await sampler.read();
    await flush();
    let stats = await sampler.read();
    expect(stats.enabled).toBe(true);
    expect(stats.platformSupported).toBe(true);
    expect(stats.hostname).toBeTruthy();
    expect(stats.systemDisk).toMatchObject({
      label: "Internal SSD",
      totalBytes: 1_000_000_000,
      availableBytes: 600_000_000,
      apfsContainer: true,
    });
    expect(stats.externalDisk).toMatchObject({
      label: "External A",
      state: "online",
      totalBytes: 4_000_000_000,
      usedBytes: 1_000_000_000,
      availableBytes: 3_000_000_000,
      percent: 25,
      apfsContainer: true,
    });
    expect(calls.info).toContain(EXT_A_MOUNT);
    expect(stats.diskIoHistory).toHaveLength(1);
    expect(stats.diskIoHistory[0]).toMatchObject({
      systemReadMibPerSec: null,
      systemWriteMibPerSec: null,
      externalReadMibPerSec: null,
      externalWriteMibPerSec: null,
    });

    state.systemRead = 4 * 1024 * 1024;
    state.systemWrite = 2 * 1024 * 1024;
    state.externalRead = 6 * 1024 * 1024;
    state.externalWrite = 3 * 1024 * 1024;
    await vi.advanceTimersByTimeAsync(2000);
    await settle(40);
    stats = await sampler.read();
    expect(stats.cpuHistory.length).toBeGreaterThanOrEqual(2);
    expect(stats.diskIoHistory.at(-1)).toMatchObject({
      systemReadMibPerSec: 2,
      systemWriteMibPerSec: 1,
      externalReadMibPerSec: 3,
      externalWriteMibPerSec: 1.5,
    });
    expect(stats.memory.pressure).toBe("normal");
    sampler.stop();
  });

  it("does not replace a measured external drive with empty capacity on settings reads or ticks", async () => {
    const state = scenario();
    const { sampler } = setup(state);
    await sampler.read();
    await flush();
    const first = (await sampler.read()).externalDisk;
    for (let i = 0; i < 4; i += 1) {
      const current = await sampler.read();
      expect(current.externalDisk).toMatchObject({
        state: "online",
        label: "External A",
        totalBytes: first.totalBytes,
        availableBytes: first.availableBytes,
      });
    }
    await vi.advanceTimersByTimeAsync(2000);
    await settle(40);
    await sampler.refresh();
    const after = (await sampler.read()).externalDisk;
    expect(after).toMatchObject({ state: "online", totalBytes: first.totalBytes, availableBytes: first.availableBytes });
    sampler.stop();
  });

  it("reports offline when the selected drive is absent and keeps a valid measurement on discovery failure as unavailable", async () => {
    const state = scenario({ list: { AllDisksAndPartitions: [] } });
    const { sampler } = setup(state);
    await sampler.read();
    await flush();
    let external = (await sampler.read()).externalDisk;
    expect(external.state).toBe("offline");

    state.list = externalList();
    await vi.advanceTimersByTimeAsync(30_000);
    await settle(50);
    external = (await sampler.read()).externalDisk;
    expect(external.state).toBe("online");
    expect(external.totalBytes).toBe(4_000_000_000);

    state.list = null;
    await vi.advanceTimersByTimeAsync(30_000);
    await settle(50);
    external = (await sampler.read()).externalDisk;
    expect(external.state).toBe("unavailable");
    expect(external.totalBytes).toBe(4_000_000_000);
    sampler.stop();
  });

  it("reports unavailable when discovery fails initially, without inventing measured bytes", async () => {
    const state = scenario({ list: null });
    const { sampler } = setup(state);
    await sampler.read();
    await flush();
    const external = (await sampler.read()).externalDisk;
    expect(external.state).toBe("unavailable");
    expect(external.totalBytes).toBe(0);
    expect(external.availableBytes).toBe(0);
    sampler.stop();
  });

  it("refuses counters and capacity when fresh info has the wrong UUID, internal status or mount", async () => {
    for (const bad of [
      info({ VolumeUUID: UUID_B }),
      info({ Internal: true }),
      info({ MountPoint: "/Volumes/Other" }),
      null,
    ]) {
      const state = scenario({ externalInfo: bad, systemRead: 0, externalRead: 0 });
      const { sampler, commands } = setup(state);
      await sampler.read();
      await flush();
      state.externalRead = 100 * 1024 * 1024;
      await vi.advanceTimersByTimeAsync(2000);
      await settle(40);
      const stats = await sampler.read();
      expect(stats.externalDisk.state).toBe("unavailable");
      expect(stats.diskIoHistory.at(-1)?.externalReadMibPerSec).toBeNull();
      expect((commands.readMountCapacity as ReturnType<typeof vi.fn>).mock.calls.some((call) => call[0] === EXT_A_MOUNT)).toBe(false);
      sampler.stop();
      vi.clearAllTimers();
    }
  });

  it("does not attribute a shared or ambiguous physical store to the external drive", async () => {
    const state = scenario({
      externalInfo: info({ APFSPhysicalStores: [{ APFSPhysicalStore: "disk0s2" }] }),
      systemRead: 2 * 1024 * 1024,
    });
    const { sampler } = setup(state);
    await sampler.read();
    await flush();
    state.systemRead = 4 * 1024 * 1024;
    state.externalRead = 8 * 1024 * 1024;
    await vi.advanceTimersByTimeAsync(2000);
    await settle(40);
    const stats = await sampler.read();
    expect(stats.diskIoHistory.at(-1)).toMatchObject({
      systemReadMibPerSec: 1,
      externalReadMibPerSec: null,
      externalWriteMibPerSec: null,
    });
    sampler.stop();
  });

  it("clears old drive history on drive switch and ignores a late refresh for the old drive", async () => {
    const state = scenario({
      list: externalList([
        { uuid: UUID_A, name: "External A", mount: EXT_A_MOUNT },
        { uuid: UUID_B, name: "External B", mount: EXT_B_MOUNT },
      ]),
    });
    const { sampler } = setup(state);
    await sampler.read();
    await flush();
    state.externalRead = 5 * 1024 * 1024;
    await vi.advanceTimersByTimeAsync(2000);
    await settle(40);
    expect((await sampler.read()).diskIoHistory.at(-1)?.externalReadMibPerSec).toBe(2.5);

    // Hold a disk refresh for the old drive mid-flight while settings switch to the new drive.
    let releaseOld!: () => void;
    state.infoGate = new Promise<void>((resolve) => { releaseOld = resolve; });
    await vi.advanceTimersByTimeAsync(28_000);
    await settle(10);
    state.settings = { enabled: true, externalVolumeUuid: UUID_B, externalLabel: "Drive B" };
    await sampler.refresh();
    let stats = await sampler.read();
    expect(stats.diskIoHistory).toHaveLength(0);
    releaseOld();
    await settle(60);
    stats = await sampler.read();
    expect(stats.externalDisk.state).toBe("online");
    expect(stats.externalDisk.label).toBe("Drive B");
    expect(stats.externalDisk.totalBytes).toBe(8_000_000_000);
    // The old drive key must not carry its rate into the new drive's first sample.
    await vi.advanceTimersByTimeAsync(2000);
    await settle(60);
    stats = await sampler.read();
    expect(stats.diskIoHistory.at(-1)?.externalReadMibPerSec).toBeNull();
    expect(stats.diskIoHistory.at(-1)?.externalWriteMibPerSec).toBeNull();
    sampler.stop();
  });

  it("recovers from a transient external info timeout on the bounded near-term retry", async () => {
    const state = scenario({ externalInfo: null });
    const { sampler, calls } = setup(state);
    await sampler.read();
    await flush();
    let stats = await sampler.read();
    expect(stats.externalDisk.state).toBe("unavailable");
    expect(calls.list).toBe(1);

    state.externalInfo = info();
    await vi.advanceTimersByTimeAsync(1000);
    await settle(60);
    stats = await sampler.read();
    expect(stats.externalDisk).toMatchObject({
      state: "online",
      totalBytes: 4_000_000_000,
      availableBytes: 3_000_000_000,
    });
    expect(calls.list).toBe(2);
    sampler.stop();
  });

  it("recovers from transient capacity failures with one bounded near-term retry", async () => {
    const recovering = scenario();
    const capacity = recovering.capacity[EXT_A_MOUNT]!;
    recovering.capacity[EXT_A_MOUNT] = null;
    const first = setup(recovering);
    await first.sampler.read();
    await flush();
    expect((await first.sampler.read()).externalDisk.state).toBe("unavailable");
    expect(first.calls.list).toBe(1);
    expect(first.calls.capacity.filter((mount) => mount === EXT_A_MOUNT)).toHaveLength(1);

    recovering.capacity[EXT_A_MOUNT] = capacity;
    await vi.advanceTimersByTimeAsync(999);
    await settle(30);
    expect(first.calls.list).toBe(1);
    await vi.advanceTimersByTimeAsync(1);
    await settle(60);
    expect(first.calls.list).toBe(2);
    expect(first.calls.capacity.filter((mount) => mount === EXT_A_MOUNT)).toHaveLength(2);
    expect((await first.sampler.read()).externalDisk).toMatchObject({
      state: "online",
      label: "External A",
      totalBytes: 4_000_000_000,
      availableBytes: 3_000_000_000,
    });
    await vi.advanceTimersByTimeAsync(5000);
    await settle(60);
    expect(first.calls.list).toBe(2);
    expect((await first.sampler.read()).externalDisk.state).toBe("online");
    first.sampler.stop();

    const persistent = scenario();
    persistent.capacity[EXT_A_MOUNT] = null;
    const second = setup(persistent);
    await second.sampler.read();
    await flush();
    expect(second.calls.list).toBe(1);
    await vi.advanceTimersByTimeAsync(5000);
    await settle(60);
    expect(second.calls.list).toBe(2);
    expect(second.calls.capacity.filter((mount) => mount === EXT_A_MOUNT)).toHaveLength(2);
    expect((await second.sampler.read()).externalDisk.state).toBe("unavailable");
    second.sampler.stop();
  });

  it("bounds the near-term retry and does not retry a mismatched identity", async () => {
    const transient = scenario({ externalInfo: null });
    const first = setup(transient);
    await first.sampler.read();
    await flush();
    expect(first.calls.list).toBe(1);
    await vi.advanceTimersByTimeAsync(5000);
    await settle(60);
    expect(first.calls.list).toBe(2);
    expect((await first.sampler.read()).externalDisk.state).toBe("unavailable");
    first.sampler.stop();

    const bad = scenario({ externalInfo: info({ VolumeUUID: UUID_B }) });
    const second = setup(bad);
    await second.sampler.read();
    await flush();
    expect(second.calls.list).toBe(1);
    await vi.advanceTimersByTimeAsync(5000);
    await settle(60);
    expect(second.calls.list).toBe(1);
    expect((await second.sampler.read()).externalDisk.state).toBe("unavailable");
    second.sampler.stop();
  });

  it("fences pending transient retries on disable, drive switch and stop", async () => {
    const disabledState = scenario({ externalInfo: null });
    const disabled = setup(disabledState);
    await disabled.sampler.read();
    await flush();
    expect(disabled.calls.list).toBe(1);
    disabledState.settings = { enabled: false, externalVolumeUuid: UUID_A, externalLabel: null };
    await disabled.sampler.refresh();
    expect(vi.getTimerCount()).toBe(0);
    await vi.advanceTimersByTimeAsync(5000);
    await settle(30);
    expect(disabled.calls.list).toBe(1);
    expect((await disabled.sampler.read()).externalDisk.state).toBe("unselected");
    disabled.sampler.stop();

    const switchState = scenario({
      externalInfo: null,
      list: externalList([
        { uuid: UUID_A, name: "External A", mount: EXT_A_MOUNT },
        { uuid: UUID_B, name: "External B", mount: EXT_B_MOUNT },
      ]),
    });
    const switched = setup(switchState);
    await switched.sampler.read();
    await flush();
    expect(switched.calls.list).toBe(1);
    switchState.settings = { enabled: true, externalVolumeUuid: UUID_B, externalLabel: "Drive B" };
    await switched.sampler.refresh();
    await flush();
    expect((await switched.sampler.read()).externalDisk).toMatchObject({ state: "online", label: "Drive B" });
    expect(vi.getTimerCount()).toBe(2);
    const listsAfterSwitch = switched.calls.list;
    await vi.advanceTimersByTimeAsync(5000);
    await settle(30);
    expect(switched.calls.list).toBe(listsAfterSwitch);
    switched.sampler.stop();

    const stoppedState = scenario({ externalInfo: null });
    const stopped = setup(stoppedState);
    await stopped.sampler.read();
    await flush();
    expect(stopped.calls.list).toBe(1);
    stopped.sampler.stop();
    expect(vi.getTimerCount()).toBe(0);
    await vi.advanceTimersByTimeAsync(5000);
    await settle(30);
    expect(stopped.calls.list).toBe(1);
  });

  it("keeps external discovery independent of a slow system disk read", async () => {
    let releaseSystem!: () => void;
    const state = scenario({
      systemInfoGate: new Promise<void>((resolve) => { releaseSystem = resolve; }),
    });
    const { sampler, calls } = setup(state);
    await sampler.read();
    await flush();
    const stats = await sampler.read();
    expect(stats.externalDisk).toMatchObject({
      state: "online",
      totalBytes: 4_000_000_000,
      availableBytes: 3_000_000_000,
    });
    expect(calls.info).toContain(EXT_A_MOUNT);
    releaseSystem();
    await settle(60);
    expect((await sampler.read()).systemDisk).toMatchObject({ totalBytes: 1_000_000_000 });
    sampler.stop();
  });

  it("contains command failures and rejections without unhandled rejection or lost state", async () => {
    const state = scenario({ ioregThrows: true });
    const { sampler } = setup(state);
    await sampler.read();
    await flush();
    let stats = await sampler.read();
    expect(stats.externalDisk.state).toBe("online");
    state.ioregThrows = false;
    state.systemRead = 2 * 1024 * 1024;
    await vi.advanceTimersByTimeAsync(2000);
    await settle(40);
    stats = await sampler.read();
    expect(stats.diskIoHistory.at(-1)?.systemReadMibPerSec).toBeNull();
    state.systemRead = 4 * 1024 * 1024;
    await vi.advanceTimersByTimeAsync(2000);
    await settle(40);
    stats = await sampler.read();
    expect(stats.diskIoHistory.at(-1)?.systemReadMibPerSec).toBe(1);
    sampler.stop();
  });

  it("timestamps throughput at the ioreg counter read, not the sample tick start", async () => {
    let releaseFirst!: () => void;
    const state = scenario({
      settings: { enabled: true, externalVolumeUuid: null, externalLabel: null },
      systemRead: 0,
      readIoregGate: new Promise<void>((resolve) => { releaseFirst = resolve; }),
    });
    const { sampler } = setup(state);
    await sampler.read();
    await flush();
    // The first sample started at t=0 but its ioreg read returned at t=4 s.
    await vi.advanceTimersByTimeAsync(4000);
    state.systemRead = 4 * 1024 * 1024;
    releaseFirst();
    await settle(60);
    state.readIoregGate = undefined;
    state.systemRead = 8 * 1024 * 1024;
    await vi.advanceTimersByTimeAsync(2000);
    await settle(60);
    const stats = await sampler.read();
    expect(stats.diskIoHistory.at(-1)?.systemReadMibPerSec).toBe(2);
    sampler.stop();
  });

  it("does not start a disk command for an in-flight sample after disable or a drive switch", async () => {
    let releaseDisabled!: () => void;
    const disabledState = scenario({
      readIoregGate: new Promise<void>((resolve) => { releaseDisabled = resolve; }),
    });
    const disabled = setup(disabledState);
    await disabled.sampler.read();
    await flush();
    disabledState.settings = { enabled: false, externalVolumeUuid: UUID_A, externalLabel: null };
    await disabled.sampler.refresh();
    const disabledInfoCalls = disabled.calls.info.length;
    releaseDisabled();
    await settle(60);
    expect(disabled.calls.info).toHaveLength(disabledInfoCalls);
    disabled.sampler.stop();

    let releaseSwitched!: () => void;
    const switchState = scenario({
      list: externalList([
        { uuid: UUID_A, name: "External A", mount: EXT_A_MOUNT },
        { uuid: UUID_B, name: "External B", mount: EXT_B_MOUNT },
      ]),
      readIoregGate: new Promise<void>((resolve) => { releaseSwitched = resolve; }),
    });
    const switched = setup(switchState);
    await switched.sampler.read();
    await flush();
    switchState.settings = { enabled: true, externalVolumeUuid: UUID_B, externalLabel: "Drive B" };
    await switched.sampler.refresh();
    await flush();
    const switchedInfoCalls = switched.calls.info.length;
    releaseSwitched();
    await settle(60);
    expect(switched.calls.info).toHaveLength(switchedInfoCalls);
    switched.sampler.stop();
  });

  it("retries a transient system disk info failure once near-term", async () => {
    const systemInfo = scenario().systemInfo;
    const state = scenario({
      settings: { enabled: true, externalVolumeUuid: null, externalLabel: null },
      systemInfo: null,
    });
    const { sampler, calls } = setup(state);
    await sampler.read();
    await flush();
    let stats = await sampler.read();
    expect(stats.systemDisk).toMatchObject({ label: "Internal SSD", totalBytes: 1_000_000_000 });
    expect(calls.info.filter((mount) => mount === "/")).toHaveLength(1);

    state.systemInfo = systemInfo;
    state.systemRead = 4 * 1024 * 1024;
    await vi.advanceTimersByTimeAsync(1000);
    await settle(60);
    expect(calls.info.filter((mount) => mount === "/")).toHaveLength(2);
    await vi.advanceTimersByTimeAsync(1000);
    await settle(60);
    state.systemRead = 8 * 1024 * 1024;
    await vi.advanceTimersByTimeAsync(2000);
    await settle(60);
    stats = await sampler.read();
    expect(stats.diskIoHistory.at(-1)?.systemReadMibPerSec).toBe(2);

    await vi.advanceTimersByTimeAsync(5000);
    await settle(60);
    expect(calls.info.filter((mount) => mount === "/")).toHaveLength(2);
    sampler.stop();
  });

  it("retries a transient system capacity failure once and bounds the retry", async () => {
    const state = scenario({ settings: { enabled: true, externalVolumeUuid: null, externalLabel: null } });
    const capacity = state.capacity["/"]!;
    state.capacity["/"] = null;
    const { sampler, calls } = setup(state);
    await sampler.read();
    await flush();
    let stats = await sampler.read();
    expect(stats.systemDisk.totalBytes).toBe(0);
    expect(calls.info.filter((mount) => mount === "/")).toHaveLength(1);
    expect(calls.capacity.filter((mount) => mount === "/")).toHaveLength(1);

    state.capacity["/"] = capacity;
    await vi.advanceTimersByTimeAsync(1000);
    await settle(60);
    stats = await sampler.read();
    expect(stats.systemDisk).toMatchObject({ totalBytes: 1_000_000_000, availableBytes: 600_000_000 });
    expect(calls.info.filter((mount) => mount === "/")).toHaveLength(2);
    expect(calls.capacity.filter((mount) => mount === "/")).toHaveLength(2);
    sampler.stop();

    const persistent = scenario({ settings: { enabled: true, externalVolumeUuid: null, externalLabel: null } });
    persistent.capacity["/"] = null;
    const second = setup(persistent);
    await second.sampler.read();
    await flush();
    await vi.advanceTimersByTimeAsync(5000);
    await settle(60);
    expect(second.calls.info.filter((mount) => mount === "/")).toHaveLength(2);
    expect(second.calls.capacity.filter((mount) => mount === "/")).toHaveLength(2);
    expect((await second.sampler.read()).systemDisk.totalBytes).toBe(0);
    second.sampler.stop();
  });

  it("does not overlap in-flight samples and does not restart after stop", async () => {
    let releaseGate!: () => void;
    const gate = new Promise<void>((resolve) => { releaseGate = resolve; });
    const state = scenario({ readIoregGate: gate });
    const { sampler, calls } = setup(state);
    await sampler.read();
    await flush();
    expect(calls.ioreg).toBe(1);
    await vi.advanceTimersByTimeAsync(6000);
    await settle(20);
    expect(calls.ioreg).toBe(1);
    releaseGate();
    await settle(40);
    state.readIoregGate = undefined;
    await vi.advanceTimersByTimeAsync(2000);
    await settle(40);
    expect(calls.ioreg).toBe(2);

    let releaseLate!: () => void;
    const lateGate = new Promise<void>((resolve) => { releaseLate = resolve; });
    state.readIoregGate = lateGate;
    await vi.advanceTimersByTimeAsync(2000);
    await settle(10);
    const callsBeforeStop = calls.ioreg;
    sampler.stop();
    expect(vi.getTimerCount()).toBe(0);
    releaseLate();
    await settle(30);
    await vi.advanceTimersByTimeAsync(60_000);
    await settle(20);
    expect(calls.ioreg).toBe(callsBeforeStop);
    expect(vi.getTimerCount()).toBe(0);
  });
});

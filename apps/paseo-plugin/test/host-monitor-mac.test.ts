import { describe, expect, it } from "vitest";
import type { PlistValue } from "../server/host-monitor/mac-exec";
import {
  bsdNameForPhysicalStore,
  parseIoregBlockStatistics,
  wholeDiskName,
} from "../server/host-monitor/mac-ioreg";
import {
  parseDiskutilExternalList,
  parseDiskutilInfo,
  validateExternalMountInfo,
  validateMountAgainstInventory,
  findVolumeByUuid,
  normalizeMountPath,
  dedupeVolumes,
} from "../server/host-monitor/mac-volumes";
import {
  diskPercent,
  macMemoryFromVmStat,
  parseVmStat,
  readMountCapacity,
} from "../server/host-monitor/stats-core";
import { ByteCounterRate } from "../server/host-monitor/rates";
import { formatBytes, formatFreeSpace, formatMibPerSec, formatPercent, formatUptime } from "../client/host-monitor/format";
import { hostMonitorSettingsSchema, DEFAULT_HOST_MONITOR_SETTINGS } from "../shared/host-monitor-settings";

const UUID_A = "AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE";
const UUID_B = "11111111-2222-3333-4444-555555555555";
const UUID_C = "66666666-7777-8888-9999-AAAAAAAAAAAA";
const UUID_D = "BBBBBBBB-CCCC-DDDD-EEEE-FFFFFFFFFFFF";

const stats = (read: number, write: number) => ({ "Bytes (Read)": read, "Bytes (Write)": write });

describe("macOS ioreg storage parser", () => {
  it("reads the real shape: driver Statistics on the driver and BSD Name on children", () => {
    const root = [
      {
        IOClass: "IOBlockStorageDriver",
        Statistics: stats(1000, 2000),
        IORegistryEntryChildren: [{ IOClass: "IOMedia", "BSD Name": "disk0", Whole: true }],
      },
      {
        IOClass: "IOBlockStorageDriver",
        Statistics: stats(3000, 4000),
        IORegistryEntryChildren: [{ IOClass: "IOMedia", "BSD Name": "disk4", Whole: true }],
      },
    ];
    const parsed = parseIoregBlockStatistics(root);
    expect(parsed.get("disk0")).toEqual({ read: 1000, write: 2000 });
    expect(parsed.get("disk4")).toEqual({ read: 3000, write: 4000 });
    expect(parsed.size).toBe(2);
  });

  it("tolerates the older array Statistics shape and rejects incomplete records", () => {
    const parsed = parseIoregBlockStatistics({
      IOClass: "IOBlockStorageDriver",
      Statistics: [{ "Bytes (Read)": "120", "Bytes (Write)": 240 }],
      IORegistryEntryChildren: [{ "BSD Name": "disk9" }],
    });
    expect(parsed.get("disk9")).toEqual({ read: 120, write: 240 });
    expect(parseIoregBlockStatistics(null).size).toBe(0);
    expect(parseIoregBlockStatistics([{ Statistics: stats(1, 2) }]).size).toBe(0);
  });

  it("maps physical stores to whole-disk counters only when unambiguous", () => {
    const map = new Map([
      ["disk0", { read: 1, write: 2 }],
      ["disk4", { read: 3, write: 4 }],
    ]);
    expect(wholeDiskName(" disk4s2 ")).toBe("disk4");
    expect(wholeDiskName("internal")).toBe("internal");
    expect(bsdNameForPhysicalStore(map, "disk4s2")).toBe("disk4");
    expect(bsdNameForPhysicalStore(map, "disk4")).toBe("disk4");
    const exact = new Map([["disk4s1", { read: 1, write: 2 }], ["disk4s2", { read: 3, write: 4 }]]);
    expect(bsdNameForPhysicalStore(exact, "disk4s2")).toBe("disk4s2");
    const ambiguous = new Map([["disk4s1", { read: 1, write: 2 }], ["disk4s2", { read: 3, write: 4 }]]);
    expect(bsdNameForPhysicalStore(ambiguous, "disk4s3")).toBeNull();
    expect(bsdNameForPhysicalStore(map, "  ")).toBeNull();
    expect(bsdNameForPhysicalStore(map, "disk7s1")).toBeNull();
  });
});

describe("diskutil volume parsing and validation", () => {
  const externalList: PlistValue = {
    AllDisksAndPartitions: [
      {
        DeviceIdentifier: "disk4",
        Content: "GUID_partition_scheme",
        OSInternal: false,
        Partitions: [
          { DeviceIdentifier: "disk4s1", Content: "EFI", VolumeUUID: UUID_A, VolumeName: "EFI" },
          { DeviceIdentifier: "disk4s2", Content: "Apple_APFS" },
          {
            DeviceIdentifier: "disk4s3",
            Content: "Microsoft Basic Data",
            VolumeUUID: UUID_B,
            VolumeName: "SHARED",
            MountPoint: "/Volumes/Example",
          },
        ],
      },
      {
        DeviceIdentifier: "disk5",
        Content: "Apple_APFS_Container",
        OSInternal: false,
        APFSVolumes: [
          { VolumeUUID: UUID_C, VolumeName: "External A", MountPoint: "/Volumes/External A", DeviceIdentifier: "disk5s1" },
          { VolumeUUID: UUID_C, VolumeName: "External A", MountPoint: "/Volumes/External A", DeviceIdentifier: "disk5s1" },
        ],
      },
    ],
  };

  it("parses APFS volumes and non-APFS formatted partitions, skipping EFI/APFS containers", () => {
    const volumes = parseDiskutilExternalList(externalList);
    expect(volumes).toEqual([
      { volumeUuid: UUID_B, volumeName: "SHARED", mountPoint: "/Volumes/Example" },
      { volumeUuid: UUID_C, volumeName: "External A", mountPoint: "/Volumes/External A" },
    ]);
    expect(findVolumeByUuid(volumes, UUID_B.toLowerCase())?.volumeName).toBe("SHARED");
    expect(findVolumeByUuid(volumes, null)).toBeNull();
    expect(parseDiskutilExternalList(null)).toEqual([]);
    expect(parseDiskutilExternalList({})).toEqual([]);
  });

  it("reads APFS nested volumes and APFSVolumeUUID fallback", () => {
    const volumes = parseDiskutilExternalList({
      AllDisksAndPartitions: [{
        DeviceIdentifier: "disk6",
        APFSVolumes: [{ APFSVolumeUUID: UUID_D.toLowerCase(), VolumeName: "Nested", MountPoint: "/Volumes/Nested" }],
        Partitions: [{
          DeviceIdentifier: "disk6s2",
          Content: "Apple_APFS",
          APFSVolumes: [{ VolumeUUID: UUID_A, VolumeName: "Inside", MountPoint: "/Volumes/Inside" }],
        }],
      }],
    });
    expect(volumes.map((v) => [v.volumeUuid, v.volumeName])).toEqual([
      [UUID_D, "Nested"],
      [UUID_A, "Inside"],
    ]);
  });

  it("dedupes by UUID preferring the mounted entry", () => {
    expect(dedupeVolumes([
      { volumeUuid: UUID_A, volumeName: "A", mountPoint: null },
      { volumeUuid: UUID_A, volumeName: "A", mountPoint: "/Volumes/A" },
    ])).toEqual([{ volumeUuid: UUID_A, volumeName: "A", mountPoint: "/Volumes/A" }]);
  });

  it("parses fresh diskutil info for APFS and non-APFS, failing safe on multi-store containers", () => {
    const apfs = parseDiskutilInfo({
      VolumeUUID: UUID_A.toLowerCase(),
      VolumeName: "External A",
      MountPoint: "/Volumes/External A",
      Internal: false,
      FilesystemType: "apfs",
      APFSPhysicalStores: [{ APFSPhysicalStore: "disk4s2" }],
    });
    expect(apfs).toMatchObject({
      volumeUuid: UUID_A,
      physicalStore: "disk4s2",
      internal: false,
      apfs: true,
      mountPoint: "/Volumes/External A",
    });
    const multi = parseDiskutilInfo({
      VolumeUUID: UUID_A,
      Internal: false,
      FilesystemType: "apfs",
      APFSPhysicalStores: [{ APFSPhysicalStore: "disk4s2" }, { APFSPhysicalStore: "disk6s2" }],
    });
    expect(multi.physicalStore).toBeNull();
    expect(multi.apfs).toBe(true);
    const nonApfs = parseDiskutilInfo({
      DeviceIdentifier: "disk7s1",
      VolumeUUID: UUID_B,
      VolumeName: "SHARED",
      MountPoint: "/Volumes/Example",
      Internal: false,
      FilesystemType: "msdos",
    });
    expect(nonApfs).toMatchObject({ physicalStore: "disk7s1", apfs: false, internal: false });
    expect(parseDiskutilInfo(null)).toEqual({
      volumeUuid: null,
      volumeName: null,
      mountPoint: null,
      physicalStore: null,
      internal: null,
      apfs: false,
    });
  });

  it("validates a fresh mount by UUID, external status and normalized mount path", () => {
    const valid = {
      VolumeUUID: UUID_A,
      MountPoint: "/Volumes/External A/",
      Internal: false,
      FilesystemType: "apfs",
      APFSPhysicalStores: [{ APFSPhysicalStore: "disk4s2" }],
    };
    expect(validateExternalMountInfo(valid, UUID_A, "/Volumes/External A")).toMatchObject({ ok: true });
    expect(validateExternalMountInfo(null, UUID_A, "/Volumes/External A")).toEqual({ ok: false, reason: "unavailable" });
    expect(validateExternalMountInfo({ ...valid, VolumeUUID: UUID_B }, UUID_A, "/Volumes/External A")).toEqual({ ok: false, reason: "uuid" });
    expect(validateExternalMountInfo({ ...valid, Internal: true }, UUID_A, "/Volumes/External A")).toEqual({ ok: false, reason: "internal" });
    const { Internal: _internal, ...missingInternal } = valid;
    expect(validateExternalMountInfo(missingInternal, UUID_A, "/Volumes/External A")).toEqual({ ok: false, reason: "internal" });
    expect(validateExternalMountInfo({ ...valid, MountPoint: "/Volumes/Other" }, UUID_A, "/Volumes/External A")).toEqual({ ok: false, reason: "mount" });
    expect(validateExternalMountInfo({ ...valid, MountPoint: null }, UUID_A, "/Volumes/External A")).toEqual({ ok: false, reason: "mount" });
  });

  it("only accepts absolute mount paths already in the external inventory", () => {
    const inventory = parseDiskutilExternalList(externalList);
    expect(validateMountAgainstInventory("/Volumes/Example/", inventory)).toMatchObject({ ok: true, volume: { volumeUuid: UUID_B } });
    expect(validateMountAgainstInventory("relative", inventory).ok).toBe(false);
    expect(validateMountAgainstInventory("/Volumes/Missing", inventory).ok).toBe(false);
    expect(validateMountAgainstInventory("/", inventory).ok).toBe(false);
    expect(normalizeMountPath("/Volumes/Example///")).toBe("/Volumes/Example");
    expect(normalizeMountPath("/")).toBe("/");
  });
});

describe("macOS memory, capacity and rates", () => {
  const vmStat = [
    "Mach Virtual Memory Statistics: (page size of 16384 bytes)",
    "Pages free:                                   362803.",
    "Pages active:                                1602245.",
    "Pages inactive:                              1456150.",
    "Pages speculative:                            144932.",
    "Pages wired down:                             272443.",
    "Pages purgeable:                               48800.",
    "File-backed pages:                            874287.",
    "Anonymous pages:                             2329040.",
    "Pages occupied by compressor:                 299000.",
  ].join("\n");

  it("parses vm_stat and computes used/cached bytes without exceeding total memory", () => {
    expect(parseVmStat(vmStat)?.pageSize).toBe(16384);
    expect(parseVmStat("not vm_stat")).toBeNull();
    const total = 64 * 1024 ** 3;
    const memory = macMemoryFromVmStat(vmStat, total)!;
    expect(memory.totalBytes).toBe(total);
    expect(memory.usedBytes).toBe((2329040 - 48800 + 272443 + 299000) * 16384);
    expect(memory.cachedBytes).toBe((874287 + 48800) * 16384);
    expect(macMemoryFromVmStat("Mach Virtual Memory Statistics: (page size of 4096 bytes)", total)).toBeNull();
    expect(macMemoryFromVmStat(vmStat, 1)?.usedBytes).toBe(1);
  });

  it("calculates disk percentage and rejects empty filesystems in capacity reads", async () => {
    expect(diskPercent(100, 300)).toBe(25);
    expect(diskPercent(0, 0)).toBe(0);
    await expect(readMountCapacity("/definitely/missing/host-monitor-mount", "Missing", false)).resolves.toBeNull();
    const root = await readMountCapacity("/", "Internal SSD", true);
    expect(root?.label).toBe("Internal SSD");
    expect(root?.totalBytes).toBeGreaterThan(0);
  });

  it("converts monotonic byte counters and resets on gaps, switches and counter resets", () => {
    const rate = new ByteCounterRate();
    expect(rate.sample("disk0", 1000, 1000)).toBeNull();
    expect(rate.sample("disk0", 1000 + 2 * 1024 * 1024, 2000)).toBeCloseTo(2, 5);
    expect(rate.sample("disk0", undefined, 3000)).toBeNull();
    expect(rate.sample("disk0", 2000, 4000)).toBeNull();
    expect(rate.sample("disk0", 2000 + 3 * 1024 * 1024, 5000)).toBeCloseTo(3, 5);
    expect(rate.sample("disk4", 1_000_000_000, 6000)).toBeNull();
    expect(rate.sample("disk4", 999_000_000, 7000)).toBeNull();
    expect(rate.sample("disk4", 999_000_000 + 1024 * 1024, 8000)).toBeCloseTo(1, 5);
    expect(rate.sample("disk4", 999_000_000 + 2 * 1024 * 1024, 50_000)).toBeNull();
    rate.reset();
    expect(rate.sample("disk4", 0, 51_000)).toBeNull();
  });
});

describe("host monitor formatting and settings schema", () => {
  it("formats free space as in the design and keeps readable MiB/s precision", () => {
    expect(formatFreeSpace(2.89 * 1024 ** 4)).toBe("2.89 TiB free");
    expect(formatBytes(1024 ** 3 * 1.5)).toBe("1.5 GiB");
    expect(formatBytes(512)).toBe("512 B");
    expect(formatMibPerSec(12.34)).toBe("12.3 MiB/s");
    expect(formatMibPerSec(99.96)).toBe("100 MiB/s");
    expect(formatMibPerSec(123.4)).toBe("123 MiB/s");
    expect(formatMibPerSec(0.01)).toBe("0 MiB/s");
    expect(formatMibPerSec(Number.NaN)).toBe("—");
    expect(formatPercent(0)).toBe("0%");
    expect(formatPercent(0.4)).toBe("0.4%");
    expect(formatPercent(42)).toBe("42%");
    expect(formatUptime(86400 + 7200)).toBe("1d 2h");
    expect(formatUptime(7200 + 60)).toBe("2h 1m");
    expect(formatUptime(120)).toBe("2m");
  });

  it("validates host-scoped settings: off by default, UUID and bounded label", () => {
    expect(DEFAULT_HOST_MONITOR_SETTINGS).toEqual({ enabled: false, externalVolumeUuid: null, externalLabel: null });
    expect(hostMonitorSettingsSchema.parse({ enabled: true, externalVolumeUuid: UUID_A, externalLabel: "  Drive A  " }))
      .toEqual({ enabled: true, externalVolumeUuid: UUID_A, externalLabel: "Drive A" });
    expect(hostMonitorSettingsSchema.safeParse({ externalVolumeUuid: "not-a-uuid" }).success).toBe(false);
    expect(hostMonitorSettingsSchema.safeParse({ externalLabel: "x".repeat(33) }).success).toBe(false);
    expect(hostMonitorSettingsSchema.safeParse({ extra: true }).success).toBe(false);
  });
});

import os from "node:os";
import { describe, expect, it } from "vitest";
import {
  MAC_COMMAND_TIMEOUT_MS,
  plistCommand,
  readIoregBlockStats,
  readMacPressure,
  readVmStat,
  runMacCommand,
} from "../server/host-monitor/mac-exec";
import { parseIoregBlockStatistics } from "../server/host-monitor/mac-ioreg";
import {
  normalizeMountPath,
  parseDiskutilExternalList,
  parseDiskutilInfo,
  validateExternalMountInfo,
} from "../server/host-monitor/mac-volumes";
import { macMemoryFromVmStat, parseVmStat, readMountCapacity } from "../server/host-monitor/stats-core";
import { startHostMonitorSampler } from "../server/host-monitor/sampler";

const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

async function waitFor<T>(read: () => Promise<T>, done: (value: T) => boolean, timeoutMs = 10_000): Promise<T> {
  const deadline = Date.now() + timeoutMs;
  let value = await read();
  while (!done(value) && Date.now() < deadline) {
    await sleep(100);
    value = await read();
  }
  return value;
}

/**
 * Live checks against the real macOS tools. They are opt-in on macOS so ordinary tests
 * stay deterministic; assertions expose only structural facts and safe bounds, and host
 * names, volume names, UUIDs and mount paths stay host-local.
 */
const LIVE_HOST_MONITOR = process.platform === "darwin" && process.env.KONTOR_HOST_MONITOR_LIVE === "1";
describe.runIf(LIVE_HOST_MONITOR)("live macOS host monitor commands", () => {
  it("runs commands directly with stdin-free bounded time and parses vm_stat and pressure", async () => {
    const version = await runMacCommand("/usr/bin/uname", ["-s"]);
    expect(version.trim()).toBe("Darwin");

    const vmStat = await readVmStat();
    expect(vmStat).not.toBeNull();
    expect(parseVmStat(vmStat!)).not.toBeNull();
    const memory = macMemoryFromVmStat(vmStat!, os.totalmem());
    expect(memory).not.toBeNull();
    expect(memory!.totalBytes).toBeGreaterThan(0);
    expect(memory!.usedBytes).toBeLessThanOrEqual(memory!.totalBytes);

    const pressure = await readMacPressure();
    expect(["normal", "warning", "critical", null]).toContain(pressure);
    expect(MAC_COMMAND_TIMEOUT_MS).toBe(5000);
  });

  it("reads real IOBlockStorageDriver counters and maps them to whole-disk keys", async () => {
    const root = await readIoregBlockStats();
    expect(root).not.toBeNull();
    const stats = parseIoregBlockStatistics(root);
    expect(stats.size).toBeGreaterThan(0);
    for (const counters of stats.values()) {
      expect(Number.isFinite(counters.read)).toBe(true);
      expect(Number.isFinite(counters.write)).toBe(true);
      expect(counters.read).toBeGreaterThanOrEqual(0);
      expect(counters.write).toBeGreaterThanOrEqual(0);
    }
  });

  it("reads real diskutil info for the system disk and statfs capacity", async () => {
    const rootInfo = await plistCommand(["info", "-plist", "/"]);
    expect(rootInfo).not.toBeNull();
    const info = parseDiskutilInfo(rootInfo);
    expect(typeof info.internal).toBe("boolean");
    expect(info.apfs).toBe(true);
    expect(normalizeMountPath(info.mountPoint ?? "")).toBe("/");
    if (info.physicalStore) expect(info.physicalStore).toMatch(/^disk\d+(s\d+)?$/);
    const capacity = await readMountCapacity("/", "Internal SSD", info.apfs);
    expect(capacity).not.toBeNull();
    expect(capacity!.totalBytes).toBeGreaterThan(0);
    expect(capacity!.availableBytes).toBeGreaterThanOrEqual(0);
    expect(capacity!.percent).toBeGreaterThanOrEqual(0);
    expect(capacity!.percent).toBeLessThanOrEqual(100);
  });

  it("discovers real external volumes and validates fresh info plus live sampler settings", async () => {
    const list = await plistCommand(["list", "-plist", "external"]);
    expect(list).not.toBeNull();
    const volumes = parseDiskutilExternalList(list);
    const mounted = volumes.find((volume) => volume.mountPoint);
    if (!mounted || !mounted.mountPoint) return;
    const info = await plistCommand(["info", "-plist", mounted.mountPoint]);
    const validation = validateExternalMountInfo(info, mounted.volumeUuid, mounted.mountPoint);
    expect(validation.ok).toBe(true);
    if (!validation.ok) return;

    const sampler = startHostMonitorSampler({
      readSettings: async () => ({
        enabled: true,
        externalVolumeUuid: mounted.volumeUuid,
        externalLabel: "Fixture Label",
      }),
    });
    try {
      await sampler.read();
      const settled = await waitFor(
        () => sampler.read(),
        (stats) => stats.externalDisk.state === "online" && stats.systemDisk.totalBytes > 0,
      );
      expect(settled.platformSupported).toBe(true);
      expect(settled.hostname).toBe(os.hostname());
      expect(settled.systemDisk.label).toBe("Internal SSD");
      expect(settled.systemDisk.totalBytes).toBeGreaterThan(0);
      expect(settled.externalDisk.state).toBe("online");
      expect(settled.externalDisk.label).toBe("Fixture Label");
      expect(settled.externalDisk.totalBytes).toBeGreaterThan(0);
      expect(settled.externalDisk.availableBytes).toBeGreaterThanOrEqual(0);
      // A second series sample must appear after the 2 s interval, with both system and
      // external read/write rates observed and all history values finite or null.
      const sampled = await waitFor(
        () => sampler.read(),
        (stats) => {
          const latest = stats.diskIoHistory[stats.diskIoHistory.length - 1];
          return stats.cpuHistory.length >= 2
            && stats.diskIoHistory.length >= 2
            && latest?.systemReadMibPerSec != null
            && latest.systemWriteMibPerSec != null
            && latest.externalReadMibPerSec != null
            && latest.externalWriteMibPerSec != null;
        },
      );
      const latest = sampled.diskIoHistory[sampled.diskIoHistory.length - 1]!;
      expect(latest.systemReadMibPerSec).not.toBeNull();
      expect(latest.systemWriteMibPerSec).not.toBeNull();
      expect(latest.externalReadMibPerSec).not.toBeNull();
      expect(latest.externalWriteMibPerSec).not.toBeNull();
      for (const sample of sampled.diskIoHistory) {
        for (const rate of [
          sample.systemReadMibPerSec,
          sample.systemWriteMibPerSec,
          sample.externalReadMibPerSec,
          sample.externalWriteMibPerSec,
        ]) {
          expect(rate === null || (Number.isFinite(rate) && rate >= 0)).toBe(true);
        }
      }
    } finally {
      sampler.stop();
    }
  }, 25_000);
});

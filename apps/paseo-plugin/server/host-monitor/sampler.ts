// Portions adapted from the Apache-2.0 host-monitor plugin by paseo-kit (Copyright (c) 2026-present banbxio); see THIRD_PARTY_NOTICES.md.
import os from "node:os";
import type { HostMonitorSettings } from "../../shared/host-monitor-settings";
import type { DiskIoSample, HostMonitorStats, HostMonitorVolume } from "../../shared/host-monitor";
import {
  computeCpuSample,
  DISK_INTERVAL_MS,
  HISTORY_LENGTH,
  readCpuTimes,
  readMacMemory,
  readMemory,
  readMountCapacity,
  SAMPLE_INTERVAL_MS,
  type MemoryPressure,
  type MemoryUsage,
} from "./stats-core";
import { ByteCounterRate } from "./rates";
import {
  findVolumeByUuid,
  parseDiskutilExternalList,
  parseDiskutilInfo,
  validateExternalMountInfo,
} from "./mac-volumes";
import { bsdNameForPhysicalStore, parseIoregBlockStatistics } from "./mac-ioreg";
import {
  plistCommand,
  readIoregBlockStats,
  readMacPressure,
  readVmStat,
  type PlistValue,
} from "./mac-exec";

export interface HostMonitorSamplerCommands {
  plistCommand(args: string[]): Promise<PlistValue | null>;
  readIoregBlockStats(): Promise<PlistValue | null>;
  readVmStat(): Promise<string | null>;
  readMacPressure(): Promise<MemoryPressure | null>;
  readMountCapacity(mount: string, label: string, apfsContainer: boolean): Promise<HostMonitorStats["systemDisk"] | null>;
}

export interface HostMonitorSamplerDeps {
  readSettings(): Promise<HostMonitorSettings | null>;
  /** Test seams; production uses the local macOS tools. */
  isMac?: boolean;
  now?: () => number;
  readMemory?: () => MemoryUsage;
  commands?: Partial<HostMonitorSamplerCommands>;
}

export interface HostMonitorSampler {
  read(): Promise<HostMonitorStats>;
  /** Re-reads settings after an external settings change. */
  refresh(): Promise<void>;
  stop(): void;
}

type InventoryState = "unknown" | "ok" | "failed";
type DiskRefreshOutcome = "done" | "retry";

const DISK_RETRY_DELAY_MS = 1000;
const MAX_DISK_RETRY_ATTEMPTS = 1;

function trimHistory<T>(history: T[]): void {
  if (history.length > HISTORY_LENGTH) history.shift();
}

function emptyDiskIoSample(at: number): DiskIoSample {
  return {
    at,
    systemReadMibPerSec: null,
    systemWriteMibPerSec: null,
    externalReadMibPerSec: null,
    externalWriteMibPerSec: null,
  };
}

function safeReadMemory(read: () => MemoryUsage): MemoryUsage {
  try {
    return read();
  } catch {
    return { totalBytes: 0, usedBytes: 0, cachedBytes: null, pressure: null };
  }
}

export function startHostMonitorSampler(deps: HostMonitorSamplerDeps): HostMonitorSampler {
  const isMac = deps.isMac ?? (process.platform === "darwin");
  const now = deps.now ?? Date.now;
  const commands: HostMonitorSamplerCommands = {
    plistCommand,
    readIoregBlockStats,
    readVmStat,
    readMacPressure,
    readMountCapacity,
    ...deps.commands,
  };
  const readMemoryNow = () => safeReadMemory(deps.readMemory ?? readMemory);

  const cpuHistory: HostMonitorStats["cpuHistory"] = [];
  const diskIoHistory: DiskIoSample[] = [];
  let previousCpu = readCpuTimes();
  let previousAt = now();
  let memory = readMemoryNow();
  let macMemory: MemoryUsage | null = isMac ? null : memory;
  let macMemoryRead: Promise<void> | null = null;

  let disposed = false;
  let enabled = false;
  let externalUuid: string | null = null;
  let externalLabel: string | null = null;
  let volumeInventory: HostMonitorVolume[] = [];
  let inventoryState: InventoryState = "unknown";
  let systemPhysicalStore: string | null = null;
  const systemMount = "/";
  const systemLabel = isMac ? "Internal SSD" : "Internal disk";
  let systemDisk = emptySystemDisk(systemLabel, isMac);
  let externalDisk = emptyExternal("unselected");

  const systemReadRate = new ByteCounterRate();
  const systemWriteRate = new ByteCounterRate();
  const externalReadRate = new ByteCounterRate();
  const externalWriteRate = new ByteCounterRate();

  let timer: ReturnType<typeof setInterval> | null = null;
  let diskTimer: ReturnType<typeof setInterval> | null = null;
  let diskRetryTimer: ReturnType<typeof setTimeout> | null = null;
  let settingsRefresh: Promise<void> | null = null;
  let settingsRefreshPending = false;
  let samplePromise: Promise<void> | null = null;
  let diskPromise: Promise<void> | null = null;
  let diskRefreshPending = false;
  let selectionGeneration = 0;

  function clearDiskRetryTimer(): void {
    if (diskRetryTimer) clearTimeout(diskRetryTimer);
    diskRetryTimer = null;
  }

  function stopTimers(): void {
    if (timer) clearInterval(timer);
    if (diskTimer) clearInterval(diskTimer);
    clearDiskRetryTimer();
    timer = null;
    diskTimer = null;
  }

  function clearRuntimeHistory(): void {
    selectionGeneration += 1;
    cpuHistory.length = 0;
    diskIoHistory.length = 0;
    systemReadRate.reset();
    systemWriteRate.reset();
    externalReadRate.reset();
    externalWriteRate.reset();
  }

  function labelFor(uuid: string | null, labelOverride: string | null, fallback: string): string {
    if (labelOverride) return labelOverride;
    if (!uuid) return "External";
    const volume = findVolumeByUuid(volumeInventory, uuid);
    return volume?.volumeName ?? fallback;
  }

  function resetExternalDiskForSelection(): void {
    if (!externalUuid) {
      externalDisk = emptyExternal("unselected");
      return;
    }
    const label = labelFor(externalUuid, externalLabel, "External");
    if (inventoryState === "ok") {
      const volume = findVolumeByUuid(volumeInventory, externalUuid);
      if (!volume || !volume.mountPoint) {
        externalDisk = emptyExternal("offline", label);
        return;
      }
    }
    // Selected and possibly mounted, but not measured/validated yet: never claim online with zero bytes.
    externalDisk = emptyExternal("unavailable", label);
  }

  function applySettings(settings: HostMonitorSettings | null): void {
    if (disposed) return;
    const nextEnabled = settings?.enabled === true;
    const nextUuid = settings?.externalVolumeUuid?.trim().toUpperCase() || null;
    const nextLabel = settings?.externalLabel?.trim() || null;
    const wasEnabled = enabled;
    const uuidChanged = nextUuid !== externalUuid;
    const labelChanged = nextLabel !== externalLabel;

    if (!nextEnabled) {
      if (wasEnabled || timer !== null || diskTimer !== null) {
        clearRuntimeHistory();
        stopTimers();
      }
      enabled = false;
      externalLabel = nextLabel;
      if (uuidChanged) {
        externalUuid = nextUuid;
        resetExternalDiskForSelection();
      } else {
        externalUuid = nextUuid;
      }
      return;
    }

    if (!wasEnabled) {
      clearRuntimeHistory();
      previousCpu = readCpuTimes();
      previousAt = now();
    }
    enabled = true;
    externalLabel = nextLabel;

    if (uuidChanged) {
      clearDiskRetryTimer();
      selectionGeneration += 1;
      externalUuid = nextUuid;
      externalReadRate.reset();
      externalWriteRate.reset();
      // A different drive must not inherit the previous drive's throughput history.
      diskIoHistory.length = 0;
      resetExternalDiskForSelection();
    } else if (labelChanged) {
      externalDisk = { ...externalDisk, label: labelFor(externalUuid, nextLabel, externalDisk.label) };
    }

    if (!wasEnabled) resetExternalDiskForSelection();

    if (!timer) startTimers();
    if (uuidChanged && wasEnabled) void runDiskRefresh();
  }

  function refreshSettings(): Promise<void> {
    if (settingsRefresh) {
      // A settings change arriving during an in-flight read must not be swallowed.
      settingsRefreshPending = true;
      return settingsRefresh;
    }
    settingsRefresh = (async () => {
      do {
        settingsRefreshPending = false;
        let settings: HostMonitorSettings | null = null;
        try {
          settings = await deps.readSettings();
        } catch {
          settings = null;
        }
        if (disposed) return;
        // An unavailable settings read keeps the last applied state and measurements.
        if (settings !== null) applySettings(settings);
      } while (settingsRefreshPending && !disposed);
    })().finally(() => {
      settingsRefresh = null;
    });
    return settingsRefresh;
  }

  async function refreshMacMemory(): Promise<void> {
    if (macMemoryRead) return macMemoryRead;
    macMemoryRead = Promise.all([commands.readVmStat(), commands.readMacPressure()])
      .then(async ([vmStat, pressure]) => {
        if (disposed) return;
        const next = await readMacMemory(vmStat, pressure);
        if (next && !disposed) {
          macMemory = next;
          memory = next;
        }
      })
      .catch(() => {})
      .finally(() => {
        macMemoryRead = null;
      });
    return macMemoryRead;
  }

  async function loadExternalInventory(): Promise<
    { ok: true; volumes: HostMonitorVolume[] } | { ok: false }
  > {
    if (!isMac) return { ok: true, volumes: [] };
    const json = await commands.plistCommand(["list", "-plist", "external"]);
    if (json === null) return { ok: false };
    return { ok: true, volumes: parseDiskutilExternalList(json) };
  }

  async function refreshSystemDisk(generation: number): Promise<DiskRefreshOutcome> {
    const stillCurrent = () => !disposed && enabled && generation === selectionGeneration;
    const systemInfo = await commands.plistCommand(["info", "-plist", systemMount]);
    if (!stillCurrent()) return "done";
    let outcome: DiskRefreshOutcome = "done";
    let systemApfs = true;
    if (systemInfo === null) {
      outcome = "retry";
    } else {
      const parsed = parseDiskutilInfo(systemInfo);
      systemPhysicalStore = parsed.physicalStore;
      if (parsed.volumeUuid !== null) systemApfs = parsed.apfs;
    }
    const systemCapacity = await commands.readMountCapacity(systemMount, systemLabel, systemApfs);
    if (!stillCurrent()) return "done";
    if (systemCapacity) systemDisk = systemCapacity;
    else outcome = "retry";
    return outcome;
  }

  async function refreshExternalDisk(inventoryOk: boolean, generation: number): Promise<DiskRefreshOutcome> {
    if (!externalUuid) {
      externalDisk = emptyExternal("unselected");
      return "done";
    }
    const selectedUuid = externalUuid;
    const label = labelFor(selectedUuid, externalLabel, externalDisk.label);
    const stillCurrent = () => !disposed && enabled && generation === selectionGeneration && externalUuid === selectedUuid;
    if (!inventoryOk) {
      // Discovery failed; keep the last measurement but never present it as current and online.
      if (stillCurrent()) externalDisk = { ...externalDisk, label, state: "unavailable" };
      return "retry";
    }
    const volume = findVolumeByUuid(volumeInventory, selectedUuid);
    if (!volume || !volume.mountPoint) {
      if (stillCurrent()) externalDisk = { ...externalDisk, label, state: "offline" };
      return "done";
    }
    const info = await commands.plistCommand(["info", "-plist", volume.mountPoint]);
    if (!stillCurrent()) return "done";
    const validation = validateExternalMountInfo(info, selectedUuid, volume.mountPoint);
    if (!validation.ok) {
      if (stillCurrent()) externalDisk = { ...externalDisk, label, state: "unavailable" };
      // A timeout/unreadable response is transient; a mismatched identity is not.
      return validation.reason === "unavailable" ? "retry" : "done";
    }
    const capacity = await commands.readMountCapacity(volume.mountPoint, label, validation.info.apfs);
    if (!stillCurrent()) return "done";
    if (!capacity) {
      if (stillCurrent()) externalDisk = { ...externalDisk, label, state: "unavailable" };
      return "retry";
    }
    externalDisk = { ...capacity, label, state: "online" };
    return "done";
  }

  async function refreshDisks(generation: number): Promise<DiskRefreshOutcome> {
    if (disposed || !enabled) return "done";
    const stillCurrent = () => !disposed && enabled && generation === selectionGeneration;
    if (!isMac) {
      const capacity = await commands.readMountCapacity("/", systemLabel, false);
      if (stillCurrent() && capacity) systemDisk = capacity;
      return "done";
    }
    const inventory = await loadExternalInventory();
    if (!stillCurrent()) return "done";
    if (inventory.ok) {
      volumeInventory = inventory.volumes;
      inventoryState = "ok";
    } else {
      inventoryState = "failed";
    }

    // Run the system and external reads together so a slow system command never delays
    // publishing the selected external drive's state.
    const systemRefresh = refreshSystemDisk(generation).catch((): DiskRefreshOutcome => "retry");
    const [externalOutcome, systemOutcome] = await Promise.all([
      refreshExternalDisk(inventory.ok, generation),
      systemRefresh,
    ]);
    return externalOutcome === "retry" || systemOutcome === "retry" ? "retry" : "done";
  }

  function scheduleDiskRetry(generation: number, attempt: number): void {
    if (attempt >= MAX_DISK_RETRY_ATTEMPTS) return;
    if (disposed || !enabled || generation !== selectionGeneration) return;
    clearDiskRetryTimer();
    diskRetryTimer = setTimeout(() => {
      diskRetryTimer = null;
      if (disposed || !enabled || generation !== selectionGeneration) return;
      void runDiskRefresh(attempt + 1);
    }, DISK_RETRY_DELAY_MS);
  }

  function runDiskRefresh(retryAttempt = 0): Promise<void> {
    if (disposed || !enabled) return Promise.resolve();
    if (diskPromise) {
      // A selection change during an in-flight refresh must run again for the new drive.
      diskRefreshPending = true;
      return diskPromise;
    }
    if (retryAttempt === 0) clearDiskRetryTimer();
    const generation = selectionGeneration;
    diskRefreshPending = false;
    let outcome: DiskRefreshOutcome = "done";
    diskPromise = refreshDisks(generation)
      .then((result) => {
        outcome = result;
      })
      .catch(() => {
        outcome = "retry";
        if (!disposed && enabled && externalUuid && generation === selectionGeneration) {
          externalDisk = {
            ...externalDisk,
            label: labelFor(externalUuid, externalLabel, externalDisk.label),
            state: "unavailable",
          };
        }
      })
      .finally(() => {
        diskPromise = null;
        if (!disposed && enabled) {
          if (outcome === "retry") scheduleDiskRetry(generation, retryAttempt);
          if (diskRefreshPending) {
            diskRefreshPending = false;
            void runDiskRefresh();
          }
        }
      });
    return diskPromise;
  }

  async function diskIoSample(generation: number): Promise<DiskIoSample> {
    if (!isMac) return emptyDiskIoSample(now());
    const root = await commands.readIoregBlockStats();
    // Rates divide the counter delta by the interval between ioreg reads, not the tick start.
    const at = now();
    if (disposed || !enabled || generation !== selectionGeneration) return emptyDiskIoSample(at);
    const stats = parseIoregBlockStatistics(root);
    const systemBsd = systemPhysicalStore
      ? bsdNameForPhysicalStore(stats, systemPhysicalStore)
      : null;
    const systemStats = systemBsd ? stats.get(systemBsd) : undefined;

    let externalBsd: string | null = null;
    let externalStats: { read: number; write: number } | undefined;
    if (externalUuid) {
      const volume = findVolumeByUuid(volumeInventory, externalUuid);
      const mount = volume?.mountPoint;
      if (mount) {
        // Validate the mount freshly before attributing its counters: a reused mount path must not
        // hand another volume's I/O (or an internal disk's) to the selected external drive.
        const info = await commands.plistCommand(["info", "-plist", mount]);
        if (disposed || !enabled || generation !== selectionGeneration) return emptyDiskIoSample(at);
        const validation = validateExternalMountInfo(info, externalUuid, mount);
        if (validation.ok && validation.info.physicalStore) {
          const bsd = bsdNameForPhysicalStore(stats, validation.info.physicalStore);
          // Shared or ambiguous physical stores are not attributed to the external drive.
          if (bsd && (!systemBsd || bsd !== systemBsd)) {
            externalBsd = bsd;
            externalStats = stats.get(bsd);
          }
        }
      }
    }

    return {
      at,
      systemReadMibPerSec: systemReadRate.sample(systemBsd ?? "system:unavailable", systemStats?.read, at),
      systemWriteMibPerSec: systemWriteRate.sample(systemBsd ?? "system:unavailable", systemStats?.write, at),
      externalReadMibPerSec: externalReadRate.sample(
        externalBsd ?? `external:${externalUuid ?? "none"}:unavailable`,
        externalStats?.read,
        at,
      ),
      externalWriteMibPerSec: externalWriteRate.sample(
        externalBsd ?? `external:${externalUuid ?? "none"}:unavailable`,
        externalStats?.write,
        at,
      ),
    };
  }

  async function sampleOnce(): Promise<void> {
    await refreshSettings();
    if (disposed || !enabled) return;
    const generation = selectionGeneration;
    const at = now();
    if (isMac) await refreshMacMemory();
    if (disposed || !enabled || generation !== selectionGeneration) return;
    memory = macMemory ?? readMemoryNow();
    const { sample, nextCpu } = computeCpuSample(previousCpu, previousAt, at, memory);
    previousCpu = nextCpu;
    previousAt = at;
    cpuHistory.push(sample);
    trimHistory(cpuHistory);
    const diskSample = await diskIoSample(generation);
    if (disposed || !enabled || generation !== selectionGeneration) return;
    diskIoHistory.push(diskSample);
    trimHistory(diskIoHistory);
  }

  function runSample(): Promise<void> {
    if (disposed || !enabled) return Promise.resolve();
    if (samplePromise) return samplePromise;
    samplePromise = sampleOnce()
      .catch(() => {})
      .finally(() => {
        samplePromise = null;
      });
    return samplePromise;
  }

  function startTimers(): void {
    if (disposed || !enabled || timer) return;
    timer = setInterval(() => {
      void runSample();
    }, SAMPLE_INTERVAL_MS);
    diskTimer = setInterval(() => {
      void runDiskRefresh();
    }, DISK_INTERVAL_MS);
    void runSample();
    void runDiskRefresh();
  }

  return {
    async read(): Promise<HostMonitorStats> {
      if (!disposed) await refreshSettings();
      const cpus = os.cpus();
      const [one = 0, five = 0, fifteen = 0] = os.loadavg();
      const current = cpuHistory[cpuHistory.length - 1] ?? null;
      return {
        enabled,
        platformSupported: isMac,
        hostname: os.hostname(),
        uptimeSeconds: os.uptime(),
        cpuCount: cpus.length,
        loadAverage: [one, five, fifteen],
        memory,
        systemDisk: enabled ? systemDisk : emptySystemDisk(systemLabel, isMac),
        externalDisk: enabled ? externalDisk : emptyExternal("unselected"),
        current,
        cpuHistory: enabled ? [...cpuHistory] : [],
        diskIoHistory: enabled ? [...diskIoHistory] : [],
      };
    },
    refresh(): Promise<void> {
      if (disposed) return Promise.resolve();
      return refreshSettings();
    },
    stop(): void {
      disposed = true;
      stopTimers();
    },
  };
}

function emptyExternal(state: HostMonitorStats["externalDisk"]["state"], label = "External"): HostMonitorStats["externalDisk"] {
  return {
    label,
    state,
    totalBytes: 0,
    usedBytes: 0,
    availableBytes: 0,
    percent: 0,
    apfsContainer: false,
  };
}

function emptySystemDisk(label: string, apfsContainer: boolean): HostMonitorStats["systemDisk"] {
  return {
    label,
    totalBytes: 0,
    usedBytes: 0,
    availableBytes: 0,
    percent: 0,
    apfsContainer,
  };
}

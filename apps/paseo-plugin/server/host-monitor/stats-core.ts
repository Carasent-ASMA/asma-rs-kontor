// Portions adapted from the Apache-2.0 host-monitor plugin by paseo-kit (Copyright (c) 2026-present banbxio); see THIRD_PARTY_NOTICES.md.
import { readFileSync } from "node:fs";
import { statfs } from "node:fs/promises";
import os from "node:os";

export const SAMPLE_INTERVAL_MS = 2000;
export const DISK_INTERVAL_MS = 30_000;
export const HISTORY_LENGTH = 90;

export type MemoryPressure = "normal" | "warning" | "critical";

export interface MemoryUsage {
  totalBytes: number;
  usedBytes: number;
  cachedBytes: number | null;
  pressure: MemoryPressure | null;
}

export interface CpuSample {
  at: number;
  cpuPercent: number;
  memoryPercent: number;
}

interface CpuTimes {
  idle: number;
  total: number;
}

function readProcCpuTimes(): CpuTimes | null {
  try {
    const line = readFileSync("/proc/stat", "utf8").split("\n", 1)[0] ?? "";
    if (!line.startsWith("cpu ")) return null;
    const [user = 0, nice = 0, system = 0, idle = 0, iowait = 0, irq = 0, softirq = 0, steal = 0] = line
      .trim()
      .split(/\s+/)
      .slice(1)
      .map(Number);
    return { idle: idle + iowait, total: user + nice + system + idle + iowait + irq + softirq + steal };
  } catch {
    return null;
  }
}

export function readCpuTimes(): CpuTimes {
  const proc = readProcCpuTimes();
  if (proc) return proc;
  let idle = 0;
  let total = 0;
  for (const cpu of os.cpus()) {
    const { user, nice, sys, idle: cpuIdle, irq } = cpu.times;
    idle += cpuIdle;
    total += user + nice + sys + cpuIdle + irq;
  }
  return { idle, total };
}

export function readMemory(): MemoryUsage {
  const totalBytes = os.totalmem();
  const usage = (usedBytes: number): MemoryUsage => ({
    totalBytes,
    usedBytes,
    cachedBytes: null,
    pressure: null,
  });
  try {
    const match = /^MemAvailable:\s+(\d+) kB/m.exec(readFileSync("/proc/meminfo", "utf8"));
    if (match) return usage(totalBytes - Number(match[1]) * 1024);
  } catch {
    // Not Linux.
  }
  return usage(totalBytes - os.freemem());
}

export function parseVmStat(output: string): { pageSize: number; pages: Map<string, number> } | null {
  const pageSize = /page size of (\d+) bytes/.exec(output);
  if (!pageSize) return null;
  const pages = new Map<string, number>();
  for (const line of output.split("\n")) {
    const match = /^"?([^":]+)"?:\s+(\d+)\.?$/.exec(line.trim());
    if (match) pages.set(match[1]!, Number(match[2]));
  }
  return { pageSize: Number(pageSize[1]), pages };
}

export function macMemoryFromVmStat(output: string, totalBytes: number): Omit<MemoryUsage, "pressure"> | null {
  const parsed = parseVmStat(output);
  if (!parsed) return null;
  const { pageSize, pages } = parsed;
  const anonymous = pages.get("Anonymous pages");
  const fileBacked = pages.get("File-backed pages");
  const wired = pages.get("Pages wired down");
  const compressor = pages.get("Pages occupied by compressor");
  if (anonymous === undefined || fileBacked === undefined || wired === undefined || compressor === undefined) {
    return null;
  }
  const purgeable = pages.get("Pages purgeable") ?? 0;
  const clamp = (bytes: number) => Math.min(Math.max(bytes, 0), totalBytes);
  return {
    totalBytes,
    usedBytes: clamp((Math.max(anonymous - purgeable, 0) + wired + compressor) * pageSize),
    cachedBytes: clamp((fileBacked + purgeable) * pageSize),
  };
}

export async function readMacMemory(
  vmStatStdout: string | null,
  pressure: MemoryPressure | null,
): Promise<MemoryUsage | null> {
  const totalBytes = os.totalmem();
  const memory = vmStatStdout === null ? null : macMemoryFromVmStat(vmStatStdout, totalBytes);
  return memory ? { ...memory, pressure } : null;
}

export function diskPercent(usedBytes: number, availableBytes: number): number {
  const usable = usedBytes + availableBytes;
  return usable > 0 ? (usedBytes / usable) * 100 : 0;
}

export async function readMountCapacity(mount: string, label: string, apfsContainer: boolean): Promise<{
  label: string;
  totalBytes: number;
  usedBytes: number;
  availableBytes: number;
  percent: number;
  apfsContainer: boolean;
} | null> {
  try {
    const fs = await statfs(mount);
    if (fs.blocks === 0) return null;
    const totalBytes = fs.blocks * fs.bsize;
    const usedBytes = totalBytes - fs.bfree * fs.bsize;
    const availableBytes = fs.bavail * fs.bsize;
    return {
      label,
      totalBytes,
      usedBytes,
      availableBytes,
      percent: diskPercent(usedBytes, availableBytes),
      apfsContainer,
    };
  } catch {
    return null;
  }
}

export function computeCpuSample(
  previousCpu: CpuTimes,
  previousAt: number,
  now: number,
  memory: MemoryUsage,
): { sample: CpuSample; nextCpu: CpuTimes } {
  const cpu = readCpuTimes();
  const seconds = Math.max((now - previousAt) / 1000, 0.001);
  const totalDelta = cpu.total - previousCpu.total;
  const idleDelta = cpu.idle - previousCpu.idle;
  return {
    nextCpu: cpu,
    sample: {
      at: now,
      cpuPercent: totalDelta > 0 ? (1 - idleDelta / totalDelta) * 100 : 0,
      memoryPercent: memory.totalBytes > 0 ? (memory.usedBytes / memory.totalBytes) * 100 : 0,
    },
  };
}
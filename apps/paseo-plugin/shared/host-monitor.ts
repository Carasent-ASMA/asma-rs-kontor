import { defineRpc } from "@getpaseo/plugin";
import { z } from "zod";

const memorySchema = z.object({
  totalBytes: z.number(),
  usedBytes: z.number(),
  cachedBytes: z.number().nullable(),
  pressure: z.enum(["normal", "warning", "critical"]).nullable(),
});

const cpuSampleSchema = z.object({
  at: z.number(),
  cpuPercent: z.number(),
  memoryPercent: z.number(),
});

const diskIoSampleSchema = z.object({
  at: z.number(),
  /** MiB/s; null on the first sample after enable, device change, counter reset, or sleep gap. */
  systemReadMibPerSec: z.number().nullable(),
  systemWriteMibPerSec: z.number().nullable(),
  externalReadMibPerSec: z.number().nullable(),
  externalWriteMibPerSec: z.number().nullable(),
});

const diskCapacitySchema = z.object({
  label: z.string(),
  totalBytes: z.number(),
  usedBytes: z.number(),
  availableBytes: z.number(),
  percent: z.number(),
  /** APFS container capacity, not a single volume slice. */
  apfsContainer: z.boolean(),
});

const externalDiskSchema = diskCapacitySchema.extend({
  state: z.enum(["online", "offline", "unavailable", "unselected"]),
});

export const hostMonitorVolumeSchema = z.object({
  volumeUuid: z.string(),
  volumeName: z.string(),
  mountPoint: z.string().nullable(),
});

export type HostMonitorVolume = z.infer<typeof hostMonitorVolumeSchema>;

const hostMonitorStatsOutput = z.object({
  enabled: z.boolean(),
  platformSupported: z.boolean(),
  hostname: z.string(),
  platform: z.string(),
  uptimeSeconds: z.number(),
  cpuCount: z.number(),
  cpuModel: z.string(),
  loadAverage: z.tuple([z.number(), z.number(), z.number()]),
  memory: memorySchema,
  systemDisk: diskCapacitySchema,
  externalDisk: externalDiskSchema,
  sampleIntervalMs: z.number(),
  current: cpuSampleSchema,
  cpuHistory: z.array(cpuSampleSchema),
  diskIoHistory: z.array(diskIoSampleSchema),
});

export const hostMonitorStatsRpc = defineRpc({
  name: "host-monitor.stats",
  input: z.object({}),
  output: hostMonitorStatsOutput,
});

export const hostMonitorListVolumesRpc = defineRpc({
  name: "host-monitor.external-volumes",
  input: z.object({}),
  output: z.object({
    platformSupported: z.boolean(),
    /** False when macOS discovery itself failed, as distinct from a successful empty list. */
    ok: z.boolean(),
    volumes: z.array(hostMonitorVolumeSchema),
  }),
});

export const hostMonitorValidateMountRpc = defineRpc({
  name: "host-monitor.validate-external-mount",
  input: z.object({ mountPath: z.string().min(1).max(512) }),
  output: z.object({
    ok: z.boolean(),
    volume: hostMonitorVolumeSchema.nullable(),
    message: z.string(),
  }),
});

export type DiskIoSample = z.infer<typeof diskIoSampleSchema>;
export type HostMonitorStats = z.infer<typeof hostMonitorStatsOutput>;
export type ExternalDiskState = z.infer<typeof externalDiskSchema.shape.state>;
import { defineSettings } from "@getpaseo/plugin";
import { z } from "zod";

export const HOST_MONITOR_SETTINGS_ID = "host-monitor";
export const HOST_MONITOR_SETTINGS_VERSION = 1;

const volumeUuid = z.string().regex(/^[0-9A-F]{8}-[0-9A-F]{4}-[0-9A-F]{4}-[0-9A-F]{4}-[0-9A-F]{12}$/i);

export const hostMonitorSettingsSchema = z.object({
  /** Footer and sampling stay off until enabled; discovery alone does not turn this on. */
  enabled: z.boolean().default(false),
  /** Stable APFS volume UUID for the chosen external disk on this host. */
  externalVolumeUuid: volumeUuid.nullable().default(null),
  /** Optional short label; defaults from volume name when unset. */
  externalLabel: z.string().trim().min(1).max(32).nullable().default(null),
}).strict();

export type HostMonitorSettings = z.infer<typeof hostMonitorSettingsSchema>;

export const DEFAULT_HOST_MONITOR_SETTINGS: HostMonitorSettings = hostMonitorSettingsSchema.parse({});

export const hostMonitorSettings = defineSettings({
  id: HOST_MONITOR_SETTINGS_ID,
  scope: "host",
  version: HOST_MONITOR_SETTINGS_VERSION,
  schema: hostMonitorSettingsSchema,
});
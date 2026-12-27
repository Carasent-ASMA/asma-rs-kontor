import type { HostMonitorVolume } from "../../shared/host-monitor";
import type { PlistValue } from "./mac-exec";

type Json = PlistValue;

// Non-volume partitions can still carry a VolumeUUID; they are not selectable external volumes.
const NON_VOLUME_PARTITION_CONTENT = new Set([
  "EFI",
  "Apple_APFS",
  "Apple_Boot",
  "Apple_CoreStorage",
  "Apple_KernelCoreDump",
  "Apple_Recovery",
  "Apple_Synthetic",
]);

function asRecord(value: Json | undefined): Record<string, Json> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value) ? value as Record<string, Json> : null;
}

function asString(value: Json | undefined): string | null {
  return typeof value === "string" && value.length > 0 ? value : null;
}

function volumeFromEntry(entry: Record<string, Json>): HostMonitorVolume | null {
  const volumeUuid = asString(entry.VolumeUUID) ?? asString(entry.APFSVolumeUUID);
  if (!volumeUuid) return null;
  return {
    volumeUuid: volumeUuid.toUpperCase(),
    volumeName: asString(entry.VolumeName) ?? "External volume",
    mountPoint: asString(entry.MountPoint),
  };
}

/**
 * Parses `diskutil list -plist external` JSON (after plutil conversion).
 * APFS containers carry their volumes under APFSVolumes; non-APFS drives carry
 * their formatted partitions under Partitions. Both shapes can appear together.
 */
export function parseDiskutilExternalList(root: Json | null | undefined): HostMonitorVolume[] {
  const doc = asRecord(root ?? null);
  if (!doc) return [];
  const disks = doc.AllDisksAndPartitions;
  if (!Array.isArray(disks)) return [];
  const volumes: HostMonitorVolume[] = [];
  for (const disk of disks) {
    const record = asRecord(disk);
    if (!record) continue;
    const apfsVolumes = record.APFSVolumes;
    if (Array.isArray(apfsVolumes)) {
      for (const volume of apfsVolumes) {
        const parsed = volumeFromEntry(asRecord(volume) ?? {});
        if (parsed) volumes.push(parsed);
      }
    }
    const partitions = record.Partitions;
    if (Array.isArray(partitions)) {
      for (const partition of partitions) {
        const part = asRecord(partition);
        if (!part) continue;
        const nested = part.APFSVolumes;
        if (Array.isArray(nested)) {
          for (const volume of nested) {
            const parsed = volumeFromEntry(asRecord(volume) ?? {});
            if (parsed) volumes.push(parsed);
          }
        }
        const content = asString(part.Content);
        if (content && NON_VOLUME_PARTITION_CONTENT.has(content)) continue;
        const parsed = volumeFromEntry(part);
        if (parsed) volumes.push(parsed);
      }
    }
  }
  return dedupeVolumes(volumes);
}

export interface ExternalVolumeInfo {
  volumeUuid: string | null;
  volumeName: string | null;
  mountPoint: string | null;
  physicalStore: string | null;
  internal: boolean | null;
  apfs: boolean;
}

/** Parses `diskutil info -plist` JSON for mount validation and physical-store lookup. */
export function parseDiskutilInfo(root: Json | null | undefined): ExternalVolumeInfo {
  const doc = asRecord(root ?? null);
  if (!doc) {
    return { volumeUuid: null, volumeName: null, mountPoint: null, physicalStore: null, internal: null, apfs: false };
  }
  const volumeUuid = asString(doc.VolumeUUID) ?? asString(doc.APFSVolumeUUID);
  const stores = doc.APFSPhysicalStores;
  const apfs = Array.isArray(stores)
    || asString(doc.APFSContainerReference) !== null
    || asString(doc.FilesystemType)?.toLowerCase() === "apfs"
    || asString(doc.Content) === "Apple_APFS";
  let physicalStore: string | null = null;
  if (apfs) {
    // Multiple physical stores (for example a Fusion drive) cannot be attributed
    // to one driver counter; keep the physical store unknown instead of guessing.
    if (Array.isArray(stores) && stores.length === 1) {
      const first = asRecord(stores[0]);
      physicalStore = asString(first?.APFSPhysicalStore);
    }
  } else {
    // Non-APFS partitions expose their own device identifier or parent whole disk.
    physicalStore = asString(doc.DeviceIdentifier) ?? asString(doc.ParentWholeDisk);
  }
  return {
    volumeUuid: volumeUuid ? volumeUuid.toUpperCase() : null,
    volumeName: asString(doc.VolumeName),
    mountPoint: asString(doc.MountPoint),
    physicalStore,
    internal: typeof doc.Internal === "boolean" ? doc.Internal : null,
    apfs,
  };
}

export function dedupeVolumes(volumes: readonly HostMonitorVolume[]): HostMonitorVolume[] {
  const seen = new Map<string, HostMonitorVolume>();
  for (const volume of volumes) {
    const existing = seen.get(volume.volumeUuid);
    if (!existing || (!existing.mountPoint && volume.mountPoint)) seen.set(volume.volumeUuid, volume);
  }
  return [...seen.values()];
}

export function normalizeMountPath(mountPath: string): string {
  const trimmed = mountPath.trim();
  if (!trimmed.startsWith("/")) return trimmed;
  return trimmed.replace(/\/+$/, "") || "/";
}

/** Validates a mount path only against the supplied external volume inventory; never probes arbitrary paths. */
export function validateMountAgainstInventory(
  mountPath: string,
  inventory: readonly HostMonitorVolume[],
): { ok: true; volume: HostMonitorVolume } | { ok: false; message: string } {
  const normalized = normalizeMountPath(mountPath);
  if (!normalized.startsWith("/")) {
    return { ok: false, message: "Enter an absolute mount path, for example /Volumes/Example." };
  }
  const match = inventory.find((volume) => volume.mountPoint && normalizeMountPath(volume.mountPoint) === normalized);
  if (!match) {
    return { ok: false, message: "That path is not a mounted external volume on this host." };
  }
  return { ok: true, volume: match };
}

export function findVolumeByUuid(inventory: readonly HostMonitorVolume[], uuid: string | null | undefined): HostMonitorVolume | null {
  if (!uuid) return null;
  const target = uuid.toUpperCase();
  return inventory.find((volume) => volume.volumeUuid === target) ?? null;
}

export type ExternalMountValidation =
  | { ok: true; info: ExternalVolumeInfo }
  | { ok: false; reason: "unavailable" | "uuid" | "internal" | "mount" };

/**
 * Validates a fresh `diskutil info -plist <mount>` payload against the stored volume UUID and
 * external status, so a reused mount path can never be attributed to the selected drive.
 */
export function validateExternalMountInfo(
  root: Json | null | undefined,
  expectedUuid: string,
  expectedMountPath: string,
): ExternalMountValidation {
  if (root === null || root === undefined || asRecord(root) === null) {
    return { ok: false, reason: "unavailable" };
  }
  const info = parseDiskutilInfo(root);
  if (!info.volumeUuid || !expectedUuid || info.volumeUuid !== expectedUuid.trim().toUpperCase()) {
    return { ok: false, reason: "uuid" };
  }
  if (info.internal !== false) {
    return { ok: false, reason: "internal" };
  }
  if (!info.mountPoint || !expectedMountPath || normalizeMountPath(info.mountPoint) !== normalizeMountPath(expectedMountPath)) {
    return { ok: false, reason: "mount" };
  }
  return { ok: true, info };
}

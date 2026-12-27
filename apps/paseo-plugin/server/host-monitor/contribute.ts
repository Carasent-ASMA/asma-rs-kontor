import type { PluginServerContext } from "@getpaseo/plugin/server";
import {
  hostMonitorListVolumesRpc,
  hostMonitorStatsRpc,
  hostMonitorValidateMountRpc,
} from "../../shared/host-monitor";
import {
  hostMonitorSettings,
  type HostMonitorSettings,
} from "../../shared/host-monitor-settings";
import {
  parseDiskutilExternalList,
  validateExternalMountInfo,
  validateMountAgainstInventory,
} from "./mac-volumes";
import { plistCommand } from "./mac-exec";
import { startHostMonitorSampler } from "./sampler";

export function contributeHostMonitor(server: PluginServerContext): () => void {
  const settings = server.registerSettings(hostMonitorSettings);
  const readSettings = async (): Promise<HostMonitorSettings | null> => {
    try {
      const state = await settings.read();
      return state.status === "ready" ? state.values : null;
    } catch {
      return null;
    }
  };
  const sampler = startHostMonitorSampler({ readSettings });
  const unsubscribeSettings = settings.subscribe(() => {
    void sampler.refresh().catch(() => {});
  });

  server.handle(hostMonitorStatsRpc, () => sampler.read());
  server.handle(hostMonitorListVolumesRpc, async () => {
    if (process.platform !== "darwin") return { platformSupported: false, ok: false, volumes: [] };
    const json = await plistCommand(["list", "-plist", "external"]);
    if (json === null) return { platformSupported: true, ok: false, volumes: [] };
    return { platformSupported: true, ok: true, volumes: parseDiskutilExternalList(json) };
  });
  server.handle(hostMonitorValidateMountRpc, async (input) => {
    if (process.platform !== "darwin") {
      return { ok: false, volume: null, message: "External volume discovery is only available on macOS." };
    }
    const json = await plistCommand(["list", "-plist", "external"]);
    if (json === null) {
      return { ok: false, volume: null, message: "External volume discovery failed on this host. Try again." };
    }
    const inventory = parseDiskutilExternalList(json);
    const result = validateMountAgainstInventory(input.mountPath, inventory);
    if (!result.ok) return { ok: false, volume: null, message: result.message };
    const mount = result.volume.mountPoint ?? input.mountPath;
    const info = await plistCommand(["info", "-plist", mount]);
    const validation = validateExternalMountInfo(info, result.volume.volumeUuid, mount);
    if (!validation.ok) {
      const message = validation.reason === "unavailable"
        ? "External volume details could not be read on this host. Try again."
        : "That path is not a mounted external volume on this host.";
      return { ok: false, volume: null, message };
    }
    return { ok: true, volume: result.volume, message: "Mounted external volume recognized." };
  });

  return () => {
    unsubscribeSettings();
    sampler.stop();
  };
}

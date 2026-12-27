import { useCallback } from "react";
import type { SettingsState } from "@getpaseo/plugin/client";
import { useSettings } from "@getpaseo/plugin/client";
import {
  hostMonitorSettings,
  hostMonitorSettingsSchema,
  type HostMonitorSettings,
} from "../shared/host-monitor-settings";

export type HostMonitorSettingsState = SettingsState<typeof hostMonitorSettingsSchema>;

export async function saveHostMonitorPatch(
  state: HostMonitorSettingsState,
  patch: Partial<HostMonitorSettings>,
): Promise<boolean> {
  if (state.status !== "ready") return false;
  return state.save({ ...state.values, ...patch }, state.revision);
}

export function useHostMonitorSettings(): {
  readonly state: HostMonitorSettingsState;
  save(patch: Partial<HostMonitorSettings>): Promise<boolean>;
} {
  const state = useSettings(hostMonitorSettings);
  const save = useCallback(
    (patch: Partial<HostMonitorSettings>) => saveHostMonitorPatch(state, patch),
    [state],
  );
  return { state, save };
}
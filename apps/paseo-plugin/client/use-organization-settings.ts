import { useCallback } from "react";
import { z } from "zod";
import type { SettingsState } from "@getpaseo/plugin/client";
import { useSettings } from "@getpaseo/plugin/client";
import {
  organizationDocumentSchema,
  organizationFoldersSchema,
  organizationFoldersSettings,
  organizationSettings,
  organizationSettingsSchema,
  type OrganizationDocumentSettings,
  type OrganizationSettings,
} from "../shared/organization";

export type OrganizationSettingsState = SettingsState<
  typeof organizationSettingsSchema
>;

export async function saveOrganizationPatch(
  state: OrganizationSettingsState,
  patch: Partial<OrganizationSettings>,
): Promise<boolean> {
  if (state.status !== "ready") {
    return false;
  }
  return state.save({ ...state.values, ...patch }, state.revision);
}

type OrganizationFoldersState = SettingsState<typeof organizationFoldersSchema>;
type OrganizationBaseState = SettingsState<typeof organizationDocumentSchema>;

/**
 * Combine the v1 organization document with the separate folder-view document.
 * The v1 document never receives grouping "folders", so a v1 plugin can still read
 * it after rollback; saving a folder choice writes only the extra document, while
 * any other preference continues to write the v1 document.
 */
export function combinedOrganizationState(base: OrganizationBaseState, folders: OrganizationFoldersState): OrganizationSettingsState {
  // A test host may return one shared state for every definition; keep it as the single document.
  if ((base as unknown) === (folders as unknown)) return base as unknown as OrganizationSettingsState;
  const idle = { save: async () => false, reset: async () => false, reload: async () => undefined };
  const shared = {
    saving: base.saving === true || folders.saving === true,
    saveError: base.saveError ?? folders.saveError ?? null,
  };
  if (base.status === "loading" || folders.status === "loading") {
    return { status: "loading", ...shared, ...idle };
  }
  if (base.status === "error") {
    return { status: "error", error: base.error, ...shared, ...idle };
  }
  if (base.status === "invalid") {
    const revision = `${base.revision}|${folders.status === "invalid" ? folders.revision : "missing"}`;
    return { status: "invalid", error: base.error, revision, ...shared, ...idle };
  }
  // The folder view is an optional second document. If it is corrupt or unavailable, degrade to
  // the default view while the primary v1 preferences stay readable and writable; never make
  // the whole settings surface unusable because of the optional folder document.
  const foldersReady = folders.status === "ready";
  const foldersRevision = folders.status === "ready" || folders.status === "invalid" ? folders.revision : "unavailable";
  // The stored v1 document never has "folders"; tolerate a shared mock that does.
  const storedGrouping = base.values.grouping as OrganizationSettings["grouping"];
  const baseGrouping = storedGrouping === "folders" ? "hierarchy" : storedGrouping;
  const folderMode = (foldersReady && folders.values.folders === true) || storedGrouping === "folders";
  const values: OrganizationSettings = { ...base.values, grouping: folderMode ? "folders" : baseGrouping };
  const baseRevision = base.revision;
  const revision = `${baseRevision}|${foldersRevision}`;
  return {
    status: "ready", values, revision,
    saving: shared.saving,
    saveError: base.saveError ?? (foldersReady ? folders.saveError : null) ?? null,
    async save(next, expected) {
      if (expected !== revision) return false;
      const nextFolderMode = next.grouping === "folders";
      let baseValues: OrganizationDocumentSettings;
      let folderValues: z.infer<typeof organizationFoldersSchema>;
      try {
        const nextGrouping = nextFolderMode ? baseGrouping : next.grouping;
        baseValues = organizationDocumentSchema.parse({ ...next, grouping: nextGrouping });
        folderValues = organizationFoldersSchema.parse({ folders: nextFolderMode });
      } catch {
        return false;
      }
      const storedFolderMode = foldersReady && folders.values.folders === true;
      const folderChanged = storedFolderMode !== nextFolderMode;
      // A requested folder-mode change needs its document; refuse before touching the base
      // document so a corrupt folder preference cannot cause a partial write.
      if (folderChanged && !foldersReady) return false;
      const baseChanged = JSON.stringify(baseValues) !== JSON.stringify(base.values);
      if (baseChanged && !(await base.save(baseValues, baseRevision))) return false;
      if (folderChanged && foldersReady && !(await folders.save(folderValues, foldersRevision))) return false;
      return true;
    },
    async reset() {
      const results = await Promise.allSettled([base.reset(), folders.reset()]);
      return results.every((result) => result.status === "fulfilled" && result.value === true);
    },
    async reload() { await Promise.allSettled([base.reload(), folders.reload()]); },
  };
}

export function useOrganizationSettings(): {
  readonly state: OrganizationSettingsState;
  save(patch: Partial<OrganizationSettings>): Promise<boolean>;
} {
  const base = useSettings(organizationSettings);
  const folders = useSettings(organizationFoldersSettings);
  const state = combinedOrganizationState(base, folders);
  const save = useCallback(
    (patch: Partial<OrganizationSettings>) => saveOrganizationPatch(state, patch),
    [state],
  );
  return { state, save };
}

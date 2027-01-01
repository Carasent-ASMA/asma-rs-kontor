import { describe, expect, it, vi } from "vitest";
import {
  DEFAULT_ORGANIZATION_SETTINGS,
  ORGANIZATION_FOLDERS_SETTINGS_ID,
  ORGANIZATION_FOLDERS_SETTINGS_VERSION,
  ORGANIZATION_SETTINGS_ID,
  ORGANIZATION_SETTINGS_VERSION,
  organizationDocumentSchema,
  organizationFoldersSettings,
  organizationSettings,
  organizationSettingsSchema,
  organizationPresentation,
} from "../shared/organization";
import { combinedOrganizationState, saveOrganizationPatch, type OrganizationSettingsState } from "../client/use-organization-settings";

describe("organization settings contract", () => {
  it("registers one host-scoped versioned document with complete defaults", () => {
    expect(organizationSettings.id).toBe(ORGANIZATION_SETTINGS_ID);
    expect(organizationSettings.scope).toBe("host");
    expect(organizationSettings.version).toBe(ORGANIZATION_SETTINGS_VERSION);
    expect(ORGANIZATION_SETTINGS_VERSION).toBe(1);
    expect(organizationSettingsSchema.parse({})).toEqual(
      DEFAULT_ORGANIZATION_SETTINGS,
    );
    expect(DEFAULT_ORGANIZATION_SETTINGS).toEqual({
      grouping: "hierarchy",
      appearance: "system",
      favorites: [],
      expandedGroups: {},
      siblingOrder: {},
      displayMappings: {},
      planAssociations: {},
    });
  });

  it.each([
    ["hierarchy", "flat", "hierarchy"],
    ["role", "flat", "role"],
    ["flat", "flat", "hierarchy"],
  ] as const)("shows a plain list for %s until a layout is saved, without adding one", (grouping, layout, remembered) => {
    const parsed = organizationSettingsSchema.parse({ grouping });
    expect(parsed).not.toHaveProperty("layout");
    expect(organizationPresentation(parsed)).toEqual({ layout, grouping: remembered });
    expect(organizationSettingsSchema.parse(JSON.parse(JSON.stringify(parsed)))).toEqual(parsed);
    expect(parsed).toEqual({ ...DEFAULT_ORGANIZATION_SETTINGS, grouping });
  });

  it.each(["grouped", "flat"] as const)("keeps explicit %s separate from the remembered grouping", (layout) => {
    const parsed = organizationSettingsSchema.parse({ grouping: "role", layout });
    expect(organizationPresentation(parsed)).toEqual({ layout, grouping: "role" });
    expect(organizationSettingsSchema.parse(JSON.parse(JSON.stringify(parsed)))).toEqual(parsed);
    expect(organizationPresentation({ grouping: "flat", layout })).toEqual({ layout, grouping: "hierarchy" });
  });

  it("rejects invalid layouts and unknown settings fields instead of falling back", () => {
    for (const layout of ["role", "", null, true]) {
      expect(organizationSettingsSchema.safeParse({ layout }).success).toBe(false);
    }
    expect(organizationSettingsSchema.safeParse({ layout: "flat", extra: true }).success).toBe(false);
    expect(organizationSettingsSchema.safeParse({ grouping: "placement" }).success).toBe(false);
  });

  it("accepts only explicit session/workspace display mappings", () => {
    const parsed = organizationSettingsSchema.parse({
      displayMappings: {
        "session:agent-1": { workstream: "Adam", epic: "ASMA-1" },
        "workspace:wks_1": { workstream: "QA" },
      },
    });
    expect(parsed.displayMappings["session:agent-1"]).toEqual({
      workstream: "Adam",
      epic: "ASMA-1",
    });
    expect(() =>
      organizationSettingsSchema.parse({
        displayMappings: { "/tmp/arbitrary": { workstream: "QA" } },
      }),
    ).toThrow();
    expect(() =>
      organizationSettingsSchema.parse({
        displayMappings: { "session:agent-1": { workstream: "QA", extra: true } },
      }),
    ).toThrow();
  });

  it("keeps persisted order, expansion, favorites and appearance typed", () => {
    const parsed = organizationSettingsSchema.parse({
      grouping: "role",
      appearance: "dark",
      favorites: ["agent-1"],
      expandedGroups: { "workstream:pr%20review": false },
      siblingOrder: { "workspace:wks_1": ["session:agent-1"] },
    });
    expect(parsed.grouping).toBe("role");
    expect(parsed.appearance).toBe("dark");
    expect(parsed.favorites).toEqual(["agent-1"]);
    expect(parsed.expandedGroups["workstream:pr%20review"]).toBe(false);
    expect(parsed.siblingOrder["workspace:wks_1"]).toEqual(["session:agent-1"]);
  });

  it("passes the current revision and preserves the local patch on conflict", async () => {
    const save = vi.fn(async () => false);
    const result = await saveOrganizationPatch(
      {
        status: "ready",
        values: { ...DEFAULT_ORGANIZATION_SETTINGS, grouping: "role", favorites: ["agent-1"] },
        revision: "rev-7",
        saving: false,
        saveError: null,
        save,
        reset: async () => false,
        reload: async () => undefined,
      },
      { appearance: "dark", layout: "flat" },
    );
    expect(result).toBe(false);
    expect(save).toHaveBeenCalledWith(
      {
        ...DEFAULT_ORGANIZATION_SETTINGS,
        grouping: "role",
        favorites: ["agent-1"],
        appearance: "dark",
        layout: "flat",
      },
      "rev-7",
    );
  });

  it("refuses to save while loading, invalid or errored", async () => {
    const save = vi.fn(async () => true);
    for (const state of [
      { status: "loading" as const },
      { status: "invalid" as const, error: "bad", revision: "rev-1" },
      { status: "error" as const, error: "offline" },
    ]) {
      const result = await saveOrganizationPatch(
        {
          ...state,
          saving: false,
          saveError: null,
          save,
          reset: async () => false,
          reload: async () => undefined,
        },
        { appearance: "light" },
      );
      expect(result).toBe(false);
    }
    expect(save).not.toHaveBeenCalled();
  });
  it("keeps the v1 host document free of folders so a v1 plugin still reads it after rollback", async () => {
    type BaseState = Parameters<typeof combinedOrganizationState>[0];
    type FoldersState = Parameters<typeof combinedOrganizationState>[1];
    const baseValues = organizationDocumentSchema.parse({ grouping: "role", appearance: "system" });
    const saveBase = vi.fn(async (_values: unknown, _revision: string) => true);
    const saveFolders = vi.fn(async (_values: unknown, _revision: string) => true);
    const base: BaseState = {
      status: "ready", values: baseValues, revision: "base-1", saving: false, saveError: null,
      save: saveBase, reset: async () => true, reload: async () => undefined,
    };
    const folders: FoldersState = {
      status: "ready", values: { folders: false }, revision: "folders-1", saving: false, saveError: null,
      save: saveFolders, reset: async () => true, reload: async () => undefined,
    };
    // A v1 strict document rejects "folders"; the separate document carries that view choice.
    expect(organizationDocumentSchema.safeParse({ ...baseValues, grouping: "folders" }).success).toBe(false);
    expect(organizationSettingsSchema.safeParse({ ...baseValues, grouping: "folders" }).success).toBe(true);
    expect(organizationFoldersSettings.id).toBe(ORGANIZATION_FOLDERS_SETTINGS_ID);
    expect(organizationFoldersSettings.version).toBe(ORGANIZATION_FOLDERS_SETTINGS_VERSION);

    const state = combinedOrganizationState(base, folders) as Extract<OrganizationSettingsState, { status: "ready" }>;
    expect(state.values.grouping).toBe("role");
    expect(await state.save({ ...state.values, grouping: "folders" }, state.revision)).toBe(true);
    expect(saveBase).not.toHaveBeenCalled();
    expect(saveFolders).toHaveBeenCalledWith({ folders: true }, "folders-1");

    saveBase.mockClear(); saveFolders.mockClear();
    const nextRevision = `${state.revision}`;
    expect(await state.save({ ...state.values, grouping: "folders", appearance: "dark" }, nextRevision)).toBe(true);
    // Base stays a valid v1 document (grouping role, never folders) and still receives other prefs.
    expect(saveBase).toHaveBeenCalledWith({ ...baseValues, appearance: "dark" }, "base-1");
    expect(organizationDocumentSchema.parse(saveBase.mock.calls[0]![0] as unknown)).toEqual({ ...baseValues, appearance: "dark" });
    expect(JSON.stringify(saveBase.mock.calls[0]![0])).not.toContain("folders");

    saveBase.mockClear(); saveFolders.mockClear();
    const folderState = combinedOrganizationState(base, { ...folders, values: { folders: true } }) as Extract<OrganizationSettingsState, { status: "ready" }>;
    expect(folderState.values.grouping).toBe("folders");
    expect(await folderState.save({ ...folderState.values, grouping: "hierarchy" }, folderState.revision)).toBe(true);
    expect(saveFolders).toHaveBeenCalledWith({ folders: false }, "folders-1");
    expect(saveBase).toHaveBeenCalledWith({ ...baseValues, grouping: "hierarchy" }, "base-1");
    // The combined state still refuses to save while unready, with the full SettingsState shape.
    const loading = combinedOrganizationState({ status: "loading", saving: false, saveError: null, save: saveBase, reset: async () => false, reload: async () => undefined }, { status: "loading", saving: false, saveError: null, save: saveFolders, reset: async () => false, reload: async () => undefined });
    expect(loading.status).toBe("loading");
    expect(await saveOrganizationPatch(loading, { appearance: "light" })).toBe(false);
  });

  it("degrades a corrupt folder document safely and reports partial two-document saves without corrupting the v1 document", async () => {
    type BaseState = Parameters<typeof combinedOrganizationState>[0];
    type FoldersState = Parameters<typeof combinedOrganizationState>[1];
    const baseValues = organizationDocumentSchema.parse({ grouping: "role", appearance: "system" });
    const saveBase = vi.fn(async (_values: unknown, _revision: string) => true);
    const resetBase = vi.fn(async () => true);
    const base: BaseState = {
      status: "ready", values: baseValues, revision: "base-1", saving: false, saveError: null,
      save: saveBase, reset: resetBase, reload: async () => undefined,
    };
    const resetFolders = vi.fn(async () => true);
    const invalidFolders = {
      status: "invalid", error: "corrupt folders document", revision: "folders-bad", saving: false, saveError: null,
      reset: resetFolders, reload: async () => undefined,
    } as unknown as FoldersState;
    // A corrupt folder document never invalidates or blocks the primary v1 preferences.
    const degraded = combinedOrganizationState(base, invalidFolders);
    expect(degraded.status).toBe("ready");
    if (degraded.status !== "ready") throw new Error("expected degraded ready state");
    expect(degraded.values.grouping).toBe("role");
    expect(await degraded.save({ ...degraded.values, appearance: "dark" }, degraded.revision)).toBe(true);
    expect(saveBase).toHaveBeenCalledWith({ ...baseValues, appearance: "dark" }, "base-1");
    expect(await degraded.reset()).toBe(true);
    expect(resetBase).toHaveBeenCalledOnce();
    expect(resetFolders).toHaveBeenCalledOnce();
    // Enabling folder view is refused before any base write while its document is corrupt.
    saveBase.mockClear();
    expect(await degraded.save({ ...degraded.values, appearance: "dark", grouping: "folders" }, degraded.revision)).toBe(false);
    expect(saveBase).not.toHaveBeenCalled();
    // An unavailable folder document degrades the same way.
    const errored = combinedOrganizationState(base, {
      status: "error", error: "offline", revision: "folders-offline", saving: false, saveError: null,
      reset: async () => false, reload: async () => undefined,
    } as unknown as FoldersState);
    expect(errored.status).toBe("ready");
    if (errored.status !== "ready") throw new Error("expected degraded ready state");
    expect(errored.values.grouping).toBe("role");

    // A two-document save that fails on the second write reports failure and never writes folder mode into v1.
    const saveFolders = vi.fn(async (_values: unknown, _revision: string) => false);
    const folders: FoldersState = {
      status: "ready", values: { folders: false }, revision: "folders-1", saving: false, saveError: null,
      save: saveFolders, reset: async () => true, reload: async () => undefined,
    };
    saveBase.mockClear();
    const both = combinedOrganizationState(base, folders);
    if (both.status !== "ready") throw new Error("expected ready state");
    expect(await both.save({ ...both.values, grouping: "folders", appearance: "dark" }, both.revision)).toBe(false);
    expect(saveBase).toHaveBeenCalledOnce();
    expect(saveFolders).toHaveBeenCalledWith({ folders: true }, "folders-1");
    expect(JSON.stringify(saveBase.mock.calls[0]![0])).not.toContain("folders");
    expect(organizationDocumentSchema.parse(saveBase.mock.calls[0]![0])).toEqual({ ...baseValues, appearance: "dark" });
    // A failed base write stops before the folder document is touched.
    saveBase.mockResolvedValueOnce(false);
    saveFolders.mockClear();
    expect(await both.save({ ...both.values, grouping: "folders", appearance: "light" }, both.revision)).toBe(false);
    expect(saveFolders).not.toHaveBeenCalled();
  });
});
;

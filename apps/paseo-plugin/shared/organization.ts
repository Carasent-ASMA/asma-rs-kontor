import { projectLibrarySchema } from "./project-folders";
import { defineSettings } from "@getpaseo/plugin";
import { z } from "zod";
import { featureValuesSchema } from "./session-create";

export const ORGANIZATION_SETTINGS_ID = "organization";
export const ORGANIZATION_SETTINGS_VERSION = 1;
/**
 * The new folder grouping lives in its own host document so the v1 organization
 * document keeps only values the v1 schema accepts. Rolling back to a v1 plugin
 * therefore still reads the saved v1 document; the extra document is ignored
 * and left untouched instead of making the preferences invalid.
 */
export const ORGANIZATION_FOLDERS_SETTINGS_ID = "organization-folders";
export const ORGANIZATION_FOLDERS_SETTINGS_VERSION = 1;

export type OrganizationGrouping = "hierarchy" | "folders" | "role" | "flat";
export type OrganizationAppearance = "system" | "light" | "dark";

export type OrganizationDisplayMapping = {
  readonly workstream?: string;
  readonly epic?: string;
};

const displayMappingSchema = z
  .object({
    workstream: z.string().trim().min(1).optional(),
    epic: z.string().trim().min(1).optional(),
  })
  .strict();

const mappingKeySchema = z
  .string()
  .trim()
  .regex(/^(session|workspace):.+$/);

const organizationSettingsFields = {
  projectLibrary: projectLibrarySchema.optional(),
  layout: z.enum(["grouped", "flat"]).optional(),
  appearance: z.enum(["system", "light", "dark"]).default("system"),
  favorites: z.array(z.string().trim().min(1)).default([]),
  expandedGroups: z.record(z.string(), z.boolean()).default({}),
  siblingOrder: z.record(z.string(), z.array(z.string().trim().min(1))).default({}),
  displayMappings: z.record(mappingKeySchema, displayMappingSchema).default({}),
  // Host-local native conversation -> configured source IDs. No filesystem paths.
  planAssociations: z.record(z.string().min(1), z.array(z.string().regex(/^[a-zA-Z0-9_-]{1,128}$/))).default({}),
  // The model New lead starts with on this host; absent or null follows Codex's own catalog default.
  newLeadDefault: z.object({
    provider: z.string().min(1).max(200), model: z.string().min(1).max(200), effort: z.string().min(1).max(200).nullable(),
    featureValues: featureValuesSchema.optional(),
  }).strict().nullable().optional(),
};

/** Combined UI/tree settings: "folders" is a view choice the host document never stores. */
export const organizationSettingsSchema = z.object({
  ...organizationSettingsFields,
  grouping: z.enum(["hierarchy", "folders", "role", "flat"]).default("hierarchy"),
}).strict();

/** The v1 host document schema: strict, and deliberately still without "folders" so a v1 plugin can read it after rollback. */
export const organizationDocumentSchema = z.object({
  ...organizationSettingsFields,
  grouping: z.enum(["hierarchy", "role", "flat"]).default("hierarchy"),
}).strict();

export type OrganizationSettings = z.infer<typeof organizationSettingsSchema>;
export type OrganizationDocumentSettings = z.infer<typeof organizationDocumentSchema>;
export type NewLeadDefault = NonNullable<OrganizationSettings["newLeadDefault"]>;

/** A plain list until a layout is saved. Legacy Flat resolves without rewriting the saved document or losing the grouping. */
export function organizationPresentation(settings: Pick<OrganizationSettings, "grouping" | "layout">): {
  readonly layout: NonNullable<OrganizationSettings["layout"]>;
  readonly grouping: Exclude<OrganizationGrouping, "flat">;
} {
  return {
    layout: settings.layout ?? "flat",
    grouping: settings.grouping === "flat" ? "hierarchy" : settings.grouping,
  };
}

export const organizationFoldersSchema = z.object({
  folders: z.boolean().default(false),
}).strict();

export const DEFAULT_ORGANIZATION_FOLDERS_SETTINGS: z.infer<typeof organizationFoldersSchema> = organizationFoldersSchema.parse({});

export const DEFAULT_ORGANIZATION_SETTINGS: OrganizationSettings =
  organizationSettingsSchema.parse({});

export const DEFAULT_ORGANIZATION_DOCUMENT_SETTINGS: OrganizationDocumentSettings =
  organizationDocumentSchema.parse({});

export const organizationSettings = defineSettings({
  id: ORGANIZATION_SETTINGS_ID,
  scope: "host",
  version: ORGANIZATION_SETTINGS_VERSION,
  schema: organizationDocumentSchema,
});

export const organizationFoldersSettings = defineSettings({
  id: ORGANIZATION_FOLDERS_SETTINGS_ID,
  scope: "host",
  version: ORGANIZATION_FOLDERS_SETTINGS_VERSION,
  schema: organizationFoldersSchema,
});

// The one session-prompt resolver and its activation store.
//
// Self-contained on purpose: it imports only node: modules and `yaml`, so the operator command
// (scripts/session-prompts.mjs) loads this exact file with Node's type stripping and cannot drift from the plugin.
import { execFile } from "node:child_process";
import { createHash } from "node:crypto";
import { constants, type BigIntStats } from "node:fs";
import { lstat, mkdir, open, readdir, realpath, rename, rm, stat } from "node:fs/promises";
import { isAbsolute, join, relative, resolve, sep } from "node:path";
import { isDeepStrictEqual } from "node:util";
import { parseDocument } from "yaml";

/** The selected-folder-relative source. The folder itself is selected explicitly, never guessed. */
export const SESSION_PROMPTS_SOURCE = "packs/session-prompts.yml";
export const SESSION_PROMPTS_SCHEMA = 1;
/** The plugin-state directory under the Paseo home; this command is its only writer. */
export const SESSION_PROMPTS_STATE = join("plugin-state", "kontor", "session-prompts-v1");
const MAX_SOURCE_BYTES = 256 * 1024;
const MAX_TEMPLATE_CHARS = 32 * 1024;
const MAX_DOMAIN_BYTES = 1024 * 1024;
const MAX_RECORD_BYTES = 4 * 1024;
const REVISION = /^[0-9a-f]{64}$/;
const ROLE = /^[A-Z][A-Z0-9]{0,15}$/;
const SECTION = /^[a-z][a-z0-9_]{0,63}$/;
const SLOT = /^[a-z][a-z0-9_-]{0,63}$/;
const ROUTE_ID = /^[A-Za-z0-9][A-Za-z0-9._:/@+-]{0,127}$/;
/** A project key names a state directory, so it is a plain tracker-style key. */
const PROJECT_KEY = /^[A-Z][A-Z0-9_]{0,31}$/;
// Control characters other than newline, and invisible or bidirectional format characters, are refused outright.
const HIDDEN = /[\u0000-\u0009\u000B-\u001F\u007F-\u009F​-‏‪-‮⁠-⁤⁦-⁩﻿]/u;

export const PROMPT_CONTEXTS = ["project-chat", "desk-chat", "ad-hoc", "ticket", "epic"] as const;
export type PromptContext = (typeof PROMPT_CONTEXTS)[number];

/**
 * Code-owned launches. Which role and context a persona kind is, and the label it has always carried, is identity:
 * configuration supplies only the text, whether the launch is offered, and an eligible fleet seat. A missing or
 * extra variant refuses instead of falling back.
 */
export const PERSONA_KINDS = {
  "lsa-project": { role: "LSA", context: "project-chat", label: "kontor-lsa-project" },
  "lsa-chat": { role: "LSA", context: "desk-chat", label: "kontor-lsa-chat" },
  "lsa-ad-hoc": { role: "LSA", context: "ad-hoc", label: "kontor-lsa-adhoc" },
  "lsa-ticket": { role: "LSA", context: "ticket", label: "kontor-lsa-ticket" },
  "lsa-bound": { role: "LSA", context: "epic", label: "kontor-lsa-bound" },
  "tpm-ticket": { role: "TPM", context: "ticket", label: "kontor-tpm-ticket" },
  "tpm-bound": { role: "TPM", context: "epic", label: "kontor-tpm-bound" },
} as const;
export type PersonaKind = keyof typeof PERSONA_KINDS;
export const KINDS = Object.keys(PERSONA_KINDS) as PersonaKind[];
const LAUNCH_VALUES = ["desk", "workspace", "workspaceId", "topic", "title", "key"] as const;
/** Only the desk chat resolves a route from the operator fleet; no other launch reads a fleet seat. */
const FLEET_CONTEXTS: readonly PromptContext[] = ["desk-chat"];

export type GovernedPrompt = { role_code: string; prompt: string };
export type ResolvedPrompts = {
  /** SHA-256 of the exact source bytes. */
  revision: string;
  /** Null: this revision switches the launch off. */
  templates: Record<PersonaKind, string | null>;
  /** The core-team seat whose fleet binding a launch's route uses; absent keeps the code's own seat selection. */
  fleetSlots: Partial<Record<PersonaKind, string>>;
  messages: { handoffIntro: string; bootstrapNotice: string };
  /** The model a new lead starts with when the operator saved none; null inherits the shipped prompt pack. */
  leadDefault: { provider: string; model: string | null } | null;
  /** Sorted by role code, as projected into the operational domain's role_prompts. */
  governed: GovernedPrompt[];
};
/** One seat of the selected core team, as the fleet-slot check reads it. */
export type Seat = { slot: string; role: string; adHoc: boolean };

export class SessionPromptsError extends Error {}
const refuse = (where: string, problem: string): never => { throw new SessionPromptsError(`${where}: ${problem}`); };
const message = (error: unknown) => error instanceof Error ? error.message : String(error);

export const sha256 = (text: string | Buffer) => createHash("sha256").update(text).digest("hex");
/** The persona label one exact template is issued under. */
export function templateVersion(kind: PersonaKind, template: string, supported: boolean): string {
  return `${PERSONA_KINDS[kind].label}${supported ? "" : "+bootstrap"}@${sha256(template).slice(0, 12)}`;
}

function record(value: unknown, where: string, keys: readonly string[], optional: readonly string[] = []): Record<string, unknown> {
  if (!value || typeof value !== "object" || Array.isArray(value)) return refuse(where, "must be a mapping");
  const extra = Object.keys(value).filter((key) => !keys.includes(key) && !optional.includes(key));
  if (extra.length) refuse(where, `has unknown key ${extra.sort()[0]}`);
  for (const key of keys) if (!(key in value)) refuse(where, `is missing ${key}`);
  return value as Record<string, unknown>;
}
function text(value: unknown, where: string): string {
  if (typeof value !== "string" || !value.trim()) return refuse(where, "must be non-empty text");
  if (value.length > MAX_TEMPLATE_CHARS) refuse(where, "exceeds 32 KiB");
  // An escaped control character is still a control character once read.
  if (HIDDEN.test(value)) refuse(where, "contains a control or invisible formatting character");
  return value;
}
function list(value: unknown, where: string): unknown[] {
  if (!Array.isArray(value) || !value.length) return refuse(where, "must be a non-empty list");
  return value;
}

/**
 * Parse and validate one session-prompts document and compose every template. Deterministic: the same bytes
 * always give the same templates. `roles` (the selected role catalog's current codes) and `seats` (the selected
 * core team) are checked when the caller knows them.
 */
export function resolveSessionPrompts(source: string, selected: { roles?: ReadonlySet<string>; seats?: readonly Seat[] } = {}): ResolvedPrompts {
  const file = SESSION_PROMPTS_SOURCE;
  if (Buffer.byteLength(source) > MAX_SOURCE_BYTES) refuse(file, "exceeds 256 KiB");
  if (source.includes("\r")) refuse(file, "must use LF line endings");
  if (HIDDEN.test(source)) refuse(file, "contains a control or invisible formatting character");
  const document = parseDocument(source, { uniqueKeys: true, prettyErrors: false });
  if (document.errors.length) refuse(file, "is not valid YAML (or repeats a key)");
  let value: unknown;
  try { value = document.toJS({ maxAliasCount: 0 }); } catch { return refuse(file, "uses YAML aliases, which are not supported"); }
  const top = record(value, file, ["schema_version", "sections", "variants", "messages", "governed"], ["lead_default"]);
  if (top.schema_version !== SESSION_PROMPTS_SCHEMA) refuse("schema_version", `must be ${SESSION_PROMPTS_SCHEMA}`);
  const sections = new Map<string, string>();
  if (!top.sections || typeof top.sections !== "object" || Array.isArray(top.sections)) refuse("sections", "must be a mapping");
  for (const [key, body] of Object.entries(top.sections as Record<string, unknown>)) {
    if (!SECTION.test(key)) refuse(`sections.${key}`, "is not a lower_snake_case name");
    sections.set(key, text(body, `sections.${key}`));
  }
  const checkRole = (role: unknown, where: string): string => {
    if (typeof role !== "string" || !ROLE.test(role)) return refuse(where, "must be a catalog role code");
    if (selected.roles && !selected.roles.has(role)) refuse(where, `names ${role}, which is not a current role in the selected role catalog`);
    return role;
  };
  const compose = (parts: unknown, where: string): string => list(parts, where).map((part, index) => {
    const at = `${where}[${index}]`;
    const entry = record(part, at, [], ["section", "text"]);
    if (("section" in entry) === ("text" in entry)) refuse(at, "names exactly one of section and text");
    if ("text" in entry) return text(entry.text, `${at}.text`);
    const name = entry.section;
    if (typeof name !== "string" || !sections.has(name)) return refuse(`${at}.section`, "names no declared section");
    return sections.get(name)!;
  }).join("\n");

  const templates: Partial<Record<PersonaKind, string | null>> = {};
  const fleetSlots: Partial<Record<PersonaKind, string>> = {};
  list(top.variants, "variants").forEach((variant, index) => {
    const at = `variants[${index}]`;
    const entry = record(variant, at, ["role", "context"], ["enabled", "parts", "fleet_slot"]);
    const role = checkRole(entry.role, `${at}.role`);
    const kind = KINDS.find((candidate) => PERSONA_KINDS[candidate].role === role && PERSONA_KINDS[candidate].context === entry.context);
    if (!kind) return refuse(at, `${role} has no supported ${String(entry.context)} launch`);
    if (kind in templates) refuse(at, `repeats ${role} ${PERSONA_KINDS[kind].context}`);
    const enabled = entry.enabled ?? true;
    if (typeof enabled !== "boolean") refuse(`${at}.enabled`, "must be true or false");
    if (enabled && !("parts" in entry)) refuse(at, "is missing parts");
    const template = "parts" in entry ? compose(entry.parts, `${at}.parts`) : null;
    if (template !== null && template.length > MAX_TEMPLATE_CHARS) refuse(at, "composes to more than 32 KiB");
    const context = PERSONA_KINDS[kind].context, scoped = context === "ticket" || context === "epic";
    for (const [, name] of (template ?? "").matchAll(/\{([^{}\s]*)\}/g)) {
      // A project chat carries no launch value: folder names and free-form titles stay out of it.
      if (context === "project-chat" || !(LAUNCH_VALUES as readonly string[]).includes(name!) || (name === "key" && !scoped))
        refuse(at, `uses {${name}}, which this launch does not fill`);
    }
    if (entry.fleet_slot !== undefined) {
      const slot = entry.fleet_slot;
      if (!FLEET_CONTEXTS.includes(PERSONA_KINDS[kind].context)) refuse(`${at}.fleet_slot`, "is read only by the desk-chat launch");
      if (typeof slot !== "string" || !SLOT.test(slot)) return refuse(`${at}.fleet_slot`, "must be a core-team role_slot_id");
      if (selected.seats) {
        const seat = selected.seats.find((candidate) => candidate.slot === slot);
        if (!seat) refuse(`${at}.fleet_slot`, `names ${slot}, which is not a seat in the selected core team`);
        if (seat!.role !== role) refuse(`${at}.fleet_slot`, `names a ${seat!.role} seat, not ${role}`);
        if (!seat!.adHoc) refuse(`${at}.fleet_slot`, `names ${slot}, which the selected core team does not allow ad hoc`);
      }
      fleetSlots[kind] = slot;
    }
    templates[kind] = enabled ? template : null;
  });
  const missing = KINDS.filter((kind) => !(kind in templates));
  if (missing.length) refuse("variants", `has no ${PERSONA_KINDS[missing[0]!].role} ${PERSONA_KINDS[missing[0]!].context} variant`);

  const messages = record(top.messages, "messages", ["handoff_intro", "bootstrap_notice"]);
  const governed: GovernedPrompt[] = [];
  const governedList = top.governed;
  if (!Array.isArray(governedList)) refuse("governed", "must be a list (it may be empty)");
  (governedList as unknown[]).forEach((entry, index) => {
    const at = `governed[${index}]`;
    const item = record(entry, at, ["role", "parts"]);
    const role = checkRole(item.role, `${at}.role`);
    if (governed.some((prompt) => prompt.role_code === role)) refuse(at, `repeats ${role}`);
    // Governed text is delivered as written: braces are literal there, never launch values.
    governed.push({ role_code: role, prompt: compose(item.parts, `${at}.parts`) });
  });
  governed.sort((a, b) => a.role_code < b.role_code ? -1 : a.role_code > b.role_code ? 1 : 0);
  let leadDefault: ResolvedPrompts["leadDefault"] = null;
  if (top.lead_default !== undefined) {
    const entry = record(top.lead_default, "lead_default", ["provider"], ["model"]);
    const id = (value: unknown, where: string) => typeof value === "string" && ROUTE_ID.test(value) ? value : refuse(where, "must be a provider or model id");
    leadDefault = { provider: id(entry.provider, "lead_default.provider"), model: entry.model === undefined ? null : id(entry.model, "lead_default.model") };
  }
  return {
    revision: sha256(source),
    templates: templates as Record<PersonaKind, string | null>,
    fleetSlots,
    leadDefault,
    messages: { handoffIntro: text(messages.handoff_intro, "messages.handoff_intro"), bootstrapNotice: text(messages.bootstrap_notice, "messages.bootstrap_notice") },
    governed,
  };
}

/** What one revision offers, for readback: the label each launch is issued under, or `off`. */
export function launchSummary(resolved: ResolvedPrompts) {
  return {
    launches: Object.fromEntries(KINDS.map((kind) => [kind, resolved.templates[kind] === null ? "off" : templateVersion(kind, resolved.templates[kind]!, true)])),
    fleet_slots: resolved.fleetSlots,
    lead_default: resolved.leadDefault,
  };
}

// ---------------------------------------------------------------------------------------------------------------
// The selected folder: project identity, references and the governed projection
// ---------------------------------------------------------------------------------------------------------------

/**
 * Whether a path lstat and the opened handle describe the same file. Windows path stat can report
 * dev 0 while the handle reports the volume serial; there the exact inode, size and modification time
 * must still agree, and any other device mismatch refuses on every platform.
 */
function sameEntry(pathInfo: BigIntStats, opened: BigIntStats): boolean {
  if (pathInfo.ino !== opened.ino) return false;
  if (pathInfo.dev === opened.dev) return true;
  return process.platform === "win32" && pathInfo.dev === 0n && opened.ino !== 0n
    && pathInfo.size === opened.size && pathInfo.mtimeNs === opened.mtimeNs;
}
/**
 * One bounded regular file, refusing symlinks and a swap between check and read. O_NOFOLLOW is
 * undefined on Windows; there the pre-open regular-file lstat, handle identity check and a
 * post-open path lstat stand in.
 */
async function readBounded(path: string, limit: number, what: string): Promise<Buffer> {
  const info = await lstat(path, { bigint: true }).catch((error: NodeJS.ErrnoException) => {
    if (error.code === "ENOENT") refuse(what, "does not exist");
    return refuse(what, "cannot be read");
  });
  if (!info.isFile()) refuse(what, "must be a regular file, not a symlink");
  if (info.size > BigInt(limit)) refuse(what, `exceeds ${Math.round(limit / 1024)} KiB`);
  const noFollow = typeof constants.O_NOFOLLOW === "number" ? constants.O_NOFOLLOW : 0;
  const handle = await open(path, constants.O_RDONLY | noFollow).catch(() => refuse(what, "cannot be read"));
  try {
    const opened = await handle.stat({ bigint: true });
    if (!opened.isFile() || !sameEntry(info, opened)) refuse(what, "changed while it was being read");
    if (!noFollow) {
      const current = await lstat(path, { bigint: true }).catch(() => refuse(what, "changed while it was being read"));
      if (!current.isFile() || !sameEntry(current, opened)) refuse(what, "changed while it was being read");
    }
    const buffer = Buffer.alloc(limit + 1);
    const { bytesRead } = await handle.read(buffer, 0, buffer.length, 0);
    if (bytesRead > limit) refuse(what, `exceeds ${Math.round(limit / 1024)} KiB`);
    return buffer.subarray(0, bytesRead);
  } finally { await handle.close(); }
}
const utf8 = (bytes: Buffer, what: string) => {
  const decoded = bytes.toString("utf8");
  if (!Buffer.from(decoded, "utf8").equals(bytes)) refuse(what, "is not UTF-8");
  return decoded;
};
const exists = (path: string) => lstat(path).then(() => true, (error: NodeJS.ErrnoException) => error.code !== "ENOENT");
/**
 * A fixed `relative` path below `base`, refusing when a directory on the way (and `relative` itself for a `directory`)
 * is a symlink or not a directory, so it never reads or writes outside `base`. `base` itself may be reached through
 * symlinks: a config folder is chosen canonically and the state root belongs to the Paseo home. An absent directory
 * ends the walk, because nothing below it exists yet; a creator checks again after creating it.
 */
async function inside(base: string, relative: string, what: string, directory = false): Promise<string> {
  const parts = relative.split("/");
  for (let end = 1; end <= parts.length - (directory ? 0 : 1); end++) {
    const dir = parts.slice(0, end).join("/");
    const info = await lstat(join(base, dir)).catch((error: NodeJS.ErrnoException) => error.code === "ENOENT" ? null : refuse(what, `${dir} cannot be read`));
    if (!info) break;
    if (!info.isDirectory()) refuse(what, `is reached through ${dir}, which must be a real directory in its folder, not a symlink or file`);
  }
  return join(base, relative);
}
/** Create a fixed owner-only directory below `base` and check the whole path again once it exists. */
async function makeInside(base: string, relative: string, what: string): Promise<string> {
  await mkdir(await inside(base, relative, what, true), { recursive: true, mode: 0o700 });
  return inside(base, relative, what, true);
}

const UNREGISTERED_PREFIX = "no registered project config folder";

/**
 * Resolve the registered project folder through the one offline JSON interface.
 * This command keeps its executable self-contained (node builtins + yaml only),
 * so the operator script and the plugin share this exact selection rule.
 */
async function registeredFolder(): Promise<string> {
  const command = process.env.KONTOR_PLUGIN_CLI_COMMAND?.trim() || "kontor";
  const answer = await new Promise<{ stdout: string; stderr: string; code: number | null; failed?: NodeJS.ErrnoException }>((done) => {
    execFile(command, ["config", "resolve"], {
      encoding: "utf8", env: process.env, timeout: 5_000, maxBuffer: 64 * 1024, windowsHide: true,
    }, (error, stdout, stderr) => {
      if (!error) return done({ stdout, stderr, code: 0 });
      const raw: unknown = (error as { code?: unknown }).code;
      const code = typeof raw === "number" ? raw : null;
      done({ stdout: stdout ?? "", stderr: stderr ?? "", code, failed: error as NodeJS.ErrnoException });
    });
  });
  if (answer.failed && typeof answer.failed.code === "string") {
    if (answer.failed.code === "ENOENT") {
      refuse("--config-dir / KONTOR_CONFIG_DIR", "no config folder selected and `kontor config resolve` is not installed");
    }
    refuse("--config-dir / KONTOR_CONFIG_DIR", "no config folder selected and `kontor config resolve` could not run");
  }
  if (answer.code === 2) {
    const line = answer.stderr.trim().split(/\r?\n/, 1)[0]?.trim() ?? "";
    const reason = line.startsWith("kontor: ") ? line.slice("kontor: ".length) : line;
    if (reason.startsWith(UNREGISTERED_PREFIX)) {
      refuse("--config-dir / KONTOR_CONFIG_DIR", "no config folder selected and no registered project folder");
    }
    if (/unrecognized subcommand|unexpected argument 'config'|unknown (?:sub)?command/i.test(reason)) {
      refuse("--config-dir / KONTOR_CONFIG_DIR", "no config folder selected and the installed `kontor` does not provide `config resolve`");
    }
    refuse("--config-dir / KONTOR_CONFIG_DIR", reason || "no config folder selected");
  }
  if (answer.code !== 0) refuse("--config-dir / KONTOR_CONFIG_DIR", "no config folder selected");
  let value: unknown;
  try { value = JSON.parse(answer.stdout); } catch { refuse("--config-dir / KONTOR_CONFIG_DIR", "the registered project resolver returned invalid JSON"); }
  const selected = value as { schema_version?: unknown; config_dir?: unknown } | null;
  if (!selected || selected.schema_version !== 1) {
    return refuse("--config-dir / KONTOR_CONFIG_DIR", "the registered project resolver returned an invalid selection");
  }
  const selectedDir = selected.config_dir;
  if (typeof selectedDir !== "string" || !isAbsolute(selectedDir)) {
    return refuse("--config-dir / KONTOR_CONFIG_DIR", "the registered project resolver returned an invalid selection");
  }
  const root = await realpath(selectedDir).catch(() => refuse("--config-dir / KONTOR_CONFIG_DIR", "the registered project folder does not exist or cannot be read"));
  if (!(await stat(root)).isDirectory()) refuse("--config-dir / KONTOR_CONFIG_DIR", "the registered project folder is not a directory");
  return root;
}

/** A canonical, existing config folder chosen explicitly or by verified registration. */
export async function selectedFolder(configDir: string | undefined): Promise<string> {
  let chosen = configDir?.trim();
  if (!chosen) {
    const environment = process.env.KONTOR_CONFIG_DIR?.trim();
    if (!environment) return registeredFolder();
    chosen = isAbsolute(environment) ? environment : resolve(process.cwd(), environment);
  }
  if (!isAbsolute(chosen)) refuse("--config-dir", "must be an absolute path");
  const root = await realpath(chosen).catch(() => refuse("--config-dir", "does not exist or cannot be read"));
  if (!(await stat(root)).isDirectory()) refuse("--config-dir", "is not a directory");
  return root;
}

/** A folder-relative reference, contained in the folder: no absolute path, no `..`, no escaping symlink. */
async function reference(root: string, value: unknown, where: string): Promise<string> {
  if (typeof value !== "string" || !value || isAbsolute(value) || value.includes("\\")
    || value.split("/").some((part) => part === "" || part === "." || part === ".."))
    return refuse(where, "must be a relative path inside the config folder");
  const resolved = await realpath(join(root, value)).catch(() => refuse(where, `names ${value}, which does not exist`));
  const insideRoot = relative(root, resolved);
  if (!insideRoot || insideRoot === ".." || insideRoot.startsWith(`..${sep}`) || isAbsolute(insideRoot))
    refuse(where, "escapes the config folder");
  return resolved;
}
function yamlValue(textValue: string, what: string): unknown {
  const document = parseDocument(textValue, { uniqueKeys: true, prettyErrors: false });
  if (document.errors.length) refuse(what, "is not valid YAML");
  try { return document.toJS(); } catch { return refuse(what, "cannot be read"); }
}
async function yamlFile(path: string, what: string, limit = MAX_SOURCE_BYTES): Promise<{ text: string; value: unknown }> {
  const textValue = utf8(await readBounded(path, limit, what), what);
  return { text: textValue, value: yamlValue(textValue, what) };
}

/**
 * The optional `orchestration_surface` block: each orchestration surface's plan and tracker spellings
 * (_docs/GLOSSARY.md). Its shape is checked exactly as kontord's bundle reader checks it, and nothing reads it: it selects
 * no project, prompt, role, permission, route or activation.
 */
function surfaceSpellings(value: unknown): void {
  const where = "orchestration_surface";
  const surfaces = record(record(value, where, ["surfaces"]).surfaces, `${where}.surfaces`, ["paseo", "kontor"]);
  const spelling = (item: unknown, at: string) => {
    if (typeof item !== "string" || !item || /\p{Cc}/u.test(item)) refuse(at, "must be non-empty text without control characters");
  };
  const spellings = (items: unknown, at: string, nonEmpty: boolean) => {
    if (!Array.isArray(items) || (nonEmpty && !items.length)) refuse(at, nonEmpty ? "must be a non-empty list" : "must be a list");
    (items as unknown[]).forEach((item, index) => spelling(item, `${at}[${index}]`));
  };
  for (const name of ["paseo", "kontor"]) {
    const at = `${where}.surfaces.${name}`;
    const surface = record(surfaces[name], at, ["field_values", "marker", "label", "label_aliases"]);
    spellings(surface.field_values, `${at}.field_values`, true);
    spelling(surface.marker, `${at}.marker`);
    if (surface.label !== null) spelling(surface.label, `${at}.label`);
    spellings(surface.label_aliases, `${at}.label_aliases`, false);
  }
}

export type SelectedDomain = { path: string; text: string; roles: Set<string> };
export type SelectedProject = { key: string | null; domain: SelectedDomain | null; seats: Seat[] | null };
/**
 * What the folder's `orchestration/orchestration.yml` selects: `project.key`, the core team's seats, and the
 * operational domain through `project.team_pack` → `operational_domain` with its first role catalog's current codes.
 */
export async function selectedProject(root: string): Promise<SelectedProject> {
  const where = "orchestration/orchestration.yml";
  const entryPath = await inside(root, where, where);
  if (!(await exists(entryPath))) return { key: null, domain: null, seats: null };
  const entry = record((await yamlFile(entryPath, where)).value, where, [], ["schema_version", "fleet", "core_team", "orchestration_surface", "project"]);
  if (entry.orchestration_surface !== undefined) surfaceSpellings(entry.orchestration_surface);
  const project = entry.project && typeof entry.project === "object" ? entry.project as Record<string, unknown> : {};
  const key = typeof project.key === "string" ? project.key : null;
  let seats: Seat[] | null = null;
  if (entry.core_team !== undefined) {
    const team = (await yamlFile(await reference(root, entry.core_team, "core_team"), "core_team")).value as { seats?: unknown };
    if (!Array.isArray(team?.seats)) refuse("core_team", "declares no seats");
    seats = (team.seats as Record<string, unknown>[]).map((seat, index) => {
      if (!seat || typeof seat.role_slot_id !== "string" || typeof seat.role_code !== "string")
        return refuse(`core_team seats[${index}]`, "must name role_slot_id and role_code");
      return { slot: seat.role_slot_id, role: seat.role_code, adHoc: seat.ad_hoc_allowed === true };
    });
  }
  if (project.team_pack === undefined) return { key, domain: null, seats };
  const manifest = record((await yamlFile(await reference(root, project.team_pack, "project.team_pack"), "project.team_pack")).value,
    "project.team_pack", ["operational_domain"], ["schema_version", "profile_pack", "committee_presets"]);
  const path = await reference(root, manifest.operational_domain, "operational_domain");
  const domainFile = await yamlFile(path, "operational_domain", MAX_DOMAIN_BYTES);
  const domain = domainFile.value as { role_catalogs?: { roles?: { role_code?: unknown; lifecycle?: unknown }[] }[] };
  const catalog = Array.isArray(domain?.role_catalogs) ? domain.role_catalogs[0] : undefined;
  if (!catalog || !Array.isArray(catalog.roles)) return refuse("operational_domain", "declares no role catalog");
  const roles = new Set(catalog.roles.filter((role) => role.lifecycle === "current" && typeof role.role_code === "string").map((role) => role.role_code as string));
  return { key, domain: { path, text: domainFile.text, roles }, seats };
}
const projectKey = (project: SelectedProject): string => {
  if (!project.key) return refuse("orchestration/orchestration.yml", "names no project.key; activation is scoped to one explicit project");
  if (!PROJECT_KEY.test(project.key)) refuse("project.key", "must be an upper-case tracker-style key");
  return project.key;
};
const selectionOf = (project: SelectedProject) => ({ roles: project.domain?.roles, seats: project.seats ?? undefined });

/** Replace one top-level YAML block (`name:` and its indented or sequence lines) or append it. */
function replaceTopLevel(textValue: string, name: string, block: string): string {
  const lines = textValue.split("\n");
  const start = lines.findIndex((line) => line.startsWith(`${name}:`));
  const replacement = block.replace(/\n$/, "").split("\n");
  if (start < 0) return `${textValue.replace(/\n*$/, "\n")}${replacement.join("\n")}\n`;
  let end = start + 1;
  // Indented lines, blank lines and column-0 sequence items still belong to the block.
  while (end < lines.length && (lines[end] === "" || /^[\s-]/.test(lines[end]!))) end++;
  while (end > start + 1 && lines[end - 1] === "") end--;
  return [...lines.slice(0, start), ...replacement, ...lines.slice(end)].join("\n");
}

/**
 * One generated text value. A plain `|-` block when every line reads back unchanged without an indentation indicator,
 * else a JSON string, which is a valid YAML double-quoted scalar. Both forms are read by the pack's own YAML reader.
 */
function scalar(value: string, indent: string): string {
  const lines = value.split("\n");
  return value && lines.every((line) => !/^\s|\s$/.test(line)) && !/^\n|\n$/.test(value)
    ? `|-\n${lines.map((line) => line ? indent + line : "").join("\n")}` : JSON.stringify(value);
}

/**
 * The operational domain text with `role_prompts` replaced by the governed prompts, every other byte kept.
 * The result is re-read and must differ from the input only in role_prompts.
 */
export function projectGovernedRolePrompts(domainText: string, governed: readonly GovernedPrompt[]): string {
  const before = yamlValue(domainText, "operational_domain");
  if (!before || typeof before !== "object" || Array.isArray(before)) refuse("operational_domain", "must be a mapping");
  const block = governed.length ? `role_prompts:\n${governed.map(({ role_code, prompt }) => `  - role_code: ${role_code}\n    prompt: ${scalar(prompt, "      ")}`).join("\n")}\n`
    : "role_prompts: []\n";
  const next = replaceTopLevel(domainText, "role_prompts", block);
  const after = yamlValue(next, "operational_domain") as Record<string, unknown>;
  const { role_prompts: _old, ...kept } = before as Record<string, unknown>;
  const { role_prompts: projected, ...unchanged } = after;
  if (!isDeepStrictEqual(kept, unchanged) || !isDeepStrictEqual(projected, governed.map(({ role_code, prompt }) => ({ role_code, prompt }))))
    refuse("operational_domain", "role_prompts could not be replaced without changing other content; edit it by hand");
  return next;
}

/** Write a file beside its target and rename it into place, so a reader sees the old or the whole new bytes. */
async function replaceFile(path: string, bytes: string, mode: number): Promise<void> {
  const temporary = `${path}.${process.pid}.${Date.now()}.tmp`;
  const handle = await open(temporary, "wx", mode);
  try { await handle.chmod(mode); await handle.writeFile(bytes); await handle.sync(); } finally { await handle.close(); }
  try { await rename(temporary, path); } catch (error) { await rm(temporary, { force: true }); throw error; }
}
async function readSource(folder: string): Promise<string> {
  return utf8(await readBounded(await inside(folder, SESSION_PROMPTS_SOURCE, SESSION_PROMPTS_SOURCE), MAX_SOURCE_BYTES, SESSION_PROMPTS_SOURCE), SESSION_PROMPTS_SOURCE);
}

// ---------------------------------------------------------------------------------------------------------------
// Activation: per project key, exact source bytes retained by hash, fenced pointers, explicit Paseo bindings.
//
//   <state>/projects/<KEY>/active.json        the revision new sessions of that project use
//   <state>/projects/<KEY>/history/<sha>.yml  every revision that project activated, byte-exact
//   <state>/bindings/<sha256(id)[:32]>.json   one Paseo project → one project key
//
// A Paseo project with no binding gets the compiled-in default. One project's revisions are never read for another.
// ---------------------------------------------------------------------------------------------------------------

export type ActiveRecord = {
  schema_version: 1; project_key: string; revision: string; config_dir: string; source: string;
  previous_revision: string | null; activated_at: string;
};
export type Binding = { schema_version: 1; paseo_project: string; project_key: string; bound_at: string };
export const promptsRoot = (paseoHome: string) => join(paseoHome, SESSION_PROMPTS_STATE);
// Fixed paths below the state root; every read and write goes through `inside`, so none follows a symlinked directory.
const historyDir = (key: string) => `projects/${key}/history`;
const activePath = (key: string) => `projects/${key}/active.json`;
const historyPath = (key: string, revision: string) => `${historyDir(key)}/${revision}.yml`;
const bindingPath = (paseoProject: string) => `bindings/${sha256(paseoProject).slice(0, 32)}.json`;
const unboundPath = (paseoProject: string) => `unbound/${sha256(paseoProject).slice(0, 32)}.json`;
const timestamp = (value: unknown) => typeof value === "string" && Number.isFinite(Date.parse(value));

function paseoProjectId(value: unknown, where = "--paseo-project"): string {
  if (typeof value !== "string" || !value || value.trim() !== value || value.length > 256 || HIDDEN.test(value))
    return refuse(where, "must be one exact Paseo project id");
  return value;
}
async function readJson(path: string, what: string, limit = MAX_RECORD_BYTES): Promise<unknown | null> {
  if (!(await exists(path))) return null;
  try { return JSON.parse(utf8(await readBounded(path, limit, what), what)); }
  catch (error) { if (error instanceof SessionPromptsError) throw error; return refuse(what, "is not JSON"); }
}

export async function readActiveRecord(root: string, key: string): Promise<ActiveRecord | null> {
  const what = `projects/${key}/active.json`;
  const value = await readJson(await inside(root, activePath(key), what), what);
  if (value === null) return null;
  const item = record(value, what, ["schema_version", "project_key", "revision", "config_dir", "source", "previous_revision", "activated_at"]);
  if (item.schema_version !== 1 || item.project_key !== key || typeof item.revision !== "string" || !REVISION.test(item.revision)
    || item.source !== SESSION_PROMPTS_SOURCE || typeof item.config_dir !== "string" || !isAbsolute(item.config_dir) || HIDDEN.test(item.config_dir)
    || !(item.previous_revision === null || (typeof item.previous_revision === "string" && REVISION.test(item.previous_revision)))
    || !timestamp(item.activated_at))
    refuse(what, "is not a schema_version 1 activation record for this project");
  return item as ActiveRecord;
}

/** The binding for one Paseo project, or null when that project is not bound. */
export async function readBinding(root: string, paseoProject: string): Promise<Binding | null> {
  const what = `binding for ${paseoProject}`;
  const value = await readJson(await inside(root, bindingPath(paseoProject), what), what);
  if (value === null) return null;
  const item = record(value, what, ["schema_version", "paseo_project", "project_key", "bound_at"]);
  if (item.schema_version !== 1 || item.paseo_project !== paseoProject || typeof item.project_key !== "string"
    || !PROJECT_KEY.test(item.project_key) || !timestamp(item.bound_at))
    refuse(what, "is not a schema_version 1 binding for this Paseo project");
  return item as Binding;
}

/** Every readable binding naming `key`; unreadable entries are reported, never guessed. */
async function bindingsOf(root: string, key: string): Promise<{ paseo_projects: string[]; problems: string[] }> {
  const names = await readdir(await inside(root, "bindings", "bindings", true)).catch((error: NodeJS.ErrnoException) => {
    if (error.code === "ENOENT") return [] as string[];
    throw error;
  });
  const found: string[] = [], problems: string[] = [];
  for (const name of names.sort()) {
    if (!/^[0-9a-f]{32}\.json$/.test(name)) continue;
    try {
      const item = record(await readJson(await inside(root, `bindings/${name}`, `bindings/${name}`), `bindings/${name}`), `bindings/${name}`, ["schema_version", "paseo_project", "project_key", "bound_at"]);
      const id = paseoProjectId(item.paseo_project, `bindings/${name}`);
      const binding = await readBinding(root, id);
      if (binding?.project_key === key) found.push(id);
    } catch (error) { problems.push(message(error)); }
  }
  return { paseo_projects: found, problems };
}

/**
 * What one Paseo project could reissue from each project it was unbound from: that project's verified retained revisions
 * at unbind time. Its existing sessions stay recoverable; its new launches never use them, and a revision the project
 * retains later is not added.
 */
type Unbound = { schema_version: 1; paseo_project: string; projects: Record<string, string[]> };
async function readUnbound(root: string, paseoProject: string): Promise<Unbound | null> {
  const what = `unbound record for ${paseoProject}`;
  const value = await readJson(await inside(root, unboundPath(paseoProject), what), what, MAX_SOURCE_BYTES);
  if (value === null) return null;
  const item = record(value, what, ["schema_version", "paseo_project", "projects"]);
  const projects = item.projects;
  if (item.schema_version !== 1 || item.paseo_project !== paseoProject || !projects || typeof projects !== "object" || Array.isArray(projects)
    || Object.entries(projects).some(([key, revisions]) => !PROJECT_KEY.test(key) || !Array.isArray(revisions) || !revisions.length
      || revisions.some((revision) => typeof revision !== "string" || !REVISION.test(revision))))
    refuse(what, "is not a schema_version 1 unbound record for this Paseo project");
  return item as Unbound;
}

/** Every intact retained revision of one project; a changed or invalid file is not a revision it can issue, so it is skipped. */
async function retainedRevisions(root: string, key: string): Promise<ResolvedPrompts[]> {
  const names = await readdir(await inside(root, historyDir(key), "history", true)).catch((error: NodeJS.ErrnoException) => {
    if (error.code === "ENOENT") return [] as string[];
    throw error;
  });
  const found: ResolvedPrompts[] = [];
  for (const name of names.sort()) {
    const revision = name.endsWith(".yml") ? name.slice(0, -4) : "";
    if (!REVISION.test(revision)) continue;
    try { found.push(resolveSessionPrompts(await readRevision(root, key, revision))); } catch {}
  }
  return found;
}

/** The exact retained bytes of one revision of one project; a missing, swapped or changed file refuses. */
export async function readRevision(root: string, key: string, revision: string): Promise<string> {
  if (!REVISION.test(revision)) refuse("revision", "must be a 64-character SHA-256");
  const what = `projects/${key} history ${revision.slice(0, 12)}`;
  const textValue = utf8(await readBounded(await inside(root, historyPath(key, revision), what), MAX_SOURCE_BYTES, what), what);
  if (sha256(textValue) !== revision) refuse(what, "does not hash to its name");
  return textValue;
}

export type PromptCatalog = {
  /** The compiled-in default: what a Paseo project without a binding uses. */
  builtin: ResolvedPrompts;
  /** What new sessions in this Paseo project use now; null when it cannot be verified (`problem` says why). */
  current: ResolvedPrompts | null;
  /** The project key the Paseo project is bound to; null uses the compiled-in default. */
  projectKey: string | null;
  active: ActiveRecord | null;
  problem: string | null;
  /**
   * Every revision this Paseo project can reissue exactly: the built-in one, each verified retained revision of the
   * project it is bound to, and each one it kept, verified again, from a project it was unbound from.
   */
  known: ResolvedPrompts[];
};

export function builtinCatalog(builtinText: string): PromptCatalog {
  const builtin = resolveSessionPrompts(builtinText);
  return { builtin, current: builtin, projectKey: null, active: null, problem: null, known: [builtin] };
}

/**
 * Daemon-free read for one request in one Paseo project. Recovery uses `known` only, so a later activation never
 * changes what an existing session's persona label means; a binding or pointer that cannot be verified refuses new
 * launches in that project only.
 */
// ponytail: re-reads and re-resolves the project's retained revisions per request; index by template hash if history grows large.
export async function loadPromptCatalog(root: string, builtinText: string, paseoProject: string | null): Promise<PromptCatalog> {
  const catalog = builtinCatalog(builtinText);
  if (paseoProject === null) return catalog;
  const add = (entry: ResolvedPrompts) => { if (!catalog.known.some((known) => known.revision === entry.revision)) catalog.known.push(entry); };
  try {
    const id = paseoProjectId(paseoProject, "Paseo project");
    // Recovery only, and only the listed revisions, each read again from that project's own history.
    for (const [key, revisions] of Object.entries((await readUnbound(root, id))?.projects ?? {})) {
      for (const revision of revisions) try { add(resolveSessionPrompts(await readRevision(root, key, revision))); } catch {}
    }
    const binding = await readBinding(root, id);
    if (!binding) return catalog;
    catalog.projectKey = binding.project_key;
    const own = await retainedRevisions(root, binding.project_key);
    for (const entry of own) add(entry);
    catalog.active = await readActiveRecord(root, binding.project_key);
    if (!catalog.active) refuse(`project ${binding.project_key}`, "is bound here but has no activation");
    const revision = catalog.active!.revision;
    // New launches use only a revision the bound project itself retains intact, never one kept from a project it left.
    catalog.current = own.find((entry) => entry.revision === revision)
      ?? refuse(`project ${binding.project_key}`, `names revision ${revision.slice(0, 12)}, which is not retained intact`);
  } catch (error) {
    catalog.current = null;
    catalog.problem = message(error);
  }
  return catalog;
}

async function withLock<T>(root: string, run: () => Promise<T>): Promise<T> {
  await mkdir(root, { recursive: true, mode: 0o700 });
  const lock = join(root, "activation.lock");
  const handle = await open(lock, "wx", 0o600).catch((error: NodeJS.ErrnoException) =>
    refuse("activation", error.code === "EEXIST"
      ? `another activation holds ${lock}; remove it only after confirming no activation is running`
      : "the state directory cannot be locked"));
  await handle.close();
  try { return await run(); } finally { await rm(lock, { force: true }); }
}
async function retain(root: string, key: string, textValue: string): Promise<string> {
  const revision = sha256(textValue);
  await makeInside(root, historyDir(key), "history");
  const path = await inside(root, historyPath(key, revision), "history");
  if (await exists(path)) {
    await readRevision(root, key, revision);
    return revision;
  }
  await replaceFile(path, textValue, 0o600);
  return revision;
}
function fence(current: ActiveRecord | null, expected: string | undefined) {
  if (expected === undefined) refuse("--expected-active", "name the active revision you read, or none");
  if ((current?.revision ?? "none") !== expected)
    refuse("--expected-active", `the active revision is ${current?.revision ?? "none"}; read the status again before changing it`);
}
async function point(root: string, next: ActiveRecord): Promise<ActiveRecord> {
  await replaceFile(await inside(root, activePath(next.project_key), "activation"), `${JSON.stringify(next, null, 2)}\n`, 0o600);
  const readback = await readActiveRecord(root, next.project_key);
  if (!readback || !isDeepStrictEqual(readback, next)) return refuse("activation", "the pointer could not be read back");
  resolveSessionPrompts(await readRevision(root, next.project_key, readback.revision));
  return readback;
}
async function bindable(root: string, key: string, id: string): Promise<void> {
  const other = await readBinding(root, id);
  if (other && other.project_key !== key) refuse(`--paseo-project ${id}`, `is bound to project ${other.project_key}; unbind it with that project's folder first`);
}
async function bind(root: string, key: string, paseoProjects: readonly string[], now: Date): Promise<void> {
  await makeInside(root, "bindings", "bindings");
  for (const id of paseoProjects) {
    if ((await readBinding(root, id))?.project_key === key) continue;
    const next: Binding = { schema_version: 1, paseo_project: id, project_key: key, bound_at: now.toISOString() };
    await replaceFile(await inside(root, bindingPath(id), `binding for ${id}`), `${JSON.stringify(next, null, 2)}\n`, 0o600);
    if (!isDeepStrictEqual(await readBinding(root, id), next)) refuse(`binding for ${id}`, "could not be read back");
  }
}

type ActivationInput = { configDir?: string; revision?: string; expectedActive?: string; paseoProjects?: readonly string[]; now?: Date };

/**
 * Activate the selected folder's exact previewed bytes for new Paseo-direct sessions of its project, and bind the
 * named Paseo projects to it. The source must still hash to `revision` (no edit since preview), the project's
 * pointer must still name `expectedActive`, and no named Paseo project may belong to another project.
 */
export async function activate(root: string, input: ActivationInput) {
  const folder = await selectedFolder(input.configDir);
  const project = await selectedProject(folder);
  const key = projectKey(project);
  const textValue = await readSource(folder);
  if (!input.revision || !REVISION.test(input.revision)) refuse("--revision", "name the revision the preview printed");
  if (sha256(textValue) !== input.revision) refuse(SESSION_PROMPTS_SOURCE, "changed after the preview; preview it again");
  resolveSessionPrompts(textValue, selectionOf(project));
  const wanted = [...new Set((input.paseoProjects ?? []).map((id) => paseoProjectId(id)))];
  const now = input.now ?? new Date();
  return withLock(root, async () => {
    const current = await readActiveRecord(root, key);
    fence(current, input.expectedActive);
    for (const id of wanted) await bindable(root, key, id);
    const before = await bindingsOf(root, key);
    if (!before.paseo_projects.length && !wanted.length)
      refuse("--paseo-project", `name the Paseo project(s) whose new sessions use ${key}'s prompts`);
    const revision = await retain(root, key, textValue);
    const active = await point(root, { schema_version: 1, project_key: key, revision, config_dir: folder, source: SESSION_PROMPTS_SOURCE,
      previous_revision: current?.revision ?? null, activated_at: now.toISOString() });
    await bind(root, key, wanted, now);
    return { active, ...(await bindingsOf(root, key)) };
  });
}

/** Point the folder's project back at one of its retained revisions, or at the compiled-in default (`builtin`). */
export async function rollback(root: string, builtinText: string, input: ActivationInput) {
  if (!input.revision) refuse("--revision", "name a retained revision or builtin");
  const folder = await selectedFolder(input.configDir);
  const key = projectKey(await selectedProject(folder));
  return withLock(root, async () => {
    const current = await readActiveRecord(root, key);
    fence(current, input.expectedActive);
    const textValue = input.revision === "builtin" ? builtinText : await readRevision(root, key, input.revision!);
    resolveSessionPrompts(textValue);
    const revision = await retain(root, key, textValue);
    const active = await point(root, { schema_version: 1, project_key: key, revision, config_dir: folder, source: SESSION_PROMPTS_SOURCE,
      previous_revision: current?.revision ?? null, activated_at: (input.now ?? new Date()).toISOString() });
    return { active, ...(await bindingsOf(root, key)) };
  });
}

/**
 * Remove one Paseo project's binding to the folder's project; its new sessions use the compiled-in default again.
 * Its existing sessions keep the revisions it could reissue at this point, and no later one.
 */
export async function unbind(root: string, input: { configDir?: string; paseoProjects?: readonly string[] }) {
  const folder = await selectedFolder(input.configDir);
  const key = projectKey(await selectedProject(folder));
  if (input.paseoProjects?.length !== 1) refuse("--paseo-project", "name exactly one Paseo project to unbind");
  const id = paseoProjectId(input.paseoProjects![0]);
  return withLock(root, async () => {
    const binding = await readBinding(root, id);
    if (!binding) refuse(`--paseo-project ${id}`, "is not bound");
    if (binding!.project_key !== key) refuse(`--paseo-project ${id}`, `is bound to project ${binding!.project_key}, not ${key}`);
    // Before the binding goes: keep what this Paseo project can reissue now, so its existing sessions stay recoverable.
    const issued = (await retainedRevisions(root, key)).map((entry) => entry.revision);
    if (issued.length) {
      const earlier = await readUnbound(root, id);
      const next: Unbound = { schema_version: 1, paseo_project: id,
        projects: { ...earlier?.projects, [key]: [...new Set([...(earlier?.projects[key] ?? []), ...issued])].sort() } };
      await makeInside(root, "unbound", "unbound");
      await replaceFile(await inside(root, unboundPath(id), `unbound record for ${id}`), `${JSON.stringify(next, null, 2)}\n`, 0o600);
      if (!isDeepStrictEqual(await readUnbound(root, id), next)) refuse(`unbound record for ${id}`, "could not be read back");
    }
    await rm(await inside(root, bindingPath(id), `binding for ${id}`));
    if (await readBinding(root, id)) refuse(`binding for ${id}`, "is still present");
    return { project_key: key, unbound: id, ...(await bindingsOf(root, key)) };
  });
}

/** Resolve the selected folder's current bytes without writing anything. */
export async function preview(input: { configDir?: string }) {
  const folder = await selectedFolder(input.configDir);
  const textValue = await readSource(folder);
  const project = await selectedProject(folder);
  const resolved = resolveSessionPrompts(textValue, selectionOf(project));
  const projected = project.domain ? projectGovernedRolePrompts(project.domain.text, resolved.governed) : null;
  return {
    config_dir: folder, source: SESSION_PROMPTS_SOURCE, revision: resolved.revision, project_key: project.key,
    role_catalog_checked: !!project.domain, core_team_checked: !!project.seats,
    ...launchSummary(resolved),
    governed: { roles: resolved.governed.map((entry) => entry.role_code), domain_in_sync: projected === null ? null : projected === project.domain!.text },
  };
}

/**
 * Readback. With `paseoProject`: exactly what that Paseo project's new sessions use, as the plugin reads it. With
 * `configDir`: that project's pointer, bindings, retained revisions and whether the folder holds an unactivated edit.
 */
export async function status(root: string, builtinText: string, input: { configDir?: string; paseoProjects?: readonly string[] }) {
  if (!input.configDir && !input.paseoProjects?.length) {
    const folder = await selectedFolder(undefined);
    return status(root, builtinText, { ...input, configDir: folder });
  }
  const builtin = resolveSessionPrompts(builtinText);
  const sessions = await Promise.all((input.paseoProjects ?? []).map(async (id) => {
    const catalog = await loadPromptCatalog(root, builtinText, paseoProjectId(id));
    return {
      paseo_project: id, project_key: catalog.projectKey, effective_revision: catalog.current?.revision ?? null,
      effective_from: catalog.problem ? "refused" : catalog.projectKey ? "activation" : "builtin", problem: catalog.problem,
      ...(catalog.current ? launchSummary(catalog.current) : {}),
    };
  }));
  let project: Record<string, unknown> | null = null;
  if (input.configDir) {
    const folder = await selectedFolder(input.configDir);
    const key = projectKey(await selectedProject(folder));
    let active: ActiveRecord | null = null, problem: string | null = null;
    try { active = await readActiveRecord(root, key); } catch (error) { problem = message(error); }
    const retained = (await readdir(await inside(root, historyDir(key), "history", true)).catch(() => [] as string[]))
      .filter((name) => REVISION.test(name.slice(0, -4)) && name.endsWith(".yml")).map((name) => name.slice(0, -4)).sort();
    let source: Record<string, unknown>;
    try {
      const pending = await preview({ configDir: folder });
      source = { ...pending, matches_active: pending.revision === (active?.revision ?? null) };
    } catch (error) { source = { config_dir: folder, problem: message(error) }; }
    project = { project_key: key, active, problem, ...(await bindingsOf(root, key)), retained, source };
  }
  return { state_dir: root, builtin_revision: builtin.revision, project, paseo_projects: sessions };
}

/**
 * Create the selected folder's session prompts from the default when absent; an existing file is never read for
 * change, replaced or merged, so operator edits survive every upgrade. When the selected operational domain already
 * carries role_prompts, they become the `governed` entries verbatim, so the first projection changes nothing a
 * governed seat receives.
 */
/** The compiled-in default for a fresh folder, with the domain's existing role_prompts moved into `governed`. */
function seedText(builtinText: string, project: SelectedProject): { text: string; migrated: string[] } {
  const current = project.domain ? (yamlValue(project.domain.text, "operational_domain") as { role_prompts?: unknown }).role_prompts : undefined;
  const existing = Array.isArray(current) ? current as { role_code?: unknown; prompt?: unknown }[] : [];
  if (!existing.length) return { text: builtinText, migrated: [] };
  const text = replaceTopLevel(builtinText, "governed", `governed:\n${existing.map((entry, index) => {
    if (typeof entry?.role_code !== "string" || !ROLE.test(entry.role_code) || typeof entry.prompt !== "string")
      return refuse(`operational_domain role_prompts[${index}]`, "must name role_code and prompt");
    return `  - role: ${entry.role_code}\n    parts:\n      - text: ${scalar(entry.prompt, "          ")}`;
  }).join("\n")}\n`);
  const migrated = existing.map((entry) => ({ role_code: entry.role_code as string, prompt: entry.prompt as string }))
    .sort((a, b) => a.role_code < b.role_code ? -1 : a.role_code > b.role_code ? 1 : 0);
  // A domain still carrying the default's own governed prompts keeps the folder on the exact neutral default.
  if (isDeepStrictEqual(resolveSessionPrompts(builtinText).governed, migrated)) return { text: builtinText, migrated: [] };
  if (!isDeepStrictEqual(resolveSessionPrompts(text, selectionOf(project)).governed, migrated))
    refuse(SESSION_PROMPTS_SOURCE, "the migrated role_prompts did not read back exactly");
  return { text, migrated: migrated.map((entry) => entry.role_code) };
}

/** What setup found in the folder: no file, the shipped default, an unchanged earlier shipped default, or custom content. */
export type SetupSource = "absent" | "default" | "previous-default" | "custom";
export type SetupPlan = {
  folder: string; project_key: string; paseo_projects: string[]; source: SetupSource; source_revision: string | null;
  active: string | null; write: "create" | "refresh" | null; text: string | null; revision: string | null; migrated: string[];
  activate: boolean; pending: string | null;
};

/**
 * Plan the installation step for one explicitly selected project, writing nothing. Shipped content (a fresh seed, the
 * current default, or an unchanged earlier default, which is refreshed) is activated without review while the
 * project has no custom activation. Custom content is never rewritten and is activated only at the `revision` its
 * preview printed. Anything that would be activated must validate, the retained activation must verify, and no named
 * Paseo project may belong to another project; otherwise this refuses before any effect.
 */
export async function planSetup(root: string, builtinText: string, input: ActivationInput, previousDefaults: readonly string[] = []): Promise<SetupPlan> {
  const folder = await selectedFolder(input.configDir);
  const project = await selectedProject(folder);
  const key = projectKey(project);
  const wanted = [...new Set((input.paseoProjects ?? []).map((id) => paseoProjectId(id)))];
  if (!wanted.length) refuse("--paseo-project", `name the Paseo project(s) whose new sessions use ${key}'s prompts`);
  for (const id of wanted) await bindable(root, key, id);
  const record = await readActiveRecord(root, key);
  if (record) resolveSessionPrompts(await readRevision(root, key, record.revision));
  const active = record?.revision ?? null;
  const builtin = sha256(builtinText);
  const shipped = (revision: string) => revision === builtin || previousDefaults.includes(revision);
  // Containment is checked even for an absent file: setup must not create it through a symlinked packs directory.
  const present = await exists(await inside(folder, SESSION_PROMPTS_SOURCE, SESSION_PROMPTS_SOURCE)) ? await readSource(folder) : null;
  const sourceRevision = present === null ? null : sha256(present);
  const source: SetupSource = sourceRevision === null ? "absent" : sourceRevision === builtin ? "default"
    : previousDefaults.includes(sourceRevision) ? "previous-default" : "custom";
  // Shipped content is applied automatically only while no custom revision is active for the project.
  const automatic = source !== "custom" && (active === null || shipped(active));
  const write = !automatic ? null : source === "absent" ? "create" : source === "previous-default" ? "refresh" : null;
  const seeded = write === "create" ? seedText(builtinText, project) : write === "refresh" ? { text: builtinText, migrated: [] } : null;
  const text = seeded?.text ?? present;
  const revision = text === null ? null : sha256(text);
  if (input.revision !== undefined && input.revision !== revision)
    refuse("--revision", `the folder's ${SESSION_PROMPTS_SOURCE} is ${revision ?? "absent"}, not ${input.revision}; preview it again`);
  let problem: string | null = null;
  if (text !== null) {
    try { resolveSessionPrompts(text, selectionOf(project)); }
    catch (error) { if (!(error instanceof SessionPromptsError)) throw error; problem = error.message; }
  }
  const activates = revision !== null && revision !== active && (automatic || input.revision !== undefined);
  if (activates && problem) refuse(SESSION_PROMPTS_SOURCE, problem);
  if (active === null && !activates)
    refuse("--revision", `${key} has no activation and ${SESSION_PROMPTS_SOURCE} has custom content; review it with preview, then pass --revision ${revision}`);
  const pending = activates || revision === active ? null
    : revision === null ? `${SESSION_PROMPTS_SOURCE} is absent; ${active} stays active`
    : `${SESSION_PROMPTS_SOURCE} (${revision}) differs from the active ${active}${problem ? ` and does not validate: ${problem}` : ""}; review it with preview, then activate it`;
  return { folder, project_key: key, paseo_projects: wanted, source, source_revision: sourceRevision, active, write, text: write ? text : null,
    revision, migrated: seeded?.migrated ?? [], activate: activates, pending };
}

/** Apply a plan: write what it planned (create-only, or refresh only the exact earlier default), then activate or bind. */
export async function applySetup(root: string, plan: SetupPlan, now = new Date()) {
  // The plan was made before the plugin install: the folder must still be where it was, and its fixed paths inside it.
  if (await realpath(plan.folder).catch(() => null) !== plan.folder) refuse("--config-dir", "moved after setup was planned; nothing was written");
  if (plan.write === "create") {
    // Owner-only: the seed may carry role_prompts migrated from an owner-only operational domain.
    await makeInside(plan.folder, "packs", SESSION_PROMPTS_SOURCE);
    const target = await inside(plan.folder, SESSION_PROMPTS_SOURCE, SESSION_PROMPTS_SOURCE);
    const handle = await open(target, "wx", 0o600).catch(() => refuse(SESSION_PROMPTS_SOURCE, "appeared after setup was planned; nothing was overwritten"));
    try { await handle.writeFile(plan.text!); await handle.sync(); } finally { await handle.close(); }
  } else if (plan.write === "refresh") {
    if (sha256(await readSource(plan.folder)) !== plan.source_revision) refuse(SESSION_PROMPTS_SOURCE, "changed after setup was planned; nothing was overwritten");
    const target = await inside(plan.folder, SESSION_PROMPTS_SOURCE, SESSION_PROMPTS_SOURCE);
    await replaceFile(target, plan.text!, (await stat(target)).mode & 0o777);
  }
  const summary = { project_key: plan.project_key, source: plan.source, written: plan.write, revision: plan.revision, migrated: plan.migrated, pending: plan.pending };
  if (plan.activate)
    return { ...summary, activated: true, ...(await activate(root, { configDir: plan.folder, revision: plan.revision!, expectedActive: plan.active ?? "none", paseoProjects: plan.paseo_projects, now })) };
  return withLock(root, async () => {
    for (const id of plan.paseo_projects) await bindable(root, plan.project_key, id);
    await bind(root, plan.project_key, plan.paseo_projects, now);
    return { ...summary, activated: false, active: await readActiveRecord(root, plan.project_key), ...(await bindingsOf(root, plan.project_key)) };
  });
}

/** Plan, then apply, the installation step; the installer runs the supported plugin install between the two. */
export async function setup(root: string, builtinText: string, input: ActivationInput, previousDefaults: readonly string[] = []) {
  return applySetup(root, await planSetup(root, builtinText, input, previousDefaults), input.now);
}

/**
 * Write the governed prompts of the selected source into the selected operational domain's role_prompts. This is
 * configuration preparation only: kontord reads it after the existing bundle preview, publish and activate.
 */
export async function projectGoverned(input: { configDir?: string; revision?: string }) {
  const folder = await selectedFolder(input.configDir);
  const textValue = await readSource(folder);
  if (!input.revision || sha256(textValue) !== input.revision) refuse(SESSION_PROMPTS_SOURCE, "name the revision the preview printed; the source changed or none was named");
  const project = await selectedProject(folder);
  const domain = project.domain ?? refuse("project.team_pack", "this folder selects no operational domain");
  const resolved = resolveSessionPrompts(textValue, selectionOf(project));
  const next = projectGovernedRolePrompts(domain.text, resolved.governed);
  const before = sha256(domain.text);
  if (next !== domain.text) {
    const again = utf8(await readBounded(domain.path, MAX_DOMAIN_BYTES, "operational_domain"), "operational_domain");
    if (sha256(again) !== before) refuse("operational_domain", "changed while it was being projected; run it again");
    await replaceFile(domain.path, next, (await stat(domain.path)).mode & 0o777);
  }
  return { revision: resolved.revision, domain_path: domain.path, changed: next !== domain.text, domain_sha256_before: before, domain_sha256_after: sha256(next),
    roles: resolved.governed.map((entry) => entry.role_code) };
}

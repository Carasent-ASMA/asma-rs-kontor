import { createHmac, randomBytes } from "node:crypto";
import { constants, closeSync, fstatSync, fsyncSync, lstatSync, mkdirSync, openSync, readSync, writeSync } from "node:fs";
import { dirname, isAbsolute, join, resolve } from "node:path";
import { readConfig } from "./config";

export type OpaqueKind = "report" | "account" | "window" | "chat" | "event";

/**
 * A host-local random mapping salt. Labels and history keys are HMACs of the
 * source identity with this salt, so a worker restart keeps the same opaque
 * reference without ever exposing an account id, raw label or chat content.
 */
export interface OpaqueIdentity {
  key(kind: OpaqueKind, hostId: string, ...parts: string[]): string;
  tag(key: string): string;
}

const SALT_BYTES = 32;
const MAX_SALT_BYTES = 64;
const directoryName = ["plugin-state", "kontor", "capacity-identity-v1"] as const;
const cache = new Map<string, OpaqueIdentity>();

const owner = (info: { uid: number; mode: number }, mask: number) =>
  (process.getuid?.() === undefined || info.uid === process.getuid?.()) && (Number(info.mode) & mask) === 0;

function privateDirectory(directory: string) {
  try {
    mkdirSync(directory, { recursive: true, mode: 0o700 });
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== "EEXIST") throw error;
  }
  const info = lstatSync(directory);
  if (!info.isDirectory() || !owner(info, 0o077)) throw new Error("The capacity identity directory is not private.");
}

function readSalt(file: string): Buffer | null {
  let fd: number;
  try {
    fd = openSync(file, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
  } catch (error) {
    return (error as NodeJS.ErrnoException).code === "ENOENT" ? null : null;
  }
  try {
    const info = fstatSync(fd);
    if (!info.isFile() || info.size < 16 || info.size > MAX_SALT_BYTES || !owner(info, 0o077)) return null;
    const bytes = Buffer.alloc(info.size);
    let length = 0;
    while (length < info.size) {
      const read = readSync(fd, bytes, length, info.size - length, null);
      if (read === 0) break;
      length += read;
    }
    return length === info.size ? bytes : null;
  } finally {
    closeSync(fd);
  }
}

function createSalt(file: string): Buffer | null {
  const bytes = randomBytes(SALT_BYTES);
  let fd: number;
  try {
    fd = openSync(file, constants.O_WRONLY | constants.O_CREAT | constants.O_EXCL | constants.O_NOFOLLOW, 0o600);
  } catch (error) {
    // Another worker won the first write; read exactly that file.
    if ((error as NodeJS.ErrnoException).code === "EEXIST") return readSalt(file);
    throw error;
  }
  try {
    const info = fstatSync(fd);
    if (!info.isFile() || !owner(info, 0o077)) throw new Error("The capacity identity file is not private.");
    writeSync(fd, bytes);
    fsyncSync(fd);
  } finally {
    closeSync(fd);
  }
  return bytes;
}

function identityFrom(salt: Buffer): OpaqueIdentity {
  const digest = (kind: OpaqueKind, hostId: string, parts: readonly string[]) =>
    createHmac("sha256", salt).update(JSON.stringify([kind, hostId, ...parts])).digest("hex");
  return {
    key(kind, hostId, ...parts) {
      return kind[0]! + digest(kind, hostId, parts).slice(0, 17);
    },
    tag(key) {
      return key.slice(-8);
    },
  };
}

/**
 * Read the one persisted mapping salt. A missing file is created once with
 * owner-only permissions. An unreadable, non-regular or non-private file
 * refuses new history identity instead of silently rotating labels.
 */
export function createOpaqueIdentity(home?: string): OpaqueIdentity | null {
  const config = readConfig();
  const base = home ?? config.paseoHome ?? dirname(config.paseoWorktreesRoot);
  if (!isAbsolute(base)) return null;
  let directory: string;
  try {
    directory = join(resolve(base), ...directoryName);
    const cached = cache.get(directory);
    if (cached) return cached;
    privateDirectory(directory);
    const file = join(directory, "salt");
    let salt = readSalt(file);
    if (!salt) salt = createSalt(file);
    if (!salt) return null;
    const identity = identityFrom(salt);
    cache.set(directory, identity);
    return identity;
  } catch {
    return null;
  }
}

/** Test seam: forget cached identities after a disposable home is removed. */
export function clearOpaqueIdentityCache(): void {
  cache.clear();
}

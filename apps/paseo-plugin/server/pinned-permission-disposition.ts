import type { PaseoAgent, PaseoApi } from "@getpaseo/client";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { createHash } from "node:crypto";
import { closeSync, constants, fstatSync, lstatSync, mkdirSync, openSync, readSync, realpathSync } from "node:fs";
import { dirname, isAbsolute, join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { parseDocument } from "yaml";
import { z } from "zod";
import { bounded } from "./agent-labels";
import { DEFAULT_LABEL_READ_TIMEOUT_MS, readConfig } from "./config";
import { QUESTION_CONFIRM_MS, QUESTION_POLL_MS } from "./session-questions";
import { questionRequestHash, stableJson, type PermissionRequestLike } from "../shared/session-questions";

const MAX_PIN_BYTES = 64 * 1024;
const MAX_PINS = 64;
const MAX_CLAIMS = 4096;
const PROVIDER = "opencode";
const key = z.string().min(1).max(400);
const digest = z.string().regex(/^[a-f0-9]{64}$/);
const scopeSchema = z.object({
  serverId: key,
  workspaceId: key,
  agentId: key,
  provider: z.literal(PROVIDER),
  sessionId: key,
}).strict();
// OpenCode's v1 actions bind a one-shot response. Its v2 projection omits request resources from the digest fields.
const responseSchema = z.discriminatedUnion("behavior", [
  z.object({ behavior: z.literal("allow"), selectedActionId: z.literal("allow_once") }).strict(),
  z.object({ behavior: z.literal("deny"), selectedActionId: z.literal("deny"), message: z.string().min(1).max(500).optional() }).strict(),
]);
const ruleSchema = z.object({
  scope: scopeSchema,
  requestHash: digest,
  expiresAt: z.iso.datetime(),
  response: responseSchema,
}).strict();
const documentSchema = z.object({
  version: z.literal(1),
  enabled: z.boolean(),
  rules: z.array(ruleSchema).max(MAX_PINS),
}).strict();

type Scope = z.infer<typeof scopeSchema>;
type Rule = z.infer<typeof ruleSchema>;
type Pin = Rule & { id: string };
type PinRead = { status: "absent" | "disabled" | "invalid" | "expired" | "enabled"; pins: readonly Pin[] };
type Request = PermissionRequestLike & { id: string; provider: string };
type AgentReadback = Pick<PaseoAgent, "id" | "workspaceId" | "provider" | "persistence" | "runtimeInfo" | "archivedAt" | "pendingPermissions" | "status">;
export type PermissionObservation = {
  agent: { id: string; workspaceId: string | null; provider: string };
  request: Request;
};

const hash = (value: unknown) => createHash("sha256").update(stableJson(value)).digest("hex");
const expired = (pin: Pin, now: number) => Date.parse(pin.expiresAt) <= now;
const owner = (info: ReturnType<typeof fstatSync>, mask: number) =>
  info.uid === process.getuid?.() && (Number(info.mode) & mask) === 0;

/** The host reads one operator-owned file. It accepts JSON with unique keys and an explicit opt-in. */
export function readPinnedDispositions(file: string, now = Date.now()): PinRead {
  const empty = (status: PinRead["status"]): PinRead => ({ status, pins: [] });
  let fd: number;
  try {
    fd = openSync(file, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
  } catch (error) {
    return empty((error as NodeJS.ErrnoException).code === "ENOENT" ? "absent" : "invalid");
  }
  try {
    let raw: string;
    try {
      const info = fstatSync(fd);
      if (!info.isFile() || !owner(info, 0o022) || info.size > MAX_PIN_BYTES) return empty("invalid");
      const bytes = Buffer.alloc(MAX_PIN_BYTES + 1);
      let length = 0;
      while (length < bytes.length) {
        const read = readSync(fd, bytes, length, bytes.length - length, null);
        if (read === 0) break;
        length += read;
      }
      if (length !== info.size || length > MAX_PIN_BYTES) return empty("invalid");
      raw = new TextDecoder("utf-8", { fatal: true }).decode(bytes.subarray(0, length));
    } finally {
      closeSync(fd);
    }
    const document = documentSchema.parse(JSON.parse(raw));
    if (parseDocument(raw).errors.length) return empty("invalid");
    if (!document.enabled || document.rules.length === 0) return empty("disabled");

    const unique = new Map<string, Pin>();
    for (const rule of document.rules) {
      const id = hash(rule);
      const binding = hash([rule.scope, rule.requestHash]);
      const prior = unique.get(binding);
      if (prior && prior.id !== id) return empty("invalid");
      unique.set(binding, { ...rule, id });
    }
    const pins = [...unique.values()].filter((pin) => !expired(pin, now));
    return pins.length ? { status: "enabled", pins } : empty("expired");
  } catch {
    return empty("invalid");
  }
}

function openClaims(home: string): DatabaseSync {
  let directory = home;
  for (const part of ["plugin-state", "kontor", "pinned-permission-dispositions-v1"]) {
    directory = join(directory, part);
    try {
      mkdirSync(directory, { mode: 0o700 });
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== "EEXIST") throw error;
    }
    const folder = lstatSync(directory);
    if (!folder.isDirectory() || !owner(folder, part === "pinned-permission-dispositions-v1" ? 0o077 : 0o022)) {
      throw new Error("The permission claim directory is not private.");
    }
  }
  const file = join(directory, "claims.sqlite");
  const fd = openSync(file, constants.O_RDWR | constants.O_CREAT | constants.O_NOFOLLOW | constants.O_NONBLOCK, 0o600);
  try {
    const info = fstatSync(fd);
    if (!info.isFile() || info.nlink !== 1 || !owner(info, 0o077)) throw new Error("The permission claim store is not private.");
  } finally {
    closeSync(fd);
  }
  const db = new DatabaseSync(file, { timeout: 100 });
  try {
    db.exec(`
      PRAGMA synchronous = FULL;
      CREATE TABLE IF NOT EXISTS permission_claims (
        request_key TEXT PRIMARY KEY,
        pin_id TEXT NOT NULL,
        claimed_at INTEGER NOT NULL,
        state TEXT NOT NULL CHECK (state IN ('uncertain', 'confirmed'))
      ) STRICT;
    `);
    return db;
  } catch (error) {
    db.close();
    throw error;
  }
}

function claim(db: DatabaseSync, requestKey: string, pinId: string, now: number) {
  // The same statement serializes the capacity check and the insert across workers.
  return db.prepare(`
    INSERT INTO permission_claims (request_key, pin_id, claimed_at, state)
    SELECT ?, ?, ?, 'uncertain' WHERE (SELECT count(*) FROM permission_claims) < ${MAX_CLAIMS}
    ON CONFLICT (request_key) DO NOTHING
  `).run(requestKey, pinId, now).changes === 1;
}

function exactSession(agent: AgentReadback, scope: Scope): boolean {
  return agent.id === scope.agentId && agent.workspaceId === scope.workspaceId &&
    agent.archivedAt == null && agent.status !== "closed" && agent.status !== "error" &&
    agent.provider === scope.provider && agent.persistence?.provider === scope.provider &&
    agent.persistence.sessionId === scope.sessionId && agent.runtimeInfo?.provider === scope.provider &&
    agent.runtimeInfo.sessionId === scope.sessionId;
}

function exactAction(request: Request, response: Rule["response"]): boolean {
  if (request.kind !== "tool" || request.provider !== PROVIDER) return false;
  const matches = request.actions?.filter((action) => action.id === response.selectedActionId) ?? [];
  if (matches.length !== 1 || matches[0]!.behavior !== response.behavior) return false;
  const action = matches[0]!;
  return response.behavior === "deny" || (action.variant !== "danger" && action.intent === undefined);
}

export const PINNED_DISPOSITION_MODE_EVENT = "kontor.pinned-disposition.mode";
export const PINNED_DISPOSITION_EVENT = "kontor.pinned-disposition.result";

type Options = {
  /** Defaults to the daemon's existing Paseo home. Test callers use a disposable directory. */
  home?: string;
  now?: () => number;
  confirmMs?: number;
  log?: (line: string) => void;
};

type Outcome = "unknown" | "missing" | "mismatched" | "ineligible" | "uncertain" | "stale" | "answered";

function createApplier(client: Pick<PaseoApi, "agents">, db: DatabaseSync, readPins: () => PinRead, now: () => number, confirmMs: number) {
  return async ({ agent, request }: PermissionObservation, signal: AbortSignal): Promise<{ outcome: Outcome; pinId: string | null }> => {
    if (signal.aborted || request.kind !== "tool" || request.provider !== PROVIDER ||
        agent.provider !== PROVIDER || !key.safeParse(request.id).success) {
      return { outcome: "ineligible", pinId: null };
    }
    const requestHash = questionRequestHash(request);
    const observed = readPins().pins.filter((pin) =>
      pin.scope.agentId === agent.id && pin.scope.workspaceId === agent.workspaceId && pin.requestHash === requestHash,
    );
    if (observed.length === 0) return { outcome: "unknown", pinId: null };

    const handle = client.agents.ref(agent.id);
    const refresh = (ms: number) => bounded(handle.refresh(), ms, signal);
    const snapshot = await refresh(DEFAULT_LABEL_READ_TIMEOUT_MS);
    if (!snapshot) return { outcome: "uncertain", pinId: null };
    const current = snapshot.agent;
    const pin = observed.find((candidate) =>
      handle.address.serverId === candidate.scope.serverId && handle.address.agentId === candidate.scope.agentId &&
      exactSession(current, candidate.scope),
    );
    if (!pin) return { outcome: "mismatched", pinId: null };
    const result = (outcome: Outcome) => ({ outcome, pinId: pin.id });
    if (!Array.isArray(current.pendingPermissions)) return result("uncertain");
    const matching = current.pendingPermissions.filter((entry) => entry.id === request.id);
    if (matching.length === 0) return result("missing");
    if (matching.length !== 1 || questionRequestHash(matching[0]!) !== requestHash ||
        matching[0]!.provider !== request.provider) return result("mismatched");
    if (!exactAction(matching[0]!, pin.response)) return result("ineligible");

    // Key by the provider session and request, even if the operator later edits the rule or the workspace moves.
    const requestKey = hash([pin.scope.serverId, pin.scope.provider, pin.scope.sessionId, request.id]);
    if (signal.aborted || expired(pin, now())) return result("stale");
    if (!claim(db, requestKey, pin.id, now())) {
      const prior = db.prepare("SELECT state FROM permission_claims WHERE request_key = ?").get(requestKey);
      return result(prior?.state === "confirmed" ? "stale" : "uncertain");
    }
    if (!readPins().pins.some((latest) => latest.id === pin.id) || signal.aborted || expired(pin, now())) {
      return result("stale");
    }

    const sent = await bounded(
      handle.respondToPermission({ requestId: request.id, response: pin.response }).then(() => true),
      DEFAULT_LABEL_READ_TIMEOUT_MS,
      signal,
    );
    if (!sent) return result("uncertain");

    const deadline = performance.now() + confirmMs;
    do {
      if (signal.aborted) break;
      const after = await refresh(Math.max(1, Math.min(DEFAULT_LABEL_READ_TIMEOUT_MS, deadline - performance.now())));
      if (!signal.aborted && after && exactSession(after.agent, pin.scope) &&
          Array.isArray(after.agent.pendingPermissions) &&
          !after.agent.pendingPermissions.some((entry) => entry.id === request.id)) {
        db.prepare("UPDATE permission_claims SET state = 'confirmed' WHERE request_key = ?").run(requestKey);
        return result("answered");
      }
      const remaining = deadline - performance.now();
      if (remaining <= 0) break;
      await new Promise<void>((resolve) => setTimeout(resolve, Math.min(QUESTION_POLL_MS, remaining)));
    } while (performance.now() < deadline);
    return result("uncertain");
  };
}

/** A valid initial pin opts in to the hook. Each observation and send reads the operator file again. */
export function contributePinnedPermissionDisposition(server: PluginServerContext, options: Options = {}): () => void {
  const { home = dirname(readConfig().paseoWorktreesRoot), now = Date.now, confirmMs = QUESTION_CONFIRM_MS, log = console.log } = options;
  const mode = (status: PinRead["status"] | "storage-unavailable", pins = 0) =>
    log(JSON.stringify({ event: PINNED_DISPOSITION_MODE_EVENT, status, pins, registered: status === "enabled" }));
  const inactive = () => {};
  let db: DatabaseSync | undefined;
  try {
    if (!isAbsolute(home)) throw new Error("An absolute Paseo home is required.");
    const root = realpathSync(home);
    const file = join(root, "plugin-config", "kontor", "pinned-permission-dispositions.json");
    const readPins = (): PinRead => {
      const directory = dirname(file);
      try {
        for (const path of [dirname(directory), directory]) {
          const info = lstatSync(path);
          if (!info.isDirectory() || !owner(info, 0o022)) return { status: "invalid", pins: [] };
        }
      } catch (error) {
        return { status: (error as NodeJS.ErrnoException).code === "ENOENT" ? "absent" : "invalid", pins: [] };
      }
      return readPinnedDispositions(file, now());
    };
    const initial = readPins();
    if (initial.status !== "enabled") {
      if (initial.status !== "absent") mode(initial.status);
      return inactive;
    }
    const ledger = openClaims(root);
    db = ledger;
    const stop = server.addHook("agent.permission.before", async (event, context) => {
      const outcome = await createApplier(context.paseo, ledger, readPins, now, confirmMs)(event, context.signal)
        .catch(() => ({ outcome: "uncertain", pinId: null }));
      if (outcome.outcome !== "unknown") {
        log(JSON.stringify({ event: PINNED_DISPOSITION_EVENT, agentId: event.agent.id, requestId: event.request.id, ...outcome }));
      }
    });
    mode("enabled", initial.pins.length);
    return () => { stop(); ledger.close(); };
  } catch {
    db?.close();
    mode("storage-unavailable");
    return inactive;
  }
}

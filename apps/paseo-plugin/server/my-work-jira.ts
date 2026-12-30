/**
 * My work's private Jira pairing: one subscription, one short-lived code, one terminal helper.
 *
 * Connect opens a subscription; this module answers it with a random code and listens on
 * `<dir>/<tag>.sock`, where `<dir>` is this user's own 0700 directory (`KONTOR_MY_WORK_DIR`, else
 * `kontor-my-work-<uid>` under the temporary directory) and `<tag>` is the code's first group. The
 * person runs `scripts/connect-my-work.py` in their own terminal, which verifies their Jira account
 * through their asma-cli context and types the code. The exchange, one JSON line each:
 *
 *   helper `pair {code}` → `challenge {words}` (and My work shows the same words) →
 *   helper `confirm` | `cancel` → `bound` → helper `identity {...}` → `view {...}` | `status {...}`.
 *
 * Nothing about the account reaches this plugin before `confirm`. The code is single use: the first
 * right code closes the listener, three wrong ones refuse the pairing, and it expires unbound after
 * two minutes. State lives in this closure only; abort, a closed socket or any message outside the
 * expected one ends the pairing and closes the socket, which stops the helper and its reader. So does
 * `no_access`: Jira refused the account or project, or the connection no longer reads as the person
 * who confirmed, and nothing is read or shown again on this pairing. A new subscription, including
 * Paseo's re-subscribe after a reconnect, starts unbound with a new code.
 *
 * The reader reads once when the pairing starts and again only when the person presses Enter in that terminal: nothing
 * here asks it to, and nothing reads on a timer. Every complete read replaces the view, removals and an empty list
 * included. Each connected update is also mirrored into this connection's private generated file
 * (`my-work-workstreams-file.ts`), which the end of the pairing removes.
 *
 * A view carries the reader's own deadline (`expiresAtMs`, Unix milliseconds on this machine's
 * clock, counted from the sweep that verified it), so a slow or buffered relay never extends it.
 * A view already past it, or claiming more than the stale window from now (a bad time or a clock
 * step), is refused and shows as expired; the expiry timer runs on the monotonic clock. "Now" is
 * the latest time this pairing's clock readings vouch for: both clocks are read before the reader
 * can start, at every line and again just before a view is published, and the highest
 * wall-minus-monotonic offset, carried on the monotonic clock, never runs backward. A wall clock
 * found behind that by more than the tolerance, a monotonic clock that regresses, or a clock that
 * reads as no number leaves this pairing's timing untrusted for good: every later view is refused,
 * since a read made before a step may still be in flight, while status lines still apply.
 *
 * A wall clock can also move and return between two lines, unseen here, while the reader sweeps.
 * So a view must also carry `expiresAfterStartMs`, the same deadline in milliseconds of the
 * reader's monotonic clock since its `start`. This side reads its own origin just before sending
 * `bound`, which the helper waits for before it starts the reader, so counting that deadline from
 * here never ends later than the reader's own. A view is shown for the earlier of the two
 * deadlines, and its timer, panel and file all use that earlier one. A view without the field is a
 * broken message.
 * Node has no peer-credential check, so the directory's owner and mode are the channel's boundary.
 */
import { randomInt, timingSafeEqual } from "node:crypto";
import { chmodSync, lstatSync, mkdirSync } from "node:fs";
import { createServer, type Socket } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { z } from "zod";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { MAX_VIEW_KEYS, WORKSTREAM_KEY, myWorkJira, myWorkJiraIdentitySchema, type MyWorkJiraEvent, type MyWorkJiraIdentity } from "../shared/my-work-jira";
import { generatedWorkstreams, myWorkHome, type GeneratedWorkstreams } from "./my-work-workstreams-file";

/** Crockford base32, the alphabet the helper normalizes a typed code to. */
const ALPHABET = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";
export const PAIRING_MS = 120_000;
export const MAX_ATTEMPTS = 3;
const MAX_LINE = 64 * 1024;
/** After both sides confirmed: the largest complete view, 5,000 keys of 128 characters quoted with commas, is 655,000 bytes. */
const MAX_VIEW_LINE = 1024 * 1024;
/** The reader's stale-permission window bounds a view; a claim beyond it is refused, never shortened into one. */
export const MAX_VALID_MS = 300_000;
/** How far the wall clock may fall behind this pairing's earlier readings (slewing, rounding) before it counts as stepped back. */
export const CLOCK_TOLERANCE_MS = 1_000;

const count = z.number().int().nonnegative();
const pairMessage = z.object({ type: z.literal("pair"), code: z.string().max(64) }).strict();
const answerMessage = z.object({ type: z.enum(["confirm", "cancel"]) }).strict();
const identityMessage = myWorkJiraIdentitySchema.extend({ type: z.literal("identity") }).strict();
const liveMessage = z.discriminatedUnion("type", [
  z.object({
    type: z.literal("view"),
    workstreams: z.array(z.string().regex(WORKSTREAM_KEY)).max(MAX_VIEW_KEYS),
    unlabelled: count,
    conflicting: count,
    invalid: count,
    expiresAtMs: z.number().int().nonnegative(),
    expiresAfterStartMs: z.number().int().nonnegative(),
  }).strict(),
  z.object({ type: z.literal("status"), state: z.enum(["pending", "no_access", "unavailable"]) }).strict(),
]);

export function channelDirectory(env: NodeJS.ProcessEnv = process.env): string {
  return env.KONTOR_MY_WORK_DIR?.trim() || join(tmpdir(), `kontor-my-work-${process.getuid?.() ?? "unknown"}`);
}

/** This user's own directory, created 0700 when absent; a link, another owner or a shared mode is refused. */
function privateDirectory(path: string): boolean {
  try {
    mkdirSync(path, { mode: 0o700 });
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== "EEXIST") return false;
  }
  const info = lstatSync(path, { throwIfNoEntry: false });
  return !!info && info.isDirectory() && info.uid === process.getuid?.() && (info.mode & 0o077) === 0;
}

const pick = (length: number) => Array.from({ length }, () => ALPHABET[randomInt(ALPHABET.length)]).join("");
const digits = () => String(randomInt(1000)).padStart(3, "0");

function same(left: string, right: string): boolean {
  const a = Buffer.from(left);
  const b = Buffer.from(right);
  return a.length === b.length && timingSafeEqual(a, b);
}

export interface PairingContext {
  push(event: MyWorkJiraEvent): unknown;
  signal: AbortSignal;
}

export interface PairingOptions {
  directory?: string;
  pairingMs?: number;
  now?: () => number;
  /** Elapsed milliseconds on a clock nobody sets, `performance.now` by default; tests pass their own. */
  monotonic?: () => number;
  /** `<PASEO_HOME>` for the generated file; tests pass a temporary one. */
  stateHome?: string;
}

/** Serves one subscription's pairing until its signal aborts or the pairing ends. */
export function pairMyWorkJira({ push, signal }: PairingContext, options: PairingOptions = {}): void {
  const directory = options.directory ?? channelDirectory();
  const now = options.now ?? Date.now;
  const monotonic = options.monotonic ?? (() => performance.now());
  /** The last monotonic reading and the highest wall-minus-monotonic offset, both first read before the reader can start. */
  let last = monotonic();
  let offset = now() - last;
  /** Set for good once a clock reads as no number, the monotonic one regresses, or the wall clock steps back. */
  let untrusted = !Number.isFinite(offset);
  /** The monotonic reading just before `bound`, never moved: the reader starts after it, so its expiries counted from here end no later. */
  let origin = Number.NaN;
  /** A push to a closed or aborted subscription fails; that failure ends the pairing, never the worker. */
  const deliver = (event: MyWorkJiraEvent, failed: () => void): void => {
    if (signal.aborted) return;
    try {
      Promise.resolve(push(event)).catch(failed);
    } catch {
      failed();
    }
  };
  if (signal.aborted) return;
  if (!privateDirectory(directory)) {
    deliver({ state: "unavailable" }, () => undefined);
    return;
  }
  const tag = pick(4);
  const code = `${tag}-${pick(4)}-${pick(4)}`;
  const path = join(directory, `${tag}.sock`);
  let peer: Socket | null = null;
  let stage: "pair" | "confirm" | "identity" | "live" = "pair";
  let attempts = 0;
  let over = false;
  let identity: MyWorkJiraIdentity | null = null;
  let viewTimer: NodeJS.Timeout | undefined;
  /** Opened at the first connected update, after it was pushed; `null` when this host offers no place for it. */
  let generated: GeneratedWorkstreams | null | undefined;
  const listener = createServer(accept);
  const pairingTimer = setTimeout(() => end("expired"), options.pairingMs ?? PAIRING_MS);

  /** Release every live resource of this subscription, whether a pairing started or not. */
  function teardown(): void {
    identity = null;
    clearTimeout(pairingTimer);
    clearTimeout(viewTimer);
    if (listener.listening) listener.close();
    peer?.destroy();
    peer = null;
  }

  function removeGenerated(): void {
    const file = generated;
    generated = null;
    file?.remove();
  }

  function end(reason: "expired" | "refused" | "cancelled" | "disconnected" | "invalid" | "revoked"): void {
    if (over) return;
    over = true;
    teardown();
    emit({ state: "ended", reason });
    // The optional file goes last: the pairing has already ended, whatever the disk does.
    removeGenerated();
  }

  function emit(event: MyWorkJiraEvent): void {
    deliver(event, () => end("disconnected"));
  }

  function send(message: object): void {
    peer?.write(`${JSON.stringify(message)}\n`);
  }

  function connected(status: "refreshing" | "ready" | "unavailable" | "expired", view: { workstreams: string[]; unlabelled: number; conflicting: number; invalid: number; expiresAt: string } | null): void {
    if (!identity || over) return;
    emit({ state: "connected", identity, status, view });
    // Optional and never throwing: My work's own view and its deadlines are already set when the disk is touched.
    if (over) return;
    if (generated === undefined) generated = generatedWorkstreams(options.stateHome ?? myWorkHome(), identity, now);
    generated?.update(status, view);
  }

  function refuse(socket: Socket): void {
    socket.destroy();
    if (peer === socket) peer = null;
    attempts += 1;
    if (attempts >= MAX_ATTEMPTS) end("refused");
  }

  /** Reads both clocks: the wall time, the monotonic one and the latest time this pairing's readings vouch for, NaN for good once untrusted. */
  function sample(): { at: number; mono: number; latest: number } {
    const at = now();
    const mono = monotonic();
    const current = at - mono;
    if (!Number.isFinite(current) || mono < last || offset - current > CLOCK_TOLERANCE_MS) untrusted = true;
    last = mono;
    offset = Math.max(offset, current);
    return { at, mono, latest: untrusted ? Number.NaN : mono + offset };
  }

  function handle(socket: Socket, line: string): void {
    sample(); // every line: a regressing or stepped clock is caught where it happens, not only on a view
    let message: unknown;
    try {
      message = JSON.parse(line);
    } catch {
      message = undefined;
    }
    if (stage === "pair") {
      const pair = pairMessage.safeParse(message);
      if (!pair.success || !same(pair.data.code, code)) return refuse(socket);
      listener.close(); // single use: nobody else reaches this subscription, and the socket file goes
      stage = "confirm";
      const words = `${digits()} ${digits()}`;
      send({ type: "challenge", words });
      emit({ state: "confirming", words });
      return;
    }
    if (stage === "confirm") {
      const answer = answerMessage.safeParse(message);
      if (!answer.success) return end("invalid");
      if (answer.data.type === "cancel") return end("cancelled");
      clearTimeout(pairingTimer);
      stage = "identity";
      origin = sample().mono;
      send({ type: "bound" });
      return;
    }
    if (stage === "identity") {
      const reported = identityMessage.safeParse(message);
      if (!reported.success) return end("invalid");
      const { type: _type, ...rest } = reported.data;
      identity = rest;
      stage = "live";
      connected("refreshing", null);
      return;
    }
    const live = liveMessage.safeParse(message);
    if (!live.success) return end("invalid");
    clearTimeout(viewTimer);
    if (live.data.type === "status") {
      // Confirmed loss of access is final for this pairing; a rate limit or an outage is not.
      if (live.data.state === "no_access") return end("revoked");
      connected(live.data.state === "pending" ? "refreshing" : "unavailable", null);
      return;
    }
    const { workstreams, unlabelled, conflicting, invalid, expiresAtMs, expiresAfterStartMs } = live.data;
    // Read again after parsing, just before publishing. Neither deadline is restarted on arrival: the wall one counts down from
    // the latest vouched-for time, the monotonic one from just before `bound`. The earlier wins, in whole milliseconds; refused
    // when it has passed, when either claims more than any view may live, or when timing is untrusted.
    const { at, mono, latest } = sample();
    const left = expiresAfterStartMs - (mono - origin);
    const remaining = Math.floor(Math.min(expiresAtMs - latest, left));
    if (!(remaining > 0 && expiresAtMs - at <= MAX_VALID_MS && left <= MAX_VALID_MS)) return connected("expired", null);
    // An expired view is denied, never shown as current: its timer runs before anything else, and the deadline My work and the
    // file show is the same one on this wall clock, never later than the reader's.
    viewTimer = setTimeout(() => connected("expired", null), remaining);
    connected("ready", { workstreams: [...new Set(workstreams)].sort(), unlabelled, conflicting, invalid, expiresAt: new Date(at + remaining).toISOString() });
  }

  function oversized(socket: Socket): void {
    if (stage === "pair") refuse(socket);
    else end("invalid");
  }

  function accept(socket: Socket): void {
    if (over || peer || stage !== "pair") {
      socket.destroy();
      return;
    }
    peer = socket;
    let buffer = "";
    socket.setEncoding("utf8");
    socket.on("data", (chunk: string) => {
      buffer += chunk;
      let index: number;
      while (!over && peer === socket && (index = buffer.indexOf("\n")) >= 0) {
        if (index > (stage === "live" ? MAX_VIEW_LINE : MAX_LINE)) return oversized(socket);
        const line = buffer.slice(0, index);
        buffer = buffer.slice(index + 1);
        handle(socket, line);
      }
      if (!over && peer === socket && buffer.length > (stage === "live" ? MAX_VIEW_LINE : MAX_LINE)) oversized(socket);
    });
    socket.on("error", () => socket.destroy());
    socket.on("close", () => {
      if (peer !== socket) return;
      if (stage === "pair") refuse(socket);
      else end("disconnected");
    });
  }

  signal.addEventListener("abort", () => end("disconnected"), { once: true });
  function unavailable(): void {
    if (over) return;
    over = true;
    teardown();
    removeGenerated();
    deliver({ state: "unavailable" }, () => undefined);
  }

  listener.on("error", unavailable);
  listener.listen(path, () => {
    if (over) return void listener.close();
    try {
      chmodSync(path, 0o600);
    } catch {
      return unavailable();
    }
    emit({ state: "pairing", code, expiresAt: new Date(now() + (options.pairingMs ?? PAIRING_MS)).toISOString() });
  });
}

export function contributeMyWorkJira(server: PluginServerContext, options: PairingOptions = {}): void {
  server.handle(myWorkJira, (_input, context) => pairMyWorkJira(context, options));
}

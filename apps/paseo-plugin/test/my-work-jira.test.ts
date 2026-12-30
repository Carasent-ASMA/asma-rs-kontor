import { readdirSync, readFileSync } from "node:fs";
import { chmod, lstat, mkdir, mkdtemp, readdir, readFile, rename, rm, symlink, writeFile } from "node:fs/promises";
import { connect, type Socket } from "node:net";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { afterAll, describe, expect, it, vi } from "vitest";
import { parse } from "yaml";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { CLOCK_TOLERANCE_MS, MAX_ATTEMPTS, MAX_VALID_MS, contributeMyWorkJira, pairMyWorkJira, type PairingContext } from "../server/my-work-jira";
import { WORKSTREAMS_FORMAT } from "../server/my-work-workstreams-file";
import { MAX_VIEW_KEYS, myWorkJiraEventSchema, type MyWorkJiraEvent } from "../shared/my-work-jira";

const temporary: string[] = [];
afterAll(() => Promise.all(temporary.map((directory) => rm(directory, { recursive: true, force: true }))));

const IDENTITY = {
  site: "site.example",
  cloudId: "0b6f9c1e-0000-4000-8000-000000000001",
  accountId: "557058:synthetic-account",
  displayName: "Synthetic Person",
  project: { id: "10001", key: "SYN", name: "Synthetic" },
};

async function channel(): Promise<string> {
  const root = await mkdtemp(join(tmpdir(), "my-work-jira-"));
  temporary.push(root);
  const directory = join(root, "channel");
  await mkdir(directory, { mode: 0o700 });
  // Every pairing in this file writes its generated file under this synthetic home, never a real one.
  await mkdir(join(root, "home"), { mode: 0o700 });
  return directory;
}

/** One subscription: its pushed events, validated as the client would read them, and its abort. */
interface SubscribeOptions { pairingMs?: number; now?: () => number; monotonic?: () => number; failAt?: MyWorkJiraEvent["state"]; failHow?: "reject" | "throw"; aborted?: boolean; stateHome?: string; serve?: (context: PairingContext) => void }

function subscribe(directory: string, options: SubscribeOptions = {}) {
  const events: MyWorkJiraEvent[] = [];
  const waiters: Array<() => void> = [];
  const controller = new AbortController();
  if (options.aborted) controller.abort();
  const context: PairingContext = {
    push: (event) => {
      events.push(myWorkJiraEventSchema.parse(event));
      waiters.splice(0).forEach((wake) => wake());
      // A closed subscription: the SDK's push rejects (or a host throws) once the subscriber is gone.
      if (event.state === options.failAt) {
        if (options.failHow === "throw") throw new Error("subscription closed");
        return Promise.reject(new Error("subscription closed"));
      }
      return Promise.resolve();
    },
    signal: controller.signal,
  };
  if (options.serve) options.serve(context);
  else pairMyWorkJira(context, { directory, pairingMs: options.pairingMs, now: options.now, monotonic: options.monotonic, stateHome: options.stateHome ?? join(dirname(directory), "home") });
  const next = async (predicate: (event: MyWorkJiraEvent) => boolean): Promise<MyWorkJiraEvent> => {
    for (;;) {
      const found = events.find(predicate);
      if (found) return found;
      await new Promise<void>((wake) => waiters.push(wake));
    }
  };
  const pairing = async () => {
    const event = await next((candidate) => candidate.state === "pairing");
    if (event.state !== "pairing") throw new Error("no pairing");
    return { code: event.code, path: join(directory, `${event.code.slice(0, 4)}.sock`) };
  };
  return { events, next, pairing, abort: () => controller.abort() };
}

/** The terminal helper's side of the socket. */
async function helper(path: string) {
  const socket: Socket = connect(path);
  await new Promise<void>((resolve, reject) => socket.once("connect", resolve).once("error", reject));
  socket.setEncoding("utf8");
  let buffer = "";
  const lines: string[] = [];
  let closed = false;
  const waiters: Array<() => void> = [];
  socket.on("data", (chunk: string) => {
    buffer += chunk;
    let index: number;
    while ((index = buffer.indexOf("\n")) >= 0) {
      lines.push(buffer.slice(0, index));
      buffer = buffer.slice(index + 1);
    }
    waiters.splice(0).forEach((wake) => wake());
  });
  socket.on("close", () => { closed = true; waiters.splice(0).forEach((wake) => wake()); });
  socket.on("error", () => undefined);
  const receive = async (): Promise<Record<string, unknown> | null> => {
    for (;;) {
      const line = lines.shift();
      if (line !== undefined) return JSON.parse(line) as Record<string, unknown>;
      if (closed) return null;
      await new Promise<void>((wake) => waiters.push(wake));
    }
  };
  const gone = async () => { while (!closed) await new Promise<void>((wake) => waiters.push(wake)); };
  return { send: (message: object) => socket.write(`${JSON.stringify(message)}\n`), raw: (text: string) => socket.write(text), receive, gone, end: () => socket.end() };
}

async function bind(directory: string, options: SubscribeOptions = {}) {
  const subscription = subscribe(directory, options);
  const { code, path } = await subscription.pairing();
  const terminal = await helper(path);
  terminal.send({ type: "pair", code });
  const challenge = await terminal.receive();
  terminal.send({ type: "confirm" });
  expect(await terminal.receive()).toEqual({ type: "bound" });
  terminal.send({ type: "identity", ...IDENTITY });
  await subscription.next((event) => event.state === "connected");
  return { subscription, terminal, challenge, path };
}

const refused = (path: string) => new Promise<boolean>((resolve) => {
  const socket = connect(path);
  socket.once("connect", () => { socket.destroy(); resolve(false); });
  socket.once("error", () => resolve(true));
});

describe("My work Jira pairing", () => {
  it("shows the same number on both sides and reveals the account only after the terminal confirms", async () => {
    const directory = await channel();
    const subscription = subscribe(directory);
    const { code, path } = await subscription.pairing();
    expect(code).toMatch(/^[0-9A-HJKMNP-TV-Z]{4}(-[0-9A-HJKMNP-TV-Z]{4}){2}$/);
    expect((await lstat(path)).mode & 0o777).toBe(0o600);
    const terminal = await helper(path);
    terminal.send({ type: "pair", code });
    const challenge = await terminal.receive();
    const confirming = await subscription.next((event) => event.state === "confirming");
    expect(challenge).toEqual({ type: "challenge", words: expect.stringMatching(/^[0-9]{3} [0-9]{3}$/) });
    expect(confirming).toEqual({ state: "confirming", words: challenge?.words });
    // Before the terminal's confirmation only pairing metadata exists on this side.
    expect(JSON.stringify(subscription.events)).not.toMatch(/account|site|project|displayName/);
    terminal.send({ type: "confirm" });
    expect(await terminal.receive()).toEqual({ type: "bound" });
    terminal.send({ type: "identity", ...IDENTITY });
    expect(await subscription.next((event) => event.state === "connected")).toEqual({ state: "connected", identity: IDENTITY, status: "refreshing", view: null });
    terminal.send({ type: "view", workstreams: ["beta", "alpha", "alpha"], unlabelled: 1, conflicting: 0, invalid: 2, expiresAtMs: Date.now() + 60_000, expiresAfterStartMs: MAX_VALID_MS });
    const ready = await subscription.next((event) => event.state === "connected" && event.status === "ready");
    expect(ready.state === "connected" && ready.view).toMatchObject({ workstreams: ["alpha", "beta"], unlabelled: 1, conflicting: 0, invalid: 2 });
    // Used once: the listener is gone, so the same code cannot pair a second terminal.
    expect(await refused(path)).toBe(true);
    subscription.abort();
    await terminal.gone();
  });

  it("refuses an identity or a view before both sides confirmed", async () => {
    const directory = await channel();
    for (const early of [{ type: "identity", ...IDENTITY }, { type: "view", workstreams: [], unlabelled: 0, conflicting: 0, invalid: 0, expiresAtMs: Date.now() + 1000, expiresAfterStartMs: MAX_VALID_MS }]) {
      const subscription = subscribe(directory);
      const { code, path } = await subscription.pairing();
      const terminal = await helper(path);
      terminal.send({ type: "pair", code });
      await terminal.receive();
      terminal.send(early);
      expect(await subscription.next((event) => event.state === "ended")).toEqual({ state: "ended", reason: "invalid" });
      await terminal.gone();
      expect(subscription.events.some((event) => event.state === "connected")).toBe(false);
    }
  });

  it("counts wrong codes and refuses the pairing after the limit", async () => {
    const directory = await channel();
    const subscription = subscribe(directory);
    const { code, path } = await subscription.pairing();
    const wrong = `${code.slice(0, 10)}${code[10] === "0" ? "1" : "0"}${code.slice(11)}`;
    for (let attempt = 1; attempt <= MAX_ATTEMPTS; attempt += 1) {
      const terminal = await helper(path);
      terminal.send(attempt === 2 ? { type: "pair", code, extra: true } : { type: "pair", code: wrong });
      expect(await terminal.receive()).toBeNull();
    }
    expect(await subscription.next((event) => event.state === "ended")).toEqual({ state: "ended", reason: "refused" });
    expect(await refused(path)).toBe(true);
  });

  it("expires an unbound code", async () => {
    const directory = await channel();
    const subscription = subscribe(directory, { pairingMs: 50 });
    const { path } = await subscription.pairing();
    expect(await subscription.next((event) => event.state === "ended")).toEqual({ state: "ended", reason: "expired" });
    expect(await refused(path)).toBe(true);
  });

  it("keeps two subscribers' codes, channels and views apart", async () => {
    const directory = await channel();
    const first = subscribe(directory);
    const second = subscribe(directory);
    const one = await first.pairing();
    const two = await second.pairing();
    expect(one.code).not.toBe(two.code);
    // The first code at the second channel is a wrong code there, never a way into the first.
    const crossed = await helper(two.path);
    crossed.send({ type: "pair", code: one.code });
    expect(await crossed.receive()).toBeNull();
    const terminal = await helper(one.path);
    terminal.send({ type: "pair", code: one.code });
    await terminal.receive();
    terminal.send({ type: "confirm" });
    await terminal.receive();
    terminal.send({ type: "identity", ...IDENTITY });
    terminal.send({ type: "view", workstreams: ["alpha"], unlabelled: 0, conflicting: 0, invalid: 0, expiresAtMs: Date.now() + 60_000, expiresAfterStartMs: MAX_VALID_MS });
    await first.next((event) => event.state === "connected" && event.status === "ready");
    expect(second.events.map((event) => event.state)).toEqual(["pairing"]);
    first.abort();
    second.abort();
  });

  it("denies an expired view, keeps the pairing through an outage or an empty read, and ends on a malformed view", async () => {
    const { subscription, terminal } = await bind(await channel());
    terminal.send({ type: "view", workstreams: ["alpha"], unlabelled: 0, conflicting: 0, invalid: 0, expiresAtMs: Date.now() + 30, expiresAfterStartMs: MAX_VALID_MS });
    await subscription.next((event) => event.state === "connected" && event.status === "ready");
    expect(await subscription.next((event) => event.state === "connected" && event.status === "expired")).toMatchObject({ view: null });
    // A rate limit or an outage, a pending read and an empty project are not a loss of access.
    terminal.send({ type: "status", state: "unavailable" });
    expect(await subscription.next((event) => event.state === "connected" && event.status === "unavailable")).toMatchObject({ view: null });
    terminal.send({ type: "status", state: "pending" });
    await subscription.next((event) => event.state === "connected" && event.status === "refreshing" && subscription.events.indexOf(event) > 2);
    terminal.send({ type: "view", workstreams: [], unlabelled: 0, conflicting: 0, invalid: 0, expiresAtMs: Date.now() + 60_000, expiresAfterStartMs: MAX_VALID_MS });
    expect(await subscription.next((event) => event.state === "connected" && event.status === "ready" && event.view?.workstreams.length === 0)).toBeTruthy();
    terminal.send({ type: "view", workstreams: ["Not A Key"], unlabelled: 0, conflicting: 0, invalid: 0, expiresAtMs: Date.now() + 60_000, expiresAfterStartMs: MAX_VALID_MS });
    expect(await subscription.next((event) => event.state === "ended")).toEqual({ state: "ended", reason: "invalid" });
    expect(subscription.events.filter((event) => event.state === "ended")).toHaveLength(1);
    await terminal.gone();
  });

  it("keeps the reader's own deadline through a delayed or buffered relay and a stepped clock", async () => {
    let clock = Date.now();
    let mono = 0;
    const deadline = clock + 60_000;
    // Delivered 59.95 s late: the deadline as sent, and the expiry 50 ms later, never a fresh minute.
    const late = await bind(await channel(), { now: () => clock, monotonic: () => mono });
    clock = deadline - 50;
    mono += 59_950;
    late.terminal.send({ type: "view", workstreams: ["alpha"], unlabelled: 0, conflicting: 0, invalid: 0, expiresAtMs: deadline, expiresAfterStartMs: 60_000 });
    const ready = await late.subscription.next((event) => event.state === "connected" && event.status === "ready");
    expect(ready.state === "connected" && ready.view?.expiresAt).toBe(new Date(deadline).toISOString());
    const started = performance.now();
    await late.subscription.next((event) => event.state === "connected" && event.status === "expired");
    expect(performance.now() - started).toBeLessThan(1_000);
    // A wall-clock step after arrival moves nothing: the expiry timer is monotonic.
    late.terminal.send({ type: "view", workstreams: ["beta"], unlabelled: 0, conflicting: 0, invalid: 0, expiresAtMs: clock + 80, expiresAfterStartMs: mono + 80 });
    await late.subscription.next((event) => event.state === "connected" && event.status === "ready" && event.view?.workstreams[0] === "beta");
    const seen = late.subscription.events.length;
    clock -= 3_600_000;
    await late.subscription.next((event) => event.state === "connected" && event.status === "expired" && late.subscription.events.indexOf(event) >= seen);
    late.subscription.abort();

    for (const [reason, at, expiresAtMs] of [
      ["buffered past its deadline", deadline + 1, deadline],
      ["exactly at its deadline", deadline, deadline],
      ["this clock stepped back an hour", deadline - 3_600_000, deadline],
      ["further ahead than the stale window", deadline - 60_000, deadline - 60_000 + MAX_VALID_MS + 1],
      ["the epoch", deadline, 0],
    ] as const) {
      clock = at;
      const bound = await bind(await channel(), { now: () => clock, monotonic: () => mono });
      bound.terminal.send({ type: "view", workstreams: ["alpha"], unlabelled: 0, conflicting: 0, invalid: 0, expiresAtMs, expiresAfterStartMs: MAX_VALID_MS });
      expect(await bound.subscription.next((event) => event.state === "connected" && event.status === "expired"), reason).toMatchObject({ view: null });
      expect(bound.subscription.events.some((event) => event.state === "connected" && event.status === "ready"), reason).toBe(false);
      expect(JSON.stringify(bound.subscription.events), reason).not.toContain("alpha");
      bound.subscription.abort();
    }
    // At the stale window exactly: shown, until then and no longer.
    clock = Date.now();
    const edge = await bind(await channel(), { now: () => clock, monotonic: () => mono });
    edge.terminal.send({ type: "view", workstreams: ["alpha"], unlabelled: 0, conflicting: 0, invalid: 0, expiresAtMs: clock + MAX_VALID_MS, expiresAfterStartMs: MAX_VALID_MS });
    const shown = await edge.subscription.next((event) => event.state === "connected" && event.status === "ready");
    expect(shown.state === "connected" && shown.view?.expiresAt).toBe(new Date(clock + MAX_VALID_MS).toISOString());
    edge.subscription.abort();
    // A time that is not a whole non-negative number of milliseconds is a broken message.
    for (const expiresAtMs of [-1, 1.5, "2026-10-25T10:00:00Z", null]) {
      const broken = await bind(await channel());
      broken.terminal.send({ type: "view", workstreams: ["alpha"], unlabelled: 0, conflicting: 0, invalid: 0, expiresAtMs, expiresAfterStartMs: MAX_VALID_MS });
      expect(await broken.subscription.next((event) => event.state === "ended")).toEqual({ state: "ended", reason: "invalid" });
    }
  });

  it("ends for good when Jira refuses access, ignores the terminal after it, and pairs again only from scratch", async () => {
    const directory = await channel();
    const { subscription, terminal, path } = await bind(directory);
    terminal.send({ type: "view", workstreams: ["alpha"], unlabelled: 0, conflicting: 0, invalid: 0, expiresAtMs: Date.now() + 60_000, expiresAfterStartMs: MAX_VALID_MS });
    await subscription.next((event) => event.state === "connected" && event.status === "ready");
    terminal.send({ type: "status", state: "no_access" });
    // Late lines already in flight behind the refusal.
    terminal.send({ type: "view", workstreams: ["beta"], unlabelled: 0, conflicting: 0, invalid: 0, expiresAtMs: Date.now() + 60_000, expiresAfterStartMs: MAX_VALID_MS });
    terminal.send({ type: "status", state: "unavailable" });
    expect(await subscription.next((event) => event.state === "ended")).toEqual({ state: "ended", reason: "revoked" });
    await terminal.gone();
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(subscription.events.at(-1)).toEqual({ state: "ended", reason: "revoked" });
    expect(JSON.stringify(subscription.events)).not.toContain("beta");
    expect(await refused(path)).toBe(true);
    // A re-subscribe has a new code; nothing of the old pairing opens it.
    const again = subscribe(directory);
    const fresh = await again.pairing();
    expect(again.events.map((event) => event.state)).toEqual(["pairing"]);
    const old = await helper(fresh.path);
    old.send({ type: "identity", ...IDENTITY });
    expect(await old.receive()).toBeNull();
    expect(again.events.map((event) => event.state)).toEqual(["pairing"]);
    again.abort();
  });

  it("cancels from the terminal, and ends when the terminal goes", async () => {
    const directory = await channel();
    const subscription = subscribe(directory);
    const { code, path } = await subscription.pairing();
    const terminal = await helper(path);
    terminal.send({ type: "pair", code });
    await terminal.receive();
    terminal.send({ type: "cancel" });
    expect(await subscription.next((event) => event.state === "ended")).toEqual({ state: "ended", reason: "cancelled" });
    const bound = await bind(directory);
    bound.terminal.end();
    expect(await bound.subscription.next((event) => event.state === "ended")).toEqual({ state: "ended", reason: "disconnected" });
  });

  it("closes the channel on abort and pushes nothing after it", async () => {
    const { subscription, terminal } = await bind(await channel());
    const before = subscription.events.length;
    subscription.abort();
    await terminal.gone();
    terminal.send({ type: "view", workstreams: ["alpha"], unlabelled: 0, conflicting: 0, invalid: 0, expiresAtMs: Date.now() + 60_000, expiresAfterStartMs: MAX_VALID_MS });
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(subscription.events.length).toBe(before);
  });

  // The reader's largest complete view: 5,000 distinct keys of 128 characters, one 655,000-byte frame.
  const largest = (count: number, length = 128) => Array.from({ length: count }, (_, index) => `k${String(index).padStart(4, "0")}${"a".repeat(length - 5)}`);
  it("delivers the largest complete view the reader can produce, whole", async () => {
    const { subscription, terminal } = await bind(await channel());
    const keys = largest(MAX_VIEW_KEYS);
    terminal.raw(`${JSON.stringify({ type: "view", workstreams: keys, unlabelled: 0, conflicting: 0, invalid: 0, expiresAtMs: Date.now() + 60_000, expiresAfterStartMs: MAX_VALID_MS })}\n`);
    const ready = await subscription.next((event) => event.state === "connected" && event.status === "ready");
    expect(ready.state === "connected" && ready.view?.workstreams).toEqual(keys);
    expect(subscription.events.some((event) => event.state === "ended")).toBe(false);
    terminal.end();
    expect(await subscription.next((event) => event.state === "ended")).toEqual({ state: "ended", reason: "disconnected" });
  });

  it("refuses an overlong line, framed or not, and a view beyond the reader's bound", async () => {
    const unframed = await bind(await channel());
    unframed.terminal.raw("x".repeat(1024 * 1024 + 1));
    expect(await unframed.subscription.next((event) => event.state === "ended")).toEqual({ state: "ended", reason: "invalid" });
    // One newline-framed, otherwise well-formed view whose line is longer than any view the reader can produce.
    const framed = await bind(await channel());
    framed.terminal.raw(`${JSON.stringify({ type: "view", workstreams: largest(8200), unlabelled: 0, conflicting: 0, invalid: 0, expiresAtMs: Date.now() + 1000, expiresAfterStartMs: MAX_VALID_MS })}\n`);
    expect(await framed.subscription.next((event) => event.state === "ended")).toEqual({ state: "ended", reason: "invalid" });
    expect(framed.subscription.events.some((event) => event.state === "connected" && event.status === "ready")).toBe(false);
    // Within the frame but more keys than the reader's walk can return.
    const counted = await bind(await channel());
    counted.terminal.raw(`${JSON.stringify({ type: "view", workstreams: largest(MAX_VIEW_KEYS + 1, 8), unlabelled: 0, conflicting: 0, invalid: 0, expiresAtMs: Date.now() + 1000, expiresAfterStartMs: MAX_VALID_MS })}\n`);
    expect(await counted.subscription.next((event) => event.state === "ended")).toEqual({ state: "ended", reason: "invalid" });
    expect(counted.subscription.events.some((event) => event.state === "connected" && event.status === "ready")).toBe(false);
  });

  it("counts an overlong framed pairing line as a wrong code", async () => {
    const directory = await channel();
    const subscription = subscribe(directory);
    const { code, path } = await subscription.pairing();
    const terminal = await helper(path);
    terminal.raw(`${JSON.stringify({ type: "pair", code, padding: "x".repeat(70 * 1024) })}\n`);
    expect(await terminal.receive()).toBeNull();
    expect(subscription.events.map((event) => event.state)).toEqual(["pairing"]);
  });

  it("does nothing for a subscription aborted before it starts", async () => {
    const directory = await channel();
    const subscription = subscribe(directory, { aborted: true });
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(subscription.events).toEqual([]);
    expect(await readdir(directory)).toEqual([]);
  });

  it("ends the pairing and closes the terminal when a push to the subscription fails", async () => {
    for (const failHow of ["reject", "throw"] as const) {
      const directory = await channel();
      const subscription = subscribe(directory, { failAt: "confirming", failHow });
      const { code, path } = await subscription.pairing();
      const terminal = await helper(path);
      terminal.send({ type: "pair", code });
      await terminal.receive();
      await terminal.gone();
      expect(await subscription.next((event) => event.state === "ended")).toEqual({ state: "ended", reason: "disconnected" });
      expect(await readdir(directory)).toEqual([]);
    }
  });

  it("is unavailable without this user's private directory", async () => {
    const root = await mkdtemp(join(tmpdir(), "my-work-jira-"));
    temporary.push(root);
    const shared = join(root, "shared");
    await mkdir(shared);
    await chmod(shared, 0o755);
    const real = join(root, "real");
    await mkdir(real, { mode: 0o700 });
    const linked = join(root, "linked");
    await symlink(real, linked);
    for (const directory of [shared, linked, join(root, "missing", "deeper")]) {
      const subscription = subscribe(directory);
      expect(await subscription.next(() => true)).toEqual({ state: "unavailable" });
    }
    const created = join(root, "created");
    const subscription = subscribe(created);
    await subscription.pairing();
    expect((await lstat(created)).mode & 0o777).toBe(0o700);
    subscription.abort();
  });
});

const view = (workstreams: string[], ms = 60_000) => ({ type: "view", workstreams, unlabelled: 3, conflicting: 2, invalid: 1, expiresAtMs: Date.now() + ms, expiresAfterStartMs: MAX_VALID_MS });
const homeOf = (directory: string) => join(dirname(directory), "home");
const myWork = (home: string) => join(home, "plugin-state", "kontor", "my-work");
const exists = (path: string) => lstat(path).then(() => true, () => false);

/** Every generated file under one synthetic home. */
async function generated(home: string): Promise<string[]> {
  const scopes = await readdir(myWork(home)).catch(() => [] as string[]);
  const files = scopes.map((scope) => join(myWork(home), scope, "configs", "workstreams.yaml"));
  const present = await Promise.all(files.map(exists));
  return files.filter((_, index) => present[index]);
}

const content = async (file: string) => parse(await readFile(file, "utf8")) as Record<string, unknown>;
const cleared = (state: string) => ({ format: WORKSTREAMS_FORMAT, state, updatedAt: expect.any(String), expiresAt: null, workstreams: [] });

describe("My work's generated workstreams file", () => {
  it("mirrors every answer into one private file: sorted keys and expiry only, removals and empty included", async () => {
    const directory = await channel();
    const home = homeOf(directory);
    const { subscription, terminal } = await bind(directory);
    const [file, ...more] = await generated(home);
    expect(more).toEqual([]);
    const configs = dirname(file!);
    const scope = dirname(configs);
    expect(scope.slice(myWork(home).length + 1)).toMatch(/^[0-9a-f]{32}$/);
    for (const folder of [myWork(home), scope, configs]) expect((await lstat(folder)).mode & 0o777).toBe(0o700);
    expect((await lstat(file!)).mode & 0o777).toBe(0o600);
    expect(await content(file!)).toEqual(cleared("refreshing"));

    const first = view(["beta", "alpha", "alpha"]);
    terminal.send(first);
    const firstReady = await subscription.next((event) => event.state === "connected" && event.status === "ready");
    // The file holds the deadline My work shows: the reader's, or a hair earlier on this clock, never later.
    const until = firstReady.state === "connected" ? firstReady.view?.expiresAt : undefined;
    expect(Date.parse(until!)).toBeLessThanOrEqual(first.expiresAtMs);
    expect(Date.parse(until!)).toBeGreaterThan(first.expiresAtMs - 1_000);
    expect(await content(file!)).toEqual({ format: WORKSTREAMS_FORMAT, state: "ready", updatedAt: expect.any(String), expiresAt: until, workstreams: ["alpha", "beta"] });
    // Keys, format and times only: nobody's account, site, cloud, name or project, and no counts.
    const raw = await readFile(file!, "utf8");
    for (const absent of [IDENTITY.accountId, IDENTITY.site, IDENTITY.cloudId, "Synthetic", "SYN", "10001", "unlabelled", "conflicting", "invalid"]) expect(raw).not.toContain(absent);
    expect(await readdir(configs)).toEqual(["workstreams.yaml"]);

    // A removed key goes, a new one comes, and an empty read is an answer too.
    terminal.send(view(["gamma", "beta"]));
    await subscription.next((event) => event.state === "connected" && event.view?.workstreams.includes("gamma") === true);
    expect((await content(file!)).workstreams).toEqual(["beta", "gamma"]);
    terminal.send(view([]));
    await subscription.next((event) => event.state === "connected" && event.status === "ready" && event.view?.workstreams.length === 0);
    expect(await content(file!)).toMatchObject({ state: "ready", workstreams: [] });

    // An outage, a pending read and an expired one leave no keys behind.
    terminal.send({ type: "status", state: "unavailable" });
    await subscription.next((event) => event.state === "connected" && event.status === "unavailable");
    expect(await content(file!)).toEqual(cleared("unavailable"));
    terminal.send(view(["alpha"], 40));
    const shown = subscription.events.length;
    await subscription.next((event) => event.state === "connected" && event.status === "expired" && subscription.events.indexOf(event) >= shown);
    expect(await content(file!)).toEqual(cleared("expired"));
    // Nothing asks the terminal to read again: not the expiry, not the file.
    expect(await Promise.race([terminal.receive(), new Promise((resolve) => setTimeout(() => resolve("quiet"), 100))])).toBe("quiet");

    subscription.abort();
    await terminal.gone();
    expect(await exists(scope)).toBe(false);
    expect(await readdir(myWork(home))).toEqual([]);
  });

  it("removes the file when Jira refuses access, the terminal goes or a push fails", async () => {
    for (const ending of ["revoked", "disconnected"] as const) {
      const directory = await channel();
      const { subscription, terminal } = await bind(directory);
      terminal.send(view(["alpha"]));
      await subscription.next((event) => event.state === "connected" && event.status === "ready");
      expect(await generated(homeOf(directory))).toHaveLength(1);
      if (ending === "revoked") terminal.send({ type: "status", state: "no_access" });
      else terminal.end();
      expect(await subscription.next((event) => event.state === "ended")).toEqual({ state: "ended", reason: ending });
      expect(await readdir(myWork(homeOf(directory)))).toEqual([]);
    }
    const directory = await channel();
    const subscription = subscribe(directory, { failAt: "connected" });
    const { code, path } = await subscription.pairing();
    const terminal = await helper(path);
    terminal.send({ type: "pair", code });
    await terminal.receive();
    terminal.send({ type: "confirm" });
    await terminal.receive();
    terminal.send({ type: "identity", ...IDENTITY });
    await subscription.next((event) => event.state === "ended");
    await terminal.gone();
    expect(await readdir(myWork(homeOf(directory))).catch(() => [])).toEqual([]);
  });

  it("keeps two connections of the same person and project in separate files", async () => {
    const directory = await channel();
    const home = homeOf(directory);
    const one = await bind(directory);
    const two = await bind(directory);
    one.terminal.send(view(["alpha"]));
    two.terminal.send(view(["beta"]));
    await one.subscription.next((event) => event.state === "connected" && event.status === "ready");
    await two.subscription.next((event) => event.state === "connected" && event.status === "ready");
    const files = await generated(home);
    expect(files).toHaveLength(2);
    expect((await Promise.all(files.map(content))).map((document) => document.workstreams).sort()).toEqual([["alpha"], ["beta"]]);
    one.terminal.end();
    await one.subscription.next((event) => event.state === "ended");
    const [left, ...rest] = await generated(home);
    expect(rest).toEqual([]);
    expect((await content(left!)).workstreams).toEqual(["beta"]);
    two.subscription.abort();
    await two.terminal.gone();
    expect(await generated(home)).toEqual([]);
  });

  it("never writes through a link or a shared folder, and leaves other files exactly as they were", async () => {
    const directory = await channel();
    const root = dirname(directory);
    const home = homeOf(directory);
    const outside = join(root, "outside");
    await mkdir(outside, { mode: 0o700 });
    await mkdir(join(home, "plugin-state", "kontor"), { recursive: true, mode: 0o700 });
    await symlink(outside, myWork(home));
    const linked = await bind(directory);
    linked.terminal.send(view(["alpha"]));
    // My work still shows the read; only the file is skipped.
    await linked.subscription.next((event) => event.state === "connected" && event.status === "ready");
    expect(await readdir(outside)).toEqual([]);
    linked.subscription.abort();
    await rm(myWork(home));

    for (const [folder, mode] of [[join(home, "plugin-state", "kontor"), 0o770], [myWork(home), 0o750]] as const) {
      await mkdir(folder, { recursive: true, mode: 0o700 });
      await chmod(folder, mode);
      const shared = await bind(directory);
      shared.terminal.send(view(["alpha"]));
      await shared.subscription.next((event) => event.state === "connected" && event.status === "ready");
      expect(await generated(home)).toEqual([]);
      shared.subscription.abort();
      await chmod(folder, 0o700);
    }

    // What others left: a crash remnant of another connection, a note, another feature's state.
    const remnant = join(myWork(home), "0123456789abcdef0123456789abcdef", "configs", "workstreams.yaml");
    await mkdir(dirname(remnant), { recursive: true, mode: 0o700 });
    const others: Record<string, string> = {
      [remnant]: "format: kontor.my-work.workstreams/v1\nstate: ready\nexpiresAt: 2000-01-01T00:00:00.000Z\nworkstreams: [old]\n",
      [join(myWork(home), "notes.txt")]: "mine\n",
      [join(home, "plugin-state", "kontor", "other-v1")]: "other\n",
    };
    for (const [path, text] of Object.entries(others)) await writeFile(path, text, { mode: 0o600 });
    const bound = await bind(directory);
    bound.terminal.send(view(["alpha"]));
    await bound.subscription.next((event) => event.state === "connected" && event.status === "ready");
    const ours = (await generated(home)).filter((file) => file !== remnant);
    expect(ours).toHaveLength(1);
    bound.subscription.abort();
    await bound.terminal.gone();
    for (const [path, text] of Object.entries(others)) expect(await readFile(path, "utf8")).toBe(text);
    expect(await exists(ours[0]!)).toBe(false);
  });

  it("stops at a file it did not write, leaves it and a linked file untouched, and does not delete them", async () => {
    for (const swap of ["file", "link"] as const) {
      const directory = await channel();
      const home = homeOf(directory);
      const { subscription, terminal } = await bind(directory);
      const [file] = await generated(home);
      const configs = dirname(file!);
      const elsewhere = join(dirname(directory), "elsewhere.yaml");
      await writeFile(elsewhere, "someone else's\n", { mode: 0o600 });
      // Replaced by rename, so the new file never shares the old one's identity.
      if (swap === "file") await writeFile(join(configs, "incoming"), "someone else's\n", { mode: 0o600 });
      else await symlink(elsewhere, join(configs, "incoming"));
      await rename(join(configs, "incoming"), file!);
      terminal.send(view(["alpha"]));
      await subscription.next((event) => event.state === "connected" && event.status === "ready");
      expect(await readFile(file!, "utf8")).toBe("someone else's\n");
      terminal.send(view(["beta"]));
      await subscription.next((event) => event.state === "connected" && event.view?.workstreams[0] === "beta");
      subscription.abort();
      await terminal.gone();
      expect(await readFile(file!, "utf8")).toBe("someone else's\n");
      expect((await lstat(file!)).isSymbolicLink()).toBe(swap === "link");
      expect(await readFile(elsewhere, "utf8")).toBe("someone else's\n");
      expect(await readdir(configs)).toEqual(["workstreams.yaml"]);
    }
  });

  it("honours only a trusted absolute home: an owned direct alias yes, a relative, shared or foreign one no", async () => {
    const directory = await channel();
    const root = dirname(directory);
    const real = join(root, "real-home");
    await mkdir(real, { mode: 0o700 });
    const alias = join(root, "alias-home");
    await symlink(real, alias);
    const aliased = await bind(directory, { stateHome: alias });
    aliased.terminal.send(view(["alpha"]));
    await aliased.subscription.next((event) => event.state === "connected" && event.status === "ready");
    expect((await content((await generated(real))[0]!)).workstreams).toEqual(["alpha"]);
    aliased.subscription.abort();
    await aliased.terminal.gone();
    expect(await generated(real)).toEqual([]);

    const shared = join(root, "shared-home");
    await mkdir(shared, { mode: 0o700 });
    await chmod(shared, 0o777);
    for (const home of ["relative/home", join(root, "missing-home"), shared, `${root}/home/../home`]) {
      const bound = await bind(directory, { stateHome: home });
      bound.terminal.send(view(["alpha"]));
      // My work still shows the read in memory; only the file is skipped.
      await bound.subscription.next((event) => event.state === "connected" && event.status === "ready");
      bound.subscription.abort();
    }
    expect(await readdir(shared)).toEqual([]);
    expect(await exists(join(root, "missing-home"))).toBe(false);
    expect(await generated(join(root, "home"))).toEqual([]);
  });

  it("stops when a folder is replaced or shared after it was made, follows nothing, and keeps the pairing", async () => {
    for (const change of ["configs linked", "scope linked", "my-work shared", "configs unreadable", "configs a file"] as const) {
      const directory = await channel();
      const root = dirname(directory);
      const home = homeOf(directory);
      const { subscription, terminal } = await bind(directory);
      terminal.send(view(["alpha"]));
      await subscription.next((event) => event.state === "connected" && event.status === "ready");
      const [file] = await generated(home);
      const configs = dirname(file!);
      const scope = dirname(configs);
      const decoy = join(root, "decoy");
      await mkdir(join(decoy, "configs"), { recursive: true, mode: 0o700 });
      await writeFile(join(decoy, "configs", "workstreams.yaml"), "decoy\n", { mode: 0o600 });
      await writeFile(join(decoy, "workstreams.yaml"), "decoy\n", { mode: 0o600 });
      if (change === "configs linked") {
        await rename(configs, join(root, "moved"));
        await symlink(decoy, configs);
      } else if (change === "scope linked") {
        await rename(scope, join(root, "moved"));
        await symlink(decoy, scope);
      } else if (change === "my-work shared") await chmod(myWork(home), 0o755);
      else if (change === "configs unreadable") await chmod(configs, 0o000);
      else {
        await rename(configs, join(root, "moved"));
        await writeFile(configs, "not a folder\n", { mode: 0o600 });
      }
      terminal.send(view(["beta"]));
      await subscription.next((event) => event.state === "connected" && event.view?.workstreams[0] === "beta");
      terminal.send({ type: "status", state: "no_access" });
      expect(await subscription.next((event) => event.state === "ended"), change).toEqual({ state: "ended", reason: "revoked" });
      await terminal.gone();
      // Nothing written or deleted through the change; the decoy is exactly as it was.
      expect(await readFile(join(decoy, "configs", "workstreams.yaml"), "utf8"), change).toBe("decoy\n");
      expect(await readFile(join(decoy, "workstreams.yaml"), "utf8"), change).toBe("decoy\n");
      if (change === "configs unreadable") await chmod(configs, 0o700);
      if (change === "my-work shared") {
        // The same folders, only shared: the connection's own file still goes, and no new keys were written there.
        expect(await exists(scope), change).toBe(false);
      } else if (change === "configs unreadable") {
        expect((await content(file!)).workstreams, change).toEqual(["alpha"]);
      } else {
        expect((await content(join(root, "moved", change === "scope linked" ? "configs/workstreams.yaml" : "workstreams.yaml"))).workstreams, change).toEqual(["alpha"]);
      }
    }
  });

  it("the production subscription writes under PASEO_HOME, here a synthetic one", async () => {
    const directory = await channel();
    const home = homeOf(directory);
    vi.stubEnv("PASEO_HOME", home);
    try {
      let handler: ((input: unknown, context: PairingContext) => void) | undefined;
      contributeMyWorkJira({ handle: (_subscription: unknown, serve: typeof handler) => { handler = serve; } } as unknown as PluginServerContext, { directory });
      const { subscription, terminal } = await bind(directory, { serve: (context) => handler!({}, context) });
      terminal.send(view(["alpha"]));
      await subscription.next((event) => event.state === "connected" && event.status === "ready");
      const [file] = await generated(home);
      expect((await content(file!)).workstreams).toEqual(["alpha"]);
      subscription.abort();
      await terminal.gone();
      expect(await generated(home)).toEqual([]);
    } finally {
      vi.unstubAllEnvs();
    }
  });
});

describe("My work's five-minute deadline on a stepped or broken clock", () => {
  // Synthetic times: the pairing binds at wall W, monotonic 0. A reader sweep promises its view for 300 s, as a wall
  // deadline and as its own monotonic expiry since start.
  const W = Date.parse("2026-12-18T12:00:00.000Z");
  const DEADLINE = W + MAX_VALID_MS;
  const KEY = "buffered-sentinel";
  const sweep = (expiresAtMs: number, expiresAfterStartMs: number, workstreams = [KEY]) => ({ type: "view", workstreams, unlabelled: 0, conflicting: 0, invalid: 0, expiresAtMs, expiresAfterStartMs });
  const shown = (workstreams: string[], expiresAtMs: number) => ({ state: "connected", identity: IDENTITY, status: "ready", view: { workstreams, unlabelled: 0, conflicting: 0, invalid: 0, expiresAt: new Date(expiresAtMs).toISOString() } });
  const ready = (workstreams: string[], expiresAtMs: number) => ({ format: WORKSTREAMS_FORMAT, state: "ready", updatedAt: expect.any(String), expiresAt: new Date(expiresAtMs).toISOString(), workstreams });
  const status = (value: string) => ({ state: "connected", identity: IDENTITY, status: value, view: null });
  const denied = status("expired");
  const refreshing = status("refreshing");
  const revoked = { state: "ended", reason: "revoked" };
  const invalid = { state: "ended", reason: "invalid" };

  /** Every generated file under one home, read synchronously. */
  function files(home: string): string[] {
    let scopes: string[] = [];
    try {
      scopes = readdirSync(myWork(home));
    } catch {
      return [];
    }
    return scopes.flatMap((scope) => {
      try {
        return [readFileSync(join(myWork(home), scope, "configs", "workstreams.yaml"), "utf8")];
      } catch {
        return [];
      }
    });
  }

  /** A real pairing on independent wall and monotonic clocks, read first before the reader's sweep can start. */
  async function paired(wall = W, mono = 0) {
    const clocks = { wall, mono };
    const directory = await channel();
    const home = homeOf(directory);
    // Each write follows its own event's push: the file read at every push and once more at the end is every state it held.
    const seen: string[] = [];
    const bound = await bind(directory, {
      serve: (context) => pairMyWorkJira({ push: (event) => { seen.push(...files(home)); return context.push(event); }, signal: context.signal }, { directory, now: () => clocks.wall, monotonic: () => clocks.mono, stateHome: home }),
    });
    const { events } = bound.subscription;
    const after = (count: number) => bound.subscription.next((event) => events.indexOf(event) >= count);
    /** Sends one line and returns the first event after it. */
    const answer = (message: object) => {
      const count = events.length;
      bound.terminal.send(message);
      return after(count);
    };
    /** A read swept just now on these clocks, valid until `expiresAtMs` on the wall clock. */
    const sweptNow = (expiresAtMs: number, workstreams = [KEY]) => sweep(expiresAtMs, clocks.mono - mono + expiresAtMs - clocks.wall, workstreams);
    const file = async () => content((await generated(home))[0]!);
    return { ...bound, clocks, home, answer, after, sweptNow, file, connectedEvents: () => events.slice(2), written: () => [...seen, ...files(home)] };
  }

  /** Neither My work nor any state of its file ever held the key. */
  function neverShown(pairing: Awaited<ReturnType<typeof paired>>): void {
    expect(JSON.stringify(pairing.subscription.events)).not.toContain(KEY);
    expect(pairing.written().filter((raw) => raw.includes(KEY))).toEqual([]);
  }

  it.each([
    ["360 s after pairing with the wall clock at W + 240 s: past its deadline", W + 240_000, 360_000],
    ["240 s after pairing with the wall clock at W + 120 s: 60 s left at most, after a 120 s step back", W + 120_000, 240_000],
  ])("never publishes a read delivered %s", async (_case, wall, mono) => {
    const pairing = await paired();
    Object.assign(pairing.clocks, { wall, mono });
    expect(await pairing.answer(sweep(DEADLINE, 300_000))).toEqual(denied);
    expect(pairing.connectedEvents()).toEqual([refreshing, denied]);
    const [file, ...more] = await generated(pairing.home);
    expect(more).toEqual([]);
    expect(await content(file!)).toEqual(cleared("expired"));
    neverShown(pairing);
    pairing.subscription.abort();
    await pairing.terminal.gone();
  });

  // The reader swept at elapsed 0 while the wall clock ran 120 s ahead, so it stamped W + 420 s; its permission still ends at
  // elapsed 300. The wall clock was back on its usual course before any line arrived here.
  it("shows that read delivered at elapsed 180 on the usual clock only until elapsed 300, in My work and its file", async () => {
    const pairing = await paired();
    Object.assign(pairing.clocks, { wall: W + 180_000, mono: 180_000 });
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      expect(await pairing.answer(sweep(W + 420_000, 300_000))).toEqual(shown([KEY], DEADLINE));
      expect(await pairing.file()).toEqual(ready([KEY], DEADLINE));
      const count = pairing.subscription.events.length;
      vi.advanceTimersByTime(119_999);
      expect(pairing.subscription.events).toHaveLength(count);
      vi.advanceTimersByTime(1);
      expect(pairing.subscription.events.slice(count)).toEqual([denied]);
      expect(await pairing.file()).toEqual(cleared("expired"));
      expect(pairing.connectedEvents()).toEqual([refreshing, shown([KEY], DEADLINE), denied]);
    } finally {
      pairing.subscription.abort();
      vi.useRealTimers();
    }
    await pairing.terminal.gone();
    expect(pairing.written().map((raw) => parse(raw)).filter((state) => state.state === "ready")).toEqual([ready([KEY], DEADLINE)]);
  });

  it("never publishes that read delivered at elapsed 360 on the usual clock", async () => {
    const pairing = await paired();
    Object.assign(pairing.clocks, { wall: W + 360_000, mono: 360_000 });
    expect(await pairing.answer(sweep(W + 420_000, 300_000))).toEqual(denied);
    expect(pairing.connectedEvents()).toEqual([refreshing, denied]);
    expect(await pairing.file()).toEqual(cleared("expired"));
    neverShown(pairing);
    pairing.subscription.abort();
    await pairing.terminal.gone();
  });

  it("shows later reads past the old deadline, each bounded by its own expiry through another hidden jump", async () => {
    const pairing = await paired();
    Object.assign(pairing.clocks, { wall: W + 1_000, mono: 1_000 });
    expect(await pairing.answer(sweep(DEADLINE, 300_000, ["alpha"]))).toEqual(shown(["alpha"], DEADLINE));
    // Enter at elapsed 200 s on a steady clock: a fresh five minutes, past the first deadline.
    Object.assign(pairing.clocks, { wall: W + 201_000, mono: 201_000 });
    expect(await pairing.answer(sweep(W + 500_000, 500_000, ["beta"]))).toEqual(shown(["beta"], W + 500_000));
    expect(await pairing.file()).toEqual(ready(["beta"], W + 500_000));
    // Enter at elapsed 400 s, swept while the wall clock ran 120 s ahead, delivered at 580 s on the usual clock: 120 s, not 240.
    Object.assign(pairing.clocks, { wall: W + 580_000, mono: 580_000 });
    expect(await pairing.answer(sweep(W + 820_000, 700_000, ["gamma"]))).toEqual(shown(["gamma"], W + 700_000));
    expect(await pairing.file()).toEqual(ready(["gamma"], W + 700_000));
    expect(pairing.connectedEvents()).toEqual([refreshing, shown(["alpha"], DEADLINE), shown(["beta"], W + 500_000), shown(["gamma"], W + 700_000)]);
    pairing.subscription.abort();
    await pairing.terminal.gone();
  });

  it.each([
    ["missing", undefined],
    ["negative", -1],
    ["fractional", 1.5],
    ["a string", "300000"],
    ["null", null],
    ["past the safe integers", 2 ** 53],
    ["a 64-bit overflow", 2 ** 64],
  ])("ends the pairing on a view whose monotonic expiry is %s, never showing it", async (_case, expiresAfterStartMs) => {
    const pairing = await paired();
    Object.assign(pairing.clocks, { wall: W + 1_000, mono: 1_000 });
    expect(await pairing.answer({ ...sweep(DEADLINE, 0), expiresAfterStartMs })).toEqual(invalid);
    expect(pairing.connectedEvents()).toEqual([refreshing, invalid]);
    await pairing.terminal.gone();
    expect(await generated(pairing.home)).toEqual([]);
    neverShown(pairing);
  });

  it("shows a read delayed on a steady clock until its own deadline, and a later read past the old one", async () => {
    const pairing = await paired();
    Object.assign(pairing.clocks, { wall: W + 299_999, mono: 299_999 });
    const alpha = await pairing.answer(pairing.sweptNow(DEADLINE, ["alpha"]));
    expect(alpha).toEqual(shown(["alpha"], DEADLINE));
    // One millisecond left, counted on the monotonic timer.
    expect(await pairing.after(pairing.subscription.events.indexOf(alpha) + 1)).toEqual(denied);
    expect(await pairing.file()).toEqual(cleared("expired"));
    Object.assign(pairing.clocks, { wall: W + 400_000, mono: 400_000 });
    expect(await pairing.answer(pairing.sweptNow(W + 700_000, ["beta"]))).toEqual(shown(["beta"], W + 700_000));
    expect(await pairing.file()).toEqual(ready(["beta"], W + 700_000));
    expect(pairing.connectedEvents()).toEqual([refreshing, shown(["alpha"], DEADLINE), denied, shown(["beta"], W + 700_000)]);
    pairing.subscription.abort();
    await pairing.terminal.gone();
  });

  it("clears the keys already shown when a refresh arrives after a step back", async () => {
    const pairing = await paired();
    Object.assign(pairing.clocks, { wall: W + 1_000, mono: 1_000 });
    expect(await pairing.answer(pairing.sweptNow(DEADLINE, ["alpha"]))).toEqual(shown(["alpha"], DEADLINE));
    expect(await pairing.file()).toEqual(ready(["alpha"], DEADLINE));
    // Enter pressed 60 s later, after the wall clock stepped back 120 s: the new sweep's deadline is on the stepped clock.
    Object.assign(pairing.clocks, { wall: W - 59_000, mono: 61_000 });
    expect(await pairing.answer(pairing.sweptNow(W - 59_000 + MAX_VALID_MS))).toEqual(denied);
    expect(await pairing.file()).toEqual(cleared("expired"));
    expect(pairing.connectedEvents()).toEqual([refreshing, shown(["alpha"], DEADLINE), denied]);
    neverShown(pairing);
    pairing.subscription.abort();
    await pairing.terminal.gone();
  });

  it("keeps a step back seen on any line for good: no clock recovery restarts a deadline, and access checks still apply", async () => {
    const pairing = await paired();
    // First seen on a status line, before any view.
    Object.assign(pairing.clocks, { wall: W - 110_000, mono: 10_000 });
    expect(await pairing.answer({ type: "status", state: "pending" })).toEqual(refreshing);
    Object.assign(pairing.clocks, { wall: W + 20_000, mono: 20_000 });
    expect(await pairing.answer(pairing.sweptNow(DEADLINE))).toEqual(denied);
    expect(await pairing.answer(pairing.sweptNow(W + 20_000 + MAX_VALID_MS))).toEqual(denied);
    expect(await pairing.answer({ type: "status", state: "unavailable" })).toEqual(status("unavailable"));
    expect(await pairing.answer({ type: "status", state: "no_access" })).toEqual(revoked);
    expect(pairing.connectedEvents()).toEqual([refreshing, refreshing, denied, denied, status("unavailable"), revoked]);
    await pairing.terminal.gone();
    expect(await generated(pairing.home)).toEqual([]);
    neverShown(pairing);
  });

  it("follows a forward step, and denies stepping back from it", async () => {
    const pairing = await paired();
    Object.assign(pairing.clocks, { wall: W + 61_000, mono: 1_000 });
    expect(await pairing.answer(pairing.sweptNow(W + 61_000 + MAX_VALID_MS, ["alpha"]))).toEqual(shown(["alpha"], W + 61_000 + MAX_VALID_MS));
    Object.assign(pairing.clocks, { wall: W + 2_000, mono: 2_000 });
    expect(await pairing.answer(pairing.sweptNow(W + 2_000 + MAX_VALID_MS))).toEqual(denied);
    expect(pairing.connectedEvents()).toEqual([refreshing, shown(["alpha"], W + 61_000 + MAX_VALID_MS), denied]);
    expect(await pairing.file()).toEqual(cleared("expired"));
    neverShown(pairing);
    pairing.subscription.abort();
    await pairing.terminal.gone();
  });

  it.each([
    ["its deadline reached on both clocks", W + 300_000, 300_000, DEADLINE, 300_000, null],
    ["1 ms before its deadline", W + 299_999, 299_999, DEADLINE, 300_000, DEADLINE],
    ["a wall clock just within the tolerance behind, counted from the later reading: nothing left", W + 10_000 - CLOCK_TOLERANCE_MS, 10_000, W + 10_000, 11_000, null],
    ["a wall clock just within the tolerance behind, 1 ms left, published on this wall clock", W + 10_000 - CLOCK_TOLERANCE_MS, 10_000, W + 10_001, 11_001, W + 10_001 - CLOCK_TOLERANCE_MS],
    ["a wall clock 1 ms beyond the tolerance behind", W + 10_000 - CLOCK_TOLERANCE_MS - 1, 10_000, W + 10_000 - CLOCK_TOLERANCE_MS - 1 + MAX_VALID_MS, 10_000 + MAX_VALID_MS, null],
    ["exactly the stale window ahead on both clocks", W + 10_000, 10_000, W + 10_000 + MAX_VALID_MS, 10_000 + MAX_VALID_MS, W + 10_000 + MAX_VALID_MS],
    ["a wall deadline 1 ms beyond the stale window", W + 10_000, 10_000, W + 10_000 + MAX_VALID_MS + 1, 10_000 + MAX_VALID_MS, null],
    ["a monotonic expiry already reached", W + 10_000, 10_000, W + 10_000 + MAX_VALID_MS, 10_000, null],
    ["a monotonic expiry 1 ms ahead", W + 10_000, 10_000, W + 10_000 + MAX_VALID_MS, 10_001, W + 10_001],
    ["a monotonic expiry 1 ms beyond the stale window", W + 10_000, 10_000, W + 10_000 + MAX_VALID_MS, 10_001 + MAX_VALID_MS, null],
  ])("at %s", async (_case, wall, mono, expiresAtMs, expiresAfterStartMs, published) => {
    const pairing = await paired();
    Object.assign(pairing.clocks, { wall, mono });
    expect(await pairing.answer(sweep(expiresAtMs, expiresAfterStartMs))).toEqual(published === null ? denied : shown([KEY], published));
    if (published !== null) {
      expect(pairing.written().map((raw) => parse(raw))).toContainEqual(ready([KEY], published));
    } else {
      expect(await pairing.file()).toEqual(cleared("expired"));
      neverShown(pairing);
    }
    pairing.subscription.abort();
    await pairing.terminal.gone();
  });

  it.each([
    ["a monotonic clock reading NaN", { mono: Number.NaN }],
    ["a monotonic clock reading +Infinity", { mono: Number.POSITIVE_INFINITY }],
    ["a monotonic clock reading -Infinity", { mono: Number.NEGATIVE_INFINITY }],
    ["a monotonic clock 1 ms behind its last reading", { mono: -1 }],
    ["a wall clock reading NaN", { wall: Number.NaN }],
  ])("denies every view for good after %s, and still ends on lost access", async (_case, broken) => {
    const pairing = await paired();
    Object.assign(pairing.clocks, broken);
    expect(await pairing.answer(sweep(DEADLINE, 300_000))).toEqual(denied);
    Object.assign(pairing.clocks, { wall: W + 1_000, mono: 1_000 });
    expect(await pairing.answer(sweep(DEADLINE, 300_000))).toEqual(denied);
    expect(await pairing.answer({ type: "status", state: "no_access" })).toEqual(revoked);
    expect(pairing.connectedEvents()).toEqual([refreshing, denied, denied, revoked]);
    await pairing.terminal.gone();
    neverShown(pairing);
  });

  it("counts from clock readings taken before the pairing code is shown", async () => {
    const directory = await channel();
    const clocks = { wall: W, mono: 0 };
    const subscription = subscribe(directory, { now: () => clocks.wall, monotonic: () => clocks.mono });
    const { code, path } = await subscription.pairing();
    // Stepped back 120 s before the terminal's first line; a reading taken only then would miss it.
    Object.assign(clocks, { wall: W + 240_000, mono: 360_000 });
    const terminal = await helper(path);
    terminal.send({ type: "pair", code });
    await terminal.receive();
    terminal.send({ type: "confirm" });
    await terminal.receive();
    terminal.send({ type: "identity", ...IDENTITY });
    await subscription.next((event) => event.state === "connected");
    terminal.send(sweep(DEADLINE, 300_000));
    expect(await subscription.next((event) => event.state === "connected" && event.status !== "refreshing")).toEqual(denied);
    expect(subscription.events.slice(2)).toEqual([refreshing, denied]);
    expect(JSON.stringify(subscription.events)).not.toContain(KEY);
    subscription.abort();
    await terminal.gone();
  });
});

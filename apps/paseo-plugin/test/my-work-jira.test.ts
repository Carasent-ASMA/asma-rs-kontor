import { chmod, lstat, mkdir, mkdtemp, readdir, rm, symlink } from "node:fs/promises";
import { connect, type Socket } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterAll, describe, expect, it } from "vitest";
import { MAX_ATTEMPTS, pairMyWorkJira } from "../server/my-work-jira";
import { myWorkJiraEventSchema, type MyWorkJiraEvent } from "../shared/my-work-jira";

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
  return directory;
}

/** One subscription: its pushed events, validated as the client would read them, and its abort. */
function subscribe(directory: string, options: { pairingMs?: number; failAt?: MyWorkJiraEvent["state"]; failHow?: "reject" | "throw"; aborted?: boolean } = {}) {
  const events: MyWorkJiraEvent[] = [];
  const waiters: Array<() => void> = [];
  const controller = new AbortController();
  if (options.aborted) controller.abort();
  pairMyWorkJira({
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
  }, { directory, pairingMs: options.pairingMs });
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

async function bind(directory: string) {
  const subscription = subscribe(directory);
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
    terminal.send({ type: "view", workstreams: ["beta", "alpha", "alpha"], unlabelled: 1, conflicting: 0, invalid: 2, validForMs: 60_000 });
    const ready = await subscription.next((event) => event.state === "connected" && event.status === "ready");
    expect(ready.state === "connected" && ready.view).toMatchObject({ workstreams: ["alpha", "beta"], unlabelled: 1, conflicting: 0, invalid: 2 });
    // Used once: the listener is gone, so the same code cannot pair a second terminal.
    expect(await refused(path)).toBe(true);
    subscription.abort();
    await terminal.gone();
  });

  it("refuses an identity or a view before both sides confirmed", async () => {
    const directory = await channel();
    for (const early of [{ type: "identity", ...IDENTITY }, { type: "view", workstreams: [], unlabelled: 0, conflicting: 0, invalid: 0, validForMs: 1000 }]) {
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
    terminal.send({ type: "view", workstreams: ["alpha"], unlabelled: 0, conflicting: 0, invalid: 0, validForMs: 60_000 });
    await first.next((event) => event.state === "connected" && event.status === "ready");
    expect(second.events.map((event) => event.state)).toEqual(["pairing"]);
    first.abort();
    second.abort();
  });

  it("denies an expired view, carries statuses without a view and ends on a malformed view", async () => {
    const { subscription, terminal } = await bind(await channel());
    terminal.send({ type: "view", workstreams: ["alpha"], unlabelled: 0, conflicting: 0, invalid: 0, validForMs: 30 });
    await subscription.next((event) => event.state === "connected" && event.status === "ready");
    expect(await subscription.next((event) => event.state === "connected" && event.status === "expired")).toMatchObject({ view: null });
    terminal.send({ type: "status", state: "no_access" });
    expect(await subscription.next((event) => event.state === "connected" && event.status === "no_access")).toMatchObject({ view: null });
    terminal.send({ type: "status", state: "unavailable" });
    await subscription.next((event) => event.state === "connected" && event.status === "unavailable");
    terminal.send({ type: "view", workstreams: ["Not A Key"], unlabelled: 0, conflicting: 0, invalid: 0, validForMs: 30 });
    expect(await subscription.next((event) => event.state === "ended")).toEqual({ state: "ended", reason: "invalid" });
    await terminal.gone();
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
    terminal.send({ type: "view", workstreams: ["alpha"], unlabelled: 0, conflicting: 0, invalid: 0, validForMs: 60_000 });
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(subscription.events.length).toBe(before);
  });

  it("refuses an overlong line, framed or not, and a view that claims to outlive the stale window", async () => {
    const unframed = await bind(await channel());
    unframed.terminal.raw("x".repeat(70 * 1024));
    expect(await unframed.subscription.next((event) => event.state === "ended")).toEqual({ state: "ended", reason: "invalid" });
    // One newline-framed, otherwise valid view whose line is too long.
    const framed = await bind(await channel());
    framed.terminal.raw(`${JSON.stringify({ type: "view", workstreams: Array.from({ length: 1000 }, (_, index) => `k${index}-${"x".repeat(60)}`), unlabelled: 0, conflicting: 0, invalid: 0, validForMs: 1000 })}\n`);
    expect(await framed.subscription.next((event) => event.state === "ended")).toEqual({ state: "ended", reason: "invalid" });
    expect(framed.subscription.events.some((event) => event.state === "connected" && event.status === "ready")).toBe(false);
    const stale = await bind(await channel());
    stale.terminal.send({ type: "view", workstreams: ["alpha"], unlabelled: 0, conflicting: 0, invalid: 0, validForMs: 300_001 });
    expect(await stale.subscription.next((event) => event.state === "ended")).toEqual({ state: "ended", reason: "invalid" });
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

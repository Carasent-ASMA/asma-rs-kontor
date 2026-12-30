import { spawn } from "node:child_process";
import { lstat, mkdir, mkdtemp, readdir, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterAll, describe, expect, it } from "vitest";
import { parse } from "yaml";
import { pairMyWorkJira } from "../server/my-work-jira";
import { MAX_VIEW_KEYS, myWorkJiraEventSchema, type MyWorkJiraEvent } from "../shared/my-work-jira";

/**
 * The whole offline path: the person's terminal helper (real `connect-my-work.py`, its relay pointed at a
 * synthetic loopback Jira) → the real `kontor-viewer-reader` → this plugin's private subscription.
 * The reader binary is built separately; set KONTOR_VIEWER_READER to its path to run this file.
 */
const READER = process.env.KONTOR_VIEWER_READER;
const DRIVER = join(__dirname, "fixtures", "my-work-jira-e2e.py");
const temporary: string[] = [];
afterAll(() => Promise.all(temporary.map((directory) => rm(directory, { recursive: true, force: true }))));

interface Seen { at: number; path: string; query: Array<[string, string]>; auth: string | null }

describe("My work Jira terminal helper", () => {
  it("refuses to read a code from anything but an interactive terminal", async () => {
    const helper = spawn("python3", ["-I", join(__dirname, "..", "scripts", "connect-my-work.py")], { env: { PATH: process.env.PATH ?? "/usr/bin:/bin" }, stdio: ["pipe", "pipe", "pipe"] });
    helper.stdin.end("AB3D-EFGH-JK7M\ny\n");
    let errors = "";
    helper.stderr.setEncoding("utf8").on("data", (chunk: string) => { errors += chunk; });
    expect(await new Promise((resolve) => helper.on("exit", resolve))).toBe(1);
    expect(errors).toContain("interactive terminal");
  });
});

/** One subscription paired with the real helper and reader against the synthetic Jira. */
async function paired(mode: "read" | "revoke" | "full" | "refresh" | "eof") {
  const root = await mkdtemp(join(tmpdir(), "my-work-e2e-"));
  temporary.push(root);
  const directory = join(root, "channel");
  await mkdir(directory, { mode: 0o700 });
  // A synthetic PASEO_HOME for the generated file; nothing reaches a real one.
  const home = join(root, "home");
  await mkdir(home, { mode: 0o700 });
  const events: Array<{ at: number; event: MyWorkJiraEvent }> = [];
  const waiters: Array<() => void> = [];
  const controller = new AbortController();
  pairMyWorkJira({
    push: (event) => {
      events.push({ at: performance.now(), event: myWorkJiraEventSchema.parse(event) });
      waiters.splice(0).forEach((wake) => wake());
    },
    signal: controller.signal,
  }, { directory, stateHome: home });
  const next = async (predicate: (event: MyWorkJiraEvent) => boolean) => {
    for (;;) {
      const found = events.find(({ event }) => predicate(event));
      if (found) return found;
      await new Promise<void>((wake) => waiters.push(wake));
    }
  };
  const pairing = (await next((event) => event.state === "pairing")).event;
  if (pairing.state !== "pairing") throw new Error("no pairing");

  const started = performance.now();
  const wallStarted = Date.now();
  const terminal = spawn("python3", ["-I", DRIVER, READER!, pairing.code.toLowerCase().replaceAll("-", " "), ...(mode === "read" ? [] : [mode])], {
    env: { PATH: process.env.PATH ?? "/usr/bin:/bin", KONTOR_MY_WORK_DIR: directory },
    stdio: ["ignore", "pipe", "pipe"],
  });
  let output = "";
  terminal.stdout.setEncoding("utf8").on("data", (chunk: string) => { output += chunk; });
  let errors = "";
  terminal.stderr.setEncoding("utf8").on("data", (chunk: string) => { errors += chunk; });
  const exited = new Promise<number | null>((resolve) => terminal.on("exit", resolve));
  /** The generated keys under the synthetic home, or `null` when no file is there. */
  const generated = async (): Promise<unknown> => {
    const base = join(home, "plugin-state", "kontor", "my-work");
    const scopes = await readdir(base).catch(() => [] as string[]);
    for (const scope of scopes) {
      const file = join(base, scope, "configs", "workstreams.yaml");
      if (await lstat(file).then(() => true, () => false)) return (parse(await readFile(file, "utf8")) as { workstreams: unknown }).workstreams;
    }
    return null;
  };
  return { events, next, controller, started, wallStarted, exited, generated, output: () => output, errors: () => errors };
}

describe.skipIf(!READER)("My work Jira, terminal to subscription", () => {
  it("pairs, confirms, reads real pages and pushes the viewer's workstreams to that subscription only", async () => {
    const { events, next, controller, started, wallStarted, exited, output: printed, errors: printedErrors } = await paired("read");
    const confirming = (await next((event) => event.state === "confirming")).event;
    const ready = await next((event) => event.state === "connected" && event.status === "ready");
    const coldScanMs = ready.at - started;

    // The terminal showed the same number My work showed, and nothing about the account preceded it.
    if (confirming.state !== "confirming") throw new Error("no confirmation");
    let output = printed();
    expect(output).toContain(`confirmation number ${confirming.words}.`);
    const order = events.map(({ event }) => event.state);
    expect(order.slice(0, 3)).toEqual(["pairing", "confirming", "connected"]);
    expect(ready.event).toMatchObject({
      state: "connected",
      identity: { site: "site.example", cloudId: "0b6f9c1e-0000-4000-8000-000000000001", accountId: "557058:synthetic-account", project: { id: "10001", key: "SYN" } },
      view: { workstreams: ["alpha", "beta"], unlabelled: 1, conflicting: 1, invalid: 0 },
    });
    // The reader's own deadline, counted from its sweep and carried unchanged through the helper and this server.
    const expiresAt = ready.event.state === "connected" ? Date.parse(ready.event.view?.expiresAt ?? "") : Number.NaN;
    expect(expiresAt).toBeGreaterThan(wallStarted + 290_000);
    expect(expiresAt).toBeLessThanOrEqual(Date.now() + 300_000);
    // Jira's text reaches neither the terminal nor My work with its control characters.
    expect(output).not.toMatch(/\x1b/);
    expect(JSON.stringify(ready.event)).not.toMatch(/\\u001b/);

    controller.abort();
    expect(await exited).toBe(0);
    output = printed();
    const errors = printedErrors();
    const report = JSON.parse(output.trim().split("\n").at(-1)!) as { exit: number; seen: Seen[] };
    const searches = report.seen.filter((read) => read.path === "/rest/api/3/search/jql");
    // One pinned credential for every read but the unauthenticated cloud id; exact level-one search pages.
    expect(report.seen.filter((read) => read.path === "/_edge/tenant_info").every((read) => read.auth === null)).toBe(true);
    expect(new Set(report.seen.filter((read) => read.path !== "/_edge/tenant_info").map((read) => read.auth))).toEqual(new Set(["Basic c3ludGhldGlj"]));
    expect(searches.map((read) => Object.fromEntries(read.query))).toEqual([
      { jql: "project = 10001 AND hierarchyLevel = 1", fields: "summary,status,issuetype,parent,labels,updated,project", maxResults: expect.any(String) },
      { jql: "project = 10001 AND hierarchyLevel = 1", fields: "summary,status,issuetype,parent,labels,updated,project", maxResults: expect.any(String), nextPageToken: "p2" },
    ]);
    expect(errors).toBe("");
    // Measurements for the change record, printed rather than asserted.
    console.info(JSON.stringify({ coldScanMs: Math.round(coldScanMs), jiraReads: report.seen.length, searchPages: searches.length,
      // Three reads verify before the person confirms (cloud id, account, project key); the rest is one sweep.
      sweepReads: report.seen.length - 3, viewBytes: JSON.stringify(ready.event).length }));
  }, 60_000);

  it("ends the pairing for good when Jira refuses the confirmed person, and both processes stop by themselves", async () => {
    const { events, next, controller, exited, output, errors } = await paired("revoke");
    expect((await next((event) => event.state === "ended")).event).toEqual({ state: "ended", reason: "revoked" });
    // No abort from this side: the reader stopped, so the helper ended.
    expect(await exited).toBe(0);
    expect(output()).toContain("Jira refused this account or project");
    const report = JSON.parse(output().trim().split("\n").at(-1)!) as { exit: number; seen: Seen[] };
    expect(report.seen.filter((read) => read.path === "/rest/api/3/search/jql")).toHaveLength(1);
    expect(events.map(({ event }) => event.state)).toEqual(["pairing", "confirming", "connected", "ended"]);
    expect(events.some(({ event }) => event.state === "connected" && event.status === "ready")).toBe(false);
    expect(errors()).toBe("");
    controller.abort();
  }, 60_000);

  it("reads again only when the person presses Enter, and the view and generated file follow removals and additions", async () => {
    const { events, next, controller, exited, generated, output, errors } = await paired("refresh");
    const first = await next((event) => event.state === "connected" && event.status === "ready");
    expect(first.event.state === "connected" && first.event.view?.workstreams).toEqual(["alpha", "beta"]);
    const second = await next((event) => event.state === "connected" && event.status === "ready" && event.view?.workstreams.includes("delta") === true);
    expect(second.event.state === "connected" && second.event.view?.workstreams).toEqual(["beta", "delta"]);
    expect(await generated()).toEqual(["beta", "delta"]);
    expect(events.some(({ event }) => event.state === "ended")).toBe(false);
    controller.abort();
    expect(await exited).toBe(0);
    expect(await generated()).toBeNull();
    expect(output()).toContain("Press Enter here to read your Jira again.");
    expect(output()).toContain("Reading your Jira again.");
    const report = JSON.parse(output().trim().split("\n").at(-1)!) as { exit: number; seen: Seen[] };
    // Two pages for the first read, one for the one the person asked for; nothing else.
    expect(report.seen.filter((read) => read.path === "/rest/api/3/search/jql")).toHaveLength(3);
    expect(errors()).toBe("");
  }, 60_000);

  it("ends the connection when the terminal's input closes, with no input left waiting", async () => {
    const { events, next, exited, generated, output, errors } = await paired("eof");
    await next((event) => event.state === "connected" && event.status === "ready");
    expect(await generated()).toEqual(["alpha", "beta"]);
    // No abort from this side: the terminal's end of input ends the helper, its reader and the pairing.
    expect((await next((event) => event.state === "ended")).event).toEqual({ state: "ended", reason: "disconnected" });
    expect(await exited).toBe(0);
    expect(output()).toContain("This terminal's input closed, so the connection ends.");
    expect(await generated()).toBeNull();
    expect(events.filter(({ event }) => event.state === "ended")).toHaveLength(1);
    expect(errors()).toBe("");
  }, 60_000);

  it("delivers the reader's largest complete walk whole: 5,000 epics, each with its own 128-character key", async () => {
    const { events, next, controller, exited, errors } = await paired("full");
    const ready = (await next((event) => event.state === "connected" && event.status === "ready")).event;
    const keys = ready.state === "connected" ? ready.view?.workstreams ?? [] : [];
    expect(keys).toHaveLength(MAX_VIEW_KEYS);
    expect(new Set(keys).size).toBe(MAX_VIEW_KEYS);
    expect(keys.every((key) => key.length === 128)).toBe(true);
    expect(keys[0]).toBe(`k0000${"a".repeat(123)}`); expect(keys.at(-1)).toBe(`k4999${"a".repeat(123)}`);
    expect(ready.state === "connected" && ready.view).toMatchObject({ unlabelled: 0, conflicting: 0, invalid: 0 });
    expect(events.some(({ event }) => event.state === "ended")).toBe(false);
    controller.abort();
    expect(await exited).toBe(0);
    expect(errors()).toBe("");
  }, 120_000);
});

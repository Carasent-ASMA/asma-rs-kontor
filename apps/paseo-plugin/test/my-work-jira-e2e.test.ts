import { spawn } from "node:child_process";
import { mkdir, mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterAll, describe, expect, it } from "vitest";
import { pairMyWorkJira } from "../server/my-work-jira";
import { myWorkJiraEventSchema, type MyWorkJiraEvent } from "../shared/my-work-jira";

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

describe.skipIf(!READER)("My work Jira, terminal to subscription", () => {
  it("pairs, confirms, reads real pages and pushes the viewer's workstreams to that subscription only", async () => {
    const root = await mkdtemp(join(tmpdir(), "my-work-e2e-"));
    temporary.push(root);
    const directory = join(root, "channel");
    await mkdir(directory, { mode: 0o700 });
    const events: Array<{ at: number; event: MyWorkJiraEvent }> = [];
    const waiters: Array<() => void> = [];
    const controller = new AbortController();
    pairMyWorkJira({
      push: (event) => {
        events.push({ at: performance.now(), event: myWorkJiraEventSchema.parse(event) });
        waiters.splice(0).forEach((wake) => wake());
      },
      signal: controller.signal,
    }, { directory });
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
    const terminal = spawn("python3", ["-I", DRIVER, READER!, pairing.code.toLowerCase().replaceAll("-", " ")], {
      env: { PATH: process.env.PATH ?? "/usr/bin:/bin", KONTOR_MY_WORK_DIR: directory },
      stdio: ["ignore", "pipe", "pipe"],
    });
    let output = "";
    terminal.stdout.setEncoding("utf8").on("data", (chunk: string) => { output += chunk; });
    let errors = "";
    terminal.stderr.setEncoding("utf8").on("data", (chunk: string) => { errors += chunk; });
    const exited = new Promise<number | null>((resolve) => terminal.on("exit", resolve));

    const confirming = (await next((event) => event.state === "confirming")).event;
    const ready = await next((event) => event.state === "connected" && event.status === "ready");
    const coldScanMs = ready.at - started;

    // The terminal showed the same number My work showed, and nothing about the account preceded it.
    if (confirming.state !== "confirming") throw new Error("no confirmation");
    expect(output).toContain(`confirmation number ${confirming.words}.`);
    const order = events.map(({ event }) => event.state);
    expect(order.slice(0, 3)).toEqual(["pairing", "confirming", "connected"]);
    expect(ready.event).toMatchObject({
      state: "connected",
      identity: { site: "site.example", cloudId: "0b6f9c1e-0000-4000-8000-000000000001", accountId: "557058:synthetic-account", project: { id: "10001", key: "SYN" } },
      view: { workstreams: ["alpha", "beta"], unlabelled: 1, conflicting: 1, invalid: 0 },
    });
    // Jira's text reaches neither the terminal nor My work with its control characters.
    expect(output).not.toMatch(/\x1b/);
    expect(JSON.stringify(ready.event)).not.toMatch(/\\u001b/);

    controller.abort();
    expect(await exited).toBe(0);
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
});

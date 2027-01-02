// Run after the production Vite build. Serve only that build to a fresh, synthetic host.
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { mkdir, readFile } from "node:fs/promises";
import { join } from "node:path";

const { chromium, expect } = createRequire(new URL("../../console/package.json", import.meta.url))("@playwright/test");
const output = process.env.EVIDENCE_DIR;
assert(output);
await mkdir(output, { recursive: true });
const server = createServer(async (request, response) => {
  const path = request.url.split("?")[0];
  if (request.method === "GET" && /^(?:\/|\/assets\/[\w.-]+\.(?:js|css))$/.test(path)) {
    const body = await readFile(new URL("../dist" + (path === "/" ? "/index.html" : path), import.meta.url)).catch(() => null);
    if (body) {
      response.setHeader("Content-Type", path === "/" ? "text/html" : path.endsWith(".js") ? "text/javascript" : "text/css");
      return response.end(body);
    }
  }
  response.writeHead(404).end();
});
await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
const origin = "http://127.0.0.1:" + server.address().port;
const browser = await chromium.launch({ executablePath: process.env.CHROMIUM, args: ["--disable-background-networking"] })
  .catch(error => { server.close(); throw error; });
const errors = [];
const events = [];
async function open(width, theme, scenario, extra = "") {
  const compact = width < 500;
  const context = await browser.newContext({ viewport: { width, height: compact ? 844 : 920 }, hasTouch: compact, serviceWorkers: "block" });
  await context.route("**/*", route => {
    if (route.request().method() === "GET" && new URL(route.request().url()).origin === origin) return route.continue();
    errors.push("external request");
    return route.abort();
  });
  await context.routeWebSocket("**/*", socket => { errors.push("socket"); socket.close(); });
  const page = await context.newPage();
  page.setDefaultTimeout(15000);
  page.on("pageerror", error => errors.push(error.message));
  page.on("console", message => {
    events.push(message.text());
    if (/^\[kontor-prototype\] paseo\.unsupported RPC work-catalog\.read$/.test(message.text())) return;
    else if (message.type() === "error" || message.text().includes("paseo.unsupported")) errors.push(message.text());
  });
  await page.goto(`${origin}/?embed=1&scenario=${scenario}&pointer=${compact ? "coarse" : "fine"}&theme=${theme}${extra}`);
  await page.getByTestId("prototype-bar").waitFor();
  return page;
}
const button = (parent, name) => parent.getByRole("button", { name, exact: typeof name === "string" });
const tap = async locator => {
  if (locator.page().viewportSize().width < 500) await locator.tap();
  else await locator.click();
};
async function fits(panel) {
  const overflow = await panel.evaluate(el => [el, ...el.querySelectorAll("div")].filter(node =>
    node.scrollWidth > node.clientWidth + 2).map(node => node.textContent.slice(0, 80)));
  assert.deepEqual(overflow, []);
}
async function capture(page, panel, name) {
  await panel.evaluate(el => el.scrollIntoView({ block: "start" }));
  await page.waitForTimeout(300);
  await fits(panel);
  await page.screenshot({ path: join(output, name + ".png") });
}
try {
  for (const [width, theme] of [[320, "dark"], [390, "light"], [820, "light"], [1440, "dark"]]) {
    const scale = width === 320 || width === 820 ? "&textScale=1.3" : "";
    events.length = 0;
    const page = await open(width, theme, "desk-review", scale);
    await page.getByRole("tab", { name: "Portfolio", exact: true }).click();
    const panel = page.getByTestId("pr-desk");
    await capture(page, panel, "desk-" + width);
    await tap(button(panel, "PR decisions 13"));
    await expect(panel).toContainText("PR decisions · 13");
    const search = panel.getByLabel("Search PR or issue key");
    await search.fill("ASMA-98003");
    const row = button(panel, /^example-library#3 /);
    if (width >= 820) { await row.focus(); await page.keyboard.press("Enter"); }
    else await tap(row);
    await expect(panel).toContainText("3 used of 3 allowed");
    await expect(panel).toContainText("Review started");
    await expect(panel).toContainText("Stage updated");
    await expect(panel).toContainText("1 open blocking");
    await expect(panel).not.toContainText("synthetic note");
    await capture(page, row, "decision-" + width);
    await fits(panel);
    await tap(button(panel, "Open PR"));
    await tap(button(panel, "Open Jira"));
    assert(events.includes("[kontor-prototype] linking.openURL https://github.com/Carasent-ASMA/example-library/pull/3"));
    assert(events.includes("[kontor-prototype] linking.openURL https://carasent.atlassian.net/browse/ASMA-98003"));
    await tap(row);
    await expect(search).toHaveValue("ASMA-98003");
    await tap(button(panel, "Blockers 19"));
    await expect(button(panel, /^example-library#/)).toHaveCount(6);
    await tap(button(panel, "Next"));
    await expect(panel).toContainText("7–12 of 19");
    await tap(button(panel, "New commit 1"));
    await tap(button(panel, /^example-library#12 /));
    await expect(panel).toContainText("No matching commit evidence");
    await expect(panel).not.toContainText("used of");
    await tap(button(panel, "Failed starts 1"));
    await expect(panel).toContainText("Missing pnpm lockfile");
    await tap(button(panel, "Seven-day trends"));
    await fits(panel);
    await page.context().close();
    console.log("PASS PR desk", width, theme, scale);

    events.length = 0;
    const settings = await open(width, theme, "source-health", scale);
    const catalog = settings.getByTestId("source-lookup");
    await capture(settings, catalog, "catalog-" + width);
    await expect(catalog).toContainText("162 configured");
    await expect(button(catalog, /^Source details:/)).toHaveCount(5);
    await tap(button(catalog, "Missing 1"));
    await tap(button(catalog, /^Source details: Example roadmap 33 /));
    await expect(catalog).toContainText("Configured file missing");
    await expect(catalog).not.toContainText("synthetic detail");
    await tap(button(catalog, "Clear filters"));
    await tap(button(catalog, "Plans (160)"));
    const field = catalog.getByLabel("Search title or issue key");
    await field.fill("Orchard");
    const plan = button(catalog, /^Source details: Orchard/);
    await expect(plan).toHaveCount(1);
    await field.fill("ASMA-97100");
    if (width >= 820) { await plan.focus(); await settings.keyboard.press("Space"); }
    else await tap(plan);
    await expect(catalog).toContainText("Full content is unverified");
    await expect(catalog).not.toContainText("fixtures/");
    await capture(settings, catalog, "source-" + width);
    const before = await plan.boundingBox();
    assert(!events.some(e => e.includes("sources.read ")));
    const index = events.length;
    await tap(button(catalog, "Open plan"));
    await expect(settings.getByText(/Fictional review document for ASMA-97100/).first()).toBeVisible();
    await tap(button(settings, "Back"));
    await expect(field).toHaveValue("ASMA-97100");
    await expect(plan).toHaveAttribute("aria-expanded", "true");
    await expect(button(catalog, "Plans (160)")).toHaveAttribute("aria-pressed", "true");
    await settings.waitForTimeout(500);
    const after = await plan.boundingBox();
    assert(Math.abs(before.y - after.y) < 50, "Settings scroll lost " + JSON.stringify([before, after]));
    assert.deepEqual(events.slice(index).filter(e => e.includes("sources.read ")), ["[kontor-prototype] sources.read sample-100"]);
    await fits(catalog);
    await settings.context().close();
    console.log("PASS source lookup", width, theme, scale);
  }
  for (const mode of ["stale", "missing", "empty"]) {
    const page = await open(390, "dark", "desk-review", "&desk=" + mode);
    await page.getByRole("tab", { name: "Portfolio", exact: true }).click();
    if (mode === "stale") {
      await expect(button(page, "Marked ready unknown")).toBeDisabled();
      await expect(page.getByTestId("pr-desk")).toContainText("Readiness unknown");
    } else if (mode === "empty") await expect(button(page, "All PRs 0")).toBeVisible();
    else await expect(page.getByText(/Decisions and blockers unknown/)).toBeVisible();
    await page.context().close();
  }
  const offline = await open(320, "light", "source-stale", "&textScale=1.3");
  const catalog = offline.getByTestId("source-lookup");
  await tap(button(catalog, /^Stale \d+/));
  await tap(button(catalog, /^Source details:/).first());
  await expect(catalog).toContainText("Retained");
  await expect(button(catalog, "Open plan")).toHaveCount(0);
  await fits(catalog);
  await offline.context().close();
  assert.deepEqual(errors, []);
  console.log("PASS stale, unavailable and empty reads, no external effects");
} finally {
  if (errors.length) console.error(errors.slice(0, 6));
  await browser.close();
  server.close();
}

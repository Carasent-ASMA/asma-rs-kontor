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
const unimplemented = new Set();
async function open(width, theme, extra = "") {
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
    // Overview requests two unrelated projections absent from this fixture host.
    if (/^\[kontor-prototype\] paseo\.unsupported RPC (pr-desk|work-catalog)\.read$/.test(message.text())) unimplemented.add(message.text());
    else if (message.type() === "error" || message.text().includes("paseo.unsupported")) errors.push(message.text());
  });
  await page.goto(`${origin}/?embed=1&scenario=integrated-review&pointer=${compact ? "coarse" : "fine"}&theme=${theme}${extra}`);
  await page.getByTestId("prototype-bar").waitFor();
  return page;
}
const tab = (page, name) => page.getByRole("tab", { name, exact: true }).click();
const card = page => page.getByTestId("ai-capacity");
const trigger = page => card(page).getByRole("button", { name: /^AI capacity/ });
const switcher = page => page.getByRole("button", { name: "Start or switch session", exact: true }).click();
async function fits(panel) {
  assert(await panel.evaluate(el => [el, ...el.querySelectorAll("div")].every(node => node.scrollWidth <= node.clientWidth + 2)), "capacity content overflows");
}
async function details(page, id, inSwitcher) {
  const root = inSwitcher ? page.getByTestId("kontor-switch-list") : page;
  await root.getByTestId("session-actions-" + id).click();
  await page.getByRole("dialog", { name: "Session actions", exact: true }).getByTestId("session-action-details").click();
  const panel = page.getByTestId(inSwitcher ? "kontor-switch-details" : "sessions-details").getByTestId("ai-capacity");
  await panel.waitFor();
  return panel;
}
try {
  for (const width of [390, 1440]) for (const theme of ["light", "dark"]) {
    const page = await open(width, theme);
    await tab(page, "Overview");
    await expect(trigger(page)).toHaveAttribute("aria-expanded", "false");
    await expect(card(page)).toContainText("1 window at limit");
    await fits(card(page));
    if (width === 390) await trigger(page).tap();
    else { await trigger(page).focus(); await page.keyboard.press("Enter"); }
    await expect(trigger(page)).toHaveAttribute("aria-expanded", "true");
    await expect(card(page)).toContainText("Manual refresh only");
    await expect(card(page)).toContainText("Weekly · Opus · 19% left");
    await expect(card(page)).toContainText("Stale");
    await expect(card(page)).toContainText("Reset unknown");
    await expect(card(page)).toContainText("ZeroSub accounts");
    await fits(card(page));
    await page.screenshot({ path: join(output, `${width}-${theme}-capacity.png`) });
    await trigger(page).click();
    await expect(card(page).getByTestId("capacity-breakdown")).toHaveCount(0);
    await page.getByRole("button", { name: /^More Kontor views/ }).click();
    await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
    await trigger(page).click();
    await expect(card(page)).toContainText("Weekly · 71% left");
    await expect(page.getByTestId("settings-saved-summary")).toHaveCount(1);
    await tab(page, "Sessions");
    const panel = await details(page, "agt_model_report_0", false);
    await expect(panel).toContainText("Move pending");
    await expect(panel).toContainText("limit · stayed");
    await expect(panel).toContainText("Weekly · 71% left");
    await expect(panel).not.toContainText("Report 2");
    await fits(panel);
    await page.screenshot({ path: join(output, `${width}-${theme}-session.png`) });
    await page.getByRole("button", { name: /^Close details:/ }).click();
    await switcher(page);
    if (!await page.getByTestId("kontor-switch-state-all").count()) {
      await page.getByTestId("kontor-switch-more").click();
      await page.getByTestId("kontor-switch-more-all").click();
    } else await page.getByTestId("kontor-switch-state-all").click();
    await page.getByTestId("kontor-switch-search").fill("Model report");
    const unlinked = await details(page, "agt_model_report_1", true);
    await expect(unlinked).toContainText("No verified session report");
    await expect(unlinked).not.toContainText("71% left");
    await page.getByTestId("kontor-switch-details-close").click();
    const linked = await details(page, "agt_model_report_0", true);
    await expect(linked).toContainText("Current account");
    await fits(linked);
    await linked.getByRole("button", { name: /^Open continuation/ }).click();
    await expect(page.getByTestId("host-agent-shim")).toContainText("Observed runtime differs");
    await page.context().close();
    console.log("PASS", width, theme, "overview, settings, both details, continuation");
  }
  for (const [mode, note] of [["unsupported", "Unsupported format"], ["timeout", "Read timed out"], ["empty", "No AI reports"], ["unavailable", "Unavailable"], ["pending", "Reading…"]]) {
    const page = await open(320, "dark", `&textScale=1.3&capacity=${mode}`);
    await tab(page, "Overview");
    await trigger(page).click();
    await expect(card(page)).toContainText(note);
    if (mode === "unsupported" || mode === "timeout") await expect(card(page)).toContainText("43% left");
    await fits(card(page));
    await switcher(page);
    await expect(page.getByTestId("kontor-switch-new-chat")).toBeEnabled();
    await page.context().close();
    console.log("PASS", mode, "320px enlarged text and New chat");
  }
  for (const message of unimplemented) console.log("Fixture gap", message);
  assert.deepEqual(errors, []);
} finally {
  await browser.close();
  server.close();
}

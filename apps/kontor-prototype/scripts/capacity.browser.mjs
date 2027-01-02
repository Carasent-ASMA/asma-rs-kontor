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
    // Portfolio requests two unrelated projections absent from this fixture host.
    if (/^\[kontor-prototype\] paseo\.unsupported RPC (pr-desk|work-catalog)\.read$/.test(message.text())) unimplemented.add(message.text());
    else if (message.type() === "error" || message.text().includes("paseo.unsupported")) errors.push(message.text());
  });
  await page.goto(`${origin}/?embed=1&scenario=integrated-review&pointer=${compact ? "coarse" : "fine"}&theme=${theme}${extra}`);
  await page.getByTestId("prototype-bar").waitFor();
  return page;
}
const tab = (page, name) => page.getByRole("tab", { name, exact: true }).click();
// A wide header shows every view it has room for; the others are in More.
async function view(page, name) {
  if (await page.getByRole("tab", { name, exact: true }).count()) return tab(page, name);
  await page.getByRole("button", { name: /^More Kontor views/ }).click();
  await page.getByRole("menuitem", { name, exact: true }).click();
}
const card = page => page.getByTestId("ai-capacity");
const trigger = page => card(page).getByRole("button", { name: /^AI capacity/ });
const switcher = page => page.getByRole("button", { name: "Start or switch session", exact: true }).click();
async function fits(panel) {
  assert(await panel.evaluate(el => [el, ...el.querySelectorAll("div")].every(node => node.scrollWidth <= node.clientWidth + 2)), "capacity content overflows");
}
async function settle(page) {
  await page.evaluate(async () => {
    await document.fonts?.ready;
    await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
  });
}
async function contained(history) {
  const problem = await history.evaluate(element => {
    const card = element.closest('[data-testid="ai-capacity"]');
    if (!card) return "History is outside the AI capacity card";
    const box = element.getBoundingClientRect(), cardBox = card.getBoundingClientRect();
    if (box.height < 120) return `History height ${Math.round(box.height)} px is too small`;
    if (box.bottom > cardBox.bottom + 1) return `History exceeds its card by ${Math.round(box.bottom - cardBox.bottom)} px`;
    if (element.scrollHeight > element.clientHeight + 2) return `History clips content by ${element.scrollHeight - element.clientHeight} px`;
    const siblings = [...(card.parentElement?.children ?? [])];
    const next = siblings[siblings.indexOf(card) + 1];
    const nextBox = next?.getBoundingClientRect();
    if (nextBox && nextBox.height > 0 && box.bottom > nextBox.top + 1) return `History overlaps the next sibling by ${Math.round(box.bottom - nextBox.top)} px`;
    return null;
  });
  assert.equal(problem, null, problem);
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
  for (const width of [320, 390, 820, 1440]) for (const theme of ["light", "dark"]) {
    const page = await open(width, theme, width === 320 || width === 820 ? "&textScale=1.3" : "");
    await tab(page, "Portfolio");
    const panelButton = name => card(page).getByRole("button", { name, exact: typeof name === "string" });
    async function activate(name) {
      const button = panelButton(name);
      await button.waitFor();
      if (width < 500) await button.tap();
      else { await button.focus(); await page.keyboard.press("Enter"); }
    }
    await expect(trigger(page)).toHaveAttribute("aria-expanded", "true");
    await expect(card(page)).toContainText("1 window at limit");
    await expect(card(page)).toContainText("Account A");
    await expect(card(page)).toContainText("Account B");
    await expect(card(page)).not.toContainText("126 credits left");
    await expect(card(page)).toContainText("1 session on restricted accounts");
    await expect(card(page)).toContainText("$27.25");
    await page.screenshot({ path: join(output, `${width}-${theme}-capacity.png`) });
    await fits(card(page));
    await activate("1 session on restricted accounts");
    await activate(/^Details · Model report/);
    await expect(page.getByTestId("capacity-details")).toContainText("Session account");
    await page.getByTestId("capacity-details").getByRole("button", { name: "Close", exact: true }).click();
    await activate(/^Codex · Account B/);
    await expect(card(page)).toContainText("85% left · 15% used");
    await activate(/^Other reports/);
    await expect(card(page)).toContainText("126 credits left");
    await activate(/^Codex · Report 1/);
    await expect(card(page)).toContainText("43% left · 57% used");
    await activate(/^Claude · Report 3/);
    await expect(card(page)).toContainText("Weekly · Opus · Unknown");
    await expect(card(page)).not.toContainText("19% left");
    await expect(card(page)).toContainText("Stale");
    await activate(/^Cursor · Report 6/);
    await expect(card(page)).toContainText("Manual refresh only");
    await fits(card(page));
    await activate("OpenCode usage");
    const usage = card(page).getByTestId("opencode-usage");
    await expect(usage).toContainText("$7.00");
    await panelButton("7 days").evaluate(el => el.scrollIntoView({ block: "center", behavior: "instant" }));
    await page.screenshot({ path: join(output, `${width}-${theme}-totals.png`) });
    await expect(usage).toContainText("2 unpriced");
    await expect(usage).toContainText("Partial estimate");
    await expect(usage).toContainText("50%");
    for (const [days, cost] of [["7 days", "$7.00"], ["30 days", "$30.00"], ["Today", "$1.00"]]) {
      await activate(days);
      await expect(usage).toContainText(cost);
      await expect(usage).toContainText("$27.25");
      await fits(card(page));
    }
    for (const metric of ["Cache", "Output", "Input", "Cost"]) {
      await activate(metric);
      await expect(panelButton(metric)).toHaveAttribute("aria-pressed", "true");
    }
    await page.screenshot({ path: join(output, `${width}-${theme}-usage.png`) });

    await activate(/^DeepSeek · Connected/);
    await expect(usage).toContainText("Model B · Unpriced");
    await expect(usage).toContainText("Reasoning");
    await expect(usage).toContainText("New input");
    await expect(usage).toContainText("Cache write");
    await activate(/^Provider 3 · Connected/);
    await expect(usage).toContainText("No usage this period");
    await expect(panelButton(/^Provider 4 · History/)).toHaveCount(1);
    await fits(card(page));
    await activate("History");
    const history = card(page).getByTestId("capacity-history");
    await history.waitFor();
    await expect(history).toContainText("Used %");
    await expect(history).toContainText("Local time");
    await expect(history).toContainText("Limit episodes");
    await expect(history).toContainText("Account block estimates");
    await expect(history).toContainText("Codex · Account A · ");
    await expect(history.getByRole("img")).toBeVisible();
    await settle(page);
    await contained(history);
    await fits(card(page));
    await page.screenshot({ path: join(output, `${width}-${theme}-history.png`) });
    await expect(history.getByRole("button", { name: "Models", exact: true })).toBeVisible();
    await history.getByRole("button", { name: "5 hours", exact: true }).click();
    await expect(history).toContainText("· 5 hours ·");
    await history.getByRole("button", { name: "Weekly", exact: true }).click();
    await expect(history).toContainText("· Weekly ·");
    await expect(history).not.toContainText("· 5 hours ·");
    await settle(page);
    await contained(history);
    await fits(card(page));
    await activate("Custom");
    const fromDate = history.getByLabel("From date, YYYY-MM-DD");
    const toDate = history.getByLabel("To date, YYYY-MM-DD");
    await fromDate.fill("2026-02-30");
    await toDate.fill("2026-03-01");
    await history.getByRole("button", { name: "Apply dates", exact: true }).click();
    await expect(history).toContainText("Use real dates");
    const calendar = new Date(), start = new Date(calendar.getFullYear(), calendar.getMonth(), calendar.getDate() - 6);
    const key = date => `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, "0")}-${String(date.getDate()).padStart(2, "0")}`;
    await fromDate.fill(key(start));
    await toDate.fill(key(calendar));
    await history.getByRole("button", { name: "Apply dates", exact: true }).click();
    await expect(history).toContainText(key(start) + " → " + key(calendar));
    await history.getByRole("button", { name: /^Providers and accounts/ }).click();
    await history.getByRole("button", { name: "Codex", exact: true }).first().click();
    const weeklyLegend = await history.getByText(/· Weekly ·/).allTextContents();
    expect(weeklyLegend.length).toBeGreaterThan(0);
    expect(weeklyLegend.every(text => text.includes("Codex") && !text.includes("Claude"))).toBe(true);
    await history.getByRole("button", { name: /^Account block estimates/ }).click();
    await expect(history).toContainText("No proven human wait is available");
    await history.getByRole("button", { name: /^Coverage, gaps and exact values/ }).click();
    await expect(history).toContainText("observed");
    await settle(page);
    await contained(history);
    await fits(card(page));
    await page.screenshot({ path: join(output, `${width}-${theme}-history-exact.png`) });
    await activate("Accounts");
    await activate("Refresh AI capacity");
    await expect(card(page)).toContainText("1 session on restricted accounts");
    await trigger(page).click();
    await expect(card(page).getByTestId("capacity-breakdown")).toHaveCount(0);
    await view(page, "Settings");
    await trigger(page).click();
    await activate("OpenCode usage");
    await expect(card(page)).toContainText("API-equivalent cost");
    await expect(page.getByTestId("settings-saved-summary")).toHaveCount(1);
    await view(page, "Sessions");
    if (width >= 820) await page.getByTestId("sessions-search").fill("Model report");
    else {
      await page.getByTestId("sessions-mobile-search-trigger").click();
      await page.getByTestId("sessions-search").fill("Model report");
    }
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
    await expect(linked).toContainText("Account move");
    await fits(linked);
    await linked.getByRole("button", { name: /^Open continuation/ }).click();
    await expect(page.getByTestId("host-agent-shim")).toContainText("Observed runtime differs");
    await page.context().close();
    console.log("PASS", width, theme, "overview, settings, both details, continuation");
  }
  for (const [mode, note] of [["unsupported", "Unsupported format"], ["timeout", "Read timed out"], ["empty", "No AI reports"], ["unavailable", "Unavailable"], ["pending", "Reading…"], ["partial", "Connections · Partial"]]) {
    const page = await open(320, "dark", `&textScale=1.3&capacity=${mode}`);
    await tab(page, "Portfolio");
    await expect(card(page)).toContainText(note);
    if (mode === "unsupported" || mode === "timeout") await expect(card(page)).toContainText("43%");
    await fits(card(page));
    await switcher(page);
    await expect(page.getByTestId("kontor-switch-new-chat")).toBeEnabled();
    await page.context().close();
    console.log("PASS", mode, "320px enlarged text and New chat");
  }
  for (const width of [320, 1280]) {
    const page = await open(width, width === 320 ? "dark" : "light", "&capacity=large&textScale=1.3");
    await tab(page, "Portfolio");
    await card(page).getByRole("button", { name: "OpenCode usage" }).click();
    const usage = card(page).getByTestId("opencode-usage");
    for (const value of ["1.44B", "1.4B", "125K", "1M", "12.3K", "1.5K sessions", "$78.25", "Input · 1.44B"]) {
      await expect(usage).toContainText(value);
    }
    await fits(card(page));
    const exact = usage.getByRole("button", { name: "Exact counts" });
    await exact.evaluate(el => el.scrollIntoView({ block: "start", behavior: "instant" }));
    await page.screenshot({ path: join(output, `${width}-large-counts.png`) });
    if (width === 320) await exact.tap();
    else { await exact.focus(); await page.keyboard.press("Enter"); }
    await expect(exact).toHaveAttribute("aria-pressed", "true");
    await usage.getByRole("button", { name: /^DeepSeek · Connected/ }).click();
    for (const n of [1435000000, 1400000000, 999999, 12300]) {
      const value = await page.evaluate(count => count.toLocaleString(), n);
      const fields = usage.getByText(value, { exact: true });
      await expect(fields).toHaveCount(3);
      if (n === 1435000000) assert(await fields.evaluateAll(elements => elements.every(el => {
        const range = document.createRange();
        range.selectNodeContents(el);
        return range.getClientRects().length === 1;
      })), "Exact count split across lines");
    }
    await fits(card(page));
    await exact.click();
    await expect(exact).toHaveAttribute("aria-pressed", "false");
    await page.context().close();
    console.log("PASS", width, "compact and exact totals, provider and model counts");
  }
  const many = await open(390, "dark", "&capacity=many");
  await tab(many, "Portfolio");
  const links = card(many).getByRole("button", { name: /^Details · Model report/ });
  await card(many).getByRole("button", { name: "7 sessions on restricted accounts" }).tap();
  await expect(links).toHaveCount(5);
  await card(many).getByRole("button", { name: "Next", exact: true }).tap();
  await expect(links).toHaveCount(2);
  await card(many).getByRole("button", { name: "Previous", exact: true }).tap();
  await expect(links).toHaveCount(5);
  await many.context().close();
  console.log("PASS paged links for confirmed routes");
  for (const message of unimplemented) console.log("Fixture gap", message);
  assert.deepEqual(errors, []);
} finally {
  await browser.close();
  server.close();
}

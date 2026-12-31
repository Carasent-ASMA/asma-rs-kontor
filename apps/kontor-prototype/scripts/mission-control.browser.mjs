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
const browser = await chromium.launch({ executablePath: process.env.CHROMIUM, args: ["--disable-background-networking"] }).catch(error => { server.close(); throw error; });
const errors = [], events = [];
async function open(width, theme, textScale = 1, scenario = "integrated-review", extra = "") {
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
    if (/^\[kontor-prototype\] paseo\.unsupported RPC (pr-desk|work-catalog)\.read$/.test(message.text())) return;
    if (message.type() === "error" || message.text().includes("paseo.unsupported")) errors.push(message.text());
  });
  await page.goto(`${origin}/?embed=1&scenario=${scenario}&pointer=${compact ? "coarse" : "fine"}&theme=${theme}&textScale=${textScale}${extra}`);
  await page.getByTestId("prototype-bar").waitFor();
  await settle(page);
  return page;
}
async function settle(page) {
  await page.evaluate(async () => { await document.fonts?.ready; await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))); });
}
async function goTo(page, name) {
  const tab = page.getByRole("tab", { name, exact: true });
  if (await tab.count()) await tab.click();
  else {
    await page.getByRole("button", { name: /^More Kontor views/ }).click();
    await page.getByRole("menuitem", { name, exact: true }).click();
  }
  await settle(page);
}
async function tap(page, locator) {
  if (await page.evaluate(() => matchMedia("(pointer: coarse)").matches)) await locator.tap();
  else await locator.click();
}
async function overflow(page) {
  return page.evaluate(() => {
    const bad = [];
    const doc = document.documentElement;
    if (doc.scrollWidth > doc.clientWidth + 1) bad.push({ where: "document", scrollWidth: doc.scrollWidth, clientWidth: doc.clientWidth });
    for (const el of document.querySelectorAll("div,[data-testid]")) {
      if (el.scrollWidth <= el.clientWidth + 2) continue;
      const style = getComputedStyle(el);
      if (style.overflowX === "auto" || style.overflowX === "scroll") continue;
      if (style.overflowX === "hidden" && style.textOverflow === "ellipsis") continue;
      if (el.closest('[data-testid="kontor-header-measure"], [aria-hidden="true"]')) continue;
      bad.push({ text: (el.textContent || "").slice(0, 60), scrollWidth: el.scrollWidth, clientWidth: el.clientWidth });
    }
    return bad.slice(0, 10);
  });
}
async function brokenWords(page, ignoredTestIds = []) {
  return page.evaluate((ignored) => {
    const problems = [];
    const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT, {
      acceptNode(node) {
        const parent = node.parentElement;
        if (!parent) return NodeFilter.FILTER_REJECT;
        const style = getComputedStyle(parent);
        if (style.display === "none" || style.visibility === "hidden" || parent.closest('[aria-hidden="true"]')) return NodeFilter.FILTER_REJECT;
        if (ignored.some(id => parent.closest(`[data-testid="${id}"]`))) return NodeFilter.FILTER_REJECT;
        if (!node.textContent.trim()) return NodeFilter.FILTER_REJECT;
        return NodeFilter.FILTER_ACCEPT;
      },
    });
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      const text = node.textContent;
      for (const match of text.matchAll(/[A-Za-z]{3,}/g)) {
        const range = document.createRange();
        range.setStart(node, match.index);
        range.setEnd(node, match.index + match[0].length);
        const rects = [...range.getClientRects()].filter(rect => rect.width > 0);
        if (new Set(rects.map(rect => Math.round(rect.top))).size > 1) problems.push({ word: match[0], text: text.slice(0, 60) });
      }
    }
    return problems.slice(0, 10);
  }, ignoredTestIds);
}
async function checkLayout(page, label, ignored = []) {
  assert.deepEqual(await overflow(page), [], `${label}: horizontal overflow`);
  assert.deepEqual(await brokenWords(page, ignored), [], `${label}: word split across lines`);
}
const box = locator => locator.evaluate(el => { const rect = el.getBoundingClientRect(); return { width: rect.width, height: rect.height }; });
try {
  for (const width of [320, 390, 768, 1440]) for (const theme of ["dark", "light"]) for (const scale of [1, 2]) {
    const page = await open(width, theme, scale);
    const label = `${width}/${theme}/${scale}x`;
    await expect(page.getByRole("heading", { name: "Mission Control", exact: true })).toBeVisible();
    await expect(page.getByTestId("mission-priority")).toContainText("Permission requested");
    await expect(page.getByRole("button", { name: "Open session waiting for input: QA • ASMA-99103 verify results", exact: true })).toBeVisible();
    await expect(page.getByRole("button", { name: /^Needs you · \d+$/ })).toBeVisible();
    await expect(page.getByRole("button", { name: "Advanced · Unknown", exact: true })).toBeDisabled();
    await expect(page.getByRole("button", { name: "Stale · Unknown", exact: true })).toBeDisabled();
    await expect(page.getByRole("button", { name: "Mark seen", exact: true })).toBeVisible();
    await expect(page.getByRole("button", { name: /^Show more events · \d+$/ })).toBeVisible();
    const all = page.getByRole("button", { name: /^All \d+$/ });
    const allBox = await box(all);
    assert(allBox.width >= 44 && allBox.height >= 44, `${label}: All control is ${JSON.stringify(allBox)}`);
    const priorityBox = await box(page.getByRole("button", { name: "Open session waiting for input: QA • ASMA-99103 verify results", exact: true }));
    assert(priorityBox.height >= 44 && priorityBox.width >= 44, `${label}: priority control is ${JSON.stringify(priorityBox)}`);
    for (const name of ["Needs you", "At risk", "Advanced", "Stale"]) {
      const tileBox = await box(page.getByRole("button", { name: new RegExp(`^${name} · `) }));
      assert(tileBox.height >= 44 && tileBox.width >= 44, `${label}: ${name} tile is ${JSON.stringify(tileBox)}`);
    }
    await checkLayout(page, `${label} Mission Control`);
    await page.screenshot({ path: join(output, `mission-${width}-${theme}-${scale}.png`) });

    await goTo(page, "Portfolio");
    await expect(page.getByRole("heading", { name: "Portfolio", exact: true })).toBeVisible();
    await expect(page.getByTestId("ai-capacity")).toBeVisible();
    for (const name of ["Open inbox", "Open decisions", "Open Tokenomics role usage", "Delivery evidence"]) await expect(page.getByRole("button", { name, exact: true })).toBeVisible();
    await expect(page.getByText("Sessions by project", { exact: true })).toBeVisible();
    assert.equal(await page.getByRole("button", { name: /^(Capacity & cost|Effort & effectiveness)$/ }).count(), 0, `${label}: unqualified sub-tabs`);
    assert.equal(await page.getByLabel("Portfolio views").count(), 0, `${label}: sub-tab group remains`);
    // Capacity internals are unchanged by this task; check everything else, plus the old sub-tab words everywhere.
    await checkLayout(page, `${label} Portfolio`, ["ai-capacity"]);
    await page.screenshot({ path: join(output, `portfolio-${width}-${theme}-${scale}.png`) });
    await page.context().close();
    console.log("PASS mission/portfolio", label);
  }

  for (const [width, theme, scale] of [[320, "dark", 2], [1440, "light", 1]]) {
    const page = await open(width, theme, scale, "mission-control");
    const label = `${width}/${theme}/${scale}x`;
    await expect(page.getByTestId("mission-priority")).toContainText("Permission requested");
    const decision = page.getByRole("button", { name: "Open decision source: Confirm the rollout date", exact: true });
    await decision.waitFor();
    const priority = page.getByTestId("mission-priority");
    await expect(priority).toContainText("Operator");
    await expect(priority).toContainText("Recorded fixture decision for review");
    await expect(priority).toContainText("Deadline unknown");
    await expect(priority).toContainText("Source read");
    await expect(priority.getByRole("button", { name: "1 more", exact: true })).toBeVisible();
    const order = await priority.evaluate(el => {
      const buttons = [...el.querySelectorAll('[role="button"]')];
      const live = buttons.find(button => button.getAttribute("aria-label") === "Open session waiting for input: QA • ASMA-99103 verify results");
      const captured = buttons.find(button => button.getAttribute("aria-label") === "Open decision source: Confirm the rollout date");
      return Boolean(live && captured && (live.compareDocumentPosition(captured) & Node.DOCUMENT_POSITION_FOLLOWING));
    });
    assert(order, `${label}: live permission must precede the captured decision`);
    const decisionBox = await box(decision);
    assert(decisionBox.height >= 44 && decisionBox.width >= 44, `${label}: decision control is ${JSON.stringify(decisionBox)}`);
    await checkLayout(page, `${label} Mission Control decision card`);
    const mark = events.length;
    await tap(page, decision);
    await expect.poll(() => events.slice(mark).some(line => line.includes("linking.openURL https://example.org/decision"))).toBe(true);
    await page.screenshot({ path: join(output, `priority-${width}-${theme}-${scale}.png`) });
    await tap(page, page.getByRole("button", { name: "Open session waiting for input: QA • ASMA-99103 verify results", exact: true }));
    await expect(page.getByTestId("host-agent-shim")).toBeVisible();
    await page.context().close();
    console.log("PASS priority and decision", label);
  }

  {
    const page = await open(390, "dark", 1, "mission-control");
    await tap(page, page.getByTestId("kontor-context-picker"));
    await tap(page, page.getByRole("menuitem", { name: /^Plan: Sessions organisation/ }));
    await expect(page.getByTestId("kontor-context-picker")).toHaveAttribute("aria-label", /Plan: Sessions organisation/);
    await expect(page.getByText("Sessions organisation", { exact: true }).first()).toBeVisible();
    await expect(page.getByTestId("mission-priority")).toBeVisible();
    await checkLayout(page, "390/dark/1x scoped Mission Control");
    await tap(page, page.getByRole("button", { name: "Back", exact: true }));
    await expect(page.getByTestId("kontor-context-picker")).toHaveAttribute("aria-label", "All projects");
    const needs = page.getByRole("button", { name: /^Needs you · \d+$/ });
    await tap(page, needs);
    await expect(needs).toHaveAttribute("aria-pressed", "true");
    await goTo(page, "Portfolio");
    await expect(page.getByRole("heading", { name: "Portfolio", exact: true })).toBeVisible();
    await tap(page, page.getByRole("button", { name: "Back", exact: true }));
    await expect(page.getByRole("heading", { name: "Mission Control", exact: true })).toBeVisible();
    await expect(page.getByRole("button", { name: /^Needs you · \d+$/ })).toHaveAttribute("aria-pressed", "true");
    await page.context().close();
    console.log("PASS touch scope and Back restore");
  }

  {
    const page = await open(1440, "light", 1);
    const risk = page.getByRole("button", { name: /^At risk · \d+$/ });
    await risk.focus();
    await page.keyboard.press("Enter");
    await expect(risk).toHaveAttribute("aria-pressed", "true");
    await page.keyboard.press("Enter");
    await expect(risk).toHaveAttribute("aria-pressed", "false");
    const row = page.getByRole("button", { name: / sessions · / }).first();
    await row.focus();
    await page.keyboard.press("Enter");
    await expect(row).toHaveAttribute("aria-expanded", "true");
    await expect(page.getByRole("button", { name: /^Open chat / }).first()).toBeVisible();
    await checkLayout(page, "1440/light/1x keyboard expanded Mission Control");
    await page.screenshot({ path: join(output, "keyboard-expanded-1440.png") });
    await page.context().close();
    console.log("PASS keyboard tile and row");
  }

  {
    const page = await open(390, "light", 1, "desk-review");
    assert.equal(await page.getByTestId("pr-desk").count(), 0, "Desk is not repeated on Mission Control");
    await goTo(page, "Portfolio");
    await expect(page.getByTestId("pr-desk")).toBeVisible();
    await expect(page.getByTestId("pr-desk")).toContainText("PR decisions");
    await expect(page.getByTestId("ai-capacity")).toBeVisible();
    await page.context().close();
    console.log("PASS Portfolio review desk path");
  }

  assert.deepEqual(errors, []);
  console.log("PASS Mission Control and Portfolio browser checks", { views: 16 });
} finally {
  if (errors.length) console.error(errors.slice(0, 8));
  await browser.close();
  server.close();
}

// Run after the production Vite build. Serve only that build to a fresh, synthetic host.
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";

const { chromium, expect } = createRequire(new URL("../../console/package.json", import.meta.url))("@playwright/test");
const output = process.env.EVIDENCE_DIR;
assert(output);
await mkdir(output, { recursive: true });
const targetSession = "QA • ASMA-99103 verify results";
const targetButton = `Open session waiting for input: ${targetSession}`;
const fixedClock = "2026-12-30T18:40:00Z";
const heightFor = width => width === 1440 ? 1000 : 844;
const firstScreenChecks = [];
const firstScreenFailures = [];
let negativeControlEvidence = null;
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
  const context = await browser.newContext({ viewport: { width, height: heightFor(width) }, hasTouch: compact, serviceWorkers: "block" });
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
  await page.clock.setFixedTime(new Date(fixedClock));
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
async function inspectFirstScreen(page, width, height) {
  return page.evaluate(({ targetLabel, width, height }) => {
    const buttons = [...document.querySelectorAll('[role="button"]')];
    const matching = buttons.filter(button => button.getAttribute("aria-label") === targetLabel);
    const button = matching[0] ?? null;
    const priority = document.querySelector('[data-testid="mission-priority"]');
    const meta = document.querySelector('[data-testid="overview-meta"]');
    const heading = [...document.querySelectorAll('[role="heading"]')].find(element => element.textContent === "Mission Control") ?? null;
    const scope = heading?.parentElement ? [...heading.parentElement.children].find(element => element !== heading && (element.textContent || "").trim() === "All projects") ?? null : null;
    const tile = buttons.find(element => /^Needs you · /.test(element.getAttribute("aria-label") || "")) ?? null;
    const nav = document.querySelector('[aria-label="Kontor views"]');
    const vv = window.visualViewport;
    const doc = document.scrollingElement;
    let scroller = button?.parentElement ?? null;
    while (scroller) {
      const style = getComputedStyle(scroller);
      if ((style.overflowY === "auto" || style.overflowY === "scroll") && scroller.scrollHeight > scroller.clientHeight) break;
      scroller = scroller.parentElement;
    }
    const rect = button?.getBoundingClientRect() ?? null;
    const scrollRect = scroller?.getBoundingClientRect() ?? null;
    const navRect = nav?.getBoundingClientRect() ?? null;
    const priorityRect = priority?.getBoundingClientRect() ?? null;
    const metaRect = meta?.getBoundingClientRect() ?? null;
    const tileRect = tile?.getBoundingClientRect() ?? null;
    const headingRect = heading?.getBoundingClientRect() ?? null;
    const scopeRect = scope?.getBoundingClientRect() ?? null;
    const hitAt = (x, y) => {
      if (!button) return null;
      const hit = document.elementFromPoint(x, y);
      return hit ? { tag: hit.tagName, ours: hit === button || button.contains(hit), label: hit.getAttribute("aria-label"), text: (hit.textContent || "").slice(0, 60) } : null;
    };
    const x = rect ? rect.left + rect.width / 2 : 0;
    const follows = (before, after) => Boolean(before && after && (before.compareDocumentPosition(after) & Node.DOCUMENT_POSITION_FOLLOWING));
    return {
      inner: [window.innerWidth, window.innerHeight],
      visualViewport: vv ? { width: vv.width, height: vv.height, scale: vv.scale, offsetLeft: vv.offsetLeft, offsetTop: vv.offsetTop, pageLeft: vv.pageLeft, pageTop: vv.pageTop } : null,
      windowScroll: [window.scrollX, window.scrollY],
      documentScroll: [doc?.scrollLeft ?? null, doc?.scrollTop ?? null],
      documentWidth: { scrollWidth: doc?.scrollWidth ?? null, clientWidth: doc?.clientWidth ?? null },
      scroller: scroller && scrollRect ? { scrollLeft: scroller.scrollLeft, scrollTop: scroller.scrollTop,
        client: [scroller.clientWidth, scroller.clientHeight], scroll: [scroller.scrollWidth, scroller.scrollHeight],
        rect: { left: scrollRect.left, right: scrollRect.right, top: scrollRect.top, bottom: scrollRect.bottom } } : null,
      button: button && rect ? { left: rect.left, right: rect.right, top: rect.top, bottom: rect.bottom, width: rect.width, height: rect.height, text: (button.textContent || "").trim() } : null,
      matchingButtons: matching.length,
      hitTop: rect ? hitAt(x, rect.top + 1) : null,
      hitBottom: rect ? hitAt(x, rect.bottom - 1) : null,
      nav: navRect ? { left: navRect.left, right: navRect.right, top: navRect.top, bottom: navRect.bottom } : null,
      priorityCount: document.querySelectorAll('[data-testid="mission-priority"]').length,
      waitsCount: document.querySelectorAll('[data-testid="goal-waits"]').length,
      order: {
        titleBeforeScope: follows(heading, scope),
        scopeBeforePriority: follows(scope, priority),
        priorityBeforeMeta: follows(priority, meta),
        priorityBeforeCounts: follows(priority, tile),
        metaBeforeCounts: follows(meta, tile),
      },
      rectOrder: {
        headingToScope: headingRect && scopeRect ? scopeRect.top - headingRect.bottom : null,
        scopeToPriority: scopeRect && priorityRect ? priorityRect.top - scopeRect.bottom : null,
        priorityToMeta: priorityRect && metaRect ? metaRect.top - priorityRect.bottom : null,
        priorityToCounts: priorityRect && tileRect ? tileRect.top - priorityRect.bottom : null,
      },
    };
  }, { targetLabel: targetButton, width, height });
}
async function checkFirstScreen(page, width, height, label) {
  const metrics = await inspectFirstScreen(page, width, height);
  const problems = [];
  const require = (passed, problem) => { if (!passed) problems.push(problem); };
  require(metrics.inner[0] === width && metrics.inner[1] === height, `inner size ${JSON.stringify(metrics.inner)}`);
  require(Boolean(metrics.visualViewport && Math.abs(metrics.visualViewport.width - width) <= 0.5 && Math.abs(metrics.visualViewport.height - height) <= 0.5
    && metrics.visualViewport.scale === 1 && metrics.visualViewport.offsetLeft === 0 && metrics.visualViewport.offsetTop === 0), `visual viewport ${JSON.stringify(metrics.visualViewport)}`);
  require(metrics.windowScroll[0] === 0 && metrics.windowScroll[1] === 0 && metrics.documentScroll[0] === 0 && metrics.documentScroll[1] === 0,
    `initial page scroll window=${JSON.stringify(metrics.windowScroll)} document=${JSON.stringify(metrics.documentScroll)}`);
  require(metrics.documentWidth.scrollWidth <= width && metrics.documentWidth.clientWidth === width, `document width ${JSON.stringify(metrics.documentWidth)}`);
  require(Boolean(metrics.scroller && metrics.scroller.scrollLeft === 0 && metrics.scroller.scrollTop === 0), `initial scroller ${JSON.stringify(metrics.scroller)}`);
  require(metrics.matchingButtons === 1, `expected one target button, found ${metrics.matchingButtons}`);
  require(metrics.priorityCount === 1, `expected one priority card, found ${metrics.priorityCount}`);
  require(metrics.order.titleBeforeScope && metrics.order.scopeBeforePriority && metrics.order.priorityBeforeMeta && metrics.order.priorityBeforeCounts,
    `document order ${JSON.stringify(metrics.order)}`);
  require(metrics.order.metaBeforeCounts && metrics.rectOrder.scopeToPriority >= -0.5 && metrics.rectOrder.priorityToMeta >= -0.5 && metrics.rectOrder.priorityToCounts >= -0.5,
    `visual order ${JSON.stringify(metrics.rectOrder)}`);
  if (metrics.button) {
    const b = metrics.button;
    require(b.width >= 44 && b.height >= 44, `control size ${b.width}x${b.height}`);
    require(b.left >= 0 && b.right <= width && b.top >= 0 && b.bottom <= height, `button outside viewport ${JSON.stringify(b)}`);
    require(Boolean(metrics.scroller && b.top >= metrics.scroller.rect.top - 0.5 && b.bottom <= metrics.scroller.rect.bottom + 0.5
      && b.left >= metrics.scroller.rect.left - 0.5 && b.right <= metrics.scroller.rect.right + 0.5), `button clipped by scroller ${JSON.stringify(metrics.scroller)}`);
    require(metrics.hitTop?.ours === true && metrics.hitBottom?.ours === true, `elementFromPoint edges top=${JSON.stringify(metrics.hitTop)} bottom=${JSON.stringify(metrics.hitBottom)}`);
    if (metrics.nav) {
      const overlap = !(metrics.nav.bottom <= b.top + 0.5 || metrics.nav.top >= b.bottom - 0.5);
      require(!overlap, `navigation overlaps button nav=${JSON.stringify(metrics.nav)} button=${JSON.stringify(b)}`);
      if (width < 768) require(b.bottom <= metrics.nav.top - 0.5, `no bottom-navigation clearance button bottom=${b.bottom} nav top=${metrics.nav.top}`);
    } else if (width < 768) require(false, "bottom navigation missing");
    require(b.text.includes("Review input"), `unexpected target button text ${b.text}`);
  } else require(false, "target button missing");
  return { label, metrics, problems };
}
async function writeFirstScreenEvidence() {
  await writeFile(join(output, "mission-first-screen.json"), JSON.stringify({ checks: firstScreenChecks, negativeControl: negativeControlEvidence, failures: firstScreenFailures }, null, 2));
}
try {
  for (const width of [320, 390, 768, 1440]) for (const theme of ["dark", "light"]) for (const scale of [1, 2]) {
    const page = await open(width, theme, scale);
    const label = `${width}/${theme}/${scale}x`;
    await expect(page.getByRole("heading", { name: "Mission Control", exact: true })).toBeVisible();
    await expect(page.getByTestId("mission-priority")).toContainText("Permission requested");
    await page.getByRole("button", { name: targetButton, exact: true }).waitFor();
    const checked = await checkFirstScreen(page, width, heightFor(width), label);
    firstScreenChecks.push(checked);
    await page.screenshot({ path: join(output, `mission-${width}-${theme}-${scale}.png`) });
    if (checked.problems.length) {
      firstScreenFailures.push({ label, problems: checked.problems });
      await page.context().close();
      console.log("FAIL first-screen access", label, checked.problems);
      continue;
    }
    await expect(page.getByRole("button", { name: targetButton, exact: true })).toBeVisible();
    await expect(page.getByRole("button", { name: /^Needs you · \d+$/ })).toBeVisible();
    await expect(page.getByRole("button", { name: "Advanced · Unknown", exact: true })).toBeDisabled();
    await expect(page.getByRole("button", { name: "Stale · Unknown", exact: true })).toBeDisabled();
    await expect(page.getByRole("button", { name: "Mark seen", exact: true })).toBeVisible();
    await expect(page.getByRole("button", { name: /^Show more events · \d+$/ })).toBeVisible();
    const all = page.getByRole("button", { name: /^All \d+$/ });
    const allBox = await box(all);
    assert(allBox.width >= 44 && allBox.height >= 44, `${label}: All control is ${JSON.stringify(allBox)}`);
    const priorityBox = await box(page.getByRole("button", { name: targetButton, exact: true }));
    assert(priorityBox.height >= 44 && priorityBox.width >= 44, `${label}: priority control is ${JSON.stringify(priorityBox)}`);
    for (const name of ["Needs you", "At risk", "Advanced", "Stale"]) {
      const tileBox = await box(page.getByRole("button", { name: new RegExp(`^${name} · `) }));
      assert(tileBox.height >= 44 && tileBox.width >= 44, `${label}: ${name} tile is ${JSON.stringify(tileBox)}`);
    }
    await checkLayout(page, `${label} Mission Control`);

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

  await writeFirstScreenEvidence();
  if (firstScreenFailures.length) {
    console.error("FIRST-SCREEN FAILURES");
    for (const failure of firstScreenFailures) console.error(`${failure.label}: ${failure.problems.join("; ")}`);
    assert.fail(`First-screen access failed for ${firstScreenFailures.length} view(s): ${firstScreenFailures.map(failure => failure.label).join(", ")}`);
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
    const order = await priority.evaluate((el, expected) => {
      const buttons = [...el.querySelectorAll('[role="button"]')];
      const live = buttons.find(button => button.getAttribute("aria-label") === expected);
      const captured = buttons.find(button => button.getAttribute("aria-label") === "Open decision source: Confirm the rollout date");
      return Boolean(live && captured && (live.compareDocumentPosition(captured) & Node.DOCUMENT_POSITION_FOLLOWING));
    }, targetButton);
    assert(order, `${label}: live permission must precede the captured decision`);
    const decisionBox = await box(decision);
    assert(decisionBox.height >= 44 && decisionBox.width >= 44, `${label}: decision control is ${JSON.stringify(decisionBox)}`);
    await checkLayout(page, `${label} Mission Control decision card`);
    const mark = events.length;
    await tap(page, decision);
    await expect.poll(() => events.slice(mark).some(line => line.includes("linking.openURL https://example.org/decision"))).toBe(true);
    await page.screenshot({ path: join(output, `priority-${width}-${theme}-${scale}.png`) });
    await tap(page, page.getByRole("button", { name: targetButton, exact: true }));
    await expect(page.getByTestId("host-agent-shim")).toBeVisible();
    await expect(page.getByTestId("host-agent-shim")).toContainText(targetSession);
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
    await expect(page.getByTestId("mission-priority")).toHaveCount(1);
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
    await tap(page, page.getByRole("button", { name: "Start or switch session", exact: true }));
    await expect(page.getByTestId("kontor-switch-sheet")).toBeVisible();
    await page.context().close();
    console.log("PASS touch scope, Back and session switch");
  }

  {
    const page = await open(1440, "light", 1);
    const urgent = page.getByRole("button", { name: targetButton, exact: true });
    await urgent.focus();
    await expect(urgent).toBeFocused();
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

  {
    const page = await open(320, "dark", 2);
    await expect(page.getByRole("heading", { name: "Mission Control", exact: true })).toBeVisible();
    await page.getByRole("button", { name: targetButton, exact: true }).waitFor();
    const baseline = await checkFirstScreen(page, 320, 844, "negative-control baseline");
    assert.deepEqual(baseline.problems, [], `negative control baseline failed: ${baseline.problems.join("; ")}`);
    const restored = await page.evaluate(() => {
      const priority = document.querySelector('[data-testid="mission-priority"]');
      const tiles = [...document.querySelectorAll('[role="button"]')].filter(element => /^(Needs you|At risk|Advanced|Stale) · /.test(element.getAttribute("aria-label") || ""));
      const lastTile = tiles[tiles.length - 1];
      if (!priority || !lastTile?.parentElement) return { moved: false };
      lastTile.parentElement.after(priority);
      return { moved: true, parentText: (priority.parentElement?.textContent || "").slice(0, 40) };
    });
    assert.equal(restored.moved, true, "negative control: former priority position could not be restored");
    const former = await checkFirstScreen(page, 320, 844, "negative-control former-order 320/dark/2x");
    assert(former.problems.length > 0, "negative control: former order was not rejected");
    assert(former.problems.some(problem => /outside viewport|clipped|elementFromPoint|clearance|order/.test(problem)),
      `negative control failed for an unexpected reason: ${JSON.stringify(former.problems)}`);
    negativeControlEvidence = { restored, problems: former.problems, metrics: former.metrics };
    await writeFirstScreenEvidence();
    console.log("PASS negative control: former priority order rejected", former.problems);
    await page.context().close();
  }

  assert.deepEqual(errors, []);
  await writeFirstScreenEvidence();
  console.log("PASS Mission Control and Portfolio browser checks", { views: 16 });
} finally {
  if (errors.length) console.error(errors.slice(0, 8));
  await browser.close();
  server.close();
}

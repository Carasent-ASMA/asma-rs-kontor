// Synthetic Portfolio Delivery preview browser check. Evidence belongs outside the repository (pass an ignored/--output dir).
import assert from "node:assert/strict";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { parseArgs } from "node:util";

const { values } = parseArgs({
  options: Object.fromEntries(["playwright", "executable", "origin", "output"].map((key) => [key, { type: "string" }])),
});
for (const key of ["playwright", "executable", "origin", "output"]) assert(values[key], `Explicit --${key} required`);
const origin = new URL(values.origin).origin;
assert.equal(new URL(origin).hostname, "127.0.0.1", "Use the isolated loopback preview");
const { chromium } = createRequire(import.meta.url)(values.playwright);
const browser = await chromium.launch({ executablePath: values.executable, headless: true, args: ["--disable-background-networking"] });
const errors = [];
const denied = [];
const failures = [];
const records = [];
await mkdir(values.output, { recursive: true });

const WIDTHS = [320, 390, 768, 1440];
const THEMES = ["dark", "light"];
const HEIGHTS = { 320: 844, 390: 844, 768: 1024, 1440: 1000 };
const EVIDENCE = /Evidence \d+ of \d+ proven/g;

function check(condition, name, detail) {
  if (!condition) failures.push({ name, detail });
  return condition;
}
function pngSize(buffer) {
  assert(buffer.length >= 24 && buffer.subarray(1, 4).toString("ascii") === "PNG", "PNG signature");
  return { width: buffer.readUInt32BE(16), height: buffer.readUInt32BE(20) };
}
async function screenshot(page, name, { fullPage = false, dpr, width, height }) {
  const path = `${values.output}/${name}.png`;
  await page.screenshot({ path, fullPage });
  const size = pngSize(await readFile(path));
  const px = (css) => Math.round(css * dpr);
  check(size.width === px(width), `${name} PNG width`, { expected: px(width), actual: size.width, dpr });
  if (!fullPage) check(size.height === px(height), `${name} PNG height`, { expected: px(height), actual: size.height, dpr });
  return { path, ...size };
}

async function open(width, theme, extra = "") {
  const height = HEIGHTS[width];
  const dpr = width <= 390 ? 2 : 1;
  const context = await browser.newContext({
    viewport: { width, height },
    deviceScaleFactor: dpr,
    hasTouch: width < 500,
    isMobile: width < 500,
    serviceWorkers: "block",
  });
  await context.route("**/*", (route) => {
    const request = route.request();
    if (request.method() === "GET" && new URL(request.url()).origin === origin) return route.continue();
    denied.push(request.url());
    return route.abort();
  });
  await context.routeWebSocket("**/*", (socket) => { denied.push(socket.url()); socket.close(); });
  const page = await context.newPage();
  page.setDefaultTimeout(10_000);
  page.on("pageerror", (error) => errors.push(error.message));
  page.on("console", (message) => { if (message.type() === "error") errors.push(message.text()); });
  await page.goto(`${origin}/portfolio-delivery.html?theme=${theme}${extra}`);
  await page.getByTestId("portfolio-delivery").waitFor();
  await page.evaluate(async () => {
    await document.fonts.ready;
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
  });
  const csp = await page.locator('meta[http-equiv="Content-Security-Policy"]').getAttribute("content");
  check(/connect-src 'none'/.test(csp ?? ""), "CSP blocks connections", { csp });
  return { context, page, dpr, height };
}

async function geometry(page, requestedWidth, requestedHeight, enlarged) {
  return page.evaluate(({ requestedWidth, requestedHeight, enlarged }) => {
    const round = (value) => Math.round(value * 100) / 100;
    const rect = (element) => {
      if (!element) return null;
      const box = element.getBoundingClientRect();
      return { left: round(box.left), right: round(box.right), top: round(box.top), bottom: round(box.bottom), width: round(box.width), height: round(box.height) };
    };
    const visible = (element) => {
      const style = getComputedStyle(element);
      const box = element.getBoundingClientRect();
      return box.width > 0 && box.height > 0 && style.display !== "none" && style.visibility !== "hidden";
    };
    const hasOwnText = (element) => [...element.childNodes].some((node) => node.nodeType === Node.TEXT_NODE && node.textContent.trim().length > 0);
    const labelElements = [...document.querySelectorAll("*")].filter((element) => visible(element) && (hasOwnText(element) || (element.getAttribute("aria-label") ?? "").trim().length > 0));
    const offenders = [];
    let maxRight = 0;
    let minLeft = Infinity;
    for (const element of labelElements) {
      const box = element.getBoundingClientRect();
      maxRight = Math.max(maxRight, box.right);
      minLeft = Math.min(minLeft, box.left);
      if (box.right > requestedWidth + 0.5 || box.left < -0.5) {
        offenders.push({
          tag: element.tagName,
          testId: element.getAttribute("data-testid"),
          ariaLabel: element.getAttribute("aria-label"),
          text: (element.textContent ?? "").trim().slice(0, 80),
          rect: rect(element),
        });
      }
    }
    const tabStrip = document.querySelector('[data-testid="portfolio-preview-tabs"]') ?? [...document.querySelectorAll("div")].find((element) => {
      const text = (element.textContent ?? "").replace(/\s+/g, "");
      return text === "DeliveryCapacity&costEffort&effectiveness" && element.children.length >= 3;
    });
    const tabs = tabStrip ? [...tabStrip.children].map((element) => {
      const textElement = element.firstElementChild ?? element;
      const style = getComputedStyle(textElement);
      return {
        text: (element.textContent ?? "").trim(),
        rect: rect(element),
        fontSize: parseFloat(style.fontSize),
        lineHeight: parseFloat(style.lineHeight),
      };
    }) : [];
    const rows = [...document.querySelectorAll('[data-testid^="portfolio-goal-ASMA-"]')];
    const firstRow = rows[0] ?? null;
    const title = firstRow ? [...firstRow.querySelectorAll("*")].find((element) => hasOwnText(element) && (element.textContent ?? "").trim() === "Harbor export") ?? null : null;
    const milestone = firstRow?.querySelector('[role="progressbar"]') ?? null;
    const stageLabels = ["plan", "build", "qualify", "merge", "deploy"];
    const stageHeadings = stageLabels.map((key) => rect(document.querySelector(`[data-testid="portfolio-stage-heading-${key}"]`)));
    const stageBars = stageLabels.map((key) => rect(firstRow?.querySelector(`[data-testid="portfolio-stage-bar-${key}"]`) ?? null));
    const stageHeadingTexts = stageLabels.map((key) => document.querySelector(`[data-testid="portfolio-stage-heading-${key}"]`)?.textContent ?? null);
    const stageHeadingFits = stageLabels.map((key) => {
      const element = document.querySelector(`[data-testid="portfolio-stage-heading-${key}"]`);
      if (!element) return null;
      const range = document.createRange();
      range.selectNodeContents(element);
      const textRects = [...range.getClientRects()].filter((entry) => entry.width > 0 && entry.height > 0);
      const box = element.getBoundingClientRect();
      const lines = new Set(textRects.map((entry) => Math.round(entry.top * 100) / 100)).size;
      return {
        key,
        textRects: textRects.length,
        lines,
        scrollWidth: element.scrollWidth,
        clientWidth: element.clientWidth,
        textLeft: textRects.length ? round(Math.min(...textRects.map((entry) => entry.left))) : null,
        textRight: textRects.length ? round(Math.max(...textRects.map((entry) => entry.right))) : null,
        boxLeft: round(box.left),
        boxRight: round(box.right),
      };
    });
    const evidenceCounts = rows.map((row) => ({
      id: row.getAttribute("data-testid"),
      visibleCount: ((row.innerText ?? "").match(/Evidence \d+ of \d+ proven/g) ?? []).length,
      visibleText: row.innerText ?? "",
      ariaLabel: row.getAttribute("aria-label"),
    }));
    const evidenceHeaders = [...document.querySelectorAll("*")].filter((element) => hasOwnText(element) && (element.textContent ?? "").trim() === "Evidence milestones").length;
    return {
      requestedWidth,
      requestedHeight,
      enlarged,
      innerWidth: window.innerWidth,
      outerWidth: window.outerWidth,
      devicePixelRatio: window.devicePixelRatio,
      visualWidth: window.visualViewport?.width ?? window.innerWidth,
      visualHeight: window.visualViewport?.height ?? window.innerHeight,
      clientWidth: document.documentElement.clientWidth,
      scrollWidth: document.documentElement.scrollWidth,
      bodyScrollWidth: document.body.scrollWidth,
      scrollHeight: document.documentElement.scrollHeight,
      scrollX: window.scrollX,
      scrollY: window.scrollY,
      activeElement: document.activeElement?.tagName ?? null,
      maxLabelRight: round(maxRight),
      minLabelLeft: Number.isFinite(minLeft) ? round(minLeft) : null,
      labelOffenders: offenders.slice(0, 20),
      tabStrip: rect(tabStrip),
      tabParent: rect(tabStrip?.parentElement ?? null),
      tabs,
      firstRow: rect(firstRow),
      firstTitle: rect(title),
      firstMilestone: rect(milestone),
      firstRowAria: firstRow?.getAttribute("aria-label") ?? null,
      trendScope: document.querySelector('[data-testid="portfolio-trend-scope"]')?.textContent ?? null,
      trendAsOf: document.querySelector('[data-testid="portfolio-trend-asof"]')?.textContent ?? null,
      stageHeadings,
      stageBars,
      stageHeadingTexts,
      stageHeadingFits,
      trendCard: rect(document.querySelector('[data-testid="portfolio-trend-card"]')),
      goalsCard: rect(document.querySelector('[data-testid="portfolio-goals-card"]')),
      detailPanes: document.querySelectorAll('[data-testid="portfolio-goal-detail"]').length,
      evidenceHeaders,
      evidenceCounts,
    };
  }, { requestedWidth, requestedHeight, enlarged });
}

function checkGeometry(label, width, height, metrics, dpr, enlarged) {
  check(Math.abs(metrics.visualWidth - width) <= 0.5, `${label} visual viewport width`, { requested: width, visual: metrics.visualWidth, inner: metrics.innerWidth });
  check(metrics.scrollWidth <= width + 1 && metrics.scrollWidth <= metrics.visualWidth + 1, `${label} horizontal scrollWidth`, {
    requested: width, visual: metrics.visualWidth, inner: metrics.innerWidth, scrollWidth: metrics.scrollWidth, bodyScrollWidth: metrics.bodyScrollWidth,
  });
  check(metrics.labelOffenders.length === 0, `${label} label bounds`, {
    requested: width, visual: metrics.visualWidth, maxRight: metrics.maxLabelRight, minLeft: metrics.minLabelLeft, offenders: metrics.labelOffenders,
  });
  check(Boolean(metrics.tabStrip && metrics.tabParent), `${label} tab strip present`);
  if (metrics.tabStrip && metrics.tabParent) {
    check(metrics.tabStrip.right <= metrics.tabParent.right + 0.5 && metrics.tabStrip.left >= metrics.tabParent.left - 0.5, `${label} tab strip constrained to parent`, {
      strip: metrics.tabStrip, parent: metrics.tabParent, requested: width,
    });
    check(metrics.tabs.length === 3, `${label} tab count`, metrics.tabs);
    for (const tab of metrics.tabs) {
      check(tab.rect && tab.rect.width > 0 && tab.rect.height >= 38 - 0.5, `${label} tab target size`, tab);
      check(tab.rect && tab.rect.right <= metrics.visualWidth + 0.5 && tab.rect.left >= -0.5, `${label} tab label bounds`, tab);
      check(tab.fontSize >= 13 - 0.01 && tab.lineHeight >= 20 - 0.01, `${label} tab text size`, tab);
    }
  }
  check(metrics.evidenceCounts.length === 6, `${label} six goal rows`, metrics.evidenceCounts);
  for (const row of metrics.evidenceCounts) {
    check(row.visibleCount === 1, `${label} one proven evidence count per row`, row);
    check((row.ariaLabel ?? "").includes("Evidence "), `${label} accessible evidence summary preserved`, row);
  }
  const blocked = metrics.evidenceCounts.find((row) => row.id === "portfolio-goal-ASMA-4102");
  const unknown = metrics.evidenceCounts.find((row) => row.id === "portfolio-goal-ASMA-4106");
  check(Boolean(blocked?.visibleText.includes("Blocked:") && blocked?.ariaLabel.includes("Blocked:")), `${label} dependency state preserved`, blocked);
  check(Boolean(unknown?.visibleText.includes("Dependency risk unknown") && unknown?.ariaLabel.includes("Dependency risk unknown")), `${label} unknown dependency state preserved`, unknown);
  check(metrics.evidenceHeaders === 0, `${label} no detail header before selection`, { headers: metrics.evidenceHeaders });
  check(metrics.detailPanes === 0, `${label} no detail pane before selection`, { panes: metrics.detailPanes });
  check((metrics.trendScope ?? "").includes("Whole portfolio") && (metrics.trendScope ?? "").includes("delivery history"), `${label} portfolio-wide trend scope explicit`, {
    trendScope: metrics.trendScope,
  });
  check((metrics.trendAsOf ?? "").includes("Current period in progress") && (metrics.trendAsOf ?? "").includes("evidence as of"), `${label} current period as-of disclosure`, {
    trendAsOf: metrics.trendAsOf,
  });
  check(metrics.stageHeadingTexts.join(",") === "Plan,Build,Qualify,Merge,Deploy", `${label} stage heading labels`, metrics.stageHeadingTexts);
  for (const heading of metrics.stageHeadingFits ?? []) {
    check(Boolean(heading), `${label} stage heading measured`);
    if (!heading) continue;
    check(heading.lines === 1, `${label} stage heading ${heading.key} stays on one intact line`, heading);
    check(heading.textRects === 1, `${label} stage heading ${heading.key} is not split`, heading);
    check(heading.scrollWidth <= heading.clientWidth + 1, `${label} stage heading ${heading.key} is not clipped`, heading);
    check(Boolean(heading.textLeft !== null && heading.textRight !== null
      && heading.textLeft >= heading.boxLeft - 0.5 && heading.textRight <= heading.boxRight + 0.5), `${label} stage heading ${heading.key} text stays inside its column`, heading);
  }
  for (let index = 0; index < 5; index++) {
    const heading = metrics.stageHeadings[index];
    const bar = metrics.stageBars[index];
    check(Boolean(heading && bar && heading.width > 0 && bar.width > 0), `${label} stage column ${index} present`, { heading, bar });
    if (!heading || !bar) continue;
    const headingCenter = heading.left + heading.width / 2;
    const barCenter = bar.left + bar.width / 2;
    check(Math.abs(headingCenter - barCenter) <= 1.5, `${label} stage heading ${index} aligned with bar`, {
      heading, bar, headingCenter: Math.round(headingCenter * 100) / 100, barCenter: Math.round(barCenter * 100) / 100,
    });
    check(Math.abs(heading.width - bar.width) <= 1.5, `${label} stage heading ${index} width matches bar`, { heading, bar });
    check(heading.right <= metrics.visualWidth + 0.5 && heading.left >= -0.5, `${label} stage heading ${index} within viewport`, heading);
  }
  if (width < 1000) {
    check(Boolean(metrics.trendCard && metrics.goalsCard && metrics.trendCard.top >= metrics.goalsCard.bottom - 0.5), `${label} compact trend below list`, {
      trend: metrics.trendCard, goals: metrics.goalsCard,
    });
  } else {
    check(Boolean(metrics.trendCard && metrics.goalsCard && metrics.trendCard.left < metrics.goalsCard.left && metrics.trendCard.top <= metrics.goalsCard.top + 20), `${label} desktop trend stays left of list`, {
      trend: metrics.trendCard, goals: metrics.goalsCard,
    });
  }
  if (!enlarged && width <= 390) {
    const row = metrics.firstRow;
    const title = metrics.firstTitle;
    const milestone = metrics.firstMilestone;
    check(Boolean(row && row.top >= 0 && row.bottom <= height + 0.5), `${label} first goal row in first viewport`, { row, viewportHeight: height });
    check(Boolean(title && title.top >= 0 && title.bottom <= height + 0.5), `${label} first goal title in first viewport`, { title, viewportHeight: height });
    check(Boolean(milestone && milestone.top >= 0 && milestone.bottom <= height + 0.5), `${label} first goal milestone in first viewport`, { milestone, viewportHeight: height });
  }
}

async function verifyOpenDetail(page, label) {
  await page.getByTestId("portfolio-goal-detail").waitFor();
  const detail = page.getByTestId("portfolio-goal-detail");
  check((await page.getByTestId("portfolio-goal-detail").count()) === 1, `${label} one detail pane`, { count: await page.getByTestId("portfolio-goal-detail").count() });
  const headers = await page.getByRole("heading", { name: "Evidence milestones", exact: true }).count();
  check(headers === 1, `${label} one Evidence milestones header`, { headers });
  const text = await detail.innerText();
  for (const expected of ["Evidence milestones", "Merged", "Qualified", "Released", "Deployed", "Investment", "unknown. Per-goal attribution is unknown.", "wider window"]) {
    check(text.includes(expected), `${label} detail text ${expected}`);
  }
  check(!text.includes("Tokens ·") && !text.includes("API-equivalent cost") && !text.includes("Agent time ·"), `${label} unknown effort hides unqualified totals`, { text });
  check(!text.includes(". per-goal attribution"), `${label} unknown effort sentence casing`, { text });
  const asOf = await page.getByTestId("portfolio-trend-asof").innerText();
  check(asOf.includes("Current period in progress") && asOf.includes("evidence as of"), `${label} as-of disclosure visible with detail`, { asOf });
}

async function backFromDetail(page, phone, label) {
  const back = page.getByRole("button", { name: /Back to goals/ });
  if (phone) await back.tap();
  else {
    await back.focus();
    check((await back.evaluate((element) => element === document.activeElement)), `${label} Back has keyboard focus`);
    await page.keyboard.press("Enter");
  }
  await page.getByTestId("portfolio-goal-detail").waitFor({ state: "detached" });
  check((await page.getByTestId("portfolio-goal-detail").count()) === 0, `${label} Back closes detail`);
}

async function exercisePeriodAndTools(page, label) {
  const period = page.getByTestId("portfolio-preview-period-control");
  await period.getByRole("button", { name: /Last 7 days/ }).click();
  check((await page.locator("body").innerText()).includes("23 Dec – 29 Dec · Oslo"), `${label} 7 day period`);
  await period.getByRole("button", { name: /Last 30 days/ }).click();
  check((await page.locator("body").innerText()).includes("30 Nov – 29 Dec · Oslo"), `${label} 30 day period`);
  await period.getByRole("button", { name: /Custom period/ }).click();
  const from = period.getByLabel("Custom period start date");
  const to = period.getByLabel("Custom period end date");
  await from.fill("2026-12-10");
  await to.fill("2026-12-01");
  await period.getByRole("button", { name: /Apply custom period/ }).click();
  check((await period.innerText()).includes("Start date must be on or before the end date."), `${label} custom date validation`);
  await from.fill("2026-12-01");
  await to.fill("2026-12-10");
  await period.getByRole("button", { name: /Apply custom period/ }).click();
  check((await page.locator("body").innerText()).includes("1 Dec – 10 Dec · Oslo"), `${label} custom date apply`);
  check((await period.getByRole("button", { name: /Custom period, selected/ }).count()) === 1, `${label} custom period selected state`);
  const compare = period.getByRole("button", { name: /Comparing with previous period/ });
  check((await compare.getAttribute("aria-pressed")) === "true", `${label} previous comparison selected`);
  await compare.click();
  check((await period.getByRole("button", { name: /Compare with previous period/ }).getAttribute("aria-pressed")) === "false", `${label} comparison off state`);
  check(!(await period.innerText()).includes("vs 21 Nov – 30 Nov"), `${label} comparison removed from label when off`);
  await period.getByRole("button", { name: /Compare with previous period/ }).click();
  await period.getByRole("button", { name: /Last 30 days/ }).click();
  await page.getByTestId("portfolio-tools").getByRole("button", { name: "Tokenomics", exact: true }).click();
  check((await page.getByTestId("portfolio-preview-notice").innerText()).includes("Tokenomics"), `${label} tool callback notice`);
  await page.getByRole("button", { name: /Verified deployments chart data/ }).click();
  check((await page.getByTestId("portfolio-trend-data").innerText()).includes("30 Nov–2 Dec: 1"), `${label} chart data disclosure`);
}

async function exerciseNormal(page, width, theme) {
  const label = `${width} ${theme} normal`;
  const phone = width < 500;
  const row = page.getByTestId("portfolio-goal-ASMA-4104");
  await row.scrollIntoViewIfNeeded();
  if (phone) await row.tap();
  else {
    await row.focus();
    check(await row.evaluate((element) => element === document.activeElement), `${label} row keyboard focus`);
    await page.keyboard.press("Enter");
  }
  await verifyOpenDetail(page, label);
  const decisionSource = page.getByRole("button", { name: "Open decision source: Earlier rollout note" });
  check((await decisionSource.count()) === 1, `${label} decision source action available`, { count: await decisionSource.count() });
  if (phone) await decisionSource.tap(); else await decisionSource.click();
  const sourceNotice = await page.getByTestId("portfolio-preview-notice").innerText();
  check(sourceNotice.includes("https://example.invalid/synthetic/decisions/earlier-rollout"), `${label} safe decision source callback`, { sourceNotice });
  await screenshot(page, `${width}-${theme}-normal-detail`, { fullPage: false, dpr: width <= 390 ? 2 : 1, width, height: HEIGHTS[width] });
  await backFromDetail(page, phone, label);
  if (!phone) {
    await row.scrollIntoViewIfNeeded();
    await row.focus();
    check(await row.evaluate((element) => element === document.activeElement), `${label} row refocused for Space`);
    await page.keyboard.press(" ");
    await verifyOpenDetail(page, `${label} Space`);
    await backFromDetail(page, false, `${label} Space`);
  }
  const scope = page.getByTestId("portfolio-scope-banner");
  const signal = page.getByRole("button", { name: /Workstream Signal/ });
  await signal.scrollIntoViewIfNeeded();
  if (phone) await signal.tap(); else await signal.click();
  await scope.waitFor();
  const scopeText = await scope.innerText();
  check(scopeText.startsWith("List filter · Signal · 2 of 6 goals."), `${label} workstream filter banner`, { scopeText });
  const filteredText = await page.locator("body").innerText();
  check(filteredText.includes("10 vs 6 previously"), `${label} filtered trend stays portfolio-wide`);
  check(filteredText.includes("not filtered to Signal"), `${label} filtered scope explicit`);
  check((await page.getByTestId("portfolio-goal-ASMA-4101").count()) === 0, `${label} workstream filter hides other rows`);
  const open = page.getByRole("button", { name: /Open goals/ });
  if (phone) await open.tap(); else await open.click();
  check((await page.getByTestId("portfolio-goal-ASMA-4102").count()) === 1, `${label} open filter keeps blocked goal`);
  await (phone ? page.getByRole("button", { name: /All goals/ }).tap() : page.getByRole("button", { name: /All goals/ }).click());
  await (phone ? page.getByRole("button", { name: /Workstream All/ }).tap() : page.getByRole("button", { name: /Workstream All/ }).click());
  check((await page.getByTestId("portfolio-goal-ASMA-4101").count()) === 1, `${label} clearing filters restores rows`);
  const deliveredFilter = page.getByRole("button", { name: /Delivered goals/ });
  const openFilter = page.getByRole("button", { name: /Open goals/ });
  const allFilter = page.getByRole("button", { name: /All goals/ });
  await (phone ? deliveredFilter.tap() : deliveredFilter.click());
  check((await page.getByTestId("portfolio-goal-ASMA-4101").count()) === 1, `${label} delivered filter includes fully delivered Harbor`);
  check((await page.getByTestId("portfolio-goal-ASMA-4104").count()) === 0, `${label} delivered filter excludes incomplete Search`);
  await (phone ? openFilter.tap() : openFilter.click());
  check((await page.getByTestId("portfolio-goal-ASMA-4101").count()) === 0, `${label} open filter excludes fully delivered Harbor`);
  check((await page.getByTestId("portfolio-goal-ASMA-4104").count()) === 1, `${label} open filter keeps incomplete Search`);
  const openCountText = await page.locator("body").innerText();
  check(openCountText.includes("5 listed goals · 0 delivered · 5 open"), `${label} open state totals truthful`, { openCountText });
  await (phone ? allFilter.tap() : allFilter.click());
  check((await page.getByTestId("portfolio-goal-ASMA-4101").count()) === 1, `${label} all filter restores Harbor`);
  if (width === 1440) await exercisePeriodAndTools(page, label);
}

async function exerciseEnlarged(page, width, theme) {
  const label = `${width} ${theme} text2x`;
  const phone = width < 500;
  const row = page.getByTestId("portfolio-goal-ASMA-4101");
  await row.scrollIntoViewIfNeeded();
  const visible = await page.evaluate(() => {
    const row = document.querySelector('[data-testid="portfolio-goal-ASMA-4101"]');
    const title = [...(row?.querySelectorAll("*") ?? [])].find((element) => [...element.childNodes].some((node) => node.nodeType === Node.TEXT_NODE && node.textContent.trim() === "Harbor export"));
    const milestone = row?.querySelector('[role="progressbar"]');
    const inside = (element) => {
      if (!element) return false;
      const box = element.getBoundingClientRect();
      return box.top >= 0 && box.bottom <= (window.visualViewport?.height ?? window.innerHeight) + 0.5;
    };
    return { row: inside(row), title: inside(title), milestone: inside(milestone) };
  });
  check(visible.title && visible.milestone, `${label} first row title and milestone reachable after scroll`, visible);
  if (phone) await row.tap();
  else {
    await row.focus();
    check(await row.evaluate((element) => element === document.activeElement), `${label} row keyboard focus`);
    await page.keyboard.press("Enter");
  }
  await verifyOpenDetail(page, label);
  await backFromDetail(page, phone, label);
  const after = await page.evaluate(() => ({
    scrollWidth: document.documentElement.scrollWidth,
    visualWidth: window.visualViewport?.width ?? window.innerWidth,
    detail: document.querySelectorAll('[data-testid="portfolio-goal-detail"]').length,
  }));
  check(after.detail === 0, `${label} detail closed`);
  check(after.scrollWidth <= after.visualWidth + 1, `${label} no overflow after interaction`, after);
}

try {
  for (const width of WIDTHS) {
    for (const theme of THEMES) {
      for (const enlarged of [false, true]) {
        const label = `${width} ${theme} ${enlarged ? "text2x" : "normal"}`;
        let session;
        try {
          session = await open(width, theme, enlarged ? "&textScale=2" : "");
          const { page, dpr, height } = session;
          const initial = await geometry(page, width, height, enlarged);
          records.push({ label, initial });
          checkGeometry(label, width, height, initial, dpr, enlarged);
          await screenshot(page, `${width}-${theme}-${enlarged ? "text2x" : "normal"}-viewport`, { fullPage: false, dpr, width, height });
          await screenshot(page, `${width}-${theme}-${enlarged ? "text2x" : "normal"}-full`, { fullPage: true, dpr, width, height });
          if (enlarged) await exerciseEnlarged(page, width, theme);
          else await exerciseNormal(page, width, theme);
        } catch (error) {
          failures.push({ name: `${label} scenario`, detail: error?.stack ?? String(error) });
        } finally {
          if (session) await session.context.close().catch(() => {});
        }
      }
    }
  }
  for (const variant of ["partial", "stale", "unavailable"]) {
    const label = `1440 dark ${variant}`;
    let session;
    try {
      session = await open(1440, "dark", `&evidence=${variant}`);
      const { page, dpr, height } = session;
      const text = await page.locator("body").innerText();
      if (variant === "partial") {
        check(text.includes("Partial coverage"), `${label} label`);
        check(text.includes("Comparison unavailable"), `${label} comparison`);
        check(text.includes("Observed lower bound"), `${label} lower bound`);
      }
      if (variant === "stale") {
        check(text.includes("Stale delivery history"), `${label} label`);
        check(text.includes("stale history"), `${label} comparison`);
      }
      if (variant === "unavailable") {
        check(text.includes("Delivery history unavailable"), `${label} label`);
        check(!text.includes("0 vs 0"), `${label} no fake zero`);
      }
      await page.getByTestId("portfolio-goal-ASMA-4104").click();
      await page.getByTestId("portfolio-goal-detail").waitFor();
      const detailText = await page.getByTestId("portfolio-goal-detail").innerText();
      check(!detailText.includes("Tokens ·") && !detailText.includes("API-equivalent cost") && !detailText.includes("Agent time ·"), `${label} hides unqualified effort totals`, { detailText });
      check(detailText.includes("Per-goal attribution is unknown."), `${label} explains unknown attribution`, { detailText });
      const metrics = await geometry(page, 1440, height, false);
      check(metrics.scrollWidth <= 1441, `${label} no horizontal overflow`, metrics);
      await screenshot(page, `1440-dark-${variant}-full`, { fullPage: true, dpr, width: 1440, height });
    } catch (error) {
      failures.push({ name: `${label} scenario`, detail: error?.stack ?? String(error) });
    } finally {
      if (session) await session.context.close().catch(() => {});
    }
  }
  {
    const label = "1440 dark restored and conflicting selection";
    let restored;
    let conflicting;
    try {
      restored = await open(1440, "dark", "&goal=ASMA-4104");
      await restored.page.getByTestId("portfolio-goal-detail").waitFor();
      check((await restored.page.getByTestId("portfolio-goal-detail").innerText()).includes("Search latency"), `${label} restores selection`);
      conflicting = await open(1440, "dark", "&goal=ASMA-4104&workstream=harbor");
      check((await conflicting.page.getByTestId("portfolio-goal-detail").count()) === 0, `${label} hidden selection has no detail`);
      check((await conflicting.page.getByTestId("portfolio-goal-ASMA-4104").count()) === 0, `${label} hidden selection has no row`);
    } catch (error) {
      failures.push({ name: `${label} scenario`, detail: error?.stack ?? String(error) });
    } finally {
      if (restored) await restored.context.close().catch(() => {});
      if (conflicting) await conflicting.context.close().catch(() => {});
    }
  }
  {
    const label = "1440 dark evidence source link";
    let session;
    try {
      session = await open(1440, "dark", "&goal=ASMA-4105");
      const { page } = session;
      await page.getByTestId("portfolio-goal-detail").waitFor();
      const evidenceLink = page.getByRole("button", { name: "Open evidence: Synthetic routing pull request" });
      check((await evidenceLink.count()) === 1, `${label} evidence action available`, { count: await evidenceLink.count() });
      await evidenceLink.click();
      const notice = await page.getByTestId("portfolio-preview-notice").innerText();
      check(notice.includes("https://example.invalid/synthetic/evidence/account-pr"), `${label} safe evidence source callback`, { notice });
      check((await page.getByTestId("portfolio-goal-detail").innerText()).includes("wider window"), `${label} detail keeps unknown investment`);
    } catch (error) {
      failures.push({ name: `${label} scenario`, detail: error?.stack ?? String(error) });
    } finally {
      if (session) await session.context.close().catch(() => {});
    }
  }
  check(denied.length === 0, "no external requests", denied);
  check(errors.length === 0, "no browser errors", errors);
  const report = { ok: failures.length === 0, failures, records, denied, errors, screenshots: values.output };
  await writeFile(`${values.output}/report.json`, JSON.stringify(report, null, 2));
  if (failures.length > 0) {
    console.error("FAIL", JSON.stringify({ failures: failures.map((failure) => ({ name: failure.name, detail: failure.detail })), report: `${values.output}/report.json` }, null, 2));
    process.exitCode = 1;
  } else {
    console.log("PASS", JSON.stringify({ screenshots: values.output, report: `${values.output}/report.json`, scenarios: records.length }));
  }
} finally {
  await browser.close();
}

// Synthetic Portfolio Delivery preview browser check. Evidence belongs outside the repository (pass an ignored/--output dir).
import assert from "node:assert/strict";
import { mkdir } from "node:fs/promises";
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
await mkdir(values.output, { recursive: true });

async function open(width, extra = "", theme = "dark") {
  const context = await browser.newContext({
    viewport: { width, height: width < 500 ? 844 : 1000 },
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
  await page.waitForTimeout(250);
  assert.match(await page.locator('meta[http-equiv="Content-Security-Policy"]').getAttribute("content"), /connect-src 'none'/);
  return { context, page };
}
const noOverflow = (page) => page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1);
const bodyText = (page) => page.locator("body").innerText();

try {
  {
    const { context, page } = await open(1440);
    assert.equal(await noOverflow(page), true, "desktop overflow");
    const text = await bodyText(page);
    for (const expected of [
      "Where work stands",
      "Whole portfolio · all 4 workstreams · all work · delivery history",
      "10 vs 6 previously",
      "Verified deployments",
      "Current milestones",
      "Needs a decision",
      "Goals today",
    ]) assert(text.includes(expected), `desktop visible text: ${expected}`);
    for (const id of ["ASMA-4101", "ASMA-4102", "ASMA-4103", "ASMA-4104", "ASMA-4105", "ASMA-4106"]) {
      assert.equal(await page.getByTestId(`portfolio-goal-${id}`).count(), 1, `goal ${id}`);
    }
    const chart = page.getByTestId("portfolio-trend-chart");
    assert.equal(await chart.getAttribute("role"), "img");
    assert((await chart.getAttribute("aria-label"))?.includes("Current period 30 Nov – 29 Dec: 10"));
    assert((await chart.getAttribute("aria-label"))?.includes("Previous period 31 Oct – 29 Nov: 6"));
    await page.screenshot({ path: `${values.output}/delivery-1440-complete.png`, fullPage: true });

    await page.getByRole("button", { name: /Workstream Harbor/ }).click();
    assert((await page.getByTestId("portfolio-scope-banner").innerText()).startsWith("List filter · Harbor · 1 of 6 goals."));
    assert.equal(await page.getByTestId("portfolio-goal-ASMA-4102").count(), 0);
    assert((await bodyText(page)).includes("10 vs 6 previously"), "trend stays portfolio-wide under a workstream filter");
    assert((await bodyText(page)).includes("not filtered to Harbor"));
    assert.equal(await noOverflow(page), true, "filtered overflow");

    await page.getByRole("button", { name: /Open goals/ }).click();
    await page.getByRole("button", { name: /Workstream All/ }).click();
    assert.equal(await page.getByTestId("portfolio-goal-ASMA-4101").count(), 0, "Open hides delivered goals");
    await page.getByRole("button", { name: /All goals/ }).click();

    const row = page.getByTestId("portfolio-goal-ASMA-4104");
    await row.focus();
    await page.keyboard.press("Enter");
    await page.getByTestId("portfolio-goal-detail").waitFor();
    const detailText = await page.getByTestId("portfolio-goal-detail").innerText();
    for (const expected of ["Evidence milestones", "Merged", "Qualified", "Released", "Deployed", "Investment", "per-goal attribution is unknown"]) {
      assert(detailText.includes(expected), `detail text: ${expected}`);
    }
    await page.screenshot({ path: `${values.output}/delivery-1440-detail.png`, fullPage: true });
    await page.getByRole("button", { name: /Back to goals/ }).click();
    assert.equal(await page.getByTestId("portfolio-goal-detail").count(), 0);
    await row.focus();
    await page.keyboard.press(" ");
    await page.getByTestId("portfolio-goal-detail").waitFor();
    await page.getByRole("button", { name: /Back to goals/ }).click();

    const period = page.getByTestId("portfolio-preview-period-control");
    await period.getByRole("button", { name: /Last 7 days/ }).click();
    assert((await bodyText(page)).includes("23 Dec – 29 Dec · Oslo"));
    await period.getByRole("button", { name: /Last 30 days/ }).click();
    assert((await bodyText(page)).includes("30 Nov – 29 Dec · Oslo"));
    await period.getByRole("button", { name: /Custom period/ }).click();
    const from = period.getByLabel("Custom period start date");
    const to = period.getByLabel("Custom period end date");
    await from.fill("2026-12-10");
    await to.fill("2026-12-01");
    await period.getByRole("button", { name: /Apply custom period/ }).click();
    assert((await period.innerText()).includes("Start date must be on or before the end date."));
    await from.fill("2026-12-01");
    await to.fill("2026-12-10");
    await period.getByRole("button", { name: /Apply custom period/ }).click();
    assert((await bodyText(page)).includes("1 Dec – 10 Dec · Oslo"));
    assert.equal(await period.getByRole("button", { name: /Custom period, selected/ }).count(), 1);
    const compare = period.getByRole("button", { name: /Comparing with previous period/ });
    assert.equal(await compare.getAttribute("aria-pressed"), "true");
    await compare.click();
    assert.equal(await period.getByRole("button", { name: /Compare with previous period/ }).getAttribute("aria-pressed"), "false");
    assert(!(await period.innerText()).includes("vs 21 Nov – 30 Nov"));
    await period.getByRole("button", { name: /Compare with previous period/ }).click();
    await period.getByRole("button", { name: /Last 30 days/ }).click();

    await page.getByTestId("portfolio-tools").getByRole("button", { name: "Tokenomics", exact: true }).click();
    assert((await page.getByTestId("portfolio-preview-notice").innerText()).includes("Tokenomics"));
    await page.getByRole("button", { name: /Verified deployments chart data/ }).click();
    assert((await page.getByTestId("portfolio-trend-data").innerText()).includes("30 Nov–2 Dec: 1"));
    await context.close();
  }

  for (const variant of ["partial", "stale", "unavailable"]) {
    const { context, page } = await open(1440, `&evidence=${variant}`);
    const text = await bodyText(page);
    assert.equal(await noOverflow(page), true, `${variant} overflow`);
    if (variant === "partial") {
      assert(text.includes("Partial coverage"), "partial label");
      assert(text.includes("Comparison unavailable"), "partial comparison");
      assert(text.includes("Observed lower bound"));
    }
    if (variant === "stale") {
      assert(text.includes("Stale delivery history"), "stale label");
      assert(text.includes("stale history"), "stale comparison");
    }
    if (variant === "unavailable") {
      assert(text.includes("Delivery history unavailable"), "unavailable label");
      assert(!text.includes("0 vs 0"), "no fake zero");
    }
    await page.screenshot({ path: `${values.output}/delivery-1440-${variant}.png`, fullPage: true });
    await context.close();
  }

  {
    const restored = await open(1440, "&goal=ASMA-4104");
    assert.equal(await restored.page.getByTestId("portfolio-goal-detail").count(), 1);
    assert((await restored.page.getByTestId("portfolio-goal-detail").innerText()).includes("Search latency"));
    await restored.context.close();
    const conflicting = await open(1440, "&goal=ASMA-4104&workstream=harbor");
    assert.equal(await conflicting.page.getByTestId("portfolio-goal-detail").count(), 0, "hidden selection must not show detail");
    assert.equal(await conflicting.page.getByTestId("portfolio-goal-ASMA-4104").count(), 0);
    await conflicting.context.close();
  }

  {
    const { context, page } = await open(390);
    assert.equal(await noOverflow(page), true, "phone overflow");
    assert((await bodyText(page)).includes("10 vs 6 previously"));
    await page.getByTestId("portfolio-goal-ASMA-4101").scrollIntoViewIfNeeded();
    await page.screenshot({ path: `${values.output}/delivery-390-complete.png`, fullPage: true });
    await page.getByTestId("portfolio-goal-ASMA-4104").tap();
    const detail = page.getByTestId("portfolio-goal-detail");
    await detail.waitFor();
    assert((await detail.innerText()).includes("Evidence milestones"));
    assert.equal(await noOverflow(page), true, "phone detail overflow");
    await page.screenshot({ path: `${values.output}/delivery-390-detail.png`, fullPage: true });
    await detail.getByRole("button", { name: /Back to goals/ }).tap();
    assert.equal(await page.getByTestId("portfolio-goal-detail").count(), 0);
    await page.getByRole("button", { name: /Workstream Signal/ }).tap();
    assert((await page.getByTestId("portfolio-scope-banner").innerText()).includes("2 of 6 goals"));
    await context.close();
  }

  for (const [width, theme] of [[320, "dark"], [390, "light"], [768, "light"]]) {
    const { context, page } = await open(width, "", theme);
    assert.equal(await noOverflow(page), true, `${width} ${theme} overflow`);
    await page.screenshot({ path: `${values.output}/delivery-${width}-${theme}.png`, fullPage: true });
    await context.close();
  }

  assert.deepEqual(denied, [], `external requests denied: ${denied.join(", ")}`);
  assert.deepEqual(errors, [], `browser errors: ${errors.join("\n")}`);
  console.log("PASS", JSON.stringify({ screenshots: values.output }));
} finally {
  await browser.close();
}

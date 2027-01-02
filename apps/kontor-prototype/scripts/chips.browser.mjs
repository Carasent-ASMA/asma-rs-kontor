// Synthetic data only. Playwright serves the built files directly from disk to a fresh browser context.
import assert from "node:assert/strict";
import { mkdir } from "node:fs/promises";
import { createRequire } from "node:module";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const { chromium } = createRequire(new URL("../../console/package.json", import.meta.url))(process.env.PLAYWRIGHT || "@playwright/test");
const output = process.env.EVIDENCE_DIR;
assert(output, "Set EVIDENCE_DIR outside the checkout");
await mkdir(output, { recursive: true });
const browser = await chromium.launch({ executablePath: process.env.CHROMIUM, args: ["--disable-background-networking"] });
const errors = [];
const origin = "http://127.0.0.1";

async function verify(width, theme, scale) {
  const touch = width < 600;
  const tag = [width, theme, scale].filter(Boolean).join("-");
  const page = await browser.newPage({
    viewport: { width, height: width === 320 ? 680 : touch ? 844 : 940 },
    deviceScaleFactor: 2, isMobile: touch, hasTouch: touch, serviceWorkers: "block",
  });
  await page.route("**/*", route => {
    const url = new URL(route.request().url());
    if (url.origin === origin && route.request().method() === "GET" && /^\/(?:assets\/[\w.-]+\.(?:js|css))?$/.test(url.pathname))
      return route.fulfill({ path: fileURLToPath(new URL("../dist" + (url.pathname === "/" ? "/index.html" : url.pathname), import.meta.url)) });
    errors.push("Unexpected request in " + tag);
    return route.abort();
  });
  await page.routeWebSocket("**/*", socket => { errors.push("Unexpected socket in " + tag); socket.close(); });
  page.on("pageerror", error => errors.push(error.message));
  page.on("console", msg => {
    if (msg.type() === "error" || msg.text().includes("paseo.unsupported")) errors.push(tag + " " + msg.text());
  });
  page.setDefaultTimeout(5000);
  const id = name => page.getByTestId(name);
  try {
    await page.goto(origin + "/?embed=1&scenario=teams&teamState=chips&theme=" + theme + "&textScale=" + scale + "&pointer=" + (touch ? "coarse" : "fine"));
    const rows = page.locator('[data-testid^="chip-row-"]');
    const names = () => rows.evaluateAll(nodes => nodes.map(n => n.dataset.testid.slice(9)));
    const original = ["Teams", "Goal", "Plan", "Kontor"];
    await id("chip-toggle-Teams").waitFor();
    assert.deepEqual(await names(), original);
    const press = async node => {
      if (touch) await node.tap();
      else { await node.focus(); await page.keyboard.press("Enter"); }
    };
    const capture = async suffix => {
      await page.screenshot({ path: join(output, tag + "-" + suffix + ".png") });
      assert(await rows.evaluateAll(nodes => nodes.every(n => n.scrollWidth <= n.clientWidth &&
        n.getBoundingClientRect().right <= innerWidth && n.getBoundingClientRect().left >= 0)));
    };
    await capture("initial");
    const plan = id("chip-toggle-Plan");
    assert.equal(await plan.getAttribute("aria-checked"), "true");
    await press(plan);
    assert.equal(await plan.getAttribute("aria-checked"), "false");
    await press(id("chip-up-Plan"));
    assert.deepEqual(await names(), ["Teams", "Plan", "Goal", "Kontor"]);
    const box = await id("chip-drag-Kontor").boundingBox();
    const top = await id("chip-drag-Teams").boundingBox();
    const x = box.x + 20, y = box.y + 20, end = top.y + 20;
    if (touch) {
      const cdp = await page.context().newCDPSession(page);
      const point = (type, at) => cdp.send("Input.dispatchTouchEvent", { type, touchPoints: at ? [{ x, y: at }] : [] });
      await point("touchStart", y);
      for (let i = 1; i <= 10; i++) await point("touchMove", y + (end - y) * i / 10);
      await point("touchEnd");
    } else {
      await page.mouse.move(x, y);
      await page.mouse.down();
      await page.mouse.move(x, end, { steps: 10 });
      await page.mouse.up();
    }
    await page.waitForFunction(() => document.querySelector('[data-testid^="chip-row-"]').dataset.testid === "chip-row-Kontor");
    assert.deepEqual(await names(), ["Kontor", "Teams", "Plan", "Goal"]);
    await capture("reordered");
    await press(page.getByRole("button", { name: "Reset order" }));
    assert.deepEqual(await names(), original);
    assert.equal(await plan.getAttribute("aria-checked"), "false");
    if (touch) await press(plan);
    else { await plan.focus(); await page.keyboard.press("Space"); }
    assert.equal(await plan.getAttribute("aria-checked"), "true");
    console.log("PASS", tag);
  } catch (error) {
    await page.screenshot({ path: join(output, tag + "-failed.png") });
    console.error(errors);
    throw error;
  } finally { await page.close(); }
}
try {
  for (const width of [390, 320, 1240]) for (const theme of ["dark", "light"])
    await verify(width, theme, width === 320 ? 1.5 : 1);
  assert.deepEqual(errors, []);
} finally { await browser.close(); }

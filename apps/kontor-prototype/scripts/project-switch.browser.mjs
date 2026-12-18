// Exercise the real client and a synthetic host. A folder chosen here never touches the operator's disk.
import { createRequire } from "node:module";
import { mkdir } from "node:fs/promises";
import { join } from "node:path";
import { strict as assert } from "node:assert";
import { preview } from "vite";

const { chromium, expect: baseExpect } = createRequire(new URL("../../console/package.json", import.meta.url))("@playwright/test");
const expect = baseExpect.configure({ timeout: 18000 });
const output = process.env.EVIDENCE_DIR;
assert(output);
await mkdir(output, { recursive: true });
const server = await preview({ preview: { host: "127.0.0.1", port: 0, open: false } });
const url = "http://127.0.0.1:" + server.httpServer.address().port;
const browser = await chromium.launch({ executablePath: process.env.CHROMIUM }).catch(e => { server.httpServer.close(); throw e; });
const errors = [];
const click = (root, name) => root.getByRole("button", { name, exact: true }).click();
async function scenario(width, theme, flags) {
  const page = await browser.newPage({ viewport: { width, height: 850 }, hasTouch: width < 500, serviceWorkers: "block" });
  await page.route("**/*", route => new URL(route.request().url()).origin === url ? route.continue() : route.abort());
  await page.routeWebSocket("**/*", socket => { errors.push("websocket"); socket.close(); });
  page.on("pageerror", error => errors.push(error.message));
  page.on("console", event => { if (event.type() === "error" && !/unsupported RPC (pr-desk|work-catalog)\.read/.test(event.text())) errors.push(event.text()); });
  await page.goto(url + "/?embed=1&scenario=integrated-review&theme=" + theme + "&pointer=" + (width < 500 ? "coarse" : "fine") + flags);
  await page.getByTestId("prototype-bar").waitFor();
  page.setDefaultTimeout(22000);
  return page;
}
try {
  for (const [width, theme] of [[1440, "dark"], [390, "light"], [320, "dark"]]) {
    const page = await scenario(width, theme, "&sidebar=kontor");
    if (width < 500 && !await page.getByTestId("host-drawer").isVisible()) await page.getByTestId("host-menu").click();
    const sidebar = page.getByTestId("kontor-sidebar-view");
    const chip = sidebar.getByTestId("kontor-project-switch");
    const panel = sidebar.getByTestId("kontor-project-panel");
    const press = name => click(panel, name);
    await expect(chip).toContainText("All projects");
    await expect(page.getByTestId("fixture-host-switch")).toHaveCount(0);
    await chip.click();
    await press("Add project");
    await press("Browse");
    await press("prj_proof_adam");
    await expect(panel.getByLabel("Folder path")).toHaveValue("/fixture/prj_proof_adam");
    await press("Use this folder");
    await panel.getByLabel("Project name").fill("Work");
    await press("BriefcaseBusiness");
    await press("Add and switch");
    await expect(chip).toContainText("Work");
    await expect(sidebar.getByTestId("kontor-switch-new-chat")).toBeVisible();
    await sidebar.screenshot({ path: join(output, width + "-scope.png") });
    await chip.click();
    await press("Project discovery");
    await press("Add discovery folder");
    await press("Use this folder");
    await expect(panel).toContainText("Garden");
    await expect(panel).not.toContainText("Drawings");
    await expect(panel).not.toContainText("Proof adam");
    await press("Ignore Empty");
    await expect(panel).not.toContainText("Empty");
    await panel.screenshot({ path: join(output, width + "-suggestions.png") });
    await press("Garden");
    await press("House");
    await press("Add and switch");
    await expect(chip).toContainText("Garden");
    await chip.click();
    await panel.screenshot({ path: join(output, width + "-menu.png") });
    assert(await panel.evaluate(el => el.scrollWidth <= el.clientWidth + 1));
    await press("All projects");
    await expect(chip).toContainText("All projects");
    await sidebar.getByTestId("kontor-switch-new-lead").click();
    await press("Garden");
    await expect(sidebar).toContainText("/fixture/garden");
    await expect(sidebar).not.toContainText("From Jira");
    await click(sidebar, "Back to sessions");
    await chip.click();
    await press("Manage projects");
    await press("Remove Garden");
    await press("Remove shortcut");
    await expect(panel).not.toContainText("Garden");
    await press("Back");
    await press("Work");
    await expect(chip).toContainText("Work");
    await chip.click();
    await press("All projects");
    await sidebar.getByTestId("kontor-switch-new-chat").click();
    await press("Work");
    await expect(page.getByTestId("host-header")).toContainText("NEW CONVERSATION");
    await page.context().close();
    console.log("PASS project scope, manual add, discovery, lead and removal", width, theme);
  }
  for (const hosts of [1, 2]) {
    const page = await scenario(1200, "dark", "&hosts=" + hosts);
    const switcher = page.getByTestId("fixture-host-switch");
    await expect(switcher).toHaveCount(hosts === 1 ? 0 : 1);
    if (hosts === 2) {
      await switcher.click();
      await expect(switcher).toContainText("Personal host");
      await page.getByRole("button", { name: /^More Kontor views/ }).click();
      await page.getByText("Settings", { exact: true }).last().click();
      await expect(page.getByText("Organization and projects", { exact: true })).toBeVisible();
      await expect(page.getByText("Personal host · Online", { exact: true })).toBeVisible();
    }
    await page.context().close();
    console.log("PASS host contribution count", hosts);
  }
  const mismatch = await scenario(1200, "light", "&sidebar=kontor&hosts=2&mismatch=1");
  await expect(mismatch.getByTestId("kontor-sidebar-view")).toContainText("active host");
  await expect(mismatch.getByTestId("kontor-switch-new-chat")).toHaveCount(0);
  await mismatch.context().close();
  console.log("PASS installation mismatch");
  assert.deepEqual(errors, []);
} catch (error) {
  const page = browser.contexts().at(-1)?.pages().at(-1);
  if (page) await page.screenshot({ path: join(output, "failure.png") });
  console.error(errors.slice(0, 5));
  throw error;
} finally {
  await browser.close();
  server.httpServer.close();
}

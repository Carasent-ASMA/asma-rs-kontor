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
// Another server's sessions come in the same list as this one's: states, search, state marks, model and row menu.
async function usualList(root, list) {
  await expect(root.getByTestId("kontor-switch-states")).toBeVisible();
  await expect(root.getByTestId("kontor-switch-search")).toBeVisible();
  await expect(list).toContainText("Remote report");
  await expect(list.getByTestId("session-row-model").first()).toBeVisible();
  await expect(list.getByTestId("session-row-state").first()).toBeVisible();
  await expect(list).toContainText("install or update Kontor there");
  assert(await list.evaluate(el => el.scrollWidth <= el.clientWidth + 1));
}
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
  for (const [width, theme] of [[320, "light"], [390, "dark"], [1440, "light"]]) {
    const page = await scenario(width, theme, "&hosts=2&nativePicker=0");
    const context = page.getByTestId("kontor-context-picker");
    const panel = page.getByTestId("kontor-context-menu");
    await expect(context).toContainText("Prototype host");
    await context.click();
    await expect(panel.getByText("Servers", { exact: true })).toBeVisible();
    await page.screenshot({ path: join(output, width + "-main-picker.png") });
    await panel.getByText("Personal host", { exact: true }).click();
    await expect(context).toContainText("Personal host");
    await usualList(page, page.getByTestId("kontor-remote-sessions"));
    await expect(page.getByRole("button", { name: "Start or switch session" })).toHaveCount(0);
    await page.screenshot({ path: join(output, width + "-main-remote.png") });
    await context.click();
    await panel.getByText("Prototype host", { exact: true }).click();
    await expect(context).toContainText("Prototype host");
    await expect(page.getByTestId("kontor-remote-sessions")).toHaveCount(0);
    await context.click();
    await panel.getByText("Personal host", { exact: true }).click();
    await page.getByText("Remote report", { exact: true }).click();
    await expect(page.getByTestId("remote-session-title")).toHaveText("Remote report");
    await page.context().close();
    console.log("PASS two-tap in-app switch without a remote plugin", width);
  }
  for (const [width, theme] of [[320, "dark"], [390, "light"], [1440, "dark"]]) {
    const page = await scenario(width, theme, "&sidebar=kontor&hosts=2");
    const sidebar = page.getByTestId("kontor-sidebar-view");
    if (width < 500 && !await sidebar.isVisible()) await page.getByTestId("host-menu").click();
    const picker = sidebar.getByTestId("kontor-server-switch");
    const menu = sidebar.getByTestId("kontor-server-menu");
    const chip = sidebar.getByTestId("kontor-project-switch");
    await expect(chip).toContainText("All projects");
    // Save a real customer/project selection, then verify it survives a server round trip.
    await chip.click();
    const panel = sidebar.getByTestId("kontor-project-panel");
    await click(panel, "Add project");
    await click(panel, "Browse");
    await click(panel, "prj_proof_adam");
    await click(panel, "Use this folder");
    await panel.getByLabel("Project name").fill("Work");
    await click(panel, "Add and switch");
    await expect(chip).toContainText("Work");
    await picker.click();
    await expect(menu).toBeVisible();
    assert(await menu.evaluate(el => el.scrollWidth <= el.clientWidth + 1));
    await sidebar.screenshot({ path: join(output, width + "-servers.png") });
    await page.keyboard.press("Escape");
    await expect(menu).toHaveCount(0);
    const select = async name => {
      await picker.click();
      await menu.getByText(name, { exact: true }).click();
      await expect(picker).toContainText(name);
    };
    await select("Personal host");
    await usualList(sidebar, sidebar.getByTestId("kontor-remote-sessions"));
    await expect(chip).toHaveCount(0);
    await expect(sidebar.getByTestId("kontor-switch-new-chat")).toHaveCount(0);
    await sidebar.getByLabel("Find a session").fill("report");
    await expect(sidebar.getByText("Remote planning", { exact: true })).toHaveCount(0);
    await sidebar.screenshot({ path: join(output, width + "-remote.png") });
    await select("Prototype host");
    await expect(chip).toContainText("Work");
    await expect(sidebar.getByTestId("kontor-remote-sessions")).toHaveCount(0);
    // The project sheet is a second two-tap entry point. It changes only the server.
    await chip.click();
    await panel.getByTestId("kontor-server-choices").getByText("Personal host", { exact: true }).click();
    await expect(picker).toContainText("Personal host");
    if (width >= 768) {
      // The sidebar fixture starts beside a native conversation. Open the plugin to inspect its selection.
      await click(page, "Kontor");
      await expect(page.getByTestId("kontor-context-picker")).toContainText("Personal host");
      await click(page, "Back to Kontor");
      await expect(chip).toContainText("Work");
      await expect(picker).toContainText("Prototype host");
      await select("Personal host");
    }
    await sidebar.getByText("Remote report", { exact: true }).click();
    await expect(page.getByTestId("remote-session-title")).toHaveText("Remote report");
    await page.context().close();
    console.log("PASS separate server menu and host-qualified navigation", width);
  }
  // With its own Kontor in the app, the chosen server's installation draws the sidebar and its page.
  for (const [width, theme] of [[390, "light"], [1440, "dark"]]) {
    const page = await scenario(width, theme, "&sidebar=kontor&hosts=2&kontor=2");
    const sidebar = page.getByTestId("kontor-sidebar-view");
    const open = async () => { if (width < 500 && !await sidebar.isVisible()) await page.getByTestId("host-menu").click(); };
    await open();
    const picker = sidebar.getByTestId("kontor-server-switch"), chip = sidebar.getByTestId("kontor-project-switch"), panel = sidebar.getByTestId("kontor-project-panel");
    const select = async name => {
      await picker.click();
      await sidebar.getByTestId("kontor-server-menu").getByText(name, { exact: true }).click();
      await expect(picker).toContainText(name);
    };
    await chip.click();
    await click(panel, "Add project");
    await click(panel, "Browse");
    await click(panel, "prj_proof_adam");
    await click(panel, "Use this folder");
    await panel.getByLabel("Project name").fill("Work");
    await click(panel, "Add and switch");
    await expect(chip).toContainText("Work");
    await select("Personal host");
    await expect(sidebar.getByText("Remote report", { exact: true })).toBeVisible();
    await expect(sidebar.getByTestId("kontor-switch-new-chat")).toBeEnabled();
    await expect(sidebar.getByTestId("kontor-switch-new-lead")).toBeEnabled();
    // The other server's projects are its own, never this one's.
    await expect(chip).toContainText("All projects");
    await expect(sidebar.getByTestId("kontor-remote-sessions")).toHaveCount(0);
    await expect(sidebar).not.toContainText("install or update Kontor there");
    await sidebar.screenshot({ path: join(output, width + "-own-kontor.png") });
    await sidebar.getByTestId("kontor-switch-new-chat").click();
    await expect(page.getByTestId("remote-session-title")).toContainText("NEW CONVERSATION");
    await open();
    await expect(picker).toContainText("Personal host");
    await expect(sidebar).toContainText("NEW CONVERSATION");
    await page.screenshot({ path: join(output, width + "-own-kontor-created.png") });
    await click(page, "Kontor");
    await expect(page.getByTestId("kontor-context-picker")).toContainText("Personal host");
    await expect(page.getByTestId("kontor-remote-sessions")).toHaveCount(0);
    await page.screenshot({ path: join(output, width + "-own-kontor-page.png") });
    // Kontor's own picker opens the other server's page, not a list of its sessions on this one.
    await page.getByTestId("kontor-context-picker").click();
    await page.getByTestId("kontor-context-menu").getByText("Prototype host", { exact: true }).click();
    await expect(page.getByTestId("kontor-context-picker")).toContainText("Prototype host");
    await expect(page.getByTestId("kontor-remote-sessions")).toHaveCount(0);
    await open();
    await expect(picker).toContainText("Prototype host");
    await expect(chip).toContainText("Work");
    await expect(sidebar).not.toContainText("NEW CONVERSATION");
    // Choosing in the sidebar while that page is open: it stops offering its own server's controls and leads there.
    await select("Personal host");
    if (width < 500) await page.getByTestId("host-drawer-scrim").click();
    const chosen = page.getByTestId("kontor-chosen-server");
    await expect(chosen).toContainText("You chose Personal host");
    await expect(page.getByTestId("kontor-context-picker")).toHaveCount(0);
    await page.screenshot({ path: join(output, width + "-own-kontor-chosen.png") });
    await click(chosen, "Open Personal host");
    await expect(page.getByTestId("kontor-context-picker")).toContainText("Personal host");
    await page.context().close();
    console.log("PASS New chat and pages of another server with its own Kontor", width);
  }
  for (const [width, theme] of [[1440, "dark"], [390, "light"], [320, "dark"]]) {
    const page = await scenario(width, theme, "&sidebar=kontor");
    if (width < 500 && !await page.getByTestId("host-drawer").isVisible()) await page.getByTestId("host-menu").click();
    const sidebar = page.getByTestId("kontor-sidebar-view");
    const chip = sidebar.getByTestId("kontor-project-switch");
    const panel = sidebar.getByTestId("kontor-project-panel");
    const press = name => click(panel, name);
    await expect(chip).toContainText("All projects");
    await expect(sidebar.getByTestId("kontor-server-switch")).toHaveCount(0);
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
    await press("Edit Garden");
    await press("Remove shortcut…");
    await press("Remove shortcut");
    await expect(panel).not.toContainText("Garden");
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
      // Settings is a tab where the header has room for every view, and in More otherwise.
      const settings = page.getByRole("tab", { name: "Settings", exact: true });
      if (await settings.count()) await settings.click();
      else {
        await page.getByRole("button", { name: /^More Kontor views/ }).click();
        await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
      }
      await expect(page.getByText("Organization and projects", { exact: true })).toBeVisible();
      await expect(page.getByText("Personal host · Online", { exact: true })).toBeVisible();
    }
    await page.context().close();
    console.log("PASS host contribution count", hosts);
  }
  const mismatch = await scenario(1200, "light", "&sidebar=kontor&hosts=2&mismatch=1");
  await expect(mismatch.getByTestId("kontor-sidebar-view")).toContainText("install or update Kontor there");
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

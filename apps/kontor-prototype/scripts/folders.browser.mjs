// Focused browser evidence for the shared Kontor folders and the read-only cleanup review.
// A fresh browser/profile, fixture preview only. Evidence belongs outside the repository.
import assert from "node:assert/strict";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { join } from "node:path";
import { parseArgs } from "node:util";

const { values } = parseArgs({ options: Object.fromEntries(["playwright", "executable", "origin", "output"].map(key => [key, { type: "string" }])) });
for (const key of ["playwright", "executable", "origin", "output"]) assert(values[key], `Explicit --${key} required`);
const origin = new URL(values.origin).origin;
assert.equal(new URL(origin).hostname, "127.0.0.1", "Use the isolated loopback preview");
const scenarioSource = await readFile(new URL("../src/scenarios.ts", import.meta.url), "utf8");
for (const id of ["kontor-folders", "kontor-folders-sidebar", "kontor-folders-archived", "kontor-folders-cleanup"]) assert(scenarioSource.includes(`id: "${id}"`), `Missing scenario ${id}`);
const { chromium } = createRequire(import.meta.url)(values.playwright);
const browser = await chromium.launch({ executablePath: values.executable, headless: true, args: ["--disable-background-networking"] });
const errors = [], denied = [], results = [];
await mkdir(values.output, { recursive: true });
const noOverflow = page => page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1);

async function newPage(width, theme) {
  const context = await browser.newContext({ viewport: { width, height: width < 500 ? 844 : 900 }, serviceWorkers: "block" });
  await context.route("**/*", route => {
    const request = route.request();
    if (request.method() === "GET" && new URL(request.url()).origin === origin) return route.continue();
    denied.push(request.url()); return route.abort();
  });
  await context.routeWebSocket("**/*", socket => { denied.push(socket.url()); socket.close(); });
  const page = await context.newPage(); page.setDefaultTimeout(8000);
  page.on("pageerror", error => errors.push(error.message));
  // Overview requests one unrelated projection absent from this synthetic host.
  page.on("console", message => {
    if (/^\[kontor-prototype\] paseo\.unsupported RPC work-catalog\.read$/.test(message.text())) return;
    if (message.type() === "error" || message.text().includes("paseo.unsupported")) errors.push(message.text());
  });
  const query = `embed=1&theme=${theme}&pointer=${width < 500 ? "coarse" : "fine"}`;
  return { context, page, query };
}

try {
  for (const width of [320, 390, 1440]) for (const theme of ["light", "dark"]) for (const extra of ["", "&textScale=1.3"]) {
    const label = `${width}-${theme}${extra ? " x1.3" : ""}`;
    {
      const { context, page, query } = await newPage(width, theme);
      await page.goto(`${origin}/?${query}&scenario=kontor-folders${extra}`);
      await page.getByTestId("prototype-bar").waitFor();
      await page.getByRole("tab", { name: "Sessions", exact: true }).waitFor();
      await page.waitForFunction(() => document.body.innerText.includes("PR Keeper") && document.body.innerText.includes("Conversations"));
      assert.match(await page.locator('meta[http-equiv="Content-Security-Policy"]').getAttribute("content"), /connect-src 'none'/);
      const list = page.getByTestId("sessions-list"), text = await list.innerText();
      for (const item of ["Adam", "Conversations", "Advisors", "Investigations", "Tickets", "Committees", "PR Review", "Reviews", "Specialists", "PR Keeper", "Follow-ups", "Kontor", "Epic • ASMA-405", "Ticket • ASMA-403 • Standalone ticket"]) {
        assert(text.includes(item), `${label}: Kontor folders shows ${item}`);
      }
      assert(!text.includes("Platform"), `${label}: conflicting workstreams never invent a wrapper`);
      assert.equal(await page.getByRole("button", { name: /^Workstream Kontor,/ }).count(), 1, `${label}: unanimous workstream wrapper`);
      await page.waitForFunction(() => document.querySelectorAll('[aria-label^="Reference to "]').length >= 1);
      assert((await list.locator('[aria-label^="Reference to "]').count()) >= 1, `${label}: Kontor lead references stay reachable`);
      const ids = await list.locator('[data-testid^="sessions-row-agt_f_"]').evaluateAll(nodes => nodes.map(node => node.dataset.testid));
      assert.equal(new Set(ids).size, ids.length, `${label}: every rendered session row is unique`);
      const group = await page.getByRole("button", { name: /^Native project Adam,/ }).boundingBox();
      assert(group && group.height >= 44, `${label}: folder row keeps its control height`);
      const cleanup = await page.getByTestId("sessions-cleanup-open").getByRole("button", { name: "Review cleanup (read-only)" }).boundingBox();
      assert(cleanup && cleanup.height >= 40, `${label}: cleanup opener keeps its control height`);
      assert(await noOverflow(page), `${label}: folders overflow`);
      if (!extra) await page.screenshot({ path: join(values.output, `${width}-${theme}-folders.png`) });
      results.push({ width, theme, textScale: extra ? 1.3 : 1, folders: "four fixed roots, owner folders, PR split, workstream wrapper, references, no invented conflicts, control heights, no overflow" });
      await context.close();
    }
    {
      const { context, page, query } = await newPage(width, theme);
      await page.goto(`${origin}/?${query}&scenario=kontor-folders-sidebar&sidebar=kontor${extra}`);
      await page.getByTestId("prototype-bar").waitFor();
      const sidebar = page.getByTestId("kontor-sidebar-view");
      await sidebar.waitFor();
      await page.waitForFunction(() => (document.querySelector('[data-testid="kontor-sidebar-view"]')?.textContent ?? "").includes("PR Keeper"));
      const text = await sidebar.innerText();
      for (const item of ["Adam", "Conversations", "PR Review", "Specialists", "Follow-ups"]) assert(text.includes(item), `${label}: sidebar shares ${item}`);
      assert(!text.includes("Platform"), `${label}: sidebar invents no workstream wrapper`);
      assert.equal(await sidebar.getByRole("button", { name: /^Workstream / }).count(), 0, `${label}: sidebar omits Kontor-only workstream wrappers`);
      assert.equal(await sidebar.locator('[aria-label^="Reference to "]').count(), 0, `${label}: sidebar omits Kontor-only lead references`);
      assert(await noOverflow(page), `${label}: sidebar overflows`);
      if (!extra) await page.screenshot({ path: join(values.output, `${width}-${theme}-folders-sidebar.png`) });
      results.push({ width, theme, textScale: extra ? 1.3 : 1, foldersSidebar: "shared folders without Kontor-only wrappers or references, no overflow" });
      await context.close();
    }
    {
      const { context, page, query } = await newPage(width, theme);
      await page.goto(`${origin}/?${query}&scenario=kontor-folders-archived${extra}`);
      await page.getByTestId("prototype-bar").waitFor();
      await page.getByTestId("sessions-row-agt_f_lsa_archived").waitFor();
      assert.equal(await page.getByTestId("sessions-row-agt_f_lsa_401").count(), 0, `${label}: ordinary rows stay out of Archived`);
      const text = await page.getByTestId("sessions-list").innerText();
      for (const item of ["Adam", "Conversations", "Epic • ASMA-401", "Website · proj_f_site_a"]) assert(text.includes(item), `${label}: archived row stays under ${item}`);
      assert(await noOverflow(page), `${label}: archived folders overflow`);
      results.push({ width, theme, textScale: extra ? 1.3 : 1, foldersArchived: "archived sessions reachable under their own folders, ordinary rows absent" });
      await context.close();
    }
    {
      const { context, page, query } = await newPage(width, theme);
      await page.goto(`${origin}/?${query}&scenario=kontor-folders-cleanup${extra}`);
      await page.getByTestId("prototype-bar").waitFor();
      const sheet = page.getByTestId("session-cleanup-sheet");
      await sheet.waitFor();
      const summary = page.getByTestId("session-cleanup-summary");
      await summary.waitFor();
      assert.match(await summary.innerText(), /^1 ready for manual review · \d+ protected · two independent reads matched$/, `${label}: cleanup summary`);
      assert.equal(await page.getByTestId("session-cleanup-eligible-agt_f_unmatched").count(), 1, `${label}: unresolved unlinked row is ready for manual review`);
      assert.equal(await page.getByTestId("session-cleanup-protected-agt_f_lsa_401").count(), 1, `${label}: linked row stays protected`);
      const sheetText = await sheet.innerText();
      for (const line of ["Manual review only. Nothing is archived, edited or relabelled here.", "Session ID agt_f_unmatched", "Read-only dry run · 0 changes · no archive action is offered here.", "Missing work-owner completion declaration", "Latest native activity evidence: updatedAt at"]) {
        assert(sheetText.includes(line), `${label}: cleanup sheet states ${line}`);
      }
      const buttons = await sheet.getByRole("button").evaluateAll(nodes => nodes.map(node => ({ label: node.getAttribute("aria-label") ?? node.textContent ?? "", testid: node.dataset.testid ?? "" })));
      assert(!buttons.some(button => /^Archive\b/i.test(button.label) || button.testid.includes("archive")), `${label}: no archive action is offered`);
      for (const name of ["Close", "Check again"]) {
        const button = sheet.getByRole("button", { name, exact: true });
        await button.waitFor();
        const box = await button.boundingBox();
        assert(box && box.height >= 40 && box.width > 0 && box.y + box.height <= page.viewportSize().height, `${label}: ${name} keeps its control height inside the sheet`);
        assert(await button.evaluate(node => [...node.querySelectorAll("div")].every(text => text.scrollHeight <= text.clientHeight + 1)), `${label}: ${name} text is not clipped`);
      }
      assert(await noOverflow(page), `${label}: cleanup overflows`);
      if (!extra) await page.screenshot({ path: join(values.output, `${width}-${theme}-cleanup.png`) });
      // Closing returns to Sessions; the visible opener reopens the read-only sheet; Check again keeps the same evidence.
      await sheet.getByRole("button", { name: "Close", exact: true }).click();
      await sheet.waitFor({ state: "detached" });
      const opener = page.getByTestId("sessions-cleanup-open").getByRole("button", { name: "Review cleanup (read-only)" });
      await opener.waitFor();
      await opener.click();
      await sheet.waitFor();
      await page.getByTestId("session-cleanup-refresh").click();
      await page.waitForFunction(() => /two independent reads matched/.test(document.querySelector('[data-testid="session-cleanup-summary"]')?.textContent ?? ""));
      assert.equal(await page.getByTestId("session-cleanup-eligible-agt_f_unmatched").count(), 1, `${label}: re-check keeps the same recommendation`);
      results.push({ width, theme, textScale: extra ? 1.3 : 1, cleanup: "read-only, 0 writes, reasons/evidence/protection, no archive action, opener reachable from Sessions, re-check stable, control heights and no overflow" });
      await context.close();
    }
  }
  assert.deepEqual(errors, [], "Browser errors or unsupported fixture APIs");
  assert.deepEqual(denied, [], "Unexpected network requests");
  const summary = { passed: results.length, errors, denied, results };
  await writeFile(join(values.output, "folders-browser-results.json"), JSON.stringify(summary, null, 2));
  console.log(JSON.stringify(summary, null, 2));
} catch (error) {
  for (const context of browser.contexts()) for (const [index, page] of context.pages().entries()) {
    await writeFile(join(values.output, `failure-${index}.txt`), `${page.url()}\n${await page.locator("body").innerText()}`);
    await page.screenshot({ path: join(values.output, `failure-${index}.png`) });
  }
  throw error;
} finally {
  await browser.close();
}

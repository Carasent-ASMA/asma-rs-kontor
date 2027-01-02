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

async function verify(width, theme, scale, state = "") {
  const touch = width < 600;
  const tag = [width, theme, scale, state].filter(Boolean).join("-");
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
  async function press(name) {
    const node = id(name);
    if (touch) return node.tap();
    await node.focus();
    assert(await node.evaluate(element => element === document.activeElement), name + " missing keyboard focus");
    await page.keyboard.press("Enter");
  }
  async function capture(label) {
    await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    await page.screenshot({ path: join(output, tag + "-" + label + ".png") });
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), width, tag + " full page overflow");
    if (label === "chip") return;
    const clipped = await id("teams-sheet").evaluate(sheet => {
      const { left, right } = sheet.getBoundingClientRect();
      const controls = sheet.querySelectorAll('[role="button"],[role="tab"],[role="radio"],[role="checkbox"]');
      return [...controls].filter(node => {
        const box = node.getBoundingClientRect();
        return box.left < left - 1 || box.right > right + 1 || box.height < 43.9 || box.width < 43.9;
      }).map(node => node.dataset.testid);
    });
    assert.deepEqual(clipped, [], tag + " small or clipped hit targets in " + label);
    const unreadable = await id("teams-sheet").evaluate(sheet => {
      // Measure legibility against the composited chip, including translucent tints.
      const channels = css => css.match(/[\d.]+/g).map(Number);
      function background(node) {
        if (!node) return [255, 255, 255];
        const [r, g, b, a = 1] = channels(getComputedStyle(node).backgroundColor);
        if (a === 1) return [r, g, b];
        const under = background(node.parentElement);
        return [r, g, b].map((v, i) => a * v + (1 - a) * under[i]);
      }
      function luminance(rgb) {
        const [r, g, b] = rgb.map(x => x / 255)
          .map(x => x <= 0.04045 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4);
        return r * 0.2126 + g * 0.7152 + b * 0.0722;
      }
      const low = [];
      for (const node of sheet.querySelectorAll("div, span")) {
        if (node.childElementCount || !node.textContent.trim() || !node.clientHeight || node.closest('[aria-disabled="true"]')) continue;
        const fg = luminance(channels(getComputedStyle(node).color));
        const bg = luminance(background(node));
        const ratio = (Math.max(fg, bg) + 0.05) / (Math.min(fg, bg) + 0.05);
        if (ratio < 4.5) low.push([node.textContent, ratio.toFixed(2)]);
      }
      return low;
    });
    assert.deepEqual(unreadable, [], tag + " low text contrast in " + label);
  }
  async function scrollToEnd(name) {
    const y = await id(name).evaluate(element => {
      element.scrollTop = element.scrollHeight;
      return element.scrollTop;
    });
    assert(y > 0, name + " must exercise scrolling");
    await page.waitForFunction(([name, y]) => document.querySelector('[data-testid="' + name + '"]')?.scrollTop === y, [name, y]);
    return y;
  }
  function expectScroll(name, y) {
    return page.waitForFunction(([name, y]) => Math.abs(document.querySelector('[data-testid="' + name + '"]')?.scrollTop - y) <= 2, [name, y]);
  }
  const count = async n => {
    const selector = '[data-testid^="team-"]';
    await page.waitForFunction(([selector, n]) => document.querySelectorAll(selector).length === n, [selector, n]);
  };
  try {
    await page.goto(origin + "/?embed=1&scenario=teams&teamState=" + state + "&theme=" + theme + "&textScale=" + scale + "&pointer=" + (touch ? "coarse" : "fine"));
    await id("teams-chip").waitFor();
    if (state === "automatic") {
      assert.match(await id("teams-chip").innerText(), /Teams 3.*3 working/);
      await capture("chip");
    }
    if (!state) {
      assert.match(await id("teams-chip").innerText(), /5.*1 needs you.*3 working.*1 done/);
      if (scale === 1) await capture("chip");
    }
    await press("teams-chip");
    if (state === "batch") {
      await press("archive-many");
      await press("archive-closed");
      await press("archive-primary");
      assert.equal(await id("archive-primary").innerText(), "Archive 20 sessions");
      await press("archive-primary");
      await id("archive-progress").waitFor();
      if (touch) await press("archive-stop");
      await id("archive-progress").waitFor({ state: "detached" });
      const results = await id("team-archive").innerText();
      assert.match(results, touch ? /15 archived · 5 to check.*Stopped before this batch/s : /20 archived · 0 to check/);
      await capture("batch-result");
      await press("archive-primary");
      if (touch) await id("role-batch-2-native-0").waitFor();
      assert.equal(await id("role-batch-0-native-0").count(), 0);
      return;
    }
    if (state === "archive") {
      const swe = "role-seats-native-0";
      await press(swe);
      assert.match(await id("seat-details").innerText(), /Last report.*12 navigation tests/s);
      assert.doesNotMatch(await id("seat-details").innerText(), /DEMO-10002/);
      await capture("seat");
      await press("archive-seat");
      assert.equal(await id("archive-primary").innerText(), "Archive 1 session");
      await capture("single");
      await press("archive-cancel");
      await id(swe).waitFor();
      async function hold(key, expected) {
        await id(key).scrollIntoViewIfNeeded();
        const box = await id(key).boundingBox();
        await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
        await page.mouse.down();
        await page.waitForTimeout(700);
        await page.mouse.up();
        await id("archive-primary").waitFor();
        assert.equal(await id("archive-primary").innerText(), expected);
        await press("archive-cancel");
      }
      if (width === 390) {
        await hold(swe, "Review 1 session");
        await hold("team-seats", "Review 9 sessions");
      }
      if (touch) {
        const input = await page.context().newCDPSession(page);
        for (const key of ["role-seats-native-4", "role-seats-native-8", "team-seats"]) {
          await id(key).scrollIntoViewIfNeeded();
          const box = await id(key).boundingBox();
          const point = { x: box.x + box.width / 2, y: box.y + box.height / 2 };
          await input.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [point] });
          await page.waitForTimeout(770);
          await input.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
          await id("archive-primary").waitFor();
          assert.equal(await page.getByRole("checkbox", { checked: true }).count(), key === "team-seats" ? 9 : 1);
          assert.equal(await id(key === "team-seats" ? "select-seats-native-8" : key.replace("role-", "select-")).getAttribute("aria-checked"), "true");
          await press("archive-cancel");
        }
        await input.detach();
      }
      await press("archive-many");
      assert.equal(await id("archive-primary").innerText(), "Select sessions");
      await press("archive-closed");
      assert.equal(await id("archive-primary").innerText(), "Review 9 sessions");
      await capture("closed");
      await press("closed-seats");
      assert.equal(await id("archive-primary").innerText(), "Select sessions");
      await press("select-room-Engineer");
      await press("archive-clear");
      assert.equal(await id("select-room-Engineer").getAttribute("aria-checked"), "false");
      assert.equal(await id("select-room-Tester").getAttribute("aria-disabled"), "true");
      assert.equal(await id("select-room-Designer").getAttribute("aria-disabled"), "true");
      await press("select-seats-native-0");
      await press("select-room-Auditor");
      await capture("mixed");
      await press("archive-primary");
      await press("archive-back");
      await press("archive-primary");
      assert.equal(await id("archive-primary").innerText(), "Archive 2 sessions");
      await capture("review");
      await press("archive-primary");
      await id("archive-progress").waitFor();
      assert.equal(await id("archive-primary").isDisabled(), true);
      await id("archive-progress").waitFor({ state: "detached" });
      assert.match(await id("team-archive").innerText(), /1 archived · 1 to check.*Skipped/s);
      await capture("results");
      await press("archive-primary");
      await id("role-room-Auditor").waitFor();
      assert.equal(await id(swe).count(), 0);
      await id("role-seats-native-1").waitFor();
      await press("role-seats-native-1");
      await press("archive-seat");
      await press("archive-primary");
      await page.getByText("Session archived.", { exact: true }).waitFor();
      await press("archive-primary");
      assert.equal(await id("role-seats-native-1").count(), 0);
      assert.match(await id("teams-sheet").innerText(), /Review notes.*Build monitor/s);
      return;
    }
    await id("teams-sheet").waitFor();
    if (["empty", "loading", "error"].includes(state)) {
      await count(0);
      assert.match(await id("teams-sheet").innerText(), { empty: /No team runs/, loading: /Loading teams/, error: /Teams unavailable/ }[state]);
      await capture("state");
      assert.equal(await id("confirm").count(), 0);
      return;
    }
    if (state === "seats" || state === "room" || state === "active-room") {
      const many = state === "seats";
      const role = n => many ? "role-seats-native-" + n : "role-room-" + ["Engineer", "Tester"][n];
      await id(role(0)).waitFor();
      assert.equal(await id("seat-details").count(), 0);
      await capture("compact");
      const target = role(many ? 6 : 1);
      const before = await id(target).boundingBox();
      await press(target);
      await id("seat-config").waitFor();
      assert.equal(await id(target).getAttribute("aria-expanded"), "true");
      assert.deepEqual(await id(target).boundingBox(), before);
      const config = () => id("seat-config").innerText();
      assert.match(await config(), /(Opus 5.6|Sonnet 4.6).*via Claude.*@ Extra High/s);
      if (many) {
        assert.match(await id("seat-details").innerText(), /Auditor 4/);
        assert.doesNotMatch(await id("seat-details").innerText(), /native[- ]\d/i);
      }
      await capture("focused");
      await press(role(0));
      assert.equal(await id("seat-details").count(), 1);
      assert.equal(await id(target).getAttribute("aria-expanded"), "false");
      assert.match(await config(), /GPT-6.*via Codex.*@ xhigh/s);
      await press(role(0));
      assert.equal(await id("seat-details").count(), 0);
      if (many) {
        await press(role(1));
        assert.match(await config(), /Effort unknown/);
        await press(role(2));
        assert.match(await config(), /DeepSeek.*Flash.*@.*max/s);
        await capture("long-model");
        await press("member-native-2");
        assert.equal(await id("specialist-chat").innerText(), "specialist-seats-2");
        await press("return-lead");
        await id("member-native-2").waitFor();
      }
      await press("filter-working");
      assert.equal(await id("seat-details").count(), 0);
      return;
    }
    await id("team-drafts").waitFor();
    await capture("teams");
    if (state === "automatic") {
      await count(3);
      assert.match(await id("teams-sheet").innerText(), /3 teams.*14 specialists/s);
      assert.equal(await page.locator('[data-testid^="role-"]').count(), 14);
      assert.match(await id("filter-done").innerText(), /Done 0/);
      assert.match(await id("role-restore-native-9").getAttribute("aria-label"), /Closed/);
      const repeated = [[10, "SWE 1", "Desktop recovery"], [11, "SWE 2", "Phone recovery"],
        [12, "QA 1", "Offline checks"], [13, "QA 2", "Sync checks"]];
      for (const [slot, label, caption] of repeated) {
        const role = id("role-restore-native-" + slot);
        assert.equal((await role.innerText()).replace(/\s+/g, " "), label);
        assert((await role.getAttribute("aria-label")).includes(caption));
        assert(await role.evaluate(node => {
          const box = node.getBoundingClientRect();
          return [...node.querySelectorAll("svg,div")].every(child => {
            const rect = child.getBoundingClientRect();
            return rect.left >= box.left - 1 && rect.right <= box.right + 1;
          });
        }), label + " overflows its touch target");
      }
      if (width === 320) {
        await scrollToEnd("list");
        await capture("repeated");
      }
      const roundTrip = async (target, expected) => {
        await press(target);
        const member = "member-native-" + target.split("-native-")[1];
        await press(member);
        assert.equal(await id("specialist-chat").innerText(), expected);
        await press("return-lead");
        await id(member).waitFor();
        await press(target);
        assert.equal(await id("seat-details").count(), 0);
      };
      for (const [run, size, first] of [["drafts", 3, 1], ["forms", 5, 4], ["restore", 6, 9]]) {
        const chat = i => "specialist-" + run + "-" + (i - first);
        for (let i = first; i < first + size; i++) await roundTrip("role-" + run + "-native-" + i, chat(i));
        await press("team-" + run);
        await id("roster-role-" + run + "-native-" + first).waitFor();
        assert.equal(await page.locator('[data-testid^="roster-role-"]').count(), size);
        assert.doesNotMatch(await id("detail").innerText(), /native[- ]\d/i);
        if (run === "restore") {
          for (const [slot, label, caption] of repeated) {
            const key = "roster-role-restore-native-" + slot;
            assert.equal((await id(key).innerText()).trim(), label);
            await press(key);
            assert((await id("seat-details").innerText()).includes(caption));
            await press(key);
          }
          await capture("roster");
        }
        for (let i = first; i < first + size; i++) await roundTrip("roster-role-" + run + "-native-" + i, chat(i));
        if (touch) await press("back");
      }
      return;
    }
    if (state === "partial") {
      assert.match(await id("teams-sheet").innerText(), /3 of 4 listed/i);
      assert(await id("role-drafts-Auditor").isDisabled());
      assert.match(await id("teams-sheet").innerText(), /1 unknown/);
      await page.getByRole("button", { name: /Unassigned specialist/ }).tap();
      assert.equal(await id("specialist-chat").innerText(), "other-specialist");
      await press("return-lead");
      await press("filter-needs");
      await count(1);
      return;
    }
    if (state === "another") {
      await press("alert-drafts");
      await press("option-0");
      await press("back");
      await press("back");
      await press("alert-forms");
      assert(await id("confirm").isDisabled());
      assert.equal(await id("option-0").getAttribute("aria-checked"), "false");
      await capture("saved-draft");
      await press("back");
      await press("back");
      await press("alert-drafts");
      assert.equal(await id("option-0").getAttribute("aria-checked"), "true");
      await press("back");
      await press("back");
      await press("alert-forms");
      await press("clear-other");
      await press("option-1");
      assert(await id("confirm").isEnabled());
      return;
    }
    if (state === "long") {
      await count(6);
      await scrollToEnd("list");
      await capture("repeated");
      await press("role-again-Regression");
      const listY = await scrollToEnd("list");
      await press("member-Regression");
      assert.equal(await id("specialist-chat").innerText(), "second-3");
      await press("return-lead");
      await expectScroll("list", listY);
      // At enlarged text the title can be partly above the role we just opened.
      // Measure the actual position once the entire team button is within reach.
      await id("team-again").scrollIntoViewIfNeeded();
      const teamY = await id("list").evaluate(element => element.scrollTop);
      assert(teamY > 0);
      await press("team-again");
      await press("roster-role-again-Regression");
      const detailY = await scrollToEnd("detail");
      await capture("duplicate-role");
      await press("member-Regression");
      assert.equal(await id("specialist-chat").innerText(), "second-3");
      await press("return-lead");
      await id("member-Regression").waitFor();
      await expectScroll("detail", detailY);
      await press("back");
      await expectScroll("list", teamY);
      return;
    }
    assert.equal(await page.locator('[data-testid^="role-"]').count(), 19);
    assert.equal(await page.getByRole("button", { name: "Close Teams" }).count(), 1);
    assert.equal(await id("teams-sheet").getByRole("tab").count(), 4);
    await press("info");
    await page.getByText(/Permission requests stay in Paseo/).waitFor();
    await press("info");
    if (!touch) {
      await page.keyboard.press("Tab");
      assert(await id("close").evaluate(node => document.activeElement === node), "Tab order from Info to Close");
    }
    for (const [name, n] of [["needs", 1], ["working", 3], ["done", 1], ["all", 5]]) {
      await press("filter-" + name);
      await count(n);
      assert.equal(await id("filter-" + name).getAttribute("aria-selected"), "true");
    }
    await press("filter-working");
    await press("team-forms");
    await press("roster-role-forms-Engineer");
    await press("member-Engineer");
    assert.equal(await id("specialist-chat").innerText(), "specialist-forms-1");
    await press("return-lead");
    await id("member-Engineer").waitFor();
    if (touch) await press("back");
    await count(3);
    await press("filter-all");
    await press("team-drafts");
    await id("review").waitFor();
    await capture("roster");
    await press("review");
    await id("confirm").waitFor();
    assert(await id("confirm").isDisabled(), "Confirmation must require an explicit choice");
    await capture("decision");
    await press("option-1");
    assert.equal(await id("option-1").getAttribute("aria-checked"), "true");
    await press("option-0");
    assert.equal(await id("option-0").getAttribute("aria-checked"), "true");
    assert.equal(await id("option-1").getAttribute("aria-checked"), "false");
    assert(await id("confirm").isEnabled());
    await capture("selected");
    await press("confirm");
    if (state === "changed" || state === "uncertain") {
      await page.getByText(state === "changed" ? /changed/i : /unconfirmed/i).first().waitFor();
      await capture("refused");
      assert(await id("confirm").isDisabled());
      if (state === "changed") {
        assert.match(await id("teams-sheet").innerText(), /Draft: This device only/i);
        assert.match(await id("teams-sheet").innerText(), /Which devices/);
        await press("discard");
        assert(await id("confirm").isDisabled());
        await press("option-1");
        assert(await id("confirm").isEnabled());
      } else {
        await press("close");
        await press("teams-chip");
        assert(await id("confirm").isDisabled());
      }
      return;
    }
    await id("filter-needs").waitFor();
    assert.match(await id("filter-needs").innerText(), /0/);
    assert.match(await id("filter-working").innerText(), /4/);
    await capture("after");
    await press("close");
    await id("teams-sheet").waitFor({ state: "detached" });
  } catch (error) {
    await page.screenshot({ path: join(output, tag + "-failure.png") });
    console.error(tag, await page.locator("body").innerText());
    throw error;
  } finally {
    await page.close();
  }
}

try {
  for (const [width, theme, scale, state] of [[390, "dark", 1, "batch"], [1240, "light", 1, "batch"], [390, "dark", 1, "archive"], [320, "light", 1.5, "archive"],
    [1240, "dark", 1, "archive"], [390, "dark", 1, "seats"], [320, "light", 1.5, "seats"],
    [1240, "dark", 1, "seats"], [390, "light", 1, "room"], [390, "dark", 1, "active-room"]]) {
    await verify(width, theme, scale, state);
    console.log("PASS", width, theme, scale, state);
  }
  for (const width of [390, 320, 1240]) {
    for (const theme of ["dark", "light"]) for (const scale of [1, 1.5]) {
      await verify(width, theme, scale);
      console.log("PASS", width, theme, scale);
    }
  }
  for (const state of ["empty", "loading", "error", "partial", "long", "changed", "uncertain", "another"]) {
    await verify(320, "light", 1.5, state);
    console.log("PASS", state);
  }
  for (const [width, theme, scale] of [[390, "dark", 1], [320, "light", 1.5], [1240, "dark", 1]]) {
    await verify(width, theme, scale, "automatic");
    console.log("PASS automatic", width, theme, scale);
  }
  assert.deepEqual(errors, []);
} finally {
  await browser.close();
}

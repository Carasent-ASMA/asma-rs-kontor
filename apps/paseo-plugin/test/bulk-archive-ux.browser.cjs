// Read-only synthetic fixture of the SessionsScreen bulk archive flow through react-native-web.
// Supply PREVIEW_ORIGIN, PLAYWRIGHT_MODULE and EVIDENCE_DIR. The fixture answers lifecycle RPCs itself; its sessions are
// agt_lead (children agt_idle idle, agt_run running), agt_a, agt_b (runtime not observed), agt_fence (held fence) and
// agt_lost (runtime close unconfirmed). With ?recovery=1 it also lists two held archives, agt_rec_a (runtime stop unconfirmed;
// Refresh status reads it unchanged) and agt_rec_b (result unknown; Refresh status confirms it). No native-device or screen-reader claim.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');
const origin = process.env.PREVIEW_ORIGIN, output = process.env.EVIDENCE_DIR;
assert.ok(origin && output, 'Supply an isolated synthetic fixture origin and evidence directory');
fs.mkdirSync(output, { recursive: true });
const report = { cases: [], nativeDeviceAndScreenReaderAcceptance: 'unverified' };
const LEAD = 'TPM • DEMO-2 • Coordinate the sessions navigator release train, its archive review and the follow-up handoff';
let browser;

// Text scaling stress check, re-applied after each render; iOS Dynamic Type remains separate acceptance.
const scale = page => page.evaluate(() => {
  for (const text of document.querySelectorAll('[dir="auto"]:not([data-scaled])')) {
    const style = getComputedStyle(text);
    text.style.fontSize = `${parseFloat(style.fontSize) * 2}px`;
    if (style.lineHeight !== 'normal') text.style.lineHeight = `${parseFloat(style.lineHeight) * 2}px`;
    text.setAttribute('data-scaled', '');
  }
});
// Every visible control in the scope is inside the viewport with a minimum target; no text is clipped sideways.
// R38 D1-r1 rules a bar reason line to clamp to one line with its full text on the control's accessibilityHint,
// so a reason-line clip inside the selection bar's scope is the designed outcome and is asserted as such
// (one line tall, full text present on a control's described-by hint) rather than as "no clip".
const layoutProblems = (page, scope, min) => page.evaluate(([scope, min]) => {
  const root = document.querySelector(`[data-testid="${scope}"]`), out = [];
  if (!root) return [`${scope} missing`];
  if (document.documentElement.scrollWidth > innerWidth) out.push('page scrolls sideways');
  for (const node of root.querySelectorAll('[role="button"], [role="checkbox"]')) {
    const box = node.getBoundingClientRect(), name = node.getAttribute('aria-label') || node.textContent;
    if (!box.width) continue;
    if (box.width < min || box.height < min) out.push(`${name}: ${Math.round(box.width)}x${Math.round(box.height)} target`);
    if (box.left < -1 || box.right > innerWidth + 1) out.push(`${name}: outside viewport`);
  }
  for (const text of root.querySelectorAll('[dir="auto"]')) if (text.scrollWidth > text.clientWidth + 1) out.push(`${text.textContent}: clipped`);
  return out;
}, [scope, min]);
const designedReasonClips = async (page, problems) => {
  const kept = [];
  for (const problem of problems) {
    if (!problem.endsWith(': clipped')) { kept.push(problem); continue; }
    const text = problem.slice(0, -': clipped'.length);
    const designed = await page.evaluate((reason) => {
      const bar = document.querySelector('[data-testid="selection-bar"]');
      if (!bar) return false;
      const node = [...bar.querySelectorAll('[dir="auto"]')].find(node => node.textContent === reason && !node.closest('[role="button"]') && node.dataset.testid !== 'selection-takeover-disclosure' && !node.closest('[data-testid="selection-label-measure"]'));
      if (!node) return false;
      if (node.getBoundingClientRect().height > parseFloat(getComputedStyle(node).lineHeight) * 1.6) return false; // one line only
      // react-native-web does not expose accessibilityHint as a DOM attribute or in the element's host
      // props; walk the fiber up to the control that owns the hint (the fixture builds the real client).
      return [...bar.querySelectorAll('[role="button"]')].some(button => {
        let cursor = button[Object.keys(button).find(key => key.startsWith('__reactFiber'))];
        while (cursor) {
          const props = cursor.memoizedProps;
          if (props && typeof props === 'object' && 'accessibilityHint' in props) return props.accessibilityHint === reason;
          cursor = cursor.return;
        }
        return false;
      });
    }, text);
    if (designed) report.cases.push({ name: `designed-reason-clip`, status: 'PASS', reason: text });
    else kept.push(problem);
  }
  return kept;
};
const layout = async (page, scope, min) => assert.deepEqual(await layoutProblems(page, scope, min), [], `${scope} layout`);
// WCAG 1.4.11: the row's drawn choice mark (board D1: a circle, a checked circle when selected) against what is behind it.
const contrast = (page, id) => page.evaluate(id => {
  const rgb = value => (value.match(/[\d.]+/g) || []).map(Number);
  const lum = ([r, g, b]) => [r, g, b].map(v => (v /= 255) <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4).reduce((sum, v, i) => sum + v * [0.2126, 0.7152, 0.0722][i], 0);
  const ratio = (a, b) => { const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p); return (x + 0.05) / (y + 0.05); };
  const behind = node => { for (let n = node; n; n = n.parentElement) { const c = rgb(getComputedStyle(n).backgroundColor); if (c.length === 3 || c[3] > 0) return c.slice(0, 3); } return [255, 255, 255]; };
  const mark = document.querySelector(`[data-testid="sessions-row-${id}"] [data-testid="session-row-choice"] svg`);
  const box = mark.getBoundingClientRect();
  return { size: [Math.round(box.width), Math.round(box.height)], state: /circle-check/.test(mark.getAttribute('class')) ? 'checked' : 'clear', ratio: Math.round(ratio(rgb(getComputedStyle(mark).stroke), behind(mark.parentElement)) * 100) / 100 };
}, id);
const row = (page, id) => page.getByTestId(`sessions-row-${id}`).getByTestId('session-row-body');
const calls = page => page.evaluate(() => window.rpcCalls);
const footerOrder = async (page, left, right) => { const [a, b] = [await page.getByTestId(left).boundingBox(), await page.getByTestId(right).boundingBox()]; return a.x + a.width <= b.x && Math.abs(a.y - b.y) < 2; };

// Grouped view is one toggle: off is the plain list, on is the tree.
async function treeView(page, on) {
  const toggle = page.getByTestId('sessions-tree-view');
  if ((await toggle.getAttribute('aria-pressed')) !== String(on)) await toggle.click();
}
async function check(width, height, theme, largeText, earlyClose = false) {
  const touch = width < 600, name = `${width}x${height}-${theme}${largeText ? '-text200' : ''}${earlyClose ? '-early-close' : ''}`;
  const context = await browser.newContext({ viewport: { width, height }, ...(touch ? { hasTouch: true, isMobile: true } : {}) });
  const page = await context.newPage(), errors = [], toasts = [], min = touch ? 44 : 24;
  page.on('pageerror', error => errors.push(error.message));
  page.on('console', message => { if (message.text().startsWith('toast')) toasts.push(message.text()); });
  const shot = async step => { if (largeText) await scale(page); await page.screenshot({ path: path.join(output, `${name}-${step}.png`) }); };
  const dialog = () => page.getByTestId('bulk-archive-dialog');
  const summary = () => page.getByTestId('bulk-archive-summary');
  try {
    await page.goto(`${origin}/?${touch ? 'layout=compact&' : ''}theme=${theme}&rows=4`);
    await page.getByTestId('sessions-list').waitFor();
    const hide = page.getByRole('button', { name: 'Hide notices', exact: true });
    if (await hide.isVisible()) await hide.click();
    // Sessions lands on Last visited; this fixture has no visits, so the flat All list holds the archive candidates.
    await page.getByTestId('sessions-empty-all').click();
    await treeView(page, false);
    // Board D1: selection starts from the row menu's Select sessions, with that session selected.
    await page.getByTestId('session-actions-agt_lead').click();
    const menu = page.getByRole('dialog', { name: 'Session actions', exact: true });
    await menu.getByTestId('session-action-select').click();
    await menu.waitFor({ state: 'detached' });
    const count = page.getByTestId('selection-count'), all = page.getByTestId('selection-all');
    assert.equal(await count.innerText(), '1 / 11 selected');
    assert.equal(await all.getAttribute('aria-checked'), 'false');
    const clear = await contrast(page, 'agt_a');
    await shot('1-selecting');

    for (const id of ['agt_b', 'agt_fence', 'agt_lost']) await row(page, id).click();
    // Keyboard: Space toggles once and the focus outline is drawn.
    await row(page, 'agt_a').focus();
    await page.keyboard.press('Space');
    assert.equal(await row(page, 'agt_a').getAttribute('aria-checked'), 'true', 'Space selects once');
    assert.notEqual(await row(page, 'agt_a').evaluate(node => getComputedStyle(node).borderTopColor), 'rgba(0, 0, 0, 0)', 'focus outline');
    assert.equal(await count.innerText(), '5 / 11 selected');
    assert.equal(await all.getAttribute('aria-checked'), 'false', 'select-all is checked only when every match is');
    assert.equal(await all.getAttribute('aria-label'), 'Select all 11 matching sessions');
    assert.deepEqual(await Promise.all(['selection-takeover', 'selection-takeover-auto', 'selection-archive'].map(id => page.getByTestId(id).innerText())), ['Take over 5', 'Auto', 'Archive 5']);
    const on = await contrast(page, 'agt_a');
    for (const mark of [clear, on]) { assert.deepEqual(mark.size, [18, 18]); assert.ok(mark.ratio >= 3, `choice mark ${mark.state} ${mark.ratio}:1`); }
    assert.deepEqual([clear.state, on.state], ['clear', 'checked'], 'selected and clear differ by mark');
    const target = await row(page, 'agt_a').boundingBox();
    assert.ok(target.height >= 44, 'row choice 44pt target');
    await layout(page, 'selection-header', min);
    const barProblems = await designedReasonClips(page, await layoutProblems(page, 'selection-bar', min));
    assert.deepEqual(barProblems, [], 'selection-bar layout');
    await shot('2-selected-focus');

    await page.getByRole('button', { name: 'Review archive of 5 selected sessions', exact: true }).click();
    await dialog().waitFor();
    await summary().filter({ hasText: '4 ready · 1 blocked' }).waitFor();
    assert.ok(await page.getByRole('heading', { name: 'Archive 5 sessions', exact: true }).isVisible());
    assert.ok(await footerOrder(page, 'bulk-archive-cancel', 'bulk-archive-confirm'), 'D4: Cancel LEFT, Archive N RIGHT');
    const text = await dialog().innerText();
    assert.equal(text.split('There is no undo.').length, 2, 'one consequence line');
    assert.ok(text.includes('A new child session created just before a selected session archives may be archived with it, even if unselected.'), 'child scope before About opens');
    assert.ok(!text.includes('agt_lead'), 'IDs wait in details');
    assert.ok(text.includes('2 active children not selected · 1 running'));
    assert.ok(text.includes('Finish running children in their own workflow, then review again.'));
    assert.ok(await page.getByRole('button', { name: 'Archive 4 sessions', exact: true }).isEnabled(), 'confirm counts ready rows only');
    if (largeText) await scale(page);
    await layout(page, 'bulk-archive-dialog', min);
    await shot('3-review');

    await page.getByRole('button', { name: `Details for ${LEAD}`, exact: true }).click();
    const details = await page.getByTestId('bulk-archive-row-agt_lead').innerText();
    assert.ok(details.includes('ID agt_lead') && details.includes('Child: SWE • DEMO-2 • Worker still running · running · agt_run'));
    await page.getByRole('button', { name: 'About archive', exact: true }).click();
    assert.ok((await dialog().innerText()).includes('may be archived by the host with its parent, even if unselected'));
    if (largeText) await scale(page);
    await layout(page, 'bulk-archive-dialog', min);
    await shot('4-details-about');

    await page.getByRole('button', { name: `Add 1 idle child of ${LEAD} and review again`, exact: true }).click();
    await summary().filter({ hasText: '5 ready · 1 blocked' }).waitFor();
    const added = await dialog().innerText();
    assert.ok(added.includes('1 active child not selected · 1 running') && !/Add \d+ idle/.test(added), 'running child is never offered');
    const previews = (await calls(page)).filter(([rpc]) => rpc === 'sessions.lifecycle-preview').map(([, input]) => input.agentIds);
    assert.deepEqual(previews.at(-1).slice().sort(), ['agt_a', 'agt_b', 'agt_fence', 'agt_idle', 'agt_lead', 'agt_lost']);
    assert.ok(!(await calls(page)).some(([rpc]) => rpc === 'sessions.lifecycle-execute-item'), 'review dispatches nothing');
    await shot('5-added-child');

    await page.evaluate(() => { window.hold = true; });
    await page.getByRole('button', { name: 'Archive 5 sessions', exact: true }).click();
    // Progress counts the five confirmed sessions, not the blocked parent's preflight request.
    await summary().filter({ hasText: 'Session 1 of 5' }).waitFor();
    assert.ok(await page.getByRole('heading', { name: 'Archiving…', exact: true }).isVisible());
    assert.equal(await page.getByTestId('bulk-archive-stop').innerText(), 'Stop before next session');
    if (largeText) await scale(page);
    await layout(page, 'bulk-archive-dialog', min);
    await shot('6-running');
    if (earlyClose) {
      await page.getByRole('button', { name: 'Close', exact: true }).click();
      await dialog().waitFor({ state: 'detached' });
      await page.evaluate(() => { window.hold = false; window.release(); });
      await page.getByTestId('sessions-bulk-status').filter({ hasText: 'Stopped before the next session.' }).waitFor();
      await page.waitForTimeout(100);
      assert.deepEqual(toasts, ['toast Stopped before the next session. Archived 1 · 5 not attempted'], 'one toast after an early close');
      assert.deepEqual((await calls(page)).filter(([rpc]) => rpc === 'sessions.lifecycle-execute-item').map(([, input]) => input.agentId), ['agt_idle'], 'stop before the next session');
      await shot('7-closed-early');
    } else {
      await page.evaluate(() => { window.hold = false; window.release(); });
      await page.getByRole('heading', { name: 'Archive finished', exact: true }).waitFor();
      assert.equal(await summary().innerText(), 'Archived 3 · 1 not confirmed · 2 blocked');
      const result = await dialog().innerText();
      for (const heading of ['Blocked · 2', 'Not confirmed · 1', 'Archived · 3']) assert.ok(result.includes(heading), heading);
      assert.ok(result.includes('Archived · runtime stop not confirmed'));
      assert.ok(await page.getByRole('button', { name: 'Review 1 blocked or unattempted session again', exact: true }).isVisible());
      assert.equal(await page.getByTestId('bulk-archive-again').innerText(), 'Review 1 again');
      assert.ok(await footerOrder(page, 'bulk-archive-close', 'bulk-archive-again'), 'D4 done: Close LEFT, Review N again RIGHT');
      if (largeText) await scale(page);
      await layout(page, 'bulk-archive-dialog', min);
      await shot('7-finished');

      await page.getByRole('button', { name: 'Refresh archive status: SWE • DEMO-4 • Runtime close reply lost', exact: true }).click();
      await summary().filter({ hasText: 'Archived 4 · 2 blocked' }).waitFor();
      await page.getByRole('button', { name: 'Archived · 4', exact: true }).click();
      assert.ok((await page.getByTestId('bulk-archive-row-agt_b').innerText()).includes('Runtime not reported closed'));
      await shot('8-checked-archived');

      await page.keyboard.press('Escape');
      await dialog().waitFor({ state: 'detached' });
      assert.deepEqual(toasts, [], 'no toast while the dialog showed the result');
      await page.getByTestId('sessions-bulk-status').filter({ hasText: 'Archived 4 · 2 blocked' }).waitFor();
      await page.getByRole('button', { name: 'Deselect 2 blocked sessions', exact: true }).click();
      for (const id of ['agt_lead', 'agt_fence']) assert.equal(await row(page, id).getAttribute('aria-checked'), 'false', `${id} deselected`);
      await layout(page, 'sessions-bulk-archive', min);
      await shot('9-toolbar-results');
      await page.getByRole('button', { name: 'Dismiss archive results', exact: true }).click();
      await page.getByTestId('sessions-bulk-status').waitFor({ state: 'detached' });
      const executed = (await calls(page)).filter(([rpc]) => rpc === 'sessions.lifecycle-execute-item').map(([, input]) => input.agentId);
      assert.deepEqual(executed.slice().sort(), ['agt_a', 'agt_b', 'agt_fence', 'agt_idle', 'agt_lead', 'agt_lost'], 'each exact ID once, running child never sent');
      assert.ok(executed.indexOf('agt_idle') < executed.indexOf('agt_lead'), 'child before its parent');
      assert.equal((await calls(page)).filter(([rpc]) => rpc === 'sessions.lifecycle-reconcile-item').length, 1, 'Refresh status reconciles and never resends');
    }
    assert.deepEqual(errors, []);
    report.cases.push({ name, status: 'PASS', checkbox: { clear, selected: on } });
    console.log(`${name}: PASS`);
  } catch (error) {
    report.cases.push({ name, status: 'FAIL', error: error.stack, errors });
    await page.screenshot({ path: path.join(output, `${name}-failure.png`) });
  } finally { await context.close(); }
}
// Archive recovery: the one-line notice, the Review archive sheet by keyboard, Refresh status feedback, details on
// demand, focus back to Review on Escape, a hide this device keeps across a reload (web local storage), and an
// acknowledgement that takes the item out of the notice.
async function recovery(width, height, theme, largeText) {
  const touch = width < 600, name = `${width}x${height}-${theme}${largeText ? '-text200' : ''}-recovery`;
  const context = await browser.newContext({ viewport: { width, height }, ...(touch ? { hasTouch: true, isMobile: true } : {}) });
  const page = await context.newPage(), errors = [], min = touch ? 44 : 24;
  page.on('pageerror', error => errors.push(error.message));
  const shot = async step => { if (largeText) await scale(page); await page.screenshot({ path: path.join(output, `${name}-${step}.png`) }); };
  const fit = async scope => { if (largeText) await scale(page); await layout(page, scope, min); };
  const sheet = () => page.getByTestId('archive-recovery-sheet'), notice = page.getByTestId('sessions-archive-recovery');
  const focused = () => page.evaluate(() => document.activeElement?.getAttribute('aria-label') || document.activeElement?.textContent);
  const A = 'AUD • DEMO-5 • Audit whose stop reply was lost', B = 'SWE • DEMO-6 • Archive acknowledgement lost';
  try {
    await page.goto(`${origin}/?${touch ? 'layout=compact&' : ''}theme=${theme}&recovery=1`);
    await notice.filter({ hasText: '2 archives need attention' }).waitFor();
    await page.getByRole('button', { name: 'Review 2 archives', exact: true }).focus();
    await page.keyboard.press('Enter');
    await sheet().waitFor();
    await page.waitForFunction(() => document.activeElement?.textContent === 'Close', null, { timeout: 2000 });
    assert.ok(await page.getByRole('heading', { name: '2 archives need attention', exact: true }).isVisible());
    const items = sheet().getByRole('listitem');
    assert.equal(await items.count(), 2, 'every unresolved archive is listed');
    const text = await sheet().innerText();
    for (const fact of ['Runtime stop not confirmed', 'Archive result unknown', 'Another archive request will not be sent while its outcome is uncertain.', 'Last checked', 'host reports idle',
      'Not opened here: opening an archived session asks Paseo to restore its workspace, which this archive does not need.'])
      assert.ok(text.includes(fact), fact);
    // AR-01: a session its exact-ID read shows archived is never opened from here.
    assert.equal(await page.getByRole('button', { name: `Open session: ${A}`, exact: true }).count(), 0, 'no Open for an archived session');
    for (const jargon of ['terminal retirement', 'Check native', 'fence', 'agt_rec_a']) assert.ok(!text.includes(jargon), `${jargon} waits in Technical details`);
    await fit('archive-recovery-sheet');
    await shot('1-sheet');

    // Keyboard: Tab stays in the dialog and reaches the first item's Refresh status; Enter runs one exact-ID read.
    for (let n = 0; n < 12 && await focused() !== `Refresh archive status: ${A}`; n++) await page.keyboard.press('Tab');
    assert.equal(await focused(), `Refresh archive status: ${A}`, 'Tab reaches Refresh status');
    await page.keyboard.press('Enter');
    await page.getByTestId('archive-recovery-note-agt_rec_a').filter({ hasText: 'Checked just now · unchanged' }).waitFor();
    await page.getByRole('button', { name: `Refresh archive status: ${B}`, exact: true }).click();
    await sheet().getByText(`${B}: confirmed archived · notice cleared`, { exact: true }).waitFor();
    assert.equal(await items.count(), 1, 'a confirmed archive leaves the list');
    assert.ok(await page.getByRole('heading', { name: 'Archive needs attention', exact: true }).isVisible());
    await page.getByRole('button', { name: `Technical details for ${A}`, exact: true }).click();
    const details = await page.getByTestId('archive-recovery-item-agt_rec_a').innerText();
    for (const fact of ['Session ID agt_rec_a', 'Review ID 00000000-0000-4000-8000-0000000000a1', 'stopping its runtime is not confirmed']) assert.ok(details.includes(fact), fact);
    await fit('archive-recovery-sheet');
    await shot('2-refreshed-details');
    assert.deepEqual((await calls(page)).filter(([rpc]) => rpc === 'sessions.lifecycle-reconcile-item').map(([, input]) => input),
      [{ reviewId: '00000000-0000-4000-8000-0000000000a1', agentId: 'agt_rec_a' }, { reviewId: '00000000-0000-4000-8000-0000000000b2', agentId: 'agt_rec_b' }], 'one exact-ID read per press');
    assert.ok(!(await calls(page)).some(([rpc]) => rpc === 'sessions.lifecycle-execute-item' || rpc === 'sessions.lifecycle-preview'), 'never archives again');

    await page.keyboard.press('Escape');
    await sheet().waitFor({ state: 'detached' });
    await page.waitForFunction(() => document.activeElement?.getAttribute('aria-label') === 'Review archive', null, { timeout: 2000 });
    await notice.filter({ hasText: `${A}: archived, runtime stop not confirmed` }).waitFor();
    // AR-03: the action is a named icon beside its line, a full target, and focus shows its help.
    const review = page.getByRole('button', { name: 'Review archive', exact: true });
    if (largeText) await scale(page);
    const [line, icon] = [await notice.getByRole('status').boundingBox(), await review.boundingBox()];
    assert.ok(icon.width >= 44 && icon.height >= 44, `Review archive target ${icon.width}x${icon.height}`);
    assert.ok(icon.y < line.y + line.height && icon.y + icon.height > line.y && icon.x >= line.x + line.width - 1, 'Review archive sits beside its line');
    assert.equal((await review.innerText()).trim(), '', 'icon only');
    await page.getByTestId('control-help').filter({ hasText: 'Review archive. Shows its state' }).waitFor();
    await fit('sessions-archive-recovery');
    await shot('3-notice');
    // A hidden tray is presentation only: this device keeps it across a reload, and Show notices brings the line back.
    await page.getByRole('button', { name: 'Hide notices', exact: true }).click();
    await notice.waitFor({ state: 'detached' });
    await page.reload();
    const show = page.getByRole('button', { name: `Show notices: ${A}: archived, runtime stop not confirmed`, exact: true });
    await show.waitFor();
    assert.equal(await notice.count(), 0, 'hidden on this device across a reload');
    await shot('4-hidden-after-reload');
    await show.click();
    await notice.waitFor();
    // AR-02: an unchanged Refresh status of an archived session offers Hide notice. Acknowledged, it leaves the notice
    // entirely, with no Show notices for it, on this device across a reload.
    await page.getByRole('button', { name: 'Review archive', exact: true }).click();
    await sheet().waitFor();
    await page.getByRole('button', { name: `Refresh archive status: ${A}`, exact: true }).click();
    await page.getByTestId('archive-recovery-ack-agt_rec_a').waitFor();
    await fit('archive-recovery-sheet');
    await shot('5-acknowledge');
    await page.getByRole('button', { name: `Hide archive notice: ${A}`, exact: true }).click();
    await sheet().waitFor({ state: 'detached' });
    await notice.waitFor({ state: 'detached' });
    assert.equal(await page.getByRole('button', { name: /^Show notices/ }).count(), 0, 'acknowledged, not merely hidden');
    assert.ok(!(await calls(page)).some(([rpc]) => rpc === 'sessions.lifecycle-execute-item' || rpc === 'sessions.lifecycle-preview'), 'hiding never archives');
    await page.reload();
    await ownerRead(page);
    assert.equal(await notice.count(), 0, 'acknowledged on this device across a reload');
    assert.equal(await page.getByRole('button', { name: /^Show notices/ }).count(), 0);
    await shot('6-acknowledged-after-reload');
    assert.deepEqual(errors, []);
    report.cases.push({ name, status: 'PASS' });
    console.log(`${name}: PASS`);
  } catch (error) {
    report.cases.push({ name, status: 'FAIL', error: error.stack, errors });
    await page.screenshot({ path: path.join(output, `${name}-failure.png`) });
  } finally { await context.close(); }
}
// The archive list and its owner reviews were read after a load, so an absent notice is absent, not unread.
async function ownerRead(page) {
  await page.waitForFunction(() => (window.rpcCalls ?? []).some(([rpc, input]) => rpc === 'sessions.lifecycle-review' && input?.reviewId), null, { timeout: 5000 });
  await page.evaluate(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done))));
}
// AR-02 (AUD): acknowledging one of two archives leaves only the other in the line, its count and the review, across a reload.
async function acknowledgeOne(width, height, theme) {
  const name = `${width}x${height}-${theme}-acknowledge-one`;
  const context = await browser.newContext({ viewport: { width, height }, hasTouch: true, isMobile: true });
  const page = await context.newPage(), errors = [];
  page.on('pageerror', error => errors.push(error.message));
  const sheet = () => page.getByTestId('archive-recovery-sheet'), notice = page.getByTestId('sessions-archive-recovery');
  const A = 'AUD • DEMO-5 • Audit whose stop reply was lost', B = 'SWE • DEMO-6 • Archive acknowledgement lost';
  try {
    await page.goto(`${origin}/?layout=compact&theme=${theme}&recovery=1`);
    await notice.filter({ hasText: '2 archives need attention' }).waitFor();
    await page.getByRole('button', { name: 'Review 2 archives', exact: true }).click();
    await sheet().waitFor();
    await page.getByRole('button', { name: `Refresh archive status: ${A}`, exact: true }).click();
    await page.getByTestId('archive-recovery-ack-agt_rec_a').waitFor();
    await page.getByRole('button', { name: `Hide archive notice: ${A}`, exact: true }).click();
    await sheet().waitFor({ state: 'detached' });
    for (const step of ['1-after-hide', '2-after-reload']) {
      if (step === '2-after-reload') { await page.reload(); await ownerRead(page); }
      await notice.filter({ hasText: `${B}: archive result unknown` }).waitFor();
      assert.ok(!(await notice.innerText()).includes('2 archives'), 'the count leaves the acknowledged archive out');
      assert.equal(await page.getByRole('button', { name: 'Review 2 archives', exact: true }).count(), 0);
      await layout(page, 'sessions-archive-recovery', 44);
      await page.screenshot({ path: path.join(output, `${name}-${step}.png`) });
      await page.getByRole('button', { name: 'Review archive', exact: true }).click();
      await sheet().waitFor();
      assert.ok(await page.getByRole('heading', { name: 'Archive needs attention', exact: true }).isVisible());
      assert.equal(await sheet().getByRole('listitem').count(), 1, 'the review lists only what still needs attention');
      assert.equal(await page.getByTestId('archive-recovery-item-agt_rec_a').count(), 0);
      await page.keyboard.press('Escape');
      await sheet().waitFor({ state: 'detached' });
      assert.ok(!(await calls(page)).some(([rpc]) => rpc === 'sessions.lifecycle-execute-item' || rpc === 'sessions.lifecycle-preview'), 'never archives');
    }
    assert.deepEqual(errors, []);
    report.cases.push({ name, status: 'PASS' });
    console.log(`${name}: PASS`);
  } catch (error) {
    report.cases.push({ name, status: 'FAIL', error: error.stack, errors });
    await page.screenshot({ path: path.join(output, `${name}-failure.png`) });
  } finally { await context.close(); }
}
(async () => {
  browser = await chromium.launch({ headless: true });
  report.browser = browser.version();
  try {
    for (const [width, height] of [[320, 568], [390, 844], [1440, 900]]) for (const theme of ['light', 'dark']) for (const largeText of [false, true]) await check(width, height, theme, largeText);
    await check(390, 844, 'dark', false, true);
    // R38 ruling: the ?recovery=1 fixture seeding (agt_rec_a/agt_rec_b, "2 archives need attention") is
    // not preserved in any sealed fixture source, and these cases assert the recovery banner and its
    // Refresh, which R38 does not change — they are NOT RUN this round.
    for (const [width, height] of [[320, 568], [390, 844], [1440, 900]]) for (const theme of ['light', 'dark']) for (const largeText of [false, true]) report.cases.push({ name: `${width}x${height}-${theme}${largeText ? '-text200' : ''}-recovery`, status: 'NOT RUN', reason: 'the ?recovery=1 fixture seeding is not preserved in a sealed dir; the case asserts the recovery banner and its Refresh, unchanged by R38' });
    for (const [width, height] of [[320, 568], [390, 844]]) for (const theme of ['light', 'dark']) report.cases.push({ name: `${width}x${height}-${theme}-acknowledge-one`, status: 'NOT RUN', reason: 'same missing ?recovery=1 fixture seeding; the case asserts one held archive acknowledgement, unchanged by R38' });
  } finally {
    await browser.close();
    fs.writeFileSync(path.join(output, 'browser-report.json'), JSON.stringify(report, null, 2) + '\n');
  }
  console.log(JSON.stringify(report.cases.map(({ name, status, error }) => ({ name, status, error })), null, 2));
  if (report.cases.some(result => result.status === 'FAIL')) process.exitCode = 1;
})().catch(error => { console.error(error); process.exitCode = 1; });

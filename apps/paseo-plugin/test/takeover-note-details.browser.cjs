// ASMA-9127 synthetic proof in Chromium: Take over's model picker keeps its short note visible and folds the
// effects and the host's limits behind one info control that Enter, Space, a click and a tap each toggle once.
// The limits are production length: TAKEOVER_LIMITS plus the governed limit, as an installed server states them.
// No live host. Supply RENDERER_PACKAGE_JSON and an EVIDENCE_DIR outside the plugin; PLAYWRIGHT_MODULE is optional.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { createRequire } = require('node:module');
const plugin = path.resolve(__dirname, '..');
const sdk = createRequire(path.join(plugin, 'package.json'));
const consoleDeps = createRequire(path.resolve(plugin, '../console/package.json'));
const rendererManifest = process.env.RENDERER_PACKAGE_JSON || process.argv[2];
const evidenceDirectory = process.env.EVIDENCE_DIR || process.argv[3];
assert.ok(rendererManifest && evidenceDirectory);
const renderer = createRequire(path.resolve(rendererManifest));
const output = path.resolve(evidenceDirectory);
assert.ok(!output.startsWith(plugin + path.sep));
const { chromium, expect } = require(process.env.PLAYWRIGHT_MODULE || consoleDeps.resolve('@playwright/test'));
const fixture = fs.mkdtempSync(path.join(os.tmpdir(), 'kontor-note-details-browser-'));
fs.mkdirSync(output, { recursive: true });
const rootOf = (resolver, name) => path.dirname(resolver.resolve(name + '/package.json'));
const react = rootOf(renderer, 'react'), dom = rootOf(renderer, 'react-dom'), native = rootOf(renderer, 'react-native-web');
assert.equal(renderer('react/package.json').version, '19.1.0');
assert.equal(renderer('react-native-web/package.json').version, '0.21.4');
// Verbatim from the server, read rather than imported so no server code loads in the page.
const governed = /const GOVERNED_CAPABILITY_LIMIT = (".*?");/.exec(fs.readFileSync(path.join(plugin, 'server/session-navigator.ts'), 'utf8'));
assert.ok(governed);
const SHORT = 'Only this takeover · Defaults stay unchanged.';
fs.writeFileSync(path.join(fixture, 'package.json'), '{"private":true,"type":"module"}\n');
fs.writeFileSync(path.join(fixture, 'index.html'), '<html><meta name="viewport" content="width=device-width, initial-scale=1"><div id="root"></div><script type="module" src="/main.tsx"></script></html>');
fs.writeFileSync(path.join(fixture, 'native.ts'), 'export * from "react-native-web";\n');
fs.writeFileSync(path.join(fixture, 'sdk-client.ts'), 'export const useRpc=()=>async()=>({features:[],problem:null});\n');
fs.writeFileSync(path.join(fixture, 'sdk-native.tsx'), `import {View} from 'react-native';
export {TextInput,ScrollView} from 'react-native';
export const Modal=Object.assign(()=>null,{Content:({children})=><View>{children}</View>});
export const useToast=()=>({show:()=>{}});
export const Icon=({name,size=16,color})=><span aria-hidden="true" data-icon={name} style={{display:'inline-block',width:size,height:size,color}}>◇</span>;
`);
fs.writeFileSync(path.join(fixture, 'main.tsx'), `import {createRoot} from 'react-dom/client';import {View} from 'react-native';
import {ModelPicker} from ${JSON.stringify(path.join(plugin, 'client/model-picker.tsx'))};
import {TAKEOVER_EFFECTS} from ${JSON.stringify(path.join(plugin, 'client/session-takeover.tsx'))};
import {TAKEOVER_LIMITS} from ${JSON.stringify(path.join(plugin, 'shared/session-lifecycle.ts'))};
document.body.style.margin='0';
const LINES=[TAKEOVER_EFFECTS,...TAKEOVER_LIMITS,${governed[1]}];
window.lines=LINES;window.calls=[];
// ?before draws the picker as it was: the short line and every sentence in one always-open paragraph.
const before=new URLSearchParams(location.search).has('before');
const colors={surface0:'#fff',surface1:'#f5f6f8',surface2:'#e6ebf2',foreground:'#20242c',foregroundMuted:'#5e6570',border:'#c7cdd7',accent:'#245bba',accentForeground:'#fff',statusSuccess:'#168047',statusWarning:'#a76b0a',statusDanger:'#b02222'};
const codex={id:'codex',label:'Codex',status:'ready',available:true,note:null,persona:'supported',defaultModel:'gpt-6-sol',defaultMode:'auto',models:[{id:'gpt-6-sol',label:'GPT-6 Sol',efforts:[{id:'high',label:'High'}],defaultEffort:'high'}],modes:[{id:'auto',label:'Default permissions',dangerous:false}]};
const log=name=>()=>window.calls.push(name);
createRoot(document.getElementById('root')).render(<View style={{height:'100vh',backgroundColor:colors.surface0}}><ModelPicker colors={colors} compact providers={[codex]} projectId="prj-fixture" value={null} codex={null}
  subtitle="For Route review" permissions={{inherited:'auto',provider:'codex'}} onAuto={log('auto')} onUse={log('use')} onCancel={log('cancel')} action={alias=>'Take over'+(alias?' with '+alias:'')}
  note={before?${JSON.stringify(SHORT)}+' '+LINES.join(' '):${JSON.stringify(SHORT)}} noteDetails={before?undefined:LINES}/></View>);
`);
let server, browser;
const report = { cases: [] };
(async () => {
  const vite = await import(consoleDeps.resolve('vite'));
  server = await vite.createServer({ root: fixture, configFile: false, logLevel: 'error', define: { global: 'globalThis', __DEV__: 'false', 'process.env.NODE_ENV': '"development"' },
    server: { host: '127.0.0.1', port: 0, fs: { allow: [fixture, plugin, native.split(path.sep + '.pnpm' + path.sep)[0]] } },
    resolve: { alias: [ { find: /^react$/, replacement: react }, { find: /^react\/(.*)$/, replacement: react + '/$1' }, { find: /^react-dom$/, replacement: dom }, { find: /^react-dom\/(.*)$/, replacement: dom + '/$1' }, { find: /^react-native$/, replacement: path.join(fixture, 'native.ts') }, { find: /^react-native-web$/, replacement: path.join(native, 'dist/index.js') }, { find: /^@getpaseo\/plugin$/, replacement: sdk.resolve('@getpaseo/plugin') }, { find: /^@getpaseo\/plugin\/client$/, replacement: path.join(fixture, 'sdk-client.ts') }, { find: /^@getpaseo\/plugin\/client\/react-native$/, replacement: path.join(fixture, 'sdk-native.tsx') } ] },
  });
  await server.listen(); browser = await chromium.launch({ headless: true });
  const open = async (query) => {
    const context = await browser.newContext({ viewport: { width: 390, height: 844 }, hasTouch: true });
    const page = await context.newPage(); page.setDefaultTimeout(5000);
    const errors = []; page.on('pageerror', (error) => errors.push(String(error)));
    await page.goto(server.resolvedUrls.local[0] + query);
    await expect(page.getByTestId('kontor-model-note')).toBeVisible();
    return { page, context, errors };
  };
  // Before: one paragraph holding every sentence, always open.
  {
    const { page, context, errors } = await open('?before');
    const note = page.getByTestId('kontor-model-note');
    const lines = await page.evaluate(() => window.lines);
    assert.equal(await note.textContent(), [SHORT, ...lines].join(' '));
    await expect(page.getByTestId('kontor-model-note-details-toggle')).toHaveCount(0);
    report.cases.push({ name: 'before', sentences: lines.length + 1, noteHeight: (await note.boundingBox()).height });
    await page.screenshot({ path: path.join(output, 'before-390.png'), fullPage: true });
    assert.deepEqual(errors, []); await context.close();
  }
  // After: the short line, then the info control, collapsed; each input toggles it exactly once.
  {
    const { page, context, errors } = await open('');
    const note = page.getByTestId('kontor-model-note');
    const toggle = page.getByRole('button', { name: 'What a takeover does' });
    const details = page.getByTestId('kontor-model-note-details');
    const lines = await page.evaluate(() => window.lines);
    assert.equal(await note.textContent(), SHORT);
    await expect(toggle).toHaveAttribute('aria-expanded', 'false');
    await expect(details).toHaveCount(0);
    for (const line of lines) await expect(page.getByText(line, { exact: true })).toHaveCount(0);
    const collapsed = (await note.boundingBox()).height + (await toggle.boundingBox()).height;
    await page.screenshot({ path: path.join(output, 'after-collapsed-390.png'), fullPage: true });
    const state = async (expanded) => {
      await expect(toggle).toHaveAttribute('aria-expanded', String(expanded));
      if (!expanded) return expect(details).toHaveCount(0);
      assert.deepEqual(await details.locator(':scope > *').allTextContents(), lines);
    };
    await toggle.focus(); await page.keyboard.press('Enter'); await state(true);
    await page.screenshot({ path: path.join(output, 'after-expanded-390.png'), fullPage: true });
    await toggle.focus(); await page.keyboard.press('Space'); await state(false);
    await toggle.click(); await state(true);
    await toggle.tap(); await state(false);
    // The confirmation footer is untouched: Use still names Take over and only it starts the takeover.
    await toggle.click(); await state(true);
    await expect(page.getByTestId('kontor-model-use')).toBeEnabled();
    await expect(page.getByTestId('kontor-model-use')).toHaveAccessibleName('Take over');
    assert.deepEqual(await page.evaluate(() => window.calls), []);
    await page.getByTestId('kontor-model-use').click();
    assert.deepEqual(await page.evaluate(() => window.calls), ['auto']);
    report.cases.push({ name: 'after', lines: lines.length, collapsedHeight: collapsed, keyboard: ['Enter', 'Space'], pointer: ['click', 'tap'] });
    assert.deepEqual(errors, []); await context.close();
  }
  fs.writeFileSync(path.join(output, 'report.json'), JSON.stringify(report, null, 2) + '\n');
  console.log(JSON.stringify(report));
})().catch((error) => { console.error(error); process.exitCode = 1; }).finally(async () => {
  if (browser) await browser.close(); if (server) await server.close(); fs.rmSync(fixture, { recursive: true, force: true });
});

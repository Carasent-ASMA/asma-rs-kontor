// Synthetic React Native Web fixture only. No daemon, account, native session or device effects.
// RENDERER_PACKAGE_JSON supplies pinned React 19.1 / React DOM 19.1 / react-native-web 0.21.4.
// EVIDENCE_DIR keeps screenshots and measurements outside the repository.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { createRequire } = require('node:module');
const plugin = path.resolve(__dirname, '..');
const sdk = createRequire(path.join(plugin, 'package.json'));
const consoleDeps = createRequire(path.resolve(plugin, '../console/package.json'));
assert.ok(process.env.RENDERER_PACKAGE_JSON && process.env.EVIDENCE_DIR, 'Supply RENDERER_PACKAGE_JSON and an external EVIDENCE_DIR');
const renderer = createRequire(path.resolve(process.env.RENDERER_PACKAGE_JSON));
const output = path.resolve(process.env.EVIDENCE_DIR);
assert.ok(!output.startsWith(plugin + path.sep), 'Evidence stays outside the plugin tree');
const { chromium, expect } = require(process.env.PLAYWRIGHT_MODULE || consoleDeps.resolve('@playwright/test'));
const fixture = fs.mkdtempSync(path.join(os.tmpdir(), 'kontor-new-lsa-browser-'));
fs.mkdirSync(output, { recursive: true });
const rootOf = (resolver, name) => path.dirname(resolver.resolve(name + '/package.json'));
const react = rootOf(renderer, 'react'), dom = rootOf(renderer, 'react-dom'), native = rootOf(renderer, 'react-native-web');
assert.equal(renderer('react/package.json').version, '19.1.0');
assert.equal(renderer('react-dom/package.json').version, '19.1.0');
assert.equal(renderer('react-native-web/package.json').version, '0.21.4');
fs.writeFileSync(path.join(fixture, 'package.json'), '{"private":true,"type":"module"}\n');
fs.writeFileSync(path.join(fixture, 'index.html'), '<html><meta name="viewport" content="width=device-width, initial-scale=1"><div id="root"></div><script type="module" src="/main.tsx"></script></html>');
fs.writeFileSync(path.join(fixture, 'native.ts'), 'export * from "react-native-web";\n');
fs.writeFileSync(path.join(fixture, 'sdk-client.ts'), `import {createContext,useContext} from 'react';
export const Host = createContext('fixture-a');
export const useRpc = contract => { const host = useContext(Host); return input => window.fixture.rpc(contract.name,input,host); };
export const getPaseoClient = () => { throw new Error('No live host in this fixture'); };
// The shared Start or switch module also serves the composer popover, which reads these; the sheet never calls them.
export const useWorkspaces = () => [];
export const useHosts = () => [];
// No saved new-lead default is read here, so every lead in this fixture names its model explicitly.
export const useSettings = () => ({ status: 'loading' });
`);
fs.writeFileSync(path.join(fixture, 'sdk-native.tsx'), `import React from 'react';
import {View} from 'react-native';
export {TextInput,ScrollView,FlatList} from 'react-native';
export const copyText = async () => {};
export const Modal = Object.assign(({open,title,children}) => open ? <View role="dialog" aria-label={title}>{children}</View> : null, { Content: ({children}) => <View>{children}</View> });
export const useToast = () => ({ error: message => { throw new Error('Unexpected toast: ' + message); }, show: () => {} });
export const Icon = ({name,icon,size=16,color}) => {if (icon && typeof icon.svg === 'string') return <span aria-hidden="true" data-icon="kontor-rainbow" style={{display:'inline-flex',width:size,height:size,alignItems:'center',justifyContent:'center'}} dangerouslySetInnerHTML={{__html:icon.svg}} />;return <span aria-hidden="true" style={{width:size,height:size,color}}>‹</span>;};
`);
fs.writeFileSync(path.join(fixture, 'main.tsx'), `import React,{useRef,useState} from 'react';
import {createRoot} from 'react-dom/client'; import {Pressable,Text,View} from 'react-native';
import {Host} from './sdk-client';
import {StartSwitchSheet} from ${JSON.stringify(path.join(plugin, 'client/start-switch-sheet.tsx'))};
import {openCreatedSession} from ${JSON.stringify(path.join(plugin, 'client/session-actions.ts'))};
import {configureRecentStorage,readRecent} from ${JSON.stringify(path.join(plugin, 'client/recent-sessions.ts'))};
document.body.style.margin='0';
const query=new URLSearchParams(location.search), scenario=query.get('scenario')||'ready';
const dark=query.get('theme')==='dark';
const colors={surface0:dark?'#15171c':'#fff',surface1:dark?'#1f222a':'#f5f6f8',surface2:dark?'#2e333e':'#e6ebf2',foreground:dark?'#ecedf0':'#20242c',foregroundMuted:dark?'#a8adb7':'#5e6570',border:dark?'#414754':'#c7cdd7',accent:dark?'#9cbfff':'#245bba',accentForeground:dark?'#15171c':'#fff',statusSuccess:'#168047',statusWarning:'#a76b0a',statusDanger:'#b02222'};
const values=new Map(); configureRecentStorage({read:key=>values.get(key),write:(key,value)=>values.set(key,value)});
let stale=false,settingsRequired=false,deskVanished=false;
const model=(id,label)=>({id,label,efforts:settingsRequired?[{id:'high',label:'High effort'}]:[],defaultEffort:settingsRequired?'high':null});
const provider=(id,label,status,available)=>({id,label,status,available,note:available?null:status,persona:'supported',models:available?[model('first','Active model'),model('second','Second model')]:[],defaultModel:'first',modes:settingsRequired?[{id:'default',label:'Default mode',dangerous:false}]:[],defaultMode:settingsRequired?'default':null});
const desk=(projectId,project,name,kind,lead={ADHOC:null,LSA:null,TPM:null})=>({projectId,project,desk:name,kind,cwd:'/fixture/'+projectId,lead});
const catalog=scope=>({enabled:true,disabledReason:null,pending:null,notes:[],catalogProjectId:deskVanished&&(scope.projectId||'project-adam')==='project-adam'?null:scope.projectId||'project-adam',issues:[],jiraProblem:null,desks:[...(!deskVanished?[desk('project-adam','DESK • ADAM','ADAM','adam',{ADHOC:'wks-adhoc',LSA:'wks-lsa',TPM:'wks-tpm'})]:[]),...(scenario==='two-desks'?[desk('project-ops','DESK • OPS','OPS','other')]:[]),...(scenario==='vanished-desk'?[desk('project-pr','DESK • PR REVIEW','PR REVIEW','pr-review',{ADHOC:'wks-pr-adhoc',LSA:'wks-pr-lsa',TPM:'wks-pr-tpm'})]:[])],profile:scenario==='nullable-refresh'?{name:'LSA',provider:'active',model:'first',effort:'retired',modeId:'retired'}:null,
 providers:scenario==='empty'||deskVanished&&(scope.projectId||'project-adam')==='project-adam'?[]:scenario==='loading'?[provider('loading','Loading provider','loading',false)]:[ {...provider('active','Active provider','ready',true),models:stale?[model('first','Active model')]:[model('first','Active model'),model('second','Second model')]}, provider('disabled','Disabled provider','disabled',false),provider('error','Error provider','error',false)]});
window.fixture={calls:[],opens:[],timings:[],failOpen:scenario==='open-failed', invalidateModel:()=>{stale=true;},restoreSettings:()=>{settingsRequired=true;},vanishDesk:()=>{deskVanished=true;},recent:host=>readRecent(host).record,
 rpc:async(name,input,host)=>{const started=performance.now();window.fixture.calls.push({name,input,host});
  if(name==='sessions.create-options'){if(scenario==='two-desks'&&input.projectId)await new Promise(resolve=>{window.fixture.finishCatalog=resolve;});await new Promise(resolve=>setTimeout(resolve,10));window.fixture.timings.push({phase:'catalog',ms:performance.now()-started});return catalog(input);}
  if(name==='sessions.create'){await new Promise(resolve=>setTimeout(resolve,180));window.fixture.timings.push({phase:'create-fixture',ms:performance.now()-started});return {requestId:input.requestId,state:scenario==='unknown'?'unknown':'verified',title:'LSA • ADHOC • '+input.topic,agentId:scenario==='unknown'?null:'fixture-created-exact',workspaceId:'wks-adhoc',message:scenario==='unknown'?'Creation may still complete.':'Created and verified.',differences:[],persona:'supported',checkedAt:new Date().toISOString()};}
  if(name==='sessions.create-features')return {features:[],problem:null};
  if(name==='sessions.create-check')return {requestId:input.requestId,state:'unknown',title:'LSA • ADHOC • Route review',agentId:null,workspaceId:'wks-adhoc',message:'Creation may still complete.',differences:[],persona:'supported',checkedAt:new Date().toISOString()};
  throw new Error('Unexpected RPC in isolated fixture: '+name);
 }};
function App(){const root=useRef(null),anchor=useRef(null);const [host,setHost]=useState('fixture-a'),[open,setOpen]=useState(true),[opened,setOpened]=useState('');
 window.fixture.switchHost=()=>setHost('fixture-b');window.fixture.close=()=>setOpen(false);
 const onOpenCreated=outcome=>{const started=performance.now();const result=openCreatedSession({outcome,serverId:host,navigation:{openAgent:input=>{if(window.fixture.failOpen)throw new Error('Fixture navigation failed');window.fixture.opens.push(input);setOpened(input.agentId);},openWorkspace:()=>{throw new Error('Unexpected workspace navigation');}}});window.fixture.timings.push({phase:'navigation',ms:performance.now()-started,ok:result.ok});if(result.ok)setOpen(false);return result;};
 return <Host.Provider value={host}><View ref={root} style={{height:innerHeight,width:innerWidth,backgroundColor:colors.surface0}}>
 <Pressable ref={anchor} accessibilityRole="button" accessibilityLabel="Start or switch" onPress={()=>setOpen(true)} style={{margin:16,minHeight:44}}><Text style={{color:colors.foreground}}>Start or switch</Text></Pressable>
 <Text testID="fixture-opened" style={{color:colors.foreground}}>{opened}</Text>
 {open?<StartSwitchSheet key={host} anchor={anchor} root={root} rootSize={{width:innerWidth,height:innerHeight}} compact={innerWidth<700} colors={colors} hostId={host} hostStatus="online" directory={{entries:[],status:'ready',live:true,lastUpdatedAt:Date.now(),error:null,staleReason:null,pages:1,includeArchived:false}} canOpen onClose={()=>setOpen(false)} onOpen={()=>{throw new Error('No directory entry in this fixture');}} onOpenCreated={onOpenCreated} onShowAll={()=>{throw new Error('Unexpected directory refresh');}}/>:null}
 </View></Host.Provider>;
}createRoot(document.getElementById('root')).render(<App/>);
`);
const report = { cases: [], nativeDevice: 'unverified', timingsAreSynthetic: true };
let server, browser;
async function pageFor(width, scenario = 'ready', theme = 'light') {
  const context = await browser.newContext({ viewport: { width, height: 844 }, hasTouch: width < 700, isMobile: width < 700 });
  const page = await context.newPage();
  page.setDefaultTimeout(5000);
  await page.goto(server.resolvedUrls.local[0] + '?scenario=' + scenario + '&theme=' + theme);
  await page.getByRole('button', { name: 'New lead', exact: true }).click();
  return { page, context };
}
// This host lists no Codex provider and no saved default is read, so a lead's model is always chosen explicitly.
async function chooseModel(page, label = 'Active model') {
  await page.getByTestId('kontor-new-lead-model').click();
  await page.getByRole('radio', { name: new RegExp(`^${label}, `) }).click();
  await page.getByTestId('kontor-model-use').click();
  await page.getByTestId('kontor-model-picker').waitFor({ state: 'detached' });
}
async function createdWaitingForOpen(page) {
  await page.getByTestId('kontor-new-lsa-verified').waitFor();
  await page.getByText('Session ID: fixture-created-exact', { exact: true }).waitFor();
  const before = await page.evaluate(() => ({ opens: window.fixture.opens, visits: window.fixture.recent('fixture-a').visits }));
  assert.deepEqual(before.opens, []); assert.deepEqual(before.visits, []);
  const open = page.getByRole('button', { name: 'Open session', exact: true });
  await expect(open).toBeEnabled();
  return open;
}
async function run(name, test) {
  try { await test(); report.cases.push({ name, status: 'PASS' }); }
  catch (error) { report.cases.push({ name, status: 'FAIL', error: String(error.stack) }); }
}
(async () => {
  const vite = await import(consoleDeps.resolve('vite'));
  server = await vite.createServer({ root: fixture, configFile: false, define: { global: 'globalThis', __DEV__: 'false', 'process.env.NODE_ENV': '"development"' },
    server: { host: '127.0.0.1', port: 0, fs: { allow: [fixture, plugin, native.split(path.sep + '.pnpm' + path.sep)[0]] } },
    resolve: { alias: [
      { find: /^react$/, replacement: react }, { find: /^react\/(.*)$/, replacement: react + '/$1' },
      { find: /^react-dom$/, replacement: dom }, { find: /^react-dom\/(.*)$/, replacement: dom + '/$1' },
      { find: /^react-native$/, replacement: path.join(fixture, 'native.ts') }, { find: /^react-native-web$/, replacement: path.join(native, 'dist/index.js') },
      { find: /^@getpaseo\/plugin$/, replacement: sdk.resolve('@getpaseo/plugin') },
      { find: /^@getpaseo\/plugin\/client$/, replacement: path.join(fixture, 'sdk-client.ts') },
      { find: /^@getpaseo\/plugin\/client\/react-native$/, replacement: path.join(fixture, 'sdk-native.tsx') },
    ] },
  });
  await server.listen(); browser = await chromium.launch({ headless: true }); report.browser = browser.version();
  try {
    for (const width of [320, 390, 1440]) for (const theme of ['light', 'dark']) await run(`${width}-${theme}-active-explicit-exact-open`, async () => {
      const { page, context } = await pageFor(width, 'ready', theme);
      try {
        await page.getByTestId('kontor-new-lead-model').click();
        await page.getByRole('radio', { name: /^Active model, first, / }).waitFor();
        assert.equal(await page.getByRole('radio', { name: /Disabled provider|Error provider/ }).count(), 0);
        assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false);
        const radios = await page.getByRole('radio').all();
        for (const radio of radios) { const box = await radio.boundingBox(); assert.ok(box && box.x >= 0 && box.x + box.width <= width + 1); if (width < 700) assert.ok(box.height >= 44); }
        await page.screenshot({ path: path.join(output, `${width}-${theme}-choices.png`) });
        await page.getByRole('radio', { name: /^Active model, first, / }).click();
        await page.getByTestId('kontor-model-use').click();
        assert.match(await page.getByTestId('kontor-new-lead-model').getAttribute('aria-label'), /^Model: Active model, first[,.]/);
        await page.getByRole('textbox', { name: 'Topic', exact: true }).fill('Route review');
        await page.getByTestId('kontor-new-lsa-create').click();
        const open = await createdWaitingForOpen(page);
        await page.screenshot({ path: path.join(output, `${width}-${theme}-created-waiting-open.png`) });
        await open.click();
        await page.getByTestId('fixture-opened').filter({ hasText: 'fixture-created-exact' }).waitFor();
        const state = await page.evaluate(() => ({ opens: window.fixture.opens, calls: window.fixture.calls, recent: window.fixture.recent('fixture-a'), timings: window.fixture.timings }));
        assert.deepEqual(state.opens, [{ agentId: 'fixture-created-exact', serverId: 'fixture-a' }]);
        assert.deepEqual(state.recent.visits.map(visit => visit.id), ['fixture-created-exact']);
        const creates = state.calls.filter(call => call.name === 'sessions.create');
        assert.equal(creates.length, 1); assert.deepEqual([creates[0].input.provider, creates[0].input.model], ['active', 'first']);
        assert.equal(state.calls.filter(call => call.name === 'sessions.create-options').length, 1);
        report.cases.push({ name: `${width}-${theme}-timings`, status: 'PASS', timings: state.timings });
      } finally { await context.close(); }
    });
    for (const scenario of ['empty', 'loading']) await run(scenario, async () => {
      const { page, context } = await pageFor(390, scenario);
      try { await page.getByRole('textbox', { name: 'Topic', exact: true }).fill('Route review'); assert.equal(await page.getByTestId('kontor-new-lsa-create').isDisabled(), true); await page.getByRole('button', { name: 'Refresh choices', exact: true }).waitFor(); if (scenario === 'loading') await page.getByText('Some providers are still loading.').waitFor(); } finally { await context.close(); }
    });
    for (const width of [320, 390, 1440]) await run(`${width}-two-desk-keyboard-refresh`, async () => {
      const { page, context } = await pageFor(width, 'two-desks');
      try {
        await chooseModel(page);
        const topic = page.getByRole('textbox', { name: 'Topic', exact: true });
        await topic.fill('Route review');
        await topic.evaluate(input => { input.setSelectionRange(2, 7); window.fixture.topicElement = input; });
        // Several desks sit side by side on one line under Desk, named without "DESK •"; an arrow chooses at once.
        const adam = page.getByRole('radio', { name: 'ADAM', exact: true });
        const ops = page.getByRole('radio', { name: 'OPS', exact: true });
        assert.deepEqual([await adam.getAttribute('aria-checked'), await adam.getAttribute('tabindex'), await ops.getAttribute('tabindex')], ['true', '0', '-1']);
        const [adamBox, opsBox] = [await adam.boundingBox(), await ops.boundingBox()];
        assert.ok(Math.abs(adamBox.y - opsBox.y) < 1 && adamBox.x + adamBox.width <= opsBox.x, `one desk line: ${JSON.stringify([adamBox, opsBox])}`);
        assert.equal(await page.getByTestId('kontor-new-lead-desk').locator('[aria-expanded]').count(), 0, 'no list to open');
        await adam.focus(); await adam.press('ArrowRight');
        await page.waitForFunction(() => typeof window.fixture.finishCatalog === 'function');
        // Asserted last, so the refresh below is still proven when focus is lost.
        const focusAfterChoice = await ops.evaluate(node => node === document.activeElement);
        const assertSelection = async () => {
          assert.deepEqual([await adam.getAttribute('aria-checked'), await ops.getAttribute('aria-checked')], ['false', 'true']);
          assert.deepEqual(await topic.evaluate(input => [input === window.fixture.topicElement, input.value, input.selectionStart, input.selectionEnd]), [true, 'Route review', 2, 7]);
        };
        await assertSelection();
        assert.equal(await page.getByTestId('kontor-new-lsa-create').isDisabled(), true);
        assert.deepEqual(await page.evaluate(() => window.fixture.opens), []);
        await page.evaluate(() => window.fixture.finishCatalog());
        await page.waitForFunction(() => window.fixture.timings.filter(event => event.phase === 'catalog').length === 2);
        await expect(page.getByTestId('kontor-new-lsa-create')).toBeEnabled();
        await assertSelection();
        const calls = await page.evaluate(() => window.fixture.calls);
        assert.deepEqual(calls.filter(call => call.name === 'sessions.create-options').map(call => call.input), [{}, { projectId: 'project-ops', role: 'LSA', start: 'ad-hoc' }]);
        assert.equal(calls.filter(call => call.name === 'sessions.create').length, 0);
        assert.deepEqual(await page.evaluate(() => window.fixture.opens), []);
        await page.screenshot({ path: path.join(output, `${width}-two-desks.png`) });
        await page.getByTestId('kontor-new-lsa-create').click();
        await (await createdWaitingForOpen(page)).click();
        await page.getByTestId('fixture-opened').filter({ hasText: 'fixture-created-exact' }).waitFor();
        const creates = await page.evaluate(() => window.fixture.calls.filter(call => call.name === 'sessions.create'));
        assert.equal(creates.length, 1); assert.equal(creates[0].input.projectId, 'project-ops');
        assert.equal(focusAfterChoice, true, 'a keyboard desk choice keeps focus on the chosen desk, not the page');
      } finally { await context.close(); }
    });
    await run('invalidated-selection', async () => {
      const { page, context } = await pageFor(390);
      try {
        await page.getByRole('textbox', { name: 'Topic', exact: true }).fill('Route review');
        await chooseModel(page, 'Second model');
        await page.evaluate(() => window.fixture.invalidateModel());
        await page.getByRole('button', { name: 'Refresh choices', exact: true }).click();
        await page.getByText(/Model second is no longer active/).waitFor();
        // No other model stands in for the one that left.
        assert.match(await page.getByTestId('kontor-new-lead-model').getAttribute('aria-label'), /^Model: none chosen/);
        assert.equal(await page.getByTestId('kontor-new-lsa-create').isDisabled(), true);
      } finally { await context.close(); }
    });
    for (const width of [320, 390, 1440]) await run(`${width}-vanished-desk-recovery`, async () => {
      const { page, context } = await pageFor(width, 'vanished-desk');
      try {
        await page.getByRole('textbox', { name: 'Topic', exact: true }).fill('Route review');
        await chooseModel(page);
        await page.evaluate(() => window.fixture.vanishDesk());
        await page.getByRole('button', { name: 'Refresh choices', exact: true }).click();
        const problem = page.getByTestId('kontor-new-lsa-problem');
        await expect(problem).toHaveText('The selected desk is no longer available. Choose a listed desk or Refresh desks.');
        assert.equal(await page.getByText('No desk on this host has lead workspaces.', { exact: true }).count(), 0, 'a listed desk is never called missing');
        assert.equal(await page.getByText(/No active provider.*host/).count(), 0);
        // The remaining desk is offered as a choice, never chosen for the operator.
        const remaining = page.getByRole('radio', { name: 'PR REVIEW', exact: true });
        assert.equal(await remaining.getAttribute('aria-checked'), 'false');
        await expect(page.getByTestId('kontor-new-lsa-create')).toBeDisabled();
        await page.getByRole('button', { name: 'Refresh desks', exact: true }).click();
        await page.waitForFunction(() => window.fixture.timings.filter(event => event.phase === 'catalog').length === 3);
        await expect(problem).toHaveText('The selected desk is no longer available. Choose a listed desk or Refresh desks.');
        assert.equal(await remaining.getAttribute('aria-checked'), 'false');
        await page.screenshot({ path: path.join(output, `${width}-vanished-desk.png`) });
        await remaining.click();
        await expect(page.getByTestId('kontor-new-lsa-create')).toBeEnabled();
        assert.equal(await remaining.getAttribute('aria-checked'), 'true');
        assert.equal(await page.getByRole('textbox', { name: 'Topic', exact: true }).inputValue(), 'Route review');
        const state = await page.evaluate(() => ({ calls: window.fixture.calls, opens: window.fixture.opens, visits: window.fixture.recent('fixture-a').visits }));
        assert.deepEqual(state.calls.filter(call => call.name === 'sessions.create-options').map(call => call.input), [{}, { projectId: 'project-adam', role: 'LSA', start: 'ad-hoc' }, { role: 'LSA', start: 'ad-hoc' }, { projectId: 'project-pr', role: 'LSA', start: 'ad-hoc' }]);
        assert.equal(state.calls.filter(call => call.name === 'sessions.create').length, 0);
        assert.deepEqual(state.opens, []); assert.deepEqual(state.visits, []);
      } finally { await context.close(); }
    });
    await run('390-nullable-settings-refresh', async () => {
      const { page, context } = await pageFor(390, 'nullable-refresh');
      try {
        await page.getByRole('textbox', { name: 'Topic', exact: true }).fill('Route review');
        await chooseModel(page);
        assert.equal(await page.getByTestId('kontor-new-lsa-create').isDisabled(), false);
        await page.evaluate(() => window.fixture.restoreSettings());
        await page.getByRole('button', { name: 'Refresh choices', exact: true }).click();
        // An effort and a mode the host now requires are never filled in for the operator.
        await page.getByText(/Effort none is no longer offered for Active model\. Choose an available effort\./).waitFor();
        assert.equal(await page.getByTestId('kontor-new-lsa-create').isDisabled(), true);
        await page.getByTestId('kontor-new-lead-model').click();
        const use = page.getByTestId('kontor-model-use');
        await expect(use).toBeDisabled();
        // The levels stand open under the chosen model, named for assistive technology only.
        assert.equal(await page.getByRole('button', { name: /^Effort:/ }).count(), 0);
        const effort = page.getByRole('radiogroup', { name: 'Effort', exact: true }).getByRole('radio', { name: 'High effort', exact: true });
        assert.equal(await effort.getAttribute('aria-checked'), 'false');
        await effort.click();
        await expect(use).toBeDisabled();
        await page.getByText(/Mode none is not offered by Active provider/).waitFor();
        await page.getByRole('button', { name: 'Permissions: Choose', exact: true }).click();
        const mode = page.getByRole('radio', { name: 'Default mode', exact: true });
        assert.equal(await mode.getAttribute('aria-checked'), 'false');
        await mode.click();
        await expect(use).toBeEnabled();
        await use.click();
        assert.equal(await page.getByTestId('kontor-new-lsa-create').isDisabled(), false);
        assert.equal(await page.evaluate(() => window.fixture.calls.filter(call => call.name === 'sessions.create').length), 0);
        assert.deepEqual(await page.evaluate(() => window.fixture.opens), []);
        await page.screenshot({ path: path.join(output, '390-nullable-settings-recovered.png') });
      } finally { await context.close(); }
    });
    await run('open-failed-retry-only', async () => {
      const { page, context } = await pageFor(390, 'open-failed');
      try {
        await chooseModel(page);
        await page.getByRole('textbox', { name: 'Topic', exact: true }).fill('Route review');
        await page.getByTestId('kontor-new-lsa-create').click();
        await (await createdWaitingForOpen(page)).click();
        await page.getByTestId('kontor-new-lsa-open-status').filter({ hasText: 'Opening failed' }).waitFor();
        await page.getByText('Session ID: fixture-created-exact', { exact: true }).waitFor();
        assert.deepEqual(await page.evaluate(() => window.fixture.recent('fixture-a').visits), []);
        await page.evaluate(() => { window.fixture.failOpen = false; });
        await page.getByRole('button', { name: 'Open session', exact: true }).click();
        await page.getByTestId('fixture-opened').filter({ hasText: 'fixture-created-exact' }).waitFor();
        assert.equal(await page.evaluate(() => window.fixture.calls.filter(call => call.name === 'sessions.create').length), 1);
      } finally { await context.close(); }
    });
    for (const cancel of ['close', 'host-switch']) await run(`late-${cancel}`, async () => {
      const { page, context } = await pageFor(390);
      try {
        await chooseModel(page);
        await page.getByRole('textbox', { name: 'Topic', exact: true }).fill('Route review');
        await page.getByTestId('kontor-new-lsa-create').click();
        // New lead has no Close of its own; Escape closes the whole sheet.
        if (cancel === 'close') { await page.keyboard.press('Escape'); await page.getByTestId('kontor-switch-sheet').waitFor({ state: 'detached' }); }
        else await page.evaluate(() => window.fixture.switchHost());
        await page.waitForTimeout(300);
        assert.equal(await page.evaluate(() => window.fixture.calls.filter(call => call.name === 'sessions.create').length), 1);
        assert.deepEqual(await page.evaluate(() => window.fixture.opens), []); assert.deepEqual(await page.evaluate(() => window.fixture.recent('fixture-a').visits), []);
      } finally { await context.close(); }
    });
  } finally { await browser.close(); await server.close(); }
  fs.writeFileSync(path.join(output, 'browser-report.json'), JSON.stringify(report, null, 2) + '\n');
  console.log(JSON.stringify(report, null, 2));
  if (report.cases.some(test => test.status === 'FAIL')) process.exitCode = 1;
})().catch(error => { console.error(error); process.exitCode = 1; }).finally(async () => {
  await Promise.allSettled([browser?.close(), server?.close()]);
  fs.rmSync(fixture, { recursive: true, force: true });
});

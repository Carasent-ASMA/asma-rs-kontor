// Synthetic React Native Web fixture only. No daemon, account, native session or device effects.
// The real Start or switch popover body runs inside a synthetic host popover (desktop) or bottom sheet (compact);
// a stand-in Kontor screen runs the real openHandOff on its `target` param, as the Kontor screen does.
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
const fixture = fs.mkdtempSync(path.join(os.tmpdir(), 'kontor-composer-popover-browser-'));
fs.mkdirSync(output, { recursive: true });
const rootOf = (resolver, name) => path.dirname(resolver.resolve(name + '/package.json'));
const react = rootOf(renderer, 'react'), dom = rootOf(renderer, 'react-dom'), native = rootOf(renderer, 'react-native-web');
assert.equal(renderer('react/package.json').version, '19.1.0');
assert.equal(renderer('react-dom/package.json').version, '19.1.0');
assert.equal(renderer('react-native-web/package.json').version, '0.21.4');
const iconRoot = path.join(rootOf(renderer, 'lucide-react'), 'dist/esm/icons');
const fixtureGlyphs = { Play: 'play', MessageCircleQuestion: 'message-circle-question', Ban: 'ban', CircleAlert: 'circle-alert', X: 'x', Plus: 'plus', ChevronDown: 'chevron-down' };
const glyphImports = Object.entries(fixtureGlyphs).map(([name, file]) => `import ${name} from ${JSON.stringify(path.join(iconRoot, file + '.mjs'))};`).join('\n');
const client = file => JSON.stringify(path.join(plugin, 'client', file));
fs.writeFileSync(path.join(fixture, 'package.json'), '{"private":true,"type":"module"}\n');
fs.writeFileSync(path.join(fixture, 'index.html'), '<html><meta name="viewport" content="width=device-width, initial-scale=1"><div id="root"></div><script type="module" src="/main.tsx"></script></html>');
fs.writeFileSync(path.join(fixture, 'native.ts'), 'export * from "react-native-web";\n');
fs.writeFileSync(path.join(fixture, 'sdk-client.ts'), `
export const useRpc = contract => input => window.fixture.rpc(contract.name, input);
export const getPaseoClient = hostId => window.fixture.client(hostId);
import {useSyncExternalStore} from 'react';
let cache;
import { DEFAULT_ORGANIZATION_SETTINGS } from ${client('../shared/organization.ts')};
export const useSettings = () => new URLSearchParams(location.search).has('quick') ?
  {status:'ready',values:{...DEFAULT_ORGANIZATION_SETTINGS,newLeadDefault:{provider:'active',model:'first',effort:null}}} : { status: 'loading' };
export const useWorkspaces = () => [];
export const useHosts = () => useSyncExternalStore(listener=>{window.fixture.hostListeners.add(listener);return()=>window.fixture.hostListeners.delete(listener)},()=>{const status=window.fixture.hostStatus;if(cache?.[0].status!==status)cache=[{serverId:'fixture-a',label:'Fixture host',status}];return cache});
`);
fs.writeFileSync(path.join(fixture, 'sdk-native.tsx'), `import React from 'react';
${glyphImports}
const icons={Play,MessageCircleQuestion,Ban,CircleAlert,X,Plus,ChevronDown};
import {Pressable,Text,View} from 'react-native';
export {TextInput,ScrollView,FlatList} from 'react-native';
export const copyText = async () => {};
export const Modal = Object.assign(({open,title,onOpenChange,children}) => open ? <View role="dialog" aria-label={title}><Pressable accessibilityRole="button" accessibilityLabel="Close" onPress={()=>onOpenChange(false)}><Text>×</Text></Pressable>{children}</View> : null, { Content: ({children}) => <View>{children}</View> });
export const useToast = () => ({ error: message => { window.fixture.toasts.push(message); }, show: message => window.fixture.toasts.push(message) });
export const Icon = ({name,icon,size=16,color}) => {if (icon && typeof icon.svg === 'string') return <span aria-hidden="true" data-icon="kontor-rainbow" style={{display:'inline-flex',width:size,height:size,alignItems:'center',justifyContent:'center'}} dangerouslySetInnerHTML={{__html:icon.svg}} />;const Glyph=icons[name];return Glyph?<Glyph aria-hidden="true" width={size} height={size} color={color}/>:<span aria-hidden="true" style={{width:size,height:size,color}}>‹</span>;};
`);
fs.writeFileSync(path.join(fixture, 'main.tsx'), `import React,{StrictMode,useEffect,useRef,useState} from 'react';
import {createRoot} from 'react-dom/client'; import {Pressable,ScrollView,Text,View} from 'react-native';
import {useToast} from '@getpaseo/plugin/client/react-native';
import {StartSwitchPopover} from ${client('start-switch-sheet.tsx')};
import {registerTopicOffer} from ${client('topic-offer.tsx')};
import {openHandOff} from ${client('session-actions.ts')};
import {configureRecentStorage,readRecent,recordVisit} from ${client('recent-sessions.ts')};
import {useSessionDirectory,startHostDirectory} from ${client('use-session-directory.ts')};
import {contributeReturnControl} from ${client('return-control.ts')};
import {switchViewPatch} from ${client('session-state-shortcuts.ts')};
import {readSessionView,patchSessionView} from ${client('session-view-store.ts')};
import {filterDirectoryEntries} from ${client('session-view.ts')};
import {providerBlockedView} from ${client('provider-blocked-filter.ts')};
document.body.style.margin='0';
const query=new URLSearchParams(location.search), dark=query.get('theme')==='dark', compact=innerWidth<700;
const card=query.get('card')||'before';
const colors={surface0:dark?'#15171c':'#fff',surface1:dark?'#1f222a':'#f5f6f8',surface2:dark?'#2e333e':'#e6ebf2',foreground:dark?'#ecedf0':'#20242c',foregroundMuted:dark?'#a8adb7':'#5e6570',border:dark?'#414754':'#c7cdd7',accent:dark?'#9cbfff':'#245bba',accentForeground:dark?'#15171c':'#fff',statusSuccess:'#168047',statusWarning:'#a76b0a',statusDanger:'#b02222'};
const HOST='fixture-a';
const reviews=new Map();
const values=new Map(); configureRecentStorage({read:key=>values.get(key),write:(key,value)=>values.set(key,value)});
const page=(id,title,archivedAt=null)=>({agent:{id,title,status:'idle',provider:'fixture',cwd:'/fixture',workspaceId:'wks-adam',model:null,labels:{},createdAt:'2026-10-22T09:00:00.000Z',updatedAt:'2026-10-22T10:00:00.000Z',archivedAt,pendingPermissions:[],requiresAttention:false,attentionReason:null,attentionTimestamp:null},project:null});
// Two sessions share a title: only the exact ID may leave a row. 25 searchable batches exceed the 20 shown matches.
const rows=[page('dup-1','Route review'),page('dup-2','Route review'),page('deploy-7','Deploy checklist'),...Array.from({length:25},(_,i)=>page('batch-'+String(i+1).padStart(2,'0'),'Batch '+String(i+1).padStart(2,'0'))),page('batch-archived','Batch archived','2026-10-22T11:00:00.000Z')];
Object.assign(rows[0].agent,{status:'running'});Object.assign(rows[1].agent,{attentionReason:'permission',requiresAttention:true});Object.assign(rows[2].agent,{attentionReason:'finished',requiresAttention:true});Object.assign(rows[3].agent,{status:'error'});Object.assign(rows[4].agent,{status:'running',attentionReason:'permission',requiresAttention:true});
// ?family=1 adds a parent whose host review finds one running child; no other case sees these rows.
if(query.get('family')){rows.push(page('fam-parent','Family lead'),page('fam-child','Family worker'));rows[rows.length-1].agent.status='running';}
const kids=id=>rows.filter(row=>id==='fam-parent'&&row.agent.id==='fam-child'&&row.agent.archivedAt===null).map(({agent})=>({id:agent.id,title:agent.title,status:agent.status,workspaceId:agent.workspaceId}));
const list=async(options={})=>{window.fixture.inventoryCalls.push(options);const visible=rows.filter(row=>options.filter?.includeArchived===true||row.agent.archivedAt===null);
 if(options.subscribe){const limit=options.page?.limit??200,entries=visible.slice(0,limit);const snapshot={requestId:'fixture',subscriptionId:'sub-1',entries,pageInfo:{totalCount:visible.length,hasMore:visible.length>entries.length,nextCursor:visible.length>entries.length?String(entries.length):null,prevCursor:null}};
  return {...snapshot,subscription:{subscriptionId:'sub-1',ready:Promise.resolve(snapshot),subscribe:observer=>{window.fixture.observers.push(observer);observer.snapshot();return()=>{};},release:async()=>{}}};}
 const start=Number(options.page?.cursor??0),end=start+(options.page?.limit??200);
 return {requestId:'fixture',entries:visible.slice(start,end),pageInfo:{totalCount:visible.length,hasMore:end<visible.length,nextCursor:end<visible.length?String(end):null,prevCursor:null}};};
const now=Date.now(); recordVisit(HOST,'dup-1',now-120000); recordVisit(HOST,'dup-2',now-60000);
const catalog={enabled:true,disabledReason:null,pending:null,notes:[],catalogProjectId:'project-adam',issues:[],jiraProblem:null,
 desks:[{projectId:'project-adam',project:'DESK • ADAM',desk:'ADAM',kind:'adam',cwd:'/fixture/project-adam',lead:{ADHOC:'wks-adhoc',LSA:'wks-lsa',TPM:'wks-tpm'}}],profile:null,
 providers:[{id:'active',label:'Active provider',status:'ready',available:true,note:null,persona:'supported',models:[{id:'first',label:'Active model',efforts:[],defaultEffort:null}],defaultModel:'first',modes:[{id:'safe',label:'Safe',dangerous:false}],defaultMode:'safe'}]};
window.fixture={archiveMode:'confirmed',hostStatus:'online',hostListeners:new Set(),inventoryCalls:[],observers:[],views:[],draft:'unfinished chat draft',pendingQuestion:'pending-permission',calls:[],screens:[],opens:[],toasts:[],results:[],closes:0,holdArrival:false,holdClose:false,failOpenScreen:false,
 client:hostId=>{if(hostId!==HOST)throw new Error('Unexpected host '+hostId);return {agents:{list}};},
 recent:()=>readRecent(HOST).record.visits.map(visit=>visit.id),
 rpc:async(name,input)=>{window.fixture.calls.push({name,input});
  if(name==='sessions.topic-choice'){
   const title='LSA • EXA-42 • REVIEW STALE PRS';
   const verified=()=>({requestId:'req',state:'verified',title,agentId:'fixture-created-exact',workspaceId:'wks-adhoc',message:'Created and verified.',differences:[],persona:'supported',checkedAt:new Date().toISOString()});
   const opened=extra=>({state:'started',title,outcome:verified(),...(extra||{})});
   if(input.action==='stay')return {state:'stayed'};
   if(input.action==='start'){
    if(card==='refused')return {state:'refused',message:'Mode plan cannot be carried. Nothing was created.'};
    return opened();
   }
   if(input.action==='check')return opened();
   if(input.action==='bringback'){
    if(card==='working')return opened({message:'It is still working. Bring it back here when it has finished; nothing was archived.'});
    return opened({broughtBack:true,message:'Brought back here.'});
   }
   if(card==='zero')return {state:'offered',dueAt:null};
   if(card==='opened'||card==='working'||card==='broughtback')return opened();
   if(card==='refused')return {state:'refused',message:'Mode plan cannot be carried. Nothing was created.'};
   if(card==='keyfailed')return {state:'started',title:'LSA • ADHOC • REVIEW STALE PRS',outcome:{...verified(),title:'LSA • ADHOC • REVIEW STALE PRS'},keyFailed:true,keyMessage:'Jira issue EXA-42 is closed; the chat key was not changed.'};
   if(card==='sent')return {state:'sent',title:'LSA • EXA-123 • Existing work',message:'Sent to LSA • EXA-123 • Existing work, which already works on this.'};
   if(card==='ambiguous')return {state:'ambiguous',names:['LSA • EXA-123 • First','LSA • EXA-123 • Second'],message:'Several chats already work on EXA-123: LSA • EXA-123 • First, LSA • EXA-123 • Second. Nothing was opened. Open the right chat and give it this summary.'};
   if(card==='unknown')return {state:'started',outcome:{...verified(),state:'unknown',agentId:null},title,message:'The creation outcome is unknown. Check again.'};
   return {state:'offered',dueAt:new Date(2026,0,1,14,32,0).toISOString()};
  }
  if(name==='sessions.create-options'){await new Promise(resolve=>setTimeout(resolve,10));
    if(query.has('outside')&&input.workspaceId)return {...catalog,catalogProjectId:null,providers:[]};
    return catalog;}
  if(name==='sessions.create-features')return {features:[],problem:null};
  if(name==='sessions.navigator-capabilities'){const no={supported:false,reason:'Not offered by this fixture host.'};return {usageTotals:no,summaries:no,draftAttach:no,takeover:no,takeoverBulk:no,takeoverRoute:no};}
  if(name==='sessions.create' && query.has('profile') && !input.quickChat.profile)return {requestId:input.requestId,state:'refused',message:'Select an LSA profile.',chatProfile:{bindingKey:'fixture',chain:'Primary',policyHash:'a'.repeat(64)}};
  if(name==='sessions.create'){await new Promise(resolve=>setTimeout(resolve,120));return {requestId:input.requestId,state:'verified',title:'LSA • ADHOC • '+(input.autoTopic?'NEW CONVERSATION '+input.requestId.slice(0,8).toUpperCase():input.topic),agentId:'fixture-created-exact',workspaceId:'wks-adhoc',message:'Created and verified.',routeNotice:query.has('profile')?'First unavailable. Using second.':undefined,differences:[],persona:'supported',checkedAt:new Date().toISOString()};}
  if(name==='sessions.lifecycle-preview'){
   // branchMode 'hold' leaves a branch review unanswered; 'fail' refuses it as an incomplete inventory would; 'hold-next'
   // holds only the next branch review until window.fixture.releaseBranch(), then answers it unchanged.
   if(input.descendants&&window.fixture.branchMode==='hold')return new Promise(()=>{});
   if(input.descendants&&window.fixture.branchMode==='hold-next'){window.fixture.branchMode=null;await new Promise(resolve=>{window.fixture.releaseBranch=resolve;});}
   if(input.descendants&&window.fixture.branchMode==='fail')throw new Error('Incomplete native inventory; no lifecycle action is allowed.');
   const blocked=window.fixture.archiveMode==='blocked',root=input.agentIds[0];
   // A single review refuses a parent with active children; a branch review lists them child-first, then the parent.
   const row=id=>{const item=rows.find(row=>row.agent.id===id);if(!item)throw new Error('Unknown exact ID');const a=item.agent,children=kids(id),parent=children.length&&!input.descendants;
    return {id:a.id,title:a.title,workspaceId:a.workspaceId,cwd:a.cwd,provider:a.provider,model:a.model,effort:null,mode:null,nativeStatus:a.status,fingerprint:'fixture',category:'candidate',eligible:!blocked&&!parent,reason:blocked?'Managed child is protected.':parent?'Has active child sessions.':'Fixture eligible.',children,outcome:blocked?'blocked':'pending',message:null};};
   const ids=input.descendants?[...kids(root).map(kid=>kid.id),root]:[root];
   const review={id:'00000000-0000-4000-8000-'+String(reviews.size+1).padStart(12,'0'),action:'archive',scope:'filtered',createdAt:new Date().toISOString(),target:input.target,rows:ids.map(row),...(input.descendants?{keepChildren:{available:false,reason:'Fixture host cannot archive a parent alone.'}}:{})};reviews.set(review.id,review);return review;
  }
  if(name==='sessions.lifecycle-execute-item'){
   await new Promise(resolve=>setTimeout(resolve,120));const review=reviews.get(input.reviewId),row=review.rows.find(row=>row.id===input.agentId);if(!row||!row.eligible)throw new Error('Unexpected archive execute');
   const item=rows.find(value=>value.agent.id===input.agentId),uncertain=window.fixture.archiveMode==='uncertain';
   if(!uncertain){item.agent={...item.agent,status:'closed',archivedAt:new Date().toISOString(),updatedAt:new Date().toISOString()};for(const observer of window.fixture.observers)observer.update({type:'agent_update',payload:{kind:'upsert',agent:item.agent,project:null}});}
   return {...row,outcome:uncertain?'uncertain':'archived',runtime:uncertain?'unconfirmed':'closed',availability:{agentId:row.id,state:'readable',nativeStatus:item.agent.status,archivedAt:item.agent.archivedAt,revision:item.agent.updatedAt,checkedAt:new Date().toISOString(),reason:'Fixture exact read.'}};
  }
  throw new Error('Unexpected RPC in isolated fixture: '+name);
 }};
window.fixture.setHost=status=>{window.fixture.hostStatus=status;for(const listener of window.fixture.hostListeners)listener()};
const pills=new Map();let notifyPills=()=>{};
contributeReturnControl({addComposerPill:item=>{pills.set(item.agentId,item);notifyPills();return {update:patch=>{Object.assign(item.button,patch);notifyPills();},remove:()=>{pills.delete(item.agentId);notifyPills();}};},openScreen:()=>{throw new Error('Unexpected pill hand-off');}},'kontor');
window.fixture.rename=(id,title)=>{const item=rows.find(row=>row.agent.id===id);item.agent={...item.agent,title};for(const observer of window.fixture.observers)observer.update({type:'agent_update',payload:{kind:'upsert',agent:item.agent,project:null}});};
startHostDirectory(HOST,'online');
const navigation={openAgent:input=>{window.fixture.opens.push(input);},openWorkspace:()=>{throw new Error('Unexpected workspace navigation');}};
/** Stand-in for the Kontor screen's hand-off effect: the same call, keyed on the same param. */
function KontorStandIn({params}){const directory=useSessionDirectory({hostId:HOST,hostStatus:'online'});const toast=useToast();const [view,setView]=useState(()=>readSessionView(HOST));
 // The switcher's state and search arrive whole, as the Kontor screen's Sessions applies them.
 useEffect(()=>{const result=openHandOff({hostId:HOST,key:params.target,entries:directory.state.entries,navigation,onOverview:()=>window.fixture.views.push('Overview'),onView:shown=>{const next=patchSessionView(HOST,switchViewPatch(readSessionView(HOST),shown));setView(next);window.fixture.views.push(shown)}});
  window.fixture.results.push(result);if(result&&!result.ok&&result.reason!=='stale')toast.error(result.message);},[params.target]);
 const matching=view.status==='provider_blocked'?providerBlockedView({state:directory.state,includeArchived:false,candidates:directory.state.entries,reads:new Map(),freshness:'Live',blocked:null}).sessions:filterDirectoryEntries(directory.state.entries,view);
 return <View><Text testID="fixture-status-filter" style={{color:colors.foreground}}>{view.status}</Text><Text testID="fixture-status-ids" style={{color:colors.foreground}}>{matching.map(entry=>entry.id).join(',')}</Text><Text testID="fixture-screen" style={{color:colors.foreground,margin:16}}>Kontor {params.target?'with a request':'without a request'}</Text></View>;}
function App(){const pill=useRef(null);const [open,setOpen]=useState(false),[route,setRoute]=useState(null),[mount,setMount]=useState(0);
 const [current,setCurrent]=useState({context:'agent',agentId:'dup-1',workspaceId:'wks-adam'});const [,redraw]=useState(0);notifyPills=()=>redraw(value=>value+1);
 window.fixture.select=(id,workspaceId='wks-adam')=>setCurrent(id?{context:'agent',agentId:id,workspaceId}:{context:'draft',workspaceId});
 const active=pills.get(current.agentId);const TITLE=current.context==='agent'?(active?.workspaceId===current.workspaceId?active.button.title:'Untitled session'):'Start or switch session';
 const dismiss=()=>{setOpen(false);setTimeout(()=>pill.current?.focus?.(),0);};
 window.fixture.show=index=>setRoute(window.fixture.screens[index]);window.fixture.remount=()=>setMount(value=>value+1);window.fixture.release=dismiss;
 // Synthetic host: Escape closes the popover at the window's bubble phase and focus returns to the pill.
 useEffect(()=>{if(!open)return;const key=event=>{if(event.key==='Escape')dismiss();};window.addEventListener('keydown',key);return()=>window.removeEventListener('keydown',key);},[open]);
 const openScreen=input=>{if(window.fixture.failOpenScreen)throw new Error('Fixture could not open Kontor.');window.fixture.screens.push(input);if(!window.fixture.holdArrival)setRoute(input);};
 const close=()=>{window.fixture.closes++;if(!window.fixture.holdClose)dismiss();};
 const content=<StartSwitchPopover host={{id:HOST,label:'Fixture host'}} theme={{colors}} layout={{compact,platform:'web'}} {...current} close={close} openScreen={openScreen} screenId="kontor"/>;
 const frame={borderWidth:1,borderColor:colors.border,backgroundColor:colors.surface1,overflow:'hidden'};
 if(query.has('topic')&&!route){
  const Offer=registerTopicOffer({openScreen,addTimelineRenderer:renderer=>renderer.Component},'kontor');
  const dueAt=card==='zero'?null:new Date(2026,0,1,14,32,0).toISOString();
  const data={id:'11111111-1111-4111-8111-111111111111',topic:'REVIEW STALE PRS',handoff:'Decide how to report stale PRs. Open questions: owners. Next step: draft a plan.',dueAt};
  return <View style={{minHeight:innerHeight,width:innerWidth,backgroundColor:colors.surface0,padding:12}}><Offer agentId="dup-1" host={{id:HOST}} theme={{colors}} item={{data}}/></View>;
 }
 return <View style={{height:innerHeight,width:innerWidth,backgroundColor:colors.surface0}}>
  {route?<StrictMode key={mount}><KontorStandIn params={route.params??{}}/></StrictMode>:<Text style={{color:colors.foreground,margin:16}}>Composer</Text>}
  <Pressable ref={pill} testID="host-pill" accessibilityRole="button" accessibilityLabel="Kontor" onPress={()=>setOpen(!open)} style={{position:'absolute',left:16,bottom:16,minHeight:44,minWidth:88,justifyContent:'center',paddingHorizontal:12,borderWidth:1,borderColor:colors.border,borderRadius:22}}><Text style={{color:colors.foreground}}>Kontor</Text></Pressable>
  {open&&!compact?<View testID="host-popover" role="dialog" aria-label={TITLE} style={{...frame,position:'absolute',left:16,bottom:68,minWidth:280,maxWidth:Math.min(420,innerWidth-32),maxHeight:440,borderRadius:10}}>
   <ScrollView testID="host-scroller" style={{flexGrow:0}} contentContainerStyle={{padding:8}}>{content}</ScrollView></View>:null}
  {open&&compact?<>
   <Pressable testID="host-backdrop" accessibilityLabel="Dismiss" onPress={dismiss} style={{position:'absolute',inset:0,backgroundColor:'rgba(0,0,0,0.35)'}}/>
   <View testID="host-popover" role="dialog" aria-label={TITLE} style={{...frame,position:'absolute',left:0,right:0,bottom:0,maxHeight:Math.round(innerHeight*0.85),borderTopLeftRadius:14,borderTopRightRadius:14}}>
    <Text testID="host-heading" role="heading" accessibilityLabel={TITLE} numberOfLines={1} style={{color:colors.foreground,fontSize:15,fontWeight:'600',padding:12,paddingBottom:4,minWidth:0,flexShrink:1}}>{TITLE}</Text>
    <ScrollView testID="host-scroller" style={{flexGrow:0}} contentContainerStyle={{padding:8,paddingBottom:24}}>{content}</ScrollView></View></>:null}
 </View>;}
createRoot(document.getElementById('root')).render(<App/>);
`);
const report = { cases: [], nativeDevice: 'unverified', hostChrome: 'synthetic popover and bottom sheet', screen: 'stand-in running the real openHandOff' };
let server, browser;
async function pageFor(width, theme = 'light', extra = '') {
  const context = await browser.newContext({ viewport: { width, height: 844 }, reducedMotion: width === 320 ? 'reduce' : 'no-preference', hasTouch: width < 700, isMobile: width < 700 });
  const page = await context.newPage();
  page.setDefaultTimeout(5000);
  await page.goto(server.resolvedUrls.local[0] + '?theme=' + theme + extra, { waitUntil: 'domcontentloaded', timeout: 60000 });
  if(extra.includes('&topic'))await page.waitForFunction(()=>window.fixture);
  else { await page.waitForFunction(()=>window.fixture?.inventoryCalls.length>=2); await openPopover(page); }
  return { page, context };
}
async function openPopover(page) {
  await page.getByTestId('host-pill').click();
  await page.getByTestId('session-row-dup-1').waitFor();
}
const state = page => page.evaluate(() => ({ screens: window.fixture.screens, opens: window.fixture.opens, views: window.fixture.views, toasts: window.fixture.toasts, recent: window.fixture.recent(), closes: window.fixture.closes, results: window.fixture.results }));
/** A hand-off URL carries one opaque key and nothing that names the session. */
function assertKeyOnly(screen, forbidden) {
  assert.equal(screen.screenId, 'kontor');
  assert.deepEqual(Object.keys(screen.params), ['target']);
  for (const text of forbidden) assert.ok(!screen.params.target.includes(text), `key leaks ${text}`);
}
const within = (box, frame) => box.x >= frame.x - 0.5 && box.x + box.width <= frame.x + frame.width + 0.5;
// A row's actions are its trailing menu (board C1); nothing runs until one is chosen.
const actionsMenu = page => page.getByRole('dialog', { name: 'Session actions', exact: true });
async function rowAction(page, id, key) {
  await page.getByTestId(`session-actions-${id}`).click();
  await actionsMenu(page).getByTestId(`session-action-${key}`).click();
  await actionsMenu(page).waitFor({ state: 'detached' });
}
const ROW_PARTS = new Set(['state', 'body', 'opened', 'origin', 'model', 'tokens', 'note', 'choice']);
const listedIds = page => page.getByTestId('kontor-switch-list').evaluate(list => [...list.querySelectorAll('[data-testid^="session-row-"]')].map(node => node.dataset.testid.slice(12)))
  .then(ids => ids.filter(id => !ROW_PARTS.has(id)));
// Every nonarchived session is listed under All, one of the states: a tile where the toolbar has room for it, else in More.
async function pickState(page, status) {
  const tile = page.getByTestId('kontor-switch-state-' + status);
  if (await tile.count()) return tile.click();
  await page.getByTestId('kontor-switch-more').click(); await page.getByTestId('kontor-switch-more-' + status).click();
}
const showAll = page => pickState(page, 'all');
/** One finger drags a row body by (dx, dy) in ten touch moves through Chromium's input pipeline; `during` runs before the lift. */
async function swipe(page, id, dx, dy = 0, during) {
  const box = await page.getByTestId(`session-row-${id}`).getByTestId('session-row-body').boundingBox();
  const x = box.x + box.width - 16, y = box.y + box.height / 2, cdp = await page.context().newCDPSession(page);
  try {
    await cdp.send('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: [{ x, y }] });
    for (let step = 1; step <= 10; step++) await cdp.send('Input.dispatchTouchEvent', { type: 'touchMove', touchPoints: [{ x: x + dx * step / 10, y: y + dy * step / 10 }] });
    if (during) await during();
    await cdp.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
  } finally { await cdp.detach(); }
}
const lifecycleCalls = page => page.evaluate(() => window.fixture.calls.filter(call => call.name.startsWith('sessions.lifecycle'))
  .map(call => call.name.slice(19) + ':' + (call.input.agentId ?? call.input.agentIds.join(',') + (call.input.descendants ? '+descendants' : ''))));
// The host limitation the dialog shows for Keep children alive before any review arrives, read from its single source.
const KEEP_UNAVAILABLE = fs.readFileSync(path.join(plugin, 'shared/session-lifecycle.ts'), 'utf8').match(/KEEP_CHILDREN_UNAVAILABLE = "([^"]+)"/)[1];
// What the dialog says when the host's availability changed during the fresh read, read from its single source.
const INTERRUPTED = fs.readFileSync(path.join(plugin, 'client/archive-children.tsx'), 'utf8').match(/const INTERRUPTED = "([^"]+)"/)[1];
const untouched = page => page.evaluate(() => ({ opens: window.fixture.opens.length, screens: window.fixture.screens.length, closes: window.fixture.closes }));
// This host lists no Codex provider and no saved default is read, so a lead names its model explicitly.
async function chooseModel(page) {
  await page.getByTestId('kontor-new-lead-model').click();
  await page.getByRole('radio', { name: /^Active model, / }).click();
  await page.getByTestId('kontor-model-use').click();
  await page.getByTestId('kontor-model-picker').waitFor({ state: 'detached' });
}
async function run(name, test) {
  if(process.env.CASE_FILTER&&(!new RegExp(process.env.CASE_FILTER).test(name)||report.cases.some(test=>test.status==='FAIL')))return;
  try { const extra = await test(); report.cases.push({ name, status: 'PASS', ...(extra ?? {}) }); }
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
      { find: /^@getpaseo\/plugin\/client\/ui$/, replacement: path.join(fixture, 'sdk-native.tsx') },
    ] },
  });
  await server.listen(); browser = await chromium.launch({ headless: true }); report.browser = browser.version();
  try {
    for(const width of [320,390,1440]) for(const theme of ['light','dark']) await run(`current-session-heading-${width}-${theme}`,async()=>{
      const {page,context}=await pageFor(width,theme);const errors=[];page.on('pageerror',error=>errors.push(error.message));
      const title=page.getByTestId(width<700?'host-heading':'kontor-switch-heading');
      try{
        await expect(title).toHaveText(width<700?'Route review · Running':'Route review');
        const reads=await page.evaluate(()=>window.fixture.inventoryCalls.length);
        await page.evaluate(()=>window.fixture.rename('dup-2','Second session'));
        await expect(title).toHaveText(width<700?'Route review · Running':'Route review');
        await page.evaluate(()=>window.fixture.select('dup-2'));
        await expect(title).toHaveText(width<700?'Second session · Needs input':'Second session');
        const long='Current session with a very long readable title '.repeat(20).trim();
        await page.evaluate(long=>window.fixture.rename('dup-2',long),long);
        await expect(title).toHaveText(long+(width<700?' · Needs input':''));
        assert.equal(await title.getAttribute('aria-label'),long+(width<700?' · Needs input':''),'full accessible title');
        assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth>innerWidth),false,'long title cannot widen the page');
        const titleBox=await title.boundingBox(),actionBox=await page.getByRole('button',{name:'New lead',exact:true}).boundingBox();
        assert.ok(titleBox.x>=0&&titleBox.x+titleBox.width<=width+1);assert.ok(actionBox.x>=0&&actionBox.x+actionBox.width<=width+1);
        if(width>=700)assert.ok(titleBox.x+titleBox.width<=actionBox.x+1,'title cannot overlap New lead');
        await page.screenshot({path:path.join(output,`current-session-heading-${width}-${theme}.png`)});
        await page.evaluate(()=>window.fixture.select('not-loaded'));
        await expect(title).toHaveText('Untitled session');
        await page.evaluate(()=>window.fixture.select('dup-1','another-workspace'));
        await expect(title).toHaveText('Untitled session');
        await page.evaluate(()=>window.fixture.select(null));
        await expect(title).toHaveText('Start or switch session');
        assert.equal(await page.evaluate(()=>window.fixture.inventoryCalls.length),reads,'title/switch adds no inventory requests');
        assert.deepEqual(await page.evaluate(()=>({opens:window.fixture.opens.length,draft:window.fixture.draft,pending:window.fixture.pendingQuestion})),{opens:0,draft:'unfinished chat draft',pending:'pending-permission'});
        assert.deepEqual(errors,[]);return {titleBox,actionBox,reads,errors,scope:'actual contribution and body; synthetic stock-shaped host chrome; no phone/AT proof'};
      }finally{await context.close();}
    });
    for(const width of [320,390,1440]) await run(`archive-menu-${width}`,async()=>{
      const {page,context}=await pageFor(width,'light');const errors=[];page.on('pageerror',error=>errors.push(error.message));
      const count=async name=>page.evaluate(name=>window.fixture.calls.filter(call=>call.name===name).length,name);
      try{
        const initial=await page.evaluate(()=>({inventory:window.fixture.inventoryCalls.length,lifecycle:window.fixture.calls.filter(call=>call.name.startsWith('sessions.lifecycle')).length}));assert.equal(initial.lifecycle,0);
        const trigger=page.getByTestId('session-actions-dup-1'),open=page.getByTestId('session-row-dup-1');
        const box=await trigger.boundingBox(),openBox=await open.getByTestId('session-row-body').boundingBox();assert.ok(box.width>=40&&box.height>=44);assert.ok(openBox.x+openBox.width<=box.x+0.5,'Open and the actions menu have independent hit areas');
        assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth>innerWidth),false);await page.screenshot({path:path.join(output,`archive-menu-${width}.png`)});
        await trigger.focus();assert.equal(await trigger.evaluate(node=>document.activeElement===node),true);await trigger.press('Enter');
        const archive=actionsMenu(page).getByTestId('session-action-archive');await archive.focus();await archive.press('Enter');
        // Asserted last, so the outcome below is still proven when no progress shows.
        const busy=await page.locator('[aria-busy="true"]').or(page.getByText(/^Archiving/)).first().waitFor({timeout:1000}).then(()=>true,()=>false);
        await expect(open).toHaveCount(0);await expect(page.getByTestId('kontor-switch-archive-result')).toHaveText('Archived Route review.');
        await expect(page.getByTestId('kontor-switch-state-running')).toHaveText('1');assert.equal(await count('sessions.lifecycle-preview'),1);assert.equal(await count('sessions.lifecycle-execute-item'),1);
        assert.deepEqual(await page.evaluate(()=>({screens:window.fixture.screens.length,opens:window.fixture.opens.length,closes:window.fixture.closes,draft:window.fixture.draft,pending:window.fixture.pendingQuestion})),{screens:0,opens:0,closes:0,draft:'unfinished chat draft',pending:'pending-permission'});
        await page.evaluate(()=>window.fixture.archiveMode='blocked');await rowAction(page,'dup-2','archive');
        await expect(page.getByTestId('kontor-switch-archive-result')).toHaveText('Managed child is protected.');await expect(page.getByTestId('session-row-dup-2')).toHaveCount(1);assert.equal(await count('sessions.lifecycle-execute-item'),1);
        await showAll(page);await page.getByRole('textbox',{name:'Find a session',exact:true}).fill('Batch');await page.evaluate(()=>window.fixture.archiveMode='uncertain');
        await rowAction(page,'batch-01','archive');
        await expect(page.getByTestId('kontor-switch-archive-result')).toContainText('archive result unknown');
        // An unresolved archive holds the row's Archive until its review settles.
        await page.getByTestId('session-actions-batch-01').click();const held=actionsMenu(page).getByTestId('session-action-archive');
        assert.equal(await held.getAttribute('aria-label'),'Archive. Archive is not available for this session right now.');await held.press('Enter');await expect(held).toHaveCount(1);
        const heldDisabled=await held.getAttribute('aria-disabled');
        await actionsMenu(page).getByRole('button',{name:'Close',exact:true}).click();await actionsMenu(page).waitFor({state:'detached'});
        await expect(page.getByTestId('session-row-batch-01')).toHaveCount(1);await expect(page.getByRole('textbox',{name:'Find a session',exact:true})).toHaveValue('Batch');
        await expect(page.getByRole('button',{name:'Open Sessions to review archive',exact:true})).toHaveCount(1);assert.equal(await count('sessions.lifecycle-execute-item'),2);
        const extra=await page.evaluate(start=>window.fixture.inventoryCalls.slice(start).map(({filter,page,subscribe})=>[filter,page,!!subscribe]),initial.inventory);
        assert.deepEqual(extra,[true,false].map(includeArchived=>[{includeArchived},{limit:1},false]),'Only the More panel reads both totals, without another inventory walk');
        await page.screenshot({path:path.join(output,`archive-menu-${width}-uncertain.png`)});
        assert.deepEqual(errors,[]);
        assert.deepEqual([busy?null:'a running single archive shows it is in progress',heldDisabled==='true'?null:'an unavailable menu item is exposed as disabled'].filter(Boolean),[]);
        return{box,openBox,inventoryReads:initial.inventory,preview:await count('sessions.lifecycle-preview'),execute:await count('sessions.lifecycle-execute-item'),exactId:true,noOpenOrClose:true,uncertainRetained:true,errors};
      }finally{await context.close();}
    });
    // Compact rows only: a deliberate leftward touch swipe runs the row menu's Archive; short, rightward and vertical drags do nothing.
    for (const width of [320, 390]) await run(`swipe-archive-${width}`, async () => {
      const { page, context } = await pageFor(width, 'light'); const errors = []; page.on('pageerror', error => errors.push(error.message));
      try {
        for (const [dx, dy] of [[-60, 0], [140, 0], [-40, -150]]) { await swipe(page, 'dup-1', dx, dy); await page.waitForTimeout(400); }
        assert.deepEqual(await lifecycleCalls(page), [], 'short, rightward and vertical drags archive nothing');
        await expect(page.getByTestId('session-row-dup-1')).toHaveCount(1);
        let armed = 0; await swipe(page, 'dup-1', -150, 0, async () => { armed = await page.getByText('Release to archive', { exact: true }).count(); });
        await expect(page.getByTestId('session-row-dup-1')).toHaveCount(0);
        await expect(page.getByTestId('kontor-switch-archive-result')).toHaveText('Archived Route review.');
        assert.equal(armed, 1, 'a drag past the threshold shows it will archive');
        assert.deepEqual(await lifecycleCalls(page), ['preview:dup-1', 'execute-item:dup-1'], 'a session without children takes the single archive path');
        assert.deepEqual(await untouched(page), { opens: 0, screens: 0, closes: 0 }, 'a swipe never opens the session or closes the popover');
        await page.screenshot({ path: path.join(output, `swipe-archive-${width}.png`) });
        assert.deepEqual(errors, []);
        return { armed, lifecycle: await lifecycleCalls(page), scope: 'touch events through Chromium CDP in a mobile-emulated viewport; no phone proof' };
      } finally { await context.close(); }
    });
    // A parent whose fresh host review has a running child: the choice, both exits, then Archive children too child-first.
    for (const width of [320, 390]) for (const theme of ['light', 'dark']) await run(`swipe-family-${width}-${theme}`, async () => {
      const { page, context } = await pageFor(width, theme, '&family=1'); const errors = []; page.on('pageerror', error => errors.push(error.message));
      const dialog = page.getByTestId('archive-children-dialog'), sheet = page.getByRole('dialog', { name: 'Archive a session with children', exact: true });
      const open = async () => { await swipe(page, 'fam-parent', -150); await expect(dialog.getByTestId('archive-children-row-fam-child')).toContainText('Family worker'); };
      try {
        await showAll(page); await page.getByRole('textbox', { name: 'Find a session', exact: true }).fill('Family'); await page.getByTestId('session-row-fam-parent').waitFor();
        await open();
        await expect(dialog.getByTestId('archive-children-running')).toHaveText('Running now: Family worker. Archive stops their active work.');
        const keep = dialog.getByRole('button', { name: 'Keep children alive, unavailable. Fixture host cannot archive a parent alone.', exact: true });
        await expect(keep).toHaveAttribute('aria-disabled', 'true');
        await expect(dialog.getByTestId('archive-children-keep-reason')).toHaveText('Fixture host cannot archive a parent alone.');
        await keep.click({ force: true }); await page.waitForTimeout(200);
        assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false, 'the choice fits the phone width');
        await page.screenshot({ path: path.join(output, `swipe-family-${width}-${theme}.png`) });
        await dialog.getByTestId('archive-children-cancel').click(); await dialog.waitFor({ state: 'detached' });
        await open(); await sheet.getByRole('button', { name: 'Close', exact: true }).first().click(); await dialog.waitFor({ state: 'detached' });
        assert.deepEqual(await lifecycleCalls(page), ['preview:fam-parent', 'preview:fam-parent+descendants', 'preview:fam-parent', 'preview:fam-parent+descendants'], 'Keep children alive, Cancel and the host close archive nothing');
        await expect(page.getByTestId('session-row-fam-parent')).toHaveCount(1); await expect(page.getByTestId('session-row-fam-child')).toHaveCount(1);
        await open(); await dialog.getByTestId('archive-children-confirm').click();
        await expect(page.getByTestId('bulk-archive-close')).toHaveCount(1);
        await expect(page.getByTestId('session-row-fam-parent')).toHaveCount(0); await expect(page.getByTestId('session-row-fam-child')).toHaveCount(0);
        const calls = await lifecycleCalls(page);
        assert.deepEqual(calls.slice(4), ['preview:fam-parent', 'preview:fam-parent+descendants', 'preview:fam-parent+descendants', 'execute-item:fam-child', 'execute-item:fam-parent'], 'one re-read, then the running child before its parent');
        await page.screenshot({ path: path.join(output, `swipe-family-${width}-${theme}-archived.png`) });
        assert.deepEqual(await untouched(page), { opens: 0, screens: 0, closes: 0 });
        assert.deepEqual(errors, []);
        return { lifecycle: calls, scope: 'touch events through Chromium CDP; synthetic host modal; no phone or assistive-technology proof' };
      } finally { await context.close(); }
    });
    // Before a usable branch review: both choices show, Archive children too is disabled, Keep children alive names the host limitation, nothing is sent.
    const UNREVIEWED = { loading: "Reading this session's child sessions on the host…", failed: "The host did not list this session's child sessions, so nothing can be archived here.", offline: 'The host is offline. Nothing can be archived until it reconnects.' };
    for (const width of [320, 390]) for (const state of Object.keys(UNREVIEWED)) await run(`swipe-family-${state}-${width}`, async () => {
      const { page, context } = await pageFor(width, 'light', '&family=1'); const errors = []; page.on('pageerror', error => errors.push(error.message));
      const dialog = page.getByTestId('archive-children-dialog');
      try {
        await showAll(page); await page.getByRole('textbox', { name: 'Find a session', exact: true }).fill('Family'); await page.getByTestId('session-row-fam-parent').waitFor();
        await page.evaluate(state => { window.fixture.branchMode = state === 'failed' ? 'fail' : 'hold'; }, state);
        await swipe(page, 'fam-parent', -150); await dialog.waitFor();
        if (state === 'offline') await page.evaluate(() => window.fixture.setHost('offline'));
        await expect(dialog).toContainText(UNREVIEWED[state]);
        const keep = dialog.getByRole('button', { name: `Keep children alive, unavailable. ${KEEP_UNAVAILABLE}`, exact: true }), archive = dialog.getByTestId('archive-children-confirm');
        await expect(keep).toHaveAttribute('aria-disabled', 'true'); await expect(archive).toHaveAttribute('aria-disabled', 'true');
        await expect(archive).toContainText('Archive children too');
        await expect(dialog.getByTestId('archive-children-keep-reason')).toHaveText(KEEP_UNAVAILABLE);
        assert.equal(await dialog.getByTestId('archive-children-row-fam-child').count(), 0, 'no child is listed before a review');
        await keep.click({ force: true }); await archive.click({ force: true }); await page.waitForTimeout(300);
        assert.deepEqual(await lifecycleCalls(page), ['preview:fam-parent', 'preview:fam-parent+descendants'], 'neither choice sends anything');
        assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false);
        await page.screenshot({ path: path.join(output, `swipe-family-${state}-${width}.png`) });
        await dialog.getByTestId('archive-children-cancel').click(); await dialog.waitFor({ state: 'detached' });
        assert.deepEqual(await lifecycleCalls(page), ['preview:fam-parent', 'preview:fam-parent+descendants'], 'Cancel sends nothing');
        await expect(page.getByTestId('session-row-fam-parent')).toHaveCount(1);
        assert.deepEqual(await untouched(page), { opens: 0, screens: 0, closes: 0 });
        assert.deepEqual(errors, []);
        return { state, lifecycle: await lifecycleCalls(page), scope: 'touch through Chromium CDP; synthetic host and modal; no phone or assistive-technology proof' };
      } finally { await context.close(); }
    });
    // The host goes offline while the fresh read is open: the read settles unchanged afterwards and nothing is handed over.
    for (const width of [320, 390]) await run(`swipe-family-offline-during-confirm-${width}`, async () => {
      const { page, context } = await pageFor(width, 'light', '&family=1'); const errors = []; page.on('pageerror', error => errors.push(error.message));
      const dialog = page.getByTestId('archive-children-dialog'), archive = dialog.getByTestId('archive-children-confirm');
      try {
        await showAll(page); await page.getByRole('textbox', { name: 'Find a session', exact: true }).fill('Family'); await page.getByTestId('session-row-fam-parent').waitFor();
        await swipe(page, 'fam-parent', -150); await expect(dialog.getByTestId('archive-children-row-fam-child')).toContainText('Family worker');
        await page.evaluate(() => { window.fixture.branchMode = 'hold-next'; });
        await archive.click(); await page.waitForFunction(() => typeof window.fixture.releaseBranch === 'function');
        assert.equal(await dialog.getByTestId('archive-children-row-fam-child').count(), 0, 'choosing ends the displayed review');
        await page.evaluate(() => window.fixture.setHost('offline'));
        await expect(dialog).toContainText('The host is offline. Nothing can be archived until it reconnects.');
        await expect(archive).toHaveAttribute('aria-disabled', 'true');
        await page.evaluate(() => window.fixture.releaseBranch()); await page.waitForTimeout(400);
        await page.evaluate(() => window.fixture.setHost('online'));
        await expect(dialog.getByTestId('archive-children-refusal')).toHaveText(INTERRUPTED);
        await expect(archive).toHaveAttribute('aria-disabled', 'true');
        await archive.click({ force: true }); await page.waitForTimeout(300);
        assert.deepEqual(await lifecycleCalls(page), ['preview:fam-parent', 'preview:fam-parent+descendants', 'preview:fam-parent+descendants'], 'the fresh read settles; nothing is archived or read again');
        assert.equal(await page.getByTestId('bulk-archive-close').count(), 0, 'no archive batch opens');
        assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false);
        await page.screenshot({ path: path.join(output, `swipe-family-offline-during-confirm-${width}.png`) });
        await dialog.getByTestId('archive-children-cancel').click(); await dialog.waitFor({ state: 'detached' });
        await expect(page.getByTestId('session-row-fam-parent')).toHaveCount(1); await expect(page.getByTestId('session-row-fam-child')).toHaveCount(1);
        assert.deepEqual(await untouched(page), { opens: 0, screens: 0, closes: 0 });
        assert.deepEqual(errors, []);
        return { lifecycle: await lifecycleCalls(page), scope: 'touch through Chromium CDP; synthetic host and modal; no phone or assistive-technology proof' };
      } finally { await context.close(); }
    });
    for (const width of [320,390,1440]) for (const theme of ['light','dark']) await run(`statuses-${width}-${theme}`,async()=>{
      const {page,context}=await pageFor(width,theme);const errors=[];page.on('pageerror',error=>errors.push(error.message));
      try{
        await expect(page.getByTestId('kontor-switch-state-running')).toHaveText('2');
        // The strip counts this host's nonarchived sessions; the heading names the host.
        await expect(page.getByText('This host',{exact:true})).toHaveCount(1);
        const expected={running:'2',needs_input:'2',error:'1'},boxes=[];
        // A state the toolbar has no whole tile for keeps its count in More.
        for(const [status,count] of Object.entries(expected)){const control=page.getByTestId('kontor-switch-state-'+status);
          if(!await control.count()){await page.getByTestId('kontor-switch-more').click();assert.ok((await page.getByTestId('kontor-switch-more-'+status).getAttribute('aria-label')).endsWith(', '+count));await page.keyboard.press('Escape');continue;}
          assert.equal(await control.innerText(),count);const box=await control.boundingBox();assert.ok(box.width>=40&&box.height>=40,'state cells keep the strip\'s 40pt floor');boxes.push(box);}
        // Provider blocked stays unknown until Kontor's Sessions reads the refusals; it is under More.
        await page.getByTestId('kontor-switch-more').click();assert.equal(await page.getByTestId('kontor-switch-more-provider_blocked').getAttribute('aria-label'),'Provider blocked (observed), …');await page.keyboard.press('Escape');
        assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth>innerWidth),false);
        await page.getByRole('button',{name:'New lead',exact:true}).waitFor();await page.getByRole('button',{name:'Open Kontor Overview',exact:true}).waitFor();
        const before=await page.evaluate(()=>({calls:window.fixture.inventoryCalls.length,draft:window.fixture.draft,pending:window.fixture.pendingQuestion}));
        await page.screenshot({path:path.join(output,`statuses-${width}-${theme}.png`)});
        await page.evaluate(()=>window.fixture.release());await page.getByTestId('host-popover').waitFor({state:'detached'});await openPopover(page);assert.equal(await page.evaluate(()=>window.fixture.inventoryCalls.length),before.calls,'opening strip must add zero inventory requests');
        await page.evaluate(()=>window.fixture.setHost('offline'));await page.waitForFunction(()=>document.querySelector('[data-testid=kontor-switch-state-running]')?.textContent==='…');
        assert.match(await page.getByTestId('kontor-switch-freshness').innerText(),/offline/i);
        await page.evaluate(()=>window.fixture.setHost('online'));await page.waitForFunction(()=>document.querySelector('[data-testid=kontor-switch-state-running]')?.textContent==='2');
        const afterReconnect=await page.evaluate(()=>window.fixture.inventoryCalls.length);await page.evaluate(()=>window.fixture.release());await page.getByTestId('host-popover').waitFor({state:'detached'});await openPopover(page);assert.equal(await page.evaluate(()=>window.fixture.inventoryCalls.length),afterReconnect);
        // A state narrows the switcher in place; Open in Sessions hands off the entire view.
        const press=page.getByTestId('kontor-switch-state-needs_input');await press.focus();assert.equal(await press.evaluate(node=>document.activeElement===node),true);await press.press('Enter');
        await expect(press).toHaveAttribute('aria-pressed','true');assert.deepEqual((await listedIds(page)).sort(),['batch-02','dup-2']);
        await page.getByTestId('kontor-switch-more').click();
        await page.getByTestId('kontor-switch-more-sessions').click();
        await page.waitForFunction(()=>window.fixture.views.length===1);await expect(page.getByTestId('fixture-status-filter')).toHaveText('needs_input');
        assert.deepEqual((await page.getByTestId('fixture-status-ids').innerText()).split(',').sort(),['batch-02','dup-2']);
        const result=await page.evaluate(()=>({screens:window.fixture.screens.length,closes:window.fixture.closes,draft:window.fixture.draft,pending:window.fixture.pendingQuestion,opens:window.fixture.opens,views:window.fixture.views,rpcs:window.fixture.calls.map(call=>call.name)}));
        assert.equal(result.screens,1);assert.equal(result.closes,1);assert.equal(result.draft,before.draft);assert.equal(result.pending,before.pending);assert.deepEqual(result.opens,[]);
        assert.deepEqual(result.views,[{status:'needs_input',query:''}]);
        assert.ok(result.rpcs.every(name=>name==='sessions.create-options'||name==='sessions.navigator-capabilities'),'only read-only catalog and capability reads');assert.deepEqual(errors,[]);
        return {boxes,expected,reopenDismissal:'Synthetic host close callback; no Escape-from-textbox claim',inventoryBefore:before.calls,inventoryAfterReconnect:afterReconnect,result,errors};
      }finally{await context.close();}
    });
    for (const width of [320, 390, 1440]) for (const theme of ['light', 'dark']) await run(`${width}-${theme}-layout`, async () => {
      const { page, context } = await pageFor(width, theme);
      try {
        const compact = width < 700;
        const frame = await page.getByTestId('host-popover').boundingBox();
        assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false);
        const scroller = await page.getByTestId('host-scroller').evaluate(node => ({ scrollWidth: node.scrollWidth, clientWidth: node.clientWidth, scrollHeight: node.scrollHeight, clientHeight: node.clientHeight }));
        assert.ok(scroller.scrollWidth <= scroller.clientWidth, 'no horizontal scroll inside the popover');
        if (compact) assert.equal(Math.round(frame.width), width);
        else { assert.ok(frame.width >= 280 - 0.5 && frame.width <= 420 + 0.5); assert.ok(frame.height <= 440 + 0.5); }
        // The host owns dismissal: the body adds no Close. Its title is checked last.
        assert.equal(await page.getByRole('heading', { name: 'Start or switch', exact: true }).count(), 0);
        assert.equal(await page.getByRole('button', { name: /^Close/ }).count(), 0);
        // The search target is its 44pt field around the input; the strip's Open Kontor Overview shares the strip's 40pt floor.
        const controls = [page.getByRole('button', { name: 'Open Kontor Overview', exact: true }), page.getByRole('button', { name: 'New lead', exact: true }), page.getByRole('textbox', { name: 'Find a session', exact: true }).locator('xpath=..'),
          page.getByTestId('session-row-dup-1'), page.getByTestId('session-row-dup-2'), page.getByRole('button', { name: 'Clear recent on this device', exact: true })];
        await expect(controls[0]).toBeInViewport();
        await expect(controls[1]).toBeVisible();
        const sizes = [];
        for (const control of controls) {
          await control.scrollIntoViewIfNeeded();
          const box = await control.boundingBox();
          assert.ok(within(box, frame), 'control inside the popover');
          sizes.push(Math.round(box.height));
          if (compact) assert.ok(box.height >= (control === controls[0] ? 40 : 44), 'compact touch target');
        }
        // Equal titles stay two rows, each its own exact ID.
        assert.deepEqual(await listedIds(page), ['dup-2', 'dup-1']);
        for (const id of ['dup-2', 'dup-1']) assert.match(await page.getByTestId(`session-row-${id}`).getByTestId('session-row-body').getAttribute('aria-label'), /^Route review\. /);
        await page.getByTestId('host-scroller').evaluate(node => node.scrollTo(0, 0));
        await page.screenshot({ path: path.join(output, `${width}-${theme}-popover.png`) });
        // The body names itself once; in the compact host sheet, which carries the same title, it must not repeat it.
        assert.equal(await page.getByRole('heading', { name: /^Route review(?: · Running)?$/ }).count(), 1, 'one current session title');
        return { frame, scroller, controlHeights: sizes };
      } finally { await context.close(); }
    });
    for (const width of [320, 390, 1440]) await run(`${width}-row-hands-off-exact-id-once`, async () => {
      const { page, context } = await pageFor(width);
      try {
        await page.evaluate(() => { window.fixture.holdArrival = true; });
        await page.getByTestId('session-row-dup-1').click();
        await page.getByTestId('host-popover').waitFor({ state: 'detached' });
        let now = await state(page);
        assert.equal(now.screens.length, 1); assertKeyOnly(now.screens[0], ['dup', 'Route']);
        // Recent changes only once the screen has opened the session.
        assert.deepEqual(now.opens, []); assert.deepEqual(now.recent, ['dup-2', 'dup-1']);
        await page.evaluate(() => window.fixture.show(0));
        await page.getByText('Kontor with a request', { exact: true }).waitFor();
        now = await state(page);
        assert.deepEqual(now.opens, [{ agentId: 'dup-1', serverId: 'fixture-a' }]);
        assert.deepEqual(now.recent, ['dup-1', 'dup-2']);
        // StrictMode ran the effect twice: the second read found the key used.
        assert.deepEqual(now.results.map(result => result?.ok ? 'ok' : result?.reason), ['ok', 'stale']);
        await page.evaluate(() => window.fixture.remount());
        await page.evaluate(() => window.fixture.show(0));
        await page.waitForFunction(() => window.fixture.results.length >= 4);
        now = await state(page);
        assert.equal(now.opens.length, 1); assert.deepEqual(now.toasts, []);
      } finally { await context.close(); }
    });
    for (const width of [320, 390, 1440]) await run(`${width}-open-kontor-opens-overview`, async () => {
      const { page, context } = await pageFor(width);
      try {
        await page.getByRole('button', { name: 'Open Kontor Overview', exact: true }).click();
        await page.getByText('Kontor with a request', { exact: true }).waitFor();
        const now = await state(page);
        assert.equal(now.screens.length, 1); assertKeyOnly(now.screens[0], ['dup', 'Route']);
        assert.deepEqual(now.views, ['Overview']);
        assert.equal(await page.getByTestId('host-popover').count(), 0);
        assert.deepEqual(now.opens, []); assert.deepEqual(now.toasts, []);
        // StrictMode ran the effect twice: the second read found the key used.
        assert.deepEqual(now.results.map(result => result?.ok ? 'ok' : result?.reason), ['ok', 'stale']);
      } finally { await context.close(); }
    });
    for (const width of [320, 390, 1440]) await run(`${width}-search-show-more-hands-off`, async () => {
      const { page, context } = await pageFor(width);
      try {
        await showAll(page);
        await page.getByRole('textbox', { name: 'Find a session', exact: true }).fill('batch');
        await expect(page.getByTestId('kontor-switch-count')).toHaveText('20 of 25');
        assert.equal((await listedIds(page)).length, 20);
        assert.equal(await page.getByTestId('session-row-batch-archived').count(), 0);
        await page.screenshot({ path: path.join(output, `${width}-search.png`) });
        // The rest are one Show more away, never silently dropped.
        await page.getByRole('button', { name: 'Show the other 5 of 25', exact: true }).click();
        await expect(page.getByTestId('kontor-switch-count')).toHaveText('25 of 25');
        assert.equal((await listedIds(page)).length, 25);
        await page.getByTestId('kontor-switch-more').click();
        await page.getByTestId('kontor-switch-more-sessions').click();
        await page.getByText('Kontor with a request', { exact: true }).waitFor();
        const now = await state(page);
        assert.equal(now.screens.length, 1); assertKeyOnly(now.screens[0], ['batch']);
        assert.deepEqual(now.views, [{ status: 'all', query: 'batch' }]); assert.deepEqual(now.opens, []); assert.deepEqual(now.toasts, []);
        assert.deepEqual(now.recent, ['dup-2', 'dup-1']);
      } finally { await context.close(); }
    });
    const cardStates = ['before','zero','refused','keyfailed','opened','sent','ambiguous','unknown','working','broughtback','stayed'];
    for (const width of [320, 390, 1440]) for (const theme of ['light','dark']) for (const card of cardStates) await run(`${width}-topic-offer-${card}-${theme}`, async () => {
      const { page, context } = await pageFor(width, theme, `&topic&card=${card}`);
      try {
        await page.getByTestId('kontor-topic-offer').waitFor();
        await page.getByText('Decide how to report stale PRs', { exact: false }).waitFor();
        const decisions = () => page.evaluate(() => window.fixture.calls.filter(c => c.name === 'sessions.topic-choice').map(c => c.input));
        const says = async text => page.getByText(text, { exact: false }).waitFor();
        let expectedButtons = [];
        if (card === 'before') {
          expectedButtons = ['Open now', 'Keep it here'];
          await says('This looks like separate work. A new chat opens at 14:32 unless you choose. This chat keeps working.');
        } else if (card === 'zero') {
          expectedButtons = ['Open now', 'Keep it here'];
          await says('This looks like separate work. This chat keeps working.');
          assert.ok(!(await page.getByTestId('kontor-topic-offer').innerText()).includes('A new chat opens at'));
        } else if (card === 'refused') {
          expectedButtons = ['Open now', 'Keep it here'];
          await says('Mode plan cannot be carried. Nothing was created.');
        } else if (card === 'keyfailed') {
          expectedButtons = ['Open chat', 'Bring back here'];
          await says('Opened: LSA • ADHOC • REVIEW STALE PRS The key could not be set: Jira issue EXA-42 is closed; the chat key was not changed.');
        } else if (card === 'opened') {
          expectedButtons = ['Open chat', 'Bring back here'];
          await says('Opened: LSA • EXA-42 • REVIEW STALE PRS');
        } else if (card === 'sent') {
          await says('Sent to LSA • EXA-123 • Existing work, which already works on this.');
        } else if (card === 'ambiguous') {
          await says('Several chats already work on EXA-123: LSA • EXA-123 • First, LSA • EXA-123 • Second. Nothing was opened. Open the right chat and give it this summary.');
        } else if (card === 'unknown') {
          expectedButtons = ['Check'];
          await says('The creation outcome is unknown. Check again.');
        } else if (card === 'working') {
          await page.getByRole('button', { name: 'Bring back here', exact: true }).click();
          await says('It is still working. Bring it back here when it has finished; nothing was archived.');
          expectedButtons = ['Open chat', 'Bring back here'];
        } else if (card === 'broughtback') {
          await page.getByRole('button', { name: 'Bring back here', exact: true }).click();
          await page.getByText('Brought back here.', { exact: true }).waitFor();
          expectedButtons = [];
        } else if (card === 'stayed') {
          await page.getByRole('button', { name: 'Keep it here', exact: true }).click();
          await page.getByText('Continuing here', { exact: true }).waitFor();
        }
        if (card !== 'stayed') {
          const buttons = await page.getByTestId('kontor-topic-offer').getByRole('button').allTextContents();
          assert.deepEqual(buttons.map(text => text.trim()), expectedButtons);
          for (const label of expectedButtons) {
            const box = await page.getByRole('button', { name: label, exact: true }).boundingBox();
            assert.ok(box.x >= 0 && box.x + box.width <= width);
          }
        }
        const calls = await decisions();
        assert.ok(calls.length >= 1 && calls.every(call => !('selection' in call)));
        assert.ok((await state(page)).opens.length === 0);
        await page.screenshot({ path: path.join(output, `${width}-topic-offer-${card}-${theme}.png`) });
        if (card === 'opened') {
          await page.getByRole('button', { name: 'Open chat', exact: true }).click();
          await page.waitForFunction(() => window.fixture.opens.length === 1);
          assert.deepEqual((await state(page)).opens, [{ agentId: 'fixture-created-exact', serverId: 'fixture-a' }]);
        }
      } finally { await context.close(); }
    });
    await run('topic-offer-actions', async () => {
      const first = await pageFor(390, 'light', '&topic&card=before');
      try {
        await first.page.getByRole('button', { name: 'Open now', exact: true }).click();
        await first.page.getByText('Opened: LSA • EXA-42 • REVIEW STALE PRS', { exact: true }).waitFor();
        const calls = await first.page.evaluate(() => window.fixture.calls.filter(c => c.name === 'sessions.topic-choice').map(c => c.input));
        assert.deepEqual(calls.map(call => call.action), ['read', 'start']);
        assert.ok(!('selection' in calls[1]));
      } finally { await first.context.close(); }
      const second = await pageFor(390, 'dark', '&topic&card=zero');
      try {
        await second.page.getByRole('button', { name: 'Keep it here', exact: true }).click();
        await second.page.getByText('Continuing here', { exact: true }).waitFor();
        const calls = await second.page.evaluate(() => window.fixture.calls.filter(c => c.name === 'sessions.topic-choice').map(c => c.input));
        assert.deepEqual(calls.map(call => call.action), ['read', 'stay']);
      } finally { await second.context.close(); }
    });
    for (const width of [320, 390, 1440]) for (const theme of ['light','dark']) await run(`${width}-new-chat-${theme}`, async () => {
      const { page, context } = await pageFor(width, theme, '&quick');
      try {
        const chat = page.getByRole('button', { name: 'New chat', exact: true });
        await chat.waitFor();
        const button = await chat.boundingBox(), more = await page.getByTestId('kontor-switch-new-lead').boundingBox();
        assert.ok(button.height >= 44 && more.width >= 44 && button.x + button.width <= more.x + 1 && more.x + more.width <= width);
        await page.screenshot({ path: path.join(output, `${width}-new-chat-${theme}.png`) });
        await chat.click();
        await page.waitForFunction(() => window.fixture.opens.length === 1);
        const created = await page.evaluate(() => window.fixture.calls.filter(call => call.name === 'sessions.create'));
        assert.equal(created.length, 1);
        assert.equal(created[0].input.autoTopic, true);
        assert.equal(created[0].input.model, 'first');
        assert.equal(created[0].input.start, 'ad-hoc');
        const now = await state(page);
        assert.deepEqual(now.opens, [{ agentId: 'fixture-created-exact', serverId: 'fixture-a' }]);
        assert.deepEqual(now.toasts, []);
      } finally { await context.close(); }
    });
    for (const width of [320, 1440]) await run(`${width}-new-chat-profile`, async () => {
      const { page, context } = await pageFor(width, 'light', '&quick&profile');
      try {
        await page.getByRole('button', { name: 'New chat', exact: true }).click();
        await expect(page.getByTestId('kontor-model-note')).toHaveText('Select an LSA profile.');
        await page.getByRole('button', { name: 'Use LSA · Primary for this chat' }).click();
        await page.waitForFunction(() => window.fixture.opens.length === 1);
        const calls = await page.evaluate(() => window.fixture.calls.filter(c => c.name === 'sessions.create'));
        assert.equal(calls.length, 2);
        assert.equal(calls[1].input.quickChat.profile.chain, 'Primary');
        assert.deepEqual((await state(page)).toasts, ['First unavailable. Using second.']);
      } finally { await context.close(); }
    });
    for (const width of [320, 390, 1440]) await run(`${width}-new-lsa-inside-popover`, async () => {
      const { page, context } = await pageFor(width);
      try {
        await page.getByRole('button', { name: 'New lead', exact: true }).click();
        await page.getByRole('heading', { name: 'New lead', exact: true }).waitFor();
        await chooseModel(page);
        await page.getByRole('textbox', { name: 'Topic', exact: true }).fill('Popover review');
        const create = page.getByTestId('kontor-new-lsa-create');
        await expect(create).toBeEnabled();
        await create.scrollIntoViewIfNeeded();
        const frame = await page.getByTestId('host-popover').boundingBox(), box = await create.boundingBox();
        assert.ok(within(box, frame) && box.y >= frame.y - 0.5 && box.y + box.height <= frame.y + frame.height + 0.5, 'Create reachable inside the popover');
        assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false);
        const scrollers = await page.evaluate(() => ['host-scroller', 'kontor-new-lsa'].map(id => { const node = document.querySelector(`[data-testid="${id}"]`); return { id, scrollHeight: node.scrollHeight, clientHeight: node.clientHeight }; }));
        await page.screenshot({ path: path.join(output, `${width}-new-lsa-form.png`) });
        await create.click();
        await page.getByTestId('kontor-new-lsa-verified').waitFor();
        await page.getByText('Session ID: fixture-created-exact', { exact: true }).waitFor();
        // A slow host close shows the hand-off status and offers no second Open.
        await page.evaluate(() => { window.fixture.holdArrival = true; window.fixture.holdClose = true; });
        await page.getByRole('button', { name: 'Open session', exact: true }).click();
        await expect(page.getByTestId('kontor-new-lsa-open-status')).toHaveText('Opening in Kontor…');
        assert.equal(await page.getByRole('button', { name: 'Open session', exact: true }).count(), 0);
        await page.screenshot({ path: path.join(output, `${width}-new-lsa-handed.png`) });
        let now = await state(page);
        assert.equal(now.closes, 1); assert.equal(now.screens.length, 1); assertKeyOnly(now.screens[0], ['fixture-created-exact', 'Popover']);
        assert.deepEqual(now.opens, []); assert.deepEqual(now.recent, ['dup-2', 'dup-1']);
        await page.evaluate(() => { window.fixture.release(); window.fixture.show(0); });
        await page.getByText('Kontor with a request', { exact: true }).waitFor();
        now = await state(page);
        assert.deepEqual(now.opens, [{ agentId: 'fixture-created-exact', serverId: 'fixture-a' }]);
        assert.deepEqual(now.recent, ['fixture-created-exact', 'dup-2', 'dup-1']);
        assert.equal(await page.evaluate(() => window.fixture.calls.filter(call => call.name === 'sessions.create').length), 1);
        assert.deepEqual(now.toasts, []);
        return { scrollers };
      } finally { await context.close(); }
    });
    // Observation only: the synthetic host's Escape is not Paseo's. Records where help draws and what each Escape closes.
    for (const width of [320, 390, 1440]) await run(`${width}-help-and-escape-observed`, async () => {
      const { page, context } = await pageFor(width);
      try {
        await page.getByRole('button', { name: 'New lead', exact: true }).click();
        const back = page.getByRole('button', { name: 'Back to sessions', exact: true });
        const help = page.getByRole('tooltip'), popover = page.getByTestId('host-popover');
        const observe = async name => {
          const shown = await help.waitFor({ timeout: 2000 }).then(() => true, () => false);
          if (!shown) return { shown };
          const frame = await popover.boundingBox(), box = await help.boundingBox();
          await page.screenshot({ path: path.join(output, `${width}-help-${name}.png`) });
          return { shown, text: await help.innerText(), insidePopover: within(box, frame) && box.y >= frame.y - 0.5 && box.y + box.height <= frame.y + frame.height + 0.5,
            insideViewport: box.x >= 0 && box.y >= 0 && box.x + box.width <= width + 0.5 && box.y + box.height <= 844 + 0.5,
            unobscured: await page.evaluate(({ x, y }) => !!document.elementFromPoint(x, y)?.closest('[role="tooltip"]'), { x: box.x + box.width / 2, y: box.y + box.height / 2 }) };
        };
        const observation = {};
        if (width >= 700) {
          await back.hover();
          observation.hover = await observe('hover');
          await page.mouse.move(0, 0);
          await help.waitFor({ state: 'detached', timeout: 2000 }).catch(() => {});
        } else {
          // A touch long hold, which shows the label instead of activating on release.
          const box = await back.boundingBox(), point = { x: box.x + box.width / 2, y: box.y + box.height / 2 };
          const cdp = await context.newCDPSession(page);
          await cdp.send('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: [point] });
          await page.waitForTimeout(700);
          observation.longHold = await observe('long-hold');
          await cdp.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
          observation.longHold.stayedInNewLsa = await page.getByRole('heading', { name: 'New lead', exact: true }).count() === 1;
          await page.getByRole('textbox', { name: 'Topic', exact: true }).focus();
        }
        // Keyboard: leave the Back button and return to it.
        await back.focus(); await page.keyboard.press('Tab'); await page.keyboard.press('Shift+Tab');
        observation.keyboard = { focusOnBack: await back.evaluate(node => node === document.activeElement), ...await observe('keyboard') };
        await page.keyboard.press('Escape');
        observation.firstEscape = { helpOpen: await help.count() > 0, popoverOpen: await popover.count() > 0 };
        if (observation.firstEscape.popoverOpen) {
          await page.keyboard.press('Escape');
          observation.secondEscape = { helpOpen: await help.count() > 0, popoverOpen: await popover.count() > 0 };
        }
        await page.waitForTimeout(50);
        observation.focusOnPillAfterClose = await page.evaluate(() => document.activeElement?.dataset?.testid === 'host-pill');
        const now = await state(page);
        assert.deepEqual(now.screens, []); assert.deepEqual(now.opens, []); assert.deepEqual(now.toasts, []);
        return { observation };
      } finally { await context.close(); }
    });
    for (const width of [320, 390, 1440]) await run(`${width}-archive-count-and-outside-desk`, async () => {
      const { page, context } = await pageFor(width, 'dark', '&outside=1');
      try {
        await page.getByTestId('kontor-switch-more').click();
        const archived = page.getByTestId('kontor-switch-more-archived');
        await expect(archived).toHaveAttribute('aria-label', 'Archived, 1');
        await expect(archived).toContainText('1');
        await archived.screenshot({ path: path.join(output, `archived-${width}.png`) });
        // Archived filters this list in place, as every state does; the archive is read only now.
        assert.equal(await page.evaluate(() => window.fixture.inventoryCalls.filter(call => call.filter?.includeArchived && call.page?.limit !== 1).length), 0);
        await archived.click();
        await expect(page.getByTestId('kontor-switch-view-name')).toHaveText('Archived');
        await expect(page.getByTestId('session-row-batch-archived')).toHaveCount(1);
        assert.deepEqual(await listedIds(page), ['batch-archived']);
        assert.deepEqual((await state(page)).screens, []);
        // All filters is a popover over the list; Escape closes only it.
        await page.getByTestId('kontor-switch-more').click();
        await page.keyboard.press('Escape');
        await page.getByRole('button', { name: 'New lead', exact: true }).click();
        await chooseModel(page);
        const calls = await page.evaluate(() => window.fixture.calls.filter(call => call.name === 'sessions.create-options'));
        assert.deepEqual(calls.map(call => call.input), [{ workspaceId: 'wks-adam' }, { projectId: 'project-adam' }]);
      } finally { await context.close(); }
    });
    await run('1440-desk-inference-from-workspace', async () => {
      const { page, context } = await pageFor(1440);
      try {
        const input = await page.evaluate(() => window.fixture.calls.find(call => call.name === 'sessions.create-options')?.input);
        assert.deepEqual(input, { workspaceId: 'wks-adam' });
        await page.getByRole('button', { name: 'New lead', exact: true }).click();
        // One desk is a fact, not a choice; the workspace the popover opened in chose it.
        await expect(page.getByTestId('kontor-new-lead-desk')).toContainText('DESK • ADAM');
      } finally { await context.close(); }
    });
    await run('390-stale-screen-leaves-newer-request', async () => {
      const { page, context } = await pageFor(390);
      try {
        await page.evaluate(() => { window.fixture.holdArrival = true; });
        await page.getByTestId('session-row-dup-1').click();
        await openPopover(page);
        await page.getByTestId('session-row-dup-2').click();
        await page.evaluate(() => window.fixture.show(0));
        await page.waitForFunction(() => window.fixture.results.length >= 2);
        let now = await state(page);
        assert.deepEqual(now.opens, []); assert.deepEqual(now.toasts, []);
        await page.evaluate(() => window.fixture.show(1));
        await page.waitForFunction(() => window.fixture.opens.length === 1);
        now = await state(page);
        assert.deepEqual(now.opens, [{ agentId: 'dup-2', serverId: 'fixture-a' }]);
        assert.deepEqual(now.toasts, []);
      } finally { await context.close(); }
    });
    await run('390-failed-screen-open-keeps-popover', async () => {
      const { page, context } = await pageFor(390);
      try {
        await page.evaluate(() => { window.fixture.failOpenScreen = true; });
        await page.getByTestId('session-row-dup-1').click();
        let now = await state(page);
        assert.deepEqual(now.toasts, ['Fixture could not open Kontor.']);
        assert.equal(now.closes, 0); assert.equal(await page.getByTestId('host-popover').count(), 1);
        assert.deepEqual(now.screens, []); assert.deepEqual(now.opens, []);
        await page.evaluate(() => { window.fixture.failOpenScreen = false; });
        await page.getByTestId('session-row-dup-1').click();
        await page.waitForFunction(() => window.fixture.opens.length === 1);
        now = await state(page);
        assert.deepEqual(now.opens, [{ agentId: 'dup-1', serverId: 'fixture-a' }]);
        assert.equal(now.toasts.length, 1);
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

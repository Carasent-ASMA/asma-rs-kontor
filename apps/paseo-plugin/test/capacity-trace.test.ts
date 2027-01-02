import { expect, it } from "vitest";
import { traceEvents, reportedFacts, type CapacityFacts } from "../client/capacity-trace";
import type { AccountSwitch } from "../shared/ai-capacity";
const at = (minute:number) => new Date(Date.UTC(2026,11,1,0,minute)).toISOString();
const scope = { start:Date.parse(at(0)), end:Date.parse(at(60)), keys:["account1"], filtered:false,
  intervals: [{ key:"account1", spans:[{ start:Date.parse(at(10)),end:Date.parse(at(15)) }] }] };
const account: AccountSwitch = { at:at(12), reason:"limit", outcome:"switched", continuation:null, route:{kind:"account",from:"account1",to:"account2"} };
const provider: AccountSwitch = { at:at(13), reason:"unknown", outcome:"switched", continuation:null,
  route:{kind:"provider",from:"Claude", to:"Codex",fromModel:"claude-opus-4-6",toModel:"gpt-5.4"} };
it("joins by account and period, never promotes an adjacent provider switch to a confirmed limit takeover", () => {
  const rows = traceEvents([account,provider,{...account,at:at(15)},{...account,at:at(60)}],scope);
  expect(rows.map(r=>[r.changed,r.inBlock])).toEqual([[true,true],[true,false],[true,false]]);
  expect(traceEvents([account,provider],{...scope,filtered:true})).toHaveLength(1);
  const recorded: AccountSwitch = { ...provider, reason:"exhausted", route:{ kind:"provider", from:"Claude", to:"Codex",
    fromModel:null, toModel:null, automatic:true, sourceAccount:"account1" } };
  expect(traceEvents([recorded],{...scope,filtered:true})).toMatchObject([{inBlock:true,changed:true}]);
  expect(traceEvents([recorded],{...scope,filtered:true,keys:["other"]})).toHaveLength(0);
  expect(traceEvents([account],{...scope,filtered:true,keys:["unrelated"]})).toHaveLength(0);
  expect(traceEvents([provider],{...scope,filtered:true,keys:["account1"],providers:["Claude"]})).toHaveLength(1);
  expect(traceEvents([provider],{...scope,filtered:true,keys:["account1"],providers:["Cursor"]})).toHaveLength(0);
  expect(traceEvents([{...account,outcome:"stayed",continuation:"next"}, {...account,outcome:"pending"}],scope).map(r=>r.changed)).toEqual([false,false]);
});
const facts: CapacityFacts = {
  waits:[{chat:"a",account:"account1",ready:at(5),started:at(10),cause:"limit"},
    {chat:"a",account:"account1",ready:at(5),started:at(10),cause:"limit"},
    {chat:"a",account:"account2",ready:at(7),started:at(12),cause:"limit"},
    {chat:"b",account:"account2",ready:at(7),started:at(12),cause:"outage"}],
  usage:[{id:"one",account:"account1",at:at(12),role:"Keeper",tokens:30},
    {id:"two",account:"account1",at:at(12),role:null,tokens:70}],
  charges:[{id:"fee1",account:"account1",at:at(0),kind:"subscription",currency:"EUR",minor:3000},
    {id:"api1",account:"account1",at:at(20),kind:"metered",currency:"USD",minor:600},
    {id:"fee2",account:"account1",at:at(60),kind:"subscription",currency:"EUR",minor:7000}],
  outages:[{provider:"Claude",start:at(20),end:at(30)}],
};
it("distinguishes outage, wait, token shares and actual costs across currencies and period boundaries", () => {
  const values=reportedFacts(facts,scope);
  expect(values.delay).toBe(12*60000);
  expect(values.limitDelay).toBe(7*60000);
  expect(values.outageDelay).toBe(5*60000);
  expect(values.incomplete).toEqual({limit:false,outage:false});
  expect(values.roles).toEqual([{role:"Unassigned",tokens:70,percent:70},{role:"Keeper",tokens:30,percent:30}]);
  expect(values.charges).toHaveLength(2);
  expect(values.outages).toHaveLength(1);
  const filtered = reportedFacts(facts,{...scope,filtered:true});
  expect(filtered.delay).toBe(5*60000);
  expect(filtered.limitDelay).toBe(5*60000);
  expect(filtered.outageDelay).toBeNull();
  expect(reportedFacts(undefined,scope)).toMatchObject({delay:null, roles:[],charges:[],outages:[]});
});
it("keeps outage and limit delays separate without double counting overlaps in one chat", () => {
  const overlapping: CapacityFacts = {
    ...facts,
    waits: [
      {chat:"same",account:"account1",ready:at(5),started:at(15),cause:"limit"},
      {chat:"same",account:"account1",ready:at(10),started:at(25),cause:"outage"},
    ],
  };
  const values = reportedFacts(overlapping, scope);
  expect(values.limitDelay).toBe(10*60000);
  expect(values.outageDelay).toBe(15*60000);
  expect(values.delay).toBe(20*60000);
  expect(values.waits.get("same")).toEqual([{start:Date.parse(at(5)),end:Date.parse(at(25))}]);
});
it("marks delay unknown when a selected wait input is incomplete", () => {
  const values = reportedFacts({ ...facts, waits: [{chat:"c",account:"account1",ready:at(5),started:null,cause:"outage"}] }, scope);
  expect(values).toMatchObject({ delay:null, limitDelay:null, outageDelay:null, incomplete:{limit:false,outage:true} });
});
it("withholds missing and conflicting records, and counts no wait from a limit or recovery alone", () => {
  const bad=reportedFacts({...facts,waits:[{...facts.waits[0]!,started:null}],
    usage:[facts.usage[0]!,{...facts.usage[0]!,tokens:44}],charges:[facts.charges[0]!,{...facts.charges[0]!,minor:0}]},scope);
  expect(bad).toMatchObject({delay:null,roles:[],charges:[]});
});

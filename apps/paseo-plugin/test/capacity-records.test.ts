import { chmodSync, linkSync, mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { afterEach, beforeEach, expect, it } from "vitest";
import { createCapacityHistory } from "../server/capacity-history";
import { readTimeline } from "../shared/ai-capacity";
import { reportedFacts } from "../client/capacity-trace";

const at = (min: number) => new Date(Date.UTC(2026, 11, 4, 0, min)).toISOString();
const range = { from: "2026-12-04", to: "2026-12-04", fromOffsetMinutes: 0, endOffsetMinutes: 0 };
const account = "a1234567890abcdef0", hostId = "local";
const records = {
  version: 1, hostId, asOf: at(1500),
  usage: [{ id: "internal-request", at: at(30), account, role: "Keeper", tokens: 200 },
    { id: "new", at: at(1440), account, role: "QA", tokens: 500 }],
  waits: [{ chat: "internal-chat", account, ready: at(-10), started: at(10), cause: "limit" }],
  outages: [{ provider: "Claude", start: at(35), end: at(90) }],
  charges: [{ id: "invoice", at: at(0), account, kind: "subscription", currency: "EUR", minor: 7000 },
    { id: "meter", at: at(10), account, kind: "metered", currency: "USD", minor: 150 }],
};
let home: string, file: string;
beforeEach(() => {
  home = mkdtempSync(join(tmpdir(), "kontor-records-"));
  const root = join(home, "plugin-state", "kontor", "capacity-history-v1");
  mkdirSync(root, { recursive: true, mode: 0o700 });
  file = join(root, "records.json");
});
afterEach(() => rmSync(home, { recursive: true, force: true }));
const write = (value: unknown) => writeFileSync(file, JSON.stringify(value), { mode: 0o600 });
async function read(host = hostId) {
  const input = { hostId: host, range };
  const data = await createCapacityHistory({ home, now: () => Date.parse(at(1600)) }).read(input);
  return readTimeline.output.parse({ ...input, agentId: null, status: "ok", data });
}
it("reads actual private host records through the production history path and presents all four facts", async () => {
  write(records);
  const result = await read();
  expect(result.status).toBe("ok");
  if (result.status !== "ok") throw new Error("Missing history");
  expect(JSON.stringify(result)).not.toMatch(/internal-chat|internal-request|invoice/);
  const facts = result.data.facts;
  expect(facts?.usage).toHaveLength(1);
  const shown = reportedFacts(facts, {start:Date.parse(at(0)),end:Date.parse(at(1440)),keys:[account],filtered:true,intervals:[]});
  expect(shown.delay).toBe(600000);
  expect(shown.roles).toEqual([{role:"Keeper",tokens:200,percent:100}]);
  expect(shown.charges.map(row=>[row.kind,row.currency,row.minor])).toEqual([["subscription","EUR",7000],["metered","USD",150]]);
  expect(shown.outages).toHaveLength(1);
  expect(await read("other")).toMatchObject({status:"ok",data:{recordState:"unavailable"}});
});
it("isolates missing and corrupt inputs without breaking quota history or leaking diagnostics", async () => {
  expect(await read()).toMatchObject({status:"ok",data:{recordState:"absent"}});
  for (const invalid of [
    { ...records, asOf: at(1700) },
    { ...records, usage: [{...records.usage[0],role:"private name"}] },
    { ...records, charges: [{ ...records.charges[0], currency:"ZZZ" }] },
    { ...records, charges: [{ ...records.charges[0], minor:-10 }] },
    { ...records, usage: [...records.usage,{ ...records.usage[0],at:at(-1),tokens:1 }] },
    { ...records, outages:[{ ...records.outages[0],provider:"private name" }] },
    { ...records, usage: Array(4097).fill(records.usage[0]) },
  ]) {
    write(invalid);
    const result = await read();
    expect(result).toMatchObject({status:"ok",data:{recordState:"unavailable"}});
    expect(JSON.stringify(result)).not.toMatch(/private name|internal-chat|invoice/);
  }
});
it.each(["world-readable","link","symlink"])("rejects non-private %s input", async mode => {
  if (mode === "symlink") {
    writeFileSync(file + ".other", JSON.stringify(records), {mode:0o600});
    symlinkSync(file + ".other",file);
  } else {
    write(records);
    if (mode === "link") linkSync(file,file + ".other");
    else chmodSync(file,0o644);
  }
  expect(await read()).toMatchObject({status:"ok",data:{recordState:"unavailable"}});
});

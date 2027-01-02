"""Run the native bridge against the qualified formatter and a fully local fake transport."""

import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from copy import deepcopy
from unittest.mock import patch

sys.path.insert(
    0, str(Path(__file__).resolve().parents[2] / "workflow/skills/epic-orchestration/scripts")
)
import test_fleet_dispatch as fixture  # noqa: E402
from kontor_fleet import dispatch as d, watcher  # noqa: E402

REAL_CHECK_OUTPUT = subprocess.check_output

# No connection to a running host or real provider. The SDK client and daemon
# discovery modules are fixtures. Only the installed pure handoff formatter is shared.
CLIENT = r"""
import fs from "node:fs";
const load=()=>JSON.parse(fs.readFileSync("page.json","utf8"));
export function createHostClient(){
 return {
  connect:async()=>{},close:async()=>{},
  getLastServerInfoMessage:()=>({serverId:load().host??"host",features:{
    providerSwitching:true,agentMessageProvenance:true,agentMessageQueue:true
  }}),
  fetchAgentTimeline:async()=>load().page,
  fetchAgent:async(options)=>{
    const doc=load(), id=options?.agentId;
    return {agent:(doc.agents && id && doc.agents[id]) || doc.agent};
  },
  listAgentQueue:async()=>{
    const {queue,held}=load();
    fs.writeFileSync("queue-read","");
    return {held:held??false,items:queue};
  },
  listPlugins:async()=>load().plugin?[load().plugin]:[],
  invokePluginRpc:async(id,method,input)=>{
    if(id!=="zerosub" || JSON.stringify(input)!=="{}") throw Error();
    const doc=load();
    if(method==="zerosub.state") return doc.pool;
    if(method==="settings.preferences.read"){
      fs.appendFileSync("preference-reads",".");
      if(doc.preferencesUnreadable) throw Error("unreadable");
      return {status:"ready",values:{forkOtherProvider:doc.forkOtherProvider??false}};
    }
    throw Error();
  },
  sendAgentMessage:async(id,text,options)=>{
    const reserved=fs.existsSync("reserved");
    fs.appendFileSync("requests",JSON.stringify({id,text,options,reserved})+"\n");
    if(load().loseAck) throw Error("lost acknowledgement");
    return {deliveryStatus:"queued",messageId:options.messageId,activeTurnBehavior:"queue"};
  },
  switchAgentProvider:async(id,options)=>{
    fs.appendFileSync("switch-calls",".");
    const {buildProviderSwitchHandoff}=await import("../../../formatter.js");
    const {page,agent}=load();
    const {summary,attachment}=buildProviderSwitchHandoff({rows:page.entries,hasOlder:false,
        fromProvider:agent.provider,toProvider:options.provider,agentTitle:agent.title,cwd:agent.cwd});
    fs.writeFileSync("sent.json",JSON.stringify({id,options,summary,blocks:[attachment.text,options.text]}),{flag:"wx"});
    throw Error("lost acknowledgement");
  }
 };
}
"""
SDK = r"""
import fs from "node:fs";
const data=()=>JSON.parse(fs.readFileSync("observed.json","utf8"));
export const getSessionInfo=async()=>({sessionId:data().sid,cwd:"/work"});
export const getSessionMessages=async()=>{
 fs.appendFileSync("provider-reads",".");
 const first=fs.readFileSync("provider-reads","utf8")===".";
 if (first && data().lag==="empty") return [];
 return [
   {type:"user",session_id:data().sid,uuid:!first && data().lag==="rotation"?"other":"native-message",
    message:{role:"user",content:data().blocks.map(text=>({type:"text",text}))}},
   {type:"assistant",session_id:data().sid,
    message:{role:"assistant",model:data().model,content:[{type:"text",text:"done"}]}}
 ].slice(0,data().inputOnly || (first && data().lag) ? 1 : 2);
};
"""

FILES = """
export const readDaemonInstance=async()=>({serverId:"host",listen:"127.0.0.1:1"});
export const resolvePaseoHome=()=>".";
export const readLocalCredentialForTarget=()=>undefined;
export const isSameDaemonInstance=()=>true;
"""


def fake_cli(test):
    folder = tempfile.TemporaryDirectory()
    test.addCleanup(folder.cleanup)
    root = Path(folder.name).resolve()
    env = patch.dict(os.environ, XDG_DATA_HOME=str(root), PASEO_HOST="")
    env.start()
    test.addCleanup(env.stop)
    cli = root / "paseo/qualified-runtime/current/source/packages/cli"
    for name, key, source in [("client", "node", CLIENT), ("server", "daemon-files", FILES)]:
        module = cli / "node_modules/@getpaseo" / name
        module.mkdir(parents=True)
        (module / "package.json").write_text(
            json.dumps({"type": "module", "exports": {"./" + key: "./fixture.js"}})
        )
        (module / "fixture.js").write_text(source)
    return cli


class OpenCodeReceipt(unittest.TestCase):
    def test_exact_first_input_and_destination_model(self):
        cli = fake_cli(self)
        # The fixture accepts only the two read operations on this synthetic
        # destination. It cannot send, create, enumerate or contact a service.
        tool = cli / "opencode"
        tool.write_text(
            "#!" + sys.executable + "\n" + r"""
import json, sys
from pathlib import Path
data = json.loads(Path("evidence.json").read_text())
sid = data["sid"]
if sys.argv[1:] == ["api", "session.get", "--param", "sessionID=" + sid]:
    print(json.dumps(data["info"]))
elif sys.argv[1:] == ["api", "GET", "/api/session/" + sid + "/message?limit=16&order=asc"]:
    print(json.dumps(data["page"]))
else:
    sys.exit(1)
"""
        )
        tool.chmod(0o700)
        script = d.continuation._PROVIDER_READ + r"""
import assert from "node:assert/strict";
import {writeFileSync} from "node:fs";
const sid="ses_00000000000000000000000000", cwd="/test";
const ref={id:"demo-flash", providerID:"vendor", variant:"max"};
const info={id:sid, location:{directory:cwd}, time:{created:1}, model:ref};
const input={type:"user", text:"context\ncontinue", id:"first"};
const answer={type:"assistant", id:"second", model:ref, content:[{type:"text",text:"ok"}]};
const request={sid,cwd,provider:"opencode",model:"vendor/demo-flash",effort:"max",blocks:["context","continue"]};
const proof=(data, overrides={}, cursor={}, args={})=>{
  writeFileSync("evidence.json", JSON.stringify({sid,info:{...info,...overrides},page:{data,cursor}}));
  return readProviderTurn({...request,...args});
};
const result=await proof([input,answer]);
assert.equal(result.model,request.model);
assert.equal(result.provider,request.provider);
assert.equal((await proof([input],{}, {},{running:true})).pendingTurn,result.turn);
for (const rows of [
  [input], [answer,input], [input,input,answer], [{...input,text:"continue"},answer],
  [{...input,files:["extra"]},answer], [input,{...answer,error:{}}],
  [input,{...answer,model:{...ref,variant:"low"}}],
  [input,{...answer,model:{...ref,providerID:"other"}}],
  [input,{...answer,content:[]}],
]) await assert.rejects(proof(rows));
for(const change of [{id:"other"},{parentID:"child"},{fork:{}},{revert:{}},
  {location:{directory:"elsewhere"}},{time:{archived:3}}])
  await assert.rejects(proof([input,answer],change));
await assert.rejects(proof([input,answer],{},{previous:"older"}));
await assert.rejects(proof([input,answer],{},{},{sid:"ses_../../other"}));
"""
        subprocess.run(
            [shutil.which("node"), "--input-type=module", "-"], input=script,
            text=True, cwd=cli, check=True, timeout=20,
            env={**os.environ, "PATH": str(cli)},
        )


CLAUDE_LIMIT_TEXTS = (
    "You've hit your org's monthly spend limit · run /usage-credits to raise it, or visit "
    "https://claude.ai/admin-settings/usage · your 5-hour limit resets 6:30am (Europe/Oslo)",
    "You've hit your monthly spend limit",
    "You've hit your 5-hour limit · resets 2:10am (Europe/Oslo)",
    "You're out of usage credits",
)
CODEX_LIMIT_TEXTS = (
    "You've hit your usage limit",
    "Your workspace is out of credits",
)
SAVED_MODEL_GONE = (
    "The saved OpenCode model is no longer in this host's catalog. "
    "Pick one in ZeroSub's settings."
)


class QuotaNotices(unittest.TestCase):
    def test_idle_claude_waits_for_plugin_evidence(self):
        for text in (
            "You’ve hit your usage limit · resets 4pm",
            "You've hit your Opus limit · resets 4pm",
            "Claude AI usage limit reached|1893400000",
            "\n\n---\n\nYou've hit your weekly limit · resets 4pm",
            "You've reached your Sonnet 4.6 limit.",
        ):
            with self.subTest(text=text):
                row = dict(type="assistant_message", text=text)
                self.assertTrue(d.continuation.quota_notice("claude", "idle", row))
                self.assertFalse(d.continuation.quota_notice("codex", "idle", row))
                self.assertIsNone(d.continuation.trigger(dict(goal_id="test"), "idle", [row]))
                self.assertIsNone(
                    d.continuation.trigger(dict(goal_id="test"), "idle", [row], pool="claude")
                )

    def test_zero_sub_limit_texts_with_and_without_the_code_line(self):
        cases = (
            ("claude", CLAUDE_LIMIT_TEXTS, (("idle", ""), ("error", "[System Error] "))),
            ("codex", CODEX_LIMIT_TEXTS, (("error", "[System Error] "),)),
        )
        for provider, texts, states in cases:
            for text in texts:
                for status, prefix in states:
                    for code in (False, True):
                        with self.subTest(
                            provider=provider, text=text, status=status, code=code
                        ):
                            row_text = prefix + text
                            if code:
                                row_text += "\n\ncode: rate_limit"
                            row = dict(type="assistant_message", text=row_text)
                            self.assertTrue(
                                d.continuation.quota_notice(provider, status, row)
                            )
                            if status == "idle":
                                other = "codex" if provider == "claude" else "claude"
                                self.assertFalse(
                                    d.continuation.quota_notice(other, "idle", row)
                                )
                            quoted = dict(
                                type="assistant_message",
                                text=prefix + "The reply quotes it: " + text
                                + ("\n\ncode: rate_limit" if code else ""),
                            )
                            self.assertFalse(
                                d.continuation.quota_notice(provider, status, quoted)
                            )

    def test_additional_anchored_limit_texts(self):
        claude_texts = (
            "API Error: Request rejected (429) · This request would exceed your "
            "account's monthly spend limit",
            "You've hit your monthly spend limit\nRun /usage-credits to continue.",
            "You've hit your org's monthly usage limit\nAsk your admin",
            "You've hit your org's monthly spend limit\nAsk your admin",
            "You've hit your usage limit\nresets 6pm",
            "You've hit your weekly limit\nresets 6pm",
        )
        for text in claude_texts:
            for status, prefix in (("idle", ""), ("error", "[System Error] ")):
                for code in (False, True):
                    with self.subTest(text=text, status=status, code=code):
                        row_text = prefix + text
                        if code:
                            row_text += "\n\ncode: rate_limit"
                        row = dict(type="assistant_message", text=row_text)
                        self.assertTrue(
                            d.continuation.quota_notice("claude", status, row)
                        )
                        self.assertFalse(
                            d.continuation.quota_notice(
                                "claude",
                                status,
                                dict(
                                    type="assistant_message",
                                    text=prefix + "The reply quotes it: " + text,
                                ),
                            )
                        )
        for text in (
            '{"error":{"type":"usage_limit_reached"}}',
        ):
            row = dict(
                type="assistant_message",
                text="[System Error] " + text + "\n\ncode: rate_limit",
            )
            with self.subTest(text=text):
                self.assertTrue(d.continuation.quota_notice("codex", "error", row))
                self.assertFalse(
                    d.continuation.quota_notice(
                        "codex",
                        "error",
                        dict(
                            type="assistant_message",
                            text="[System Error] The reply quotes " + text + ".",
                        ),
                    )
                )
        for text in (
            "API Error: Request rejected (429) · This request would exceed your "
            "account's monthly spend limit line in this file.",
            "You've hit your monthly spend limit line in this file.",
            "I saw the text: You've hit your monthly spend limit\nand fixed it",
        ):
            with self.subTest(text=text):
                self.assertFalse(
                    d.continuation.quota_notice(
                        "claude", "idle", dict(type="assistant_message", text=text)
                    )
                )

    def test_limit_trigger_ignores_finished_commands_but_refuses_running(self):
        fields = dict(goal_id="test", brief="test")
        failed = dict(
            type="tool_call",
            callId="grep",
            name="shell",
            status="failed",
            error={"message": "Command exited with code 1"},
            detail=dict(
                type="shell", command="grep -rn absent .", cwd="/work", exitCode=1, output=""
            ),
        )
        completed = dict(type="tool_call", callId="read", name="Read", status="completed")
        row = dict(
            type="assistant_message",
            text="[System Error] "
            + CLAUDE_LIMIT_TEXTS[0]
            + "\n\ncode: rate_limit",
        )
        plugin = dict(type="plugin", pluginId="zerosub", kind="zerosub-switch")
        self.assertEqual(
            d.continuation.trigger(fields, "error", [failed, completed, row, plugin], pool="claude"),
            "pool_exhausted",
        )
        running = dict(failed, callId="running", status="running")
        self.assertIsNone(
            d.continuation.trigger(fields, "error", [running, completed, row, plugin], pool="claude")
        )
        pending = dict(failed, callId="pending", status="pending")
        self.assertIsNone(
            d.continuation.trigger(fields, "error", [pending, row, plugin], pool="claude")
        )
        # Unknown errors and crashes keep the old refusal on a failed command.
        unknown = dict(type="assistant_message", text="[System Error] Something went wrong")
        self.assertIsNone(
            d.continuation.trigger(fields, "error", [failed, unknown, plugin], pool="claude")
        )

    def test_prose_and_warnings_do_not_imply_a_refusal(self):
        for text in (
            "You’ve used 80% of your usage limit",
            "You've hit your GitHub API rate limit.",
            "You've hit your usage limit line in this file.",
            "Claude AI usage limit reached|example",
            "The message says: You've hit your limit.",
        ):
            with self.subTest(text=text):
                self.assertFalse(
                    d.continuation.quota_notice(
                        "claude", "idle", dict(type="assistant_message", text=text)
                    )
                )
        for text in (
            "The reply quotes it: Claude AI usage limit reached|1893400000",
            "Claude AI usage limit reached|1893400000 is quoted here",
        ):
            with self.subTest(text=text):
                self.assertFalse(
                    d.continuation.quota_notice(
                        "claude", "idle", dict(type="assistant_message", text=text)
                    )
                )
        self.assertTrue(
            d.continuation.quota_notice(
                "claude",
                "idle",
                dict(type="assistant_message", text="Claude AI usage limit reached|1893400000"),
            )
        )
        for text in (
            '"type":"usage_limit_reached"',
            '{"type":"usage_limit_reached"}',
            '{"type":"usage_limit_reached","code":"usage_limit_reached",'
            '"message":"You\'ve hit your usage limit. Try again at 9:00 PM.",'
            '"plan_type":"pro","resets_at":1900000000,"limit_window_minutes":300}',
        ):
            with self.subTest(text=text):
                self.assertTrue(
                    d.continuation.quota_notice(
                        "codex",
                        "error",
                        dict(type="assistant_message", text="[System Error] " + text),
                    )
                )
        for text in (
            'The reply quotes "type":"usage_limit_reached".',
            '{"type":"usage_limit_reached"} is quoted here.',
            'The reply quotes {"type":"usage_limit_reached","code":"usage_limit_reached"}.',
        ):
            with self.subTest(text=text):
                self.assertFalse(
                    d.continuation.quota_notice(
                        "codex",
                        "error",
                        dict(type="assistant_message", text="[System Error] " + text),
                    )
                )


@unittest.skipUnless(shutil.which("node"), "needs Node for the qualified client bridge")
class NativeResume(unittest.TestCase):
    def setUp(self):
        self.cli = fake_cli(self)
        os.environ.pop("PASEO_AGENT_ID", None)
        self.place = dict(cwd="/work", workspace_id="workspace")
        self.attempt = dict(
            agent_id="agent",
            accepted_id="original",
            provider="codex",
            model="source",
            mode="auto-review",
            effort="xhigh",
        )
        self.agent = dict(
            id="agent",
            title="Task",
            provider="codex",
            model="source",
            status="idle",
            currentModeId="auto-review",
            effectiveThinkingOptionId="xhigh",
            cwd="/work",
            workspaceId="workspace",
            pendingPermissions=[],
            waitingOn=0,
            persistence=dict(sessionId="session"),
            runtimeInfo=dict(sessionId="session"),
        )
        self.rows = []
        self.page = dict(
            agentId="agent", epoch="generation", activeSegmentStartSeq=0, entries=self.rows
        )
        self.host = dict(agent=self.agent, page=self.page, queue=[])
        self.add("started", "user_message", messageId="original", text="Finish the draft")
        marker = "KONTOR_CHECKPOINT draft"
        self.add("started", "assistant_message", text=marker)
        self.session = d.guidance._hash(["host", "agent", "session", "generation", 0])
        self.resume = dict(
            id="62b5b1e1-ad2a-4479-98c8-999cb2eef45a",
            session=self.session,
            prior_input="original",
            last=d._sha(marker),
            error=None,
            expiry=4102444800000,
        )
        self.text = d.continuation.instruction({"message_id": "original"}, "nonce")
        self.record = dict(
            resume=self.resume,
            nonce="nonce",
            seq=2,
            prompt_hash=d._sha(self.text),
            reason="checkpoint",
        )
        self.requests = self.cli / "requests"
        self.reserved = self.cli / "reserved"

    def add(self, turn, kind, **item):
        seq = len(self.rows) + 1
        self.rows.append(
            dict(
                provider="codex",
                seqStart=seq,
                seqEnd=seq,
                turnId=turn,
                item=dict(type=kind, **item),
            )
        )

    def call(self, reserve=None):
        (self.cli / "page.json").write_text(json.dumps(self.host))
        return d.continuation.native_resume(
            self.attempt, self.place, "Task", self.record, reserve=reserve
        )

    def reserve(self):
        self.assertTrue((self.cli / "queue-read").exists())
        self.assertFalse(self.requests.exists())
        self.reserved.touch(exist_ok=False)

    def assert_sent_once(self):
        options = dict(messageId=self.resume["id"], activeTurnBehavior="queue")
        if parent := os.environ.get("PASEO_AGENT_ID"):
            options["sourceAgentId"] = parent
        self.assertEqual(
            [json.loads(line) for line in self.requests.read_text().splitlines()],
            [dict(id="agent", text=self.text, options=options, reserved=True)],
        )

    def accepted(self):
        self.add("continued", "user_message", messageId=self.resume["id"], text=self.text)
        self.add("continued", "assistant_message", text="Completed")

    def test_overlapping_projected_tools_preserve_input_and_reply_boundaries(self):
        self.rows[-1].update(seqStart=6, seqEnd=6)
        self.record["seq"] = 6
        for start in (2, 3):
            self.rows.insert(start - 1, dict(seqStart=start, seqEnd=start + 2, item={"type": "tool_call"}))
        self.call(self.reserve)
        self.assert_sent_once()

    def test_final_read_after_gate_refuses_new_permission_without_sending(self):
        def reserve():
            self.reserve()
            self.agent["pendingPermissions"] = [{"id": "new"}]
            (self.cli / "page.json").write_text(json.dumps(self.host))

        self.assertEqual(self.call(reserve), {"withheld": True})
        self.assertTrue(self.reserved.exists())
        self.assertFalse(self.requests.exists())

    def test_caller_loss_during_final_native_read_withholds_resume(self):
        def confirm():
            raise ValueError("Caller gone")

        self.assertEqual(self.call(lambda: confirm), {"withheld": True})
        self.assertFalse(self.requests.exists())

    def test_lost_ack_reconciles_the_same_reserved_turn_after_expiry(self):
        self.host["loseAck"] = True
        self.assertEqual(self.call(self.reserve), {})
        self.assert_sent_once()
        with self.assertRaises(ValueError):
            self.call()
        self.resume["expiry"] = 1
        self.accepted()
        for _ in range(2):
            self.assertEqual(
                self.call(), dict(first=3, turn=d._sha("continued"), session=self.session)
            )
        self.assert_sent_once()

    def test_legacy_lead_switch_across_projected_page_boundary(self):
        # The SDK can fold the completion of a tool on the next page into its earlier row.
        sdk = self.cli / "node_modules/@getpaseo/client/fixture.js"
        sdk.write_text(sdk.read_text().replace("async()=>load().page,",
                                               "async(id,opts)=>load()[opts.direction],"))
        a = self.agent
        a.update(provider="claude", model="newer", createdAt="2027-01-01T12:00:00Z")
        for part in ("persistence", "runtimeInfo"):
            a[part].update(provider="claude", sessionId="new")
        old = d.guidance._hash(["host", "agent", "first", a["workspaceId"], a["cwd"], "codex", "old"])

        def row(item, *numbers):
            return dict(seqStart=numbers[0], seqEnd=numbers[-1], item=item,
                        sourceSeqRanges=[dict(startSeq=n, endSeq=n) for n in numbers])

        first = row(dict(type="provider_switch", fromProvider="codex", fromModel="old", fromSessionId="first",
                         toProvider="opencode", toModel="m", toSessionId="middle"), 1)
        second = row(dict(type="provider_switch", fromProvider="opencode", fromModel="m2", fromSessionId="middle",
                          toProvider="claude", toModel="new", toSessionId=None), 2)
        tool = row(dict(type="tool_call"), 3, 5)
        common = dict(agentId="agent", agent=a, epoch="epoch", activeSegmentStartSeq=2, projection="projected",
                      retirements=[], error=None, reset=False, gap=False, staleCursor=False,
                      window=dict(minSeq=1, maxSeq=6, nextSeq=7))
        tail = dict(common, entries=[row(dict(type="tool_call"), 4), row(dict(type="tool_call"), 6)],
                    direction="tail", hasOlder=True, hasNewer=False, startCursor=dict(epoch="epoch", seq=4))
        before = dict(common, entries=[first, second, tool], direction="before", hasOlder=False, hasNewer=True)

        def read():
            (self.cli / "page.json").write_text(json.dumps(dict(agent=a, tail=tail, before=before)))
            return d.supervision.parent_identity("agent", old)

        self.assertEqual(read(), old)
        for target, change in ((before, dict(epoch="other")), (first["item"], dict(toSessionId="foreign")),
                               (first, dict(rejected=True)), (tool, dict(sourceSeqRanges=tool["sourceSeqRanges"][:1])),
                               (a, dict(cwd="/elsewhere")), (a, dict(parentAgentId="foreign"))):
            with self.subTest(change=change), patch.dict(target, change):
                self.assertNotEqual(read(), old)

    def test_parent_step_accepts_waiting_and_missing_runtime_session(self):
        def proof(agent):
            (self.cli / "page.json").write_text(
                json.dumps(dict(self.host, agent=agent))
            )
            return d.supervision.parent_identity("agent")

        base = proof(self.agent)
        self.assertEqual(len(base), 64)
        self.assertEqual(proof(dict(self.agent, waitingOn=1)), base)
        self.assertEqual(proof(dict(self.agent, status="error")), base)
        no_runtime = dict(self.agent)
        no_runtime.pop("runtimeInfo")
        self.assertEqual(proof(no_runtime), base)
        for runtime in (None, {}, {"sessionId": None}):
            with self.subTest(runtime=runtime):
                self.assertEqual(proof(dict(self.agent, runtimeInfo=runtime)), base)
        no_persistence = dict(self.agent)
        no_persistence.pop("persistence")
        for agent in (
            dict(self.agent, runtimeInfo={"sessionId": "other"}),
            dict(self.agent, runtimeInfo={"sessionId": ""}),
            no_persistence,
            dict(self.agent, persistence={}),
            dict(self.agent, persistence={"sessionId": ""}),
            dict(self.agent, persistence={"sessionId": " "}),
            dict(self.agent, archivedAt="2024-01-01T00:00:00Z"),
            dict(self.agent, status="closed"),
            dict(self.agent, pendingPermissions=[{"id": "permission"}]),
        ):
            with self.subTest(agent=agent):
                with self.assertRaises(ValueError):
                    proof(agent)

    def test_transport_failure_uses_the_real_parent_and_preserves_the_input(self):
        error = "Connection reset by peer"
        self.agent.update(status="error", lastError=error)
        last = "[System Error] " + error
        self.rows[-1].update(turnId=None, item=dict(type="assistant_message", text=last))
        self.resume.update(last=d._sha(last), error=d._sha(error))
        self.record.update(reason="transport")
        with patch.dict(self.agent, lastError="different failure"):
            with self.assertRaises(ValueError):
                self.call(self.reserve)
            self.assertFalse(self.reserved.exists())
            self.assertFalse(self.requests.exists())
        with patch.dict(os.environ, PASEO_AGENT_ID="parent"):
            self.assertEqual(self.call(self.reserve), {})
            self.assert_sent_once()

    def test_declined_reservation_sends_nothing(self):
        def decline():
            self.reserve()
            raise ValueError("assignment changed")

        with self.assertRaises(ValueError):
            self.call(decline)
        self.assertTrue(self.reserved.exists())
        self.assertFalse(self.requests.exists())

    def test_timeout_reconnects_only_for_an_unissued_read_on_the_same_host(self):
        modules = self.cli / "node_modules/@getpaseo"
        daemon = modules / "server/fixture.js"
        (modules / "client/fixture.js").write_text(CLIENT.replace(
            "connect:async()=>{},",
            """
  helloRejection:load().reject ? {reason:"denied"} : null,
  getConnectionState:()=>({status:"disconnected",reason:"Connection timed out"}),
  connect:async()=>{
    fs.appendFileSync("connects", ".");
    if (load().always || fs.readFileSync("connects","utf8")===".") {
      const trace=arguments[1]?.trace;
      if (!load().noTrace && trace?.isEnabled())
        trace.beginSection("paseo.connection.state",{
          to:"disconnected",event:load().event??"CONNECT_TIMEOUT",reasonCode:"connect_timeout"
        });
      throw Error(load().problem??"Connection timed out");
    }
  },""",
        ))
        calls = self.cli / "connects"
        native = d.continuation
        ready = dict(self.attempt, ready_id="original")
        for scenario, changes, count in [
            ("restored", {}, 2),
            ("timeout twice", {"always": True}, 2),
            ("rejected", {"reject": True}, 1),
            ("other error", {"problem": "denied", "event": "TRANSPORT_ERROR"}, 1),
            ("close with timeout text", {"event": "TRANSPORT_CLOSE"}, 1),
            ("unknown cause", {"noTrace": True}, 1),
            ("replaced", {}, 1),
            ("send", {}, 1),
        ]:
            with self.subTest(scenario=scenario):
                calls.unlink(missing_ok=True)
                daemon.write_text(FILES.replace(
                    "isSameDaemonInstance=()=>true",
                    "isSameDaemonInstance=()=>" + json.dumps(scenario != "replaced"),
                ))
                if scenario == "send":
                    with self.assertRaises(ValueError):
                        self.call(self.reserve)
                else:
                    (self.cli / "page.json").write_text(json.dumps({**self.host, **changes}))
                    with patch.object(native, "snapshot", return_value=("checkout", d._sha(""))):
                        receipt = native.enroll(self.place, ready, self.rows[-1]["item"])
                    if scenario == "restored":
                        self.assertEqual((receipt["session"], receipt["seq"]), (self.session, 2))
                    else:
                        self.assertIsNone(receipt)
                self.assertEqual(calls.read_text(), "." * count)
                self.assertFalse(self.reserved.exists())
                self.assertFalse(self.requests.exists())

    def test_owner_socket_without_legacy_export_never_falls_back(self):
        modules = self.cli / "node_modules/@getpaseo"
        daemon = modules / "server/fixture.js"
        modern = FILES.replace("export const readLocalCredentialForTarget=()=>undefined;", "")
        client = modules / "client/fixture.js"
        client.write_text(CLIENT.replace(
            "function createHostClient(){",
            """function createHostClient(target, options){
  fs.appendFileSync("targets", target+"\\n");
  if (target!=="/owner.sock" || "localCredential" in options) throw Error();
""",
        ))
        for endpoint in (None, "relative", "/unavailable.sock", "/owner.sock"):
            daemon.write_text(modern.replace(
                'serverId:"host"', 'serverId:"host",ownerEndpoint:' + json.dumps(endpoint)
            ))
            if endpoint == "/owner.sock":
                self.call(self.reserve)
            else:
                with self.assertRaises(ValueError):
                    self.call(self.reserve)
                self.assertFalse(self.reserved.exists())
                self.assertFalse(self.requests.exists())
        self.assertEqual((self.cli / "targets").read_text().splitlines(), [
            "/unavailable.sock", "/owner.sock",
        ])
        self.assert_sent_once()

    def test_gated_send_disables_liveness_heartbeat_but_read_keeps_it(self):
        modules = self.cli / "node_modules/@getpaseo"
        client = modules / "client/fixture.js"
        client.write_text(CLIENT.replace(
            "export function createHostClient(){",
            """export function createHostClient(target, options){
  fs.appendFileSync("options", JSON.stringify(
    Object.hasOwn(options,"livenessHeartbeat")
      ? {livenessHeartbeat:options.livenessHeartbeat} : {}
  )+"\\n");
""",
        ))
        self.assertEqual(self.call(self.reserve), {})
        d.continuation._native({"agent_id": "agent"}, {"step": "parent"})
        self.assertEqual(
            [json.loads(line) for line in (self.cli / "options").read_text().splitlines()],
            [{"livenessHeartbeat": False}, {}],
        )
        self.assert_sent_once()

    def test_invalid_preflight_neither_reserves_nor_sends(self):
        for target, change in (
            (self.host, dict(queue=[dict(id="queued")])),
            (self.host, dict(held=True)),
            (self.host, dict(host="replaced")),
            (self.page, dict(activeSegmentStartSeq=1)),
            (self.page, dict(epoch="replaced")),
            (self.page, dict(hasOlder=True)),
            (self.agent, dict(title="Another task")),
            (self.agent, dict(status="running")),
            (self.agent, dict(pendingPermissions=[dict(id="permission")])),
            (self.agent, dict(backgroundWork=dict(runningCount=1))),
            (self.agent, dict(nextTurnPending=True)),
            (self.agent, dict(activeTurn=dict(turnId="busy"))),
            (self.agent, dict(runtimeInfo=dict(sessionId="changed"))),
            (self.agent, dict(provider="claude")),
            (self.resume, dict(expiry=1)),
            (self.resume, dict(id="invalid")),
            (self.resume, dict(prior_input="other")),
            (self.record, dict(prompt_hash=d._sha("foreign"))),
            (self.rows[0], dict(turnId=None)),
            (self.rows[0], dict(provider="other")),
            (self.rows[1], dict(turnId=None)),
            (self.rows[1], dict(turnId="unrelated")),
            (self.rows[1], dict(provider="other")),
        ):
            with self.subTest(change=change), patch.dict(target, change):
                with self.assertRaises(ValueError):
                    self.call(self.reserve)
                self.assertFalse(self.reserved.exists())
                self.assertFalse(self.requests.exists())
        self.add("human", "user_message", messageId="stop", text="stop")
        self.add("human", "assistant_message", text="Stopped")
        with self.assertRaises(ValueError):
            self.call(self.reserve)
        self.assertFalse(self.reserved.exists())
        self.assertFalse(self.requests.exists())

    def test_unrelated_or_rejected_input_cannot_prove_a_continuation(self):
        self.accepted()
        for target, change in (
            (self.rows[2], dict(turnId=None)),
            (self.rows[2], dict(provider="other")),
            (self.rows[2], dict(seqStart=2)),
            (self.rows[2], dict(seqStart=20)),
            (self.rows[2], dict(rejected=True)),
            (self.rows[0], dict(rejected=True)),
            (self.rows[2], dict(seqEnd=4)),
            (self.rows[3], dict(turnId=None)),
            (self.rows[3], dict(turnId="")),
            (self.rows[2]["item"], dict(messageId="foreign")),
            (self.rows[2]["item"], dict(text="different continuation")),
            (self.rows[1]["item"], dict(text="different checkpoint")),
            (self.rows[1], dict(turnId=None)),
            (self.rows[1], dict(turnId="unrelated")),
            (self.rows[1], dict(provider="other")),
            (self.rows[3], dict(provider="other")),
            (self.rows[3], dict(turnId="foreign")),
            (self.rows[0]["item"], dict(messageId="other")),
            (self.page, dict(gap=True)),
            (self.page, dict(agentId="other")),
            (self.page, dict(activeSegmentStartSeq=3)),
            (self.host, dict(queue=[dict(id=self.resume["id"])])),
            (self.resume, dict(session=d._sha("other"))),
            (self.record, dict(seq=1)),
        ):
            with self.subTest(change=change), patch.dict(target, change):
                with self.assertRaises(ValueError):
                    self.call()
        with patch.dict(self.rows[2], turnId="started"), patch.dict(self.rows[3], turnId="started"):
            with self.assertRaises(ValueError):
                self.call()
        self.accepted()
        with self.assertRaises(ValueError):
            self.call()
        self.assertFalse(self.requests.exists())

    PARENT = "00000000-0000-4000-8000-000000000241"
    PROBE = "00000000-0000-4000-8000-000000000242"
    WORK = "00000000-0000-4000-8000-000000000243"
    LATER = "00000000-0000-4000-8000-000000000245"
    RESUME_ID = "62b5b1e1-ad2a-4479-98c8-999cb2eef45a"

    def parent_page(self, *, later_sender=None, later_kind="peer"):
        self.rows.clear()
        self.attempt.update(
            accepted_id=self.WORK,
            ready_id=self.PROBE,
            parent_input=dict(owner=self.PARENT, id=self.WORK),
        )
        self.agent["labels"] = {"paseo.parent-agent-id": self.PARENT}
        self.page["agent"] = self.agent
        error = "[System Error] Connection reset by peer"

        def delivery(sender, text, identity):
            return dict(
                name="agent_message",
                callId="paseo-agent-message:" + identity,
                status="completed",
                error=None,
                agentMessage=dict(event="message", sender=dict(id=sender), text=text),
            )

        self.add("probe-turn", "tool_call", **delivery(self.PARENT, "probe", self.PROBE))
        self.add("probe-turn", "assistant_message", text="READY")
        self.add(
            "work-turn", "tool_call", **delivery(self.PARENT, "Finish the draft", self.WORK)
        )
        self.add(None, "assistant_message", text=error)
        self.text = d.continuation.instruction(
            {"message_id": self.WORK}, "nonce", lead_follow=True
        )
        self.add(
            "resumed-turn", "user_message", messageId=self.RESUME_ID, text=self.text
        )
        sender = later_sender or self.PARENT
        if later_kind == "peer":
            later = delivery(sender, "Also update the docs", self.LATER)
            self.add("later-turn", "tool_call", **later)
        else:
            self.add(
                "later-turn",
                "user_message",
                messageId=self.LATER,
                text="Also update the docs",
            )
        self.add("later-turn", "assistant_message", text="Completed")
        self.resume = dict(
            id=self.RESUME_ID,
            session=self.session,
            prior_input=self.WORK,
            last=d._sha(error),
            error=d._sha("Connection reset by peer"),
            expiry=4102444800000,
        )
        self.record = dict(
            resume=self.resume,
            nonce="nonce",
            seq=4,
            prompt_hash=d._sha(self.text),
            reason="transport",
            lead_follow=True,
        )

    def test_resume_proof_with_later_lead_message(self):
        self.parent_page()
        self.assertEqual(
            self.call(),
            dict(first=5, turn=d._sha("resumed-turn"), session=self.session),
        )

    def test_resume_proof_refuses_later_message_from_another_sender(self):
        for kind, sender in (("peer", "00000000-0000-4000-8000-000000000299"), ("person", None)):
            with self.subTest(kind=kind):
                self.parent_page(later_sender=sender, later_kind="peer" if kind == "peer" else "person")
                with self.assertRaises(ValueError):
                    self.call()


@unittest.skipUnless(shutil.which("node"), "needs Node for the qualified client bridge")
class TransportReplay(unittest.TestCase):
    def test_timeout_after_own_commit_resumes_once_and_refuses_unknown_cases(self):
        cli = fake_cli(self)
        os.environ.pop("PASEO_AGENT_ID", None)
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        repo = Path(temp.name).resolve()

        def git(*args):
            return subprocess.check_output(["git", "-C", str(repo), *args]).decode().strip()

        def commit(message):
            subprocess.check_output(
                [
                    "git", "-C", str(repo),
                    "-c", "user.name=Test",
                    "-c", "user.email=test@example.org",
                    "commit", "--no-gpg-sign", "-qm", message,
                ]
            )
            return git("rev-parse", "HEAD")

        git("init", "-q", "-b", "test")
        (repo / "base.txt").write_text("base\n")
        git("add", "--", "base.txt")
        base_commit = commit("Base")
        place = dict(cwd=str(repo), workspace_id="workspace")
        place_entry = dict(place, commit=base_commit)
        attempt = dict(
            agent_id="agent",
            accepted_id="original",
            provider="opencode",
            model="source",
            mode="build",
            effort="max",
        )
        error_text = "[System Error] The operation timed out.\n\ncode: unknown"
        rows = [
            dict(
                seqStart=1,
                seqEnd=1,
                turnId="original-turn",
                provider="opencode",
                timestamp="2026-12-24T12:20:00.000Z",
                item=dict(
                    type="user_message",
                    messageId="original",
                    text="Finish the task",
                ),
            ),
            dict(
                seqStart=2,
                seqEnd=2,
                turnId=None,
                provider="opencode",
                timestamp="2026-12-24T12:26:00.000Z",
                item=dict(type="assistant_message", text=error_text),
            ),
        ]
        agent = dict(
            id="agent",
            title="Task",
            provider="opencode",
            model="source",
            currentModeId="build",
            effectiveThinkingOptionId="max",
            status="error",
            lastError="The operation timed out.",
            cwd=str(repo),
            workspaceId="workspace",
            pendingPermissions=[],
            waitingOn=0,
            runtimeInfo={"sessionId": "opencode-session"},
            persistence={"sessionId": "opencode-session"},
        )
        page = dict(
            agentId="agent",
            epoch="generation",
            activeSegmentStartSeq=0,
            entries=rows,
        )
        host = dict(page=page, agent=agent, queue=[])
        (cli / "page.json").write_text(json.dumps(host))
        anchor, initial = d.continuation.snapshot(place_entry)
        self.assertEqual(initial, d._sha(""))
        (repo / "work.py").write_text("one\n")
        git("add", "--", "work.py")
        worker_head = commit("Worker change")
        self.assertNotEqual(worker_head, base_commit)
        with self.assertRaisesRegex(ValueError, "Checkout or branch changed"):
            d.continuation.snapshot(place_entry)
        committed_anchor, committed_work = d.continuation.snapshot(
            place_entry, allow_descendant=True
        )
        self.assertEqual(committed_anchor, anchor)
        self.assertNotEqual(committed_work, initial)
        git("checkout", "-q", "-b", "other")
        with self.assertRaisesRegex(ValueError, "Checkout identity changed"):
            d._guard_work(
                place_entry,
                attempt,
                {"placement_unchanged": True},
                [],
                {"checkout": anchor, "attempts": []},
                allow_descendant=True,
            )
        git("checkout", "-q", "test")
        session_id, seq = d.continuation.session(
            place_entry, attempt, "error", rows[-1]["item"], "original"
        )
        self.assertEqual(seq, 2)
        mapped = [
            dict(type="user_message", messageId="original", text="Finish the task"),
            rows[-1]["item"],
        ]
        self.assertEqual(
            d._guard_work(
                place_entry,
                attempt,
                {"placement_unchanged": True, "Status": "error"},
                mapped,
                {"checkout": anchor, "session": session_id, "seq": 1, "attempts": []},
                allow_descendant=True,
            ),
            (committed_work, 2),
        )
        with self.assertRaisesRegex(ValueError, "Checkout or branch changed"):
            d._guard_work(
                place_entry,
                attempt,
                {"placement_unchanged": True, "Status": "error"},
                mapped,
                {"checkout": anchor, "session": session_id, "seq": 1, "attempts": []},
            )
        fields = dict(goal_id="goal", brief="Task")
        self.assertEqual(
            d.continuation.trigger(fields, "error", [rows[-1]["item"]], provider="opencode"),
            "transport",
        )
        self.assertIsNone(
            d.continuation.trigger(fields, "error", [rows[-1]["item"]], provider="codex")
        )
        unknown = dict(
            rows[-1]["item"],
            text="[System Error] The operation timed out. Please retry.\n\ncode: unknown",
        )
        self.assertIsNone(
            d.continuation.trigger(fields, "error", [unknown], provider="opencode")
        )
        other = dict(
            rows[-1]["item"], text="[System Error] Unknown backend failure.\n\ncode: unknown"
        )
        self.assertIsNone(
            d.continuation.trigger(fields, "error", [other], provider="opencode")
        )
        nonce = "resume-" + "a" * 32
        message = d.continuation.instruction({"message_id": "original"}, nonce)
        resume_id = "62b5b1e1-ad2a-4479-98c8-999cb2eef45a"
        record = dict(
            nonce=nonce,
            reason="transport",
            prompt_hash=d._sha(message),
            seq=seq,
            offset=3,
            resume=dict(
                id=resume_id,
                prior_input="original",
                last=d._sha(error_text),
                error=d._sha(d.continuation.error_text(error_text)),
                session=session_id,
                expiry=4102444800000,
            ),
        )
        reserved = cli / "reserved"
        requests = cli / "requests"

        def reserve():
            self.assertTrue((cli / "queue-read").exists())
            self.assertFalse(requests.exists())
            reserved.touch(exist_ok=False)

        self.assertEqual(
            d.continuation.native_resume(attempt, place_entry, "Task", record, reserve=reserve),
            {},
        )
        self.assertTrue(reserved.exists())
        sent = [json.loads(line) for line in requests.read_text().splitlines()]
        self.assertEqual(len(sent), 1)
        self.assertEqual(sent[0]["id"], "agent")
        self.assertEqual(sent[0]["text"], message)
        self.assertEqual(
            sent[0]["options"],
            dict(messageId=resume_id, activeTurnBehavior="queue"),
        )
        self.assertTrue(sent[0]["reserved"])
        tree = git("rev-parse", "HEAD^{tree}")
        rewritten = subprocess.check_output(
            [
                "git", "-C", str(repo),
                "-c", "user.name=Test",
                "-c", "user.email=test@example.org",
                "commit-tree", tree, "-m", "Rewritten root",
            ]
        ).decode().strip()
        git("update-ref", "refs/heads/test", rewritten)
        with self.assertRaisesRegex(ValueError, "Checkout or branch changed"):
            d.continuation.snapshot(place_entry)
        with self.assertRaisesRegex(ValueError, "Checkout or branch changed"):
            d.continuation.snapshot(place_entry, allow_descendant=True)


@unittest.skipUnless(
    os.environ.get("PASEO_HANDOFF_FORMATTER") and shutil.which("node"),
    "needs the qualified Paseo formatter and Node",
)
class CommitRecovery(unittest.TestCase):
    """Real dispatch, real Git checkout and the real bridge against fake Paseo."""

    AGENT = "12345678-0000-0000-0000-000000000000"
    SESSION_ID = "source-session"
    PARENT = "00000000-0000-4000-8000-000000000241"
    PROBE = "00000000-0000-4000-8000-000000000242"
    CORRECTION = "00000000-0000-4000-8000-000000000244"
    LATER = "00000000-0000-4000-8000-000000000245"

    def start_world(self, source="opencode", *, lead=False):
        self.source = source
        self.lead = lead
        self.watch_grant = None
        owner = self.owner = fixture.Dispatch()
        owner.setUp()
        self.addCleanup(owner.doCleanups)
        real = patch.object(subprocess, "check_output", REAL_CHECK_OUTPUT)
        real.start()
        self.addCleanup(real.stop)
        cli = self.cli = fake_cli(self)
        native = Path(os.environ["PASEO_HANDOFF_FORMATTER"]).resolve(strict=True)
        formatter = (
            cli.parent / "server/dist/server/server/agent/provider-switch/handoff-context.js"
        )
        formatter.parent.mkdir(parents=True)
        formatter.symlink_to(native)
        (cli / "formatter.js").symlink_to(native)
        tool = cli / "opencode"
        tool.write_text(
            "#!" + sys.executable + "\n" + r"""
import json, sys
if sys.argv[1:] == ["api", "server.info"]:
    print(json.dumps({"version": "2.0.0"}))
else:
    sys.exit(1)
"""
        )
        tool.chmod(0o700)
        env = patch.dict(
            os.environ, PATH=str(cli) + os.pathsep + os.environ.get("PATH", "")
        )
        env.start()
        self.addCleanup(env.stop)
        repo = self.repo = owner.cwd
        shutil.rmtree(repo)
        origin = owner.root / "source-repo"
        origin.mkdir()
        self.git_at(origin, "init", "-q", "-b", "test")
        (origin / "base.txt").write_text("base\n")
        self.git_at(origin, "add", "--", "base.txt")
        self.git_at(
            origin, "-c", "user.name=Test", "-c", "user.email=test@example.org",
            "-c", "commit.gpgsign=false", "commit", "-qm", "Base",
        )
        self.git_at(origin, "worktree", "add", "-q", "-b", "task", str(repo))
        base = self.git("rev-parse", "HEAD")
        owner.placement["commit"] = base
        owner.place.write_text(json.dumps(owner.placement))
        owner.reject = False
        config = owner.root / "orchestration/tooling.yml"
        config.write_text(
            (
                "direct_delivery:\n  roles: {team/example/make: DEV}\n"
                "  modes: {claude: auto-review, codex: auto-review, opencode: build}\n"
                "  watch_bindings: [team/example/make]\n"
            )
            if lead
            else (
                "direct_delivery:\n  recovery_scope: fleet\n  slot_roles: {make: DEV}\n"
                "  modes: {claude: auto-review, codex: auto-review, opencode: build}\n"
            )
        )
        (owner.root / "orchestration/fleet.yml").write_text(
            "schema_version: 2\nbindings: {team/example/make: configured}\n"
        )
        owner.host.write_text(
            "provider_accounts:\n"
            "  one: {provider: claude, native_alias: claude}\n"
            "  two: {provider: codex, native_alias: codex}\n"
            "  three: {provider: opencode, native_alias: opencode}\n"
        )
        chain = {
            "claude": (("claude", "one"), ("codex", "two"), ("opencode", "three")),
            "codex": (("codex", "two"), ("claude", "one"), ("opencode", "three")),
            "opencode": (("opencode", "three"), ("claude", "one"), ("codex", "two")),
        }[source]
        self.session_hash = d.guidance._hash(
            ["host", self.AGENT, self.SESSION_ID, "epoch", 0]
        )
        self.seq = 2

        def resolve(path, host, binding, *, unavailable_accounts, excluded_vendors):
            for provider, account in chain:
                if account in unavailable_accounts:
                    continue
                return dict(
                    binding_key=binding,
                    provider=provider,
                    account=account,
                    model="a/b",
                    effort="high",
                    policy_hash=d._sha(
                        (owner.root / "orchestration/fleet.yml").read_text()
                    ),
                    host_hash=d._sha(owner.host.read_text()),
                    receipt={
                        "body": {
                            "selected_validity": {
                                "valid_until": owner.placement["expires_at"]
                            }
                        }
                    },
                )
            raise d.direct.DirectRouteError("No eligible route.")

        def session(place, attempt, status, last, input_id, pool=None):
            return self.session_hash, self.seq

        def enroll(place, attempt, last):
            checkout, work = d.continuation.snapshot(place)
            if work != d._sha(""):
                return None
            return dict(
                session=self.session_hash, seq=2, attempts=[], checkout=checkout,
                initial=work,
            )

        for module, attr, value in (
            (d.direct, "resolve_direct", resolve),
            (d.continuation, "session", session),
            (d.continuation, "enroll", enroll),
            (d.reply, "proof", lambda *args, **kwargs: dict(result_sha256=d._sha(args[-1][-1]["text"]))),
            (d.reply, "wait", lambda *args, **kwargs: None),
            (d, "_SWITCH_READBACK_SECONDS", 0),
        ):
            mock = patch.object(module, attr, value)
            mock.start()
            self.addCleanup(mock.stop)
        if lead:
            env_parent = patch.dict(os.environ, PASEO_AGENT_ID=self.PARENT)
            env_parent.start()
            self.addCleanup(env_parent.stop)
            for module, attr, value in (
                (d.supervision, "parent_identity", lambda parent, expected=None: fixture.DIGEST),
                (d.follow, "subscribe", lambda *args, **kwargs: True),
                (d, "_SEND_READBACK_SECONDS", 0),
            ):
                mock = patch.object(module, attr, value)
                mock.start()
                self.addCleanup(mock.stop)
            self.watch_grant = lambda *_: fixture.DIGEST
            paseo = owner.paseo

            def lead_paseo(*args):
                result = paseo(*args)
                if args[0] == "run":
                    self.a = owner.agents[-1]
                    self.a["seat"]["labels"]["paseo.parent-agent-id"] = self.PARENT
                    self.a["rows"] = [
                        self.delivery(self.PARENT, args[-1], self.PROBE),
                        dict(type="assistant_message", text="READY"),
                    ]
                    self.write_host()
                return result

            mock = patch.object(d, "_paseo", lead_paseo)
            mock.start()
            self.addCleanup(mock.stop)
        if lead:
            self.assertEqual(self.deliver()["status"], "uncertain")
            self.a = owner.agents[-1]
            project = d.guidance._config(owner.root)[0]
            state = d._read_state(project, fixture.GOAL)
            work = state["attempts"][-1]["parent_input"]["id"]
            self.a["rows"].append(self.delivery(self.PARENT, fixture.PROMPT, work))
            self.write_host()
            self.assertEqual(self.deliver()["status"], "accepted")
        else:
            self.assertEqual(self.deliver()["status"], "accepted")
            self.a = owner.agents[-1]
            self.write_host()

    def delivery(self, sender, text, identity):
        return dict(
            type="tool_call",
            name="agent_message",
            callId="paseo-agent-message:" + identity,
            status="completed",
            error=None,
            agentMessage=dict(event="message", sender=dict(id=sender), text=text),
        )

    def deliver(self):
        options = {}
        if getattr(self, "watch_grant", None) is not None:
            options["watch_grant"] = self.watch_grant
        return self.owner.deliver(supervise=True, **options)

    def git_at(self, cwd, *args):
        return subprocess.check_output(
            [
                "git", "-C", str(cwd),
                "-c", "user.name=Test", "-c", "user.email=test@example.org",
                *args,
            ],
            stderr=subprocess.DEVNULL,
        ).decode().strip()

    def git(self, *args):
        return self.git_at(self.repo, *args)

    def commit_file(self, name="work.txt"):
        (self.repo / name).write_text("work\n")
        self.git("add", "--", name)
        self.git(
            "-c", "user.name=Test", "-c", "user.email=test@example.org",
            "-c", "commit.gpgsign=false", "commit", "-qm", "Worker change",
        )

    def entries(self):
        provider = self.a["info"]["Provider"]
        entries = []
        turn = "probe-turn"
        number = 0
        for index, row in enumerate(self.a["rows"], 1):
            if index > 2 and (
                row.get("type") in ("user_message", "parent_input")
                or (getattr(self, "lead", False) and d.reply.peer(row))
            ):
                number += 1
                turn = f"turn-{number}"
            item = deepcopy(row)
            text = item.get("text")
            error = (
                isinstance(text, str) and text.startswith("[System Error] ")
            )
            entries.append(
                dict(
                    seqStart=index,
                    seqEnd=index,
                    provider=provider,
                    timestamp=f"2024-12-24T05:00:{index:02d}.000Z",
                    turnId=None if item.get("type") == "plugin" or error else turn,
                    item=item,
                )
            )
        return entries

    def switch_pool(self):
        expiry = "2099-12-31T23:59:59.000Z"
        accounts = [
            dict(
                id=f"{family}-a",
                label="Primary" if family == "claude" else "Secondary",
                family=family,
                auth="subscription",
                status="ready",
                disabled=False,
                limitedUntil=None,
                ceilingHit=False,
            )
            for family in ("claude", "codex")
        ]
        pool = dict(
            version=1,
            autoSwitch=True,
            providers={"claude": "claude", "codex": "codex"},
            agents=[],
            accounts=accounts,
        )
        install = dict(
            identity=dict(kind="npm", packageName="@kapybara/zerosub"),
            currentRevision="1.46.0",
        )
        plugin = dict(id="zerosub", enabled=True, status="running", installation=install)
        return plugin, pool

    def write_host(self, *, plugin=None, pool=None, **extra):
        info = self.a["info"]
        entries = self.entries()
        last_error = None
        if info["Status"] == "error":
            errors = [
                row for row in self.a["rows"]
                if row.get("type") == "assistant_message"
                and isinstance(row.get("text"), str)
                and row["text"].startswith("[System Error] ")
            ]
            if errors:
                last_error = d.continuation.error_text(errors[-1]["text"])
        agent = dict(
            id=info["Id"],
            title=fixture.TITLE,
            labels=deepcopy(self.a["seat"]["labels"]),
            cwd=info["Cwd"],
            provider=info["Provider"],
            model=info["Model"],
            currentModeId=info["Mode"],
            effectiveThinkingOptionId=info["Thinking"],
            workspaceId="w",
            status=info["Status"],
            lastError=last_error,
            waitingOn=0,
            pendingPermissions=[],
            runtimeInfo=dict(
                sessionId=self.SESSION_ID,
                provider=info["Provider"],
                model=info["Model"],
            ),
            persistence=dict(
                sessionId=self.SESSION_ID, provider=info["Provider"]
            ),
        )
        page = dict(
            agentId=info["Id"],
            epoch="epoch",
            activeSegmentStartSeq=0,
            entries=entries,
            direction="tail",
            projection="projected",
            error=None,
            reset=False,
            staleCursor=False,
            gap=False,
            hasOlder=False,
            hasNewer=False,
            window=dict(minSeq=1, maxSeq=len(entries), nextSeq=len(entries) + 1),
            agent=deepcopy(agent),
        )
        self.host = dict(
            agent=agent,
            page=page,
            queue=[],
            plugin=plugin,
            pool=pool,
            **extra,
        )
        (self.cli / "page.json").write_text(json.dumps(self.host))

    def fail_turn(self, error, *, code=None):
        self.a["rows"].append(
            dict(type="assistant_message", text="[System Error] " + error)
        )
        if code:
            self.a["rows"][-1]["text"] += "\n\ncode: " + code
        self.a["info"]["Status"] = self.a["seat"]["status"] = "error"
        self.seq = len(self.a["rows"])

    def advance(self, *, plugin=None, pool=None, **extra):
        self.write_host(plugin=plugin, pool=pool, **extra)
        return self.deliver()

    def test_transport_after_commit_resumes(self):
        self.start_world("opencode")
        self.commit_file()
        self.fail_turn("The operation timed out.", code="unknown")
        result = self.advance()
        requests = self.cli / "requests"
        self.assertTrue(requests.exists(), result)
        self.assertEqual(len(requests.read_text().splitlines()), 1)

    def test_codex_crash_after_commit_holds(self):
        self.start_world("codex")
        self.commit_file()
        self.fail_turn("Codex app-server exited with code 1 and signal null\nprovider crashed")
        result = self.advance()
        self.assertEqual(
            (result["status"], result.get("reason")),
            ("held", "continuation_preflight"),
        )
        self.assertFalse((self.cli / "requests").exists())
        self.assertFalse((self.cli / "switch-calls").exists())

    def test_opencode_non_limit_failures_after_commit_hold(self):
        for error in ("Model retired", "Provider unavailable", "Insufficient Balance"):
            with self.subTest(error=error):
                self.start_world("opencode")
                self.commit_file()
                self.fail_turn(error)
                plugin, pool = self.switch_pool()
                result = self.advance(plugin=plugin, pool=pool)
                self.assertEqual(
                    (result["status"], result.get("reason")),
                    ("held", "continuation_preflight"),
                )
                self.assertFalse((self.cli / "requests").exists())
                self.assertFalse((self.cli / "switch-calls").exists())

    def test_unknown_error_after_commit_sends_nothing(self):
        self.start_world("opencode")
        self.commit_file()
        self.fail_turn("Unknown backend failure.")
        result = self.advance()
        self.assertNotIn(result["status"], ("accepted", "resume_unconfirmed"))
        self.assertFalse((self.cli / "requests").exists())
        self.assertFalse((self.cli / "switch-calls").exists())

    def test_commit_between_timeouts_is_progress(self):
        self.start_world("opencode")
        self.fail_turn("The operation timed out.", code="unknown")
        self.advance()
        requests = self.cli / "requests"
        first = json.loads(requests.read_text().splitlines()[0])
        self.a["rows"].append(
            dict(
                type="user_message",
                text=first["text"],
                messageId=first["options"]["messageId"],
            )
        )
        self.a["rows"].append(
            dict(
                type="assistant_message",
                text="[System Error] The operation timed out.\n\ncode: unknown",
            )
        )
        self.a["info"]["Status"] = self.a["seat"]["status"] = "error"
        self.seq = len(self.a["rows"])
        self.commit_file()
        self.advance()
        lines = [json.loads(line) for line in requests.read_text().splitlines()]
        self.assertEqual(len(lines), 2)
        self.assertNotEqual(
            lines[0]["options"]["messageId"], lines[1]["options"]["messageId"]
        )

    def test_same_timeout_without_new_work_stops(self):
        self.start_world("opencode")
        self.fail_turn("The operation timed out.", code="unknown")
        self.advance()
        requests = self.cli / "requests"
        first = json.loads(requests.read_text().splitlines()[0])
        self.a["rows"].append(
            dict(
                type="user_message",
                text=first["text"],
                messageId=first["options"]["messageId"],
            )
        )
        self.a["rows"].append(
            dict(
                type="assistant_message",
                text="[System Error] The operation timed out.\n\ncode: unknown",
            )
        )
        self.a["info"]["Status"] = self.a["seat"]["status"] = "error"
        self.seq = len(self.a["rows"])
        result = self.advance()
        self.assertEqual(result["status"], "no_progress")
        self.assertEqual(len(requests.read_text().splitlines()), 1)

    def test_commit_between_plan_and_send_is_noticed(self):
        self.start_world("opencode")
        self.fail_turn("The operation timed out.", code="unknown")
        save = d._save
        committed = []

        def commit_before_send(*args, **kwargs):
            save(*args, **kwargs)
            if args[3] == "resuming" and not committed:
                committed.append(True)
                self.commit_file()

        with patch.object(d, "_save", commit_before_send):
            with self.assertRaises(ValueError):
                self.advance()
        self.assertEqual(committed, [True])
        self.assertFalse((self.cli / "requests").exists())

    def request_lines(self):
        requests = self.cli / "requests"
        if not requests.exists():
            return []
        return [json.loads(line) for line in requests.read_text().splitlines()]

    def record_result(self):
        project = d.guidance._config(self.owner.root)[0]
        state = d._read_state(project, fixture.GOAL)
        attempt = state["attempts"][-1]
        with d.guidance._history(project) as db:
            db.execute(
                "INSERT OR IGNORE INTO pins VALUES (?,?,?,?,?,?,?,?)",
                (
                    attempt["assignment_id"],
                    d._sha("scope"),
                    fixture.GOAL,
                    d._sha(fixture.PROMPT),
                    0,
                    d._sha("profile"),
                    "guided",
                    attempt["prompt_hash"],
                ),
            )
        expected = dict(
            assignment_id=attempt["assignment_id"],
            outcome="verified",
            executor="worker",
            verifier="checker",
        )
        evidence_path = self.owner.root / "evidence.json"
        result_path = self.owner.root / "result.json"
        evidence_path.write_text(json.dumps({**expected, "evidence": {"check": "ok"}}))
        result_path.write_text(json.dumps({**expected, "evidence_path": str(evidence_path)}))
        return d.guidance.record(self.owner.root, result_path)

    def test_commit_with_lead_correction_timeout_resumes_once(self):
        self.start_world("opencode", lead=True)
        self.commit_file()
        self.a["rows"].append(
            self.delivery(self.PARENT, "Please correct the work", self.CORRECTION)
        )
        self.fail_turn("The operation timed out.", code="unknown")
        result = self.advance()
        self.assertIn(result["status"], ("resume_unconfirmed", "accepted"))
        lines = self.request_lines()
        self.assertEqual(len(lines), 2)
        self.assertEqual(lines[0]["text"], fixture.PROMPT)
        resume = lines[1]
        self.assertIn("lead's latest message counts", resume["text"])
        state = d._read_state(d.guidance._config(self.owner.root)[0], fixture.GOAL)
        (record,) = state["recovery"]["attempts"]
        self.assertEqual(record["reason"], "transport")
        self.assertTrue(record["lead_follow"])
        self.assertEqual(record["resume"]["prior_input"], self.CORRECTION)
        self.assertEqual(record["resume"]["id"], resume["options"]["messageId"])

    def test_correction_failed_edit_later_lead_message_resumes_and_records_result(self):
        self.start_world("opencode", lead=True)
        self.commit_file()
        self.a["rows"].append(
            self.delivery(self.PARENT, "Please correct the work", self.CORRECTION)
        )
        self.a["rows"].append(
            dict(
                type="tool_call",
                name="Edit",
                callId="edit-1",
                status="failed",
                error={"message": "String not found"},
            )
        )
        self.fail_turn("The operation timed out.", code="unknown")
        self.advance()
        lines = self.request_lines()
        self.assertEqual(len(lines), 2)
        resume = lines[1]
        self.assertIn("lead's latest message counts", resume["text"])
        self.assertTrue(resume["text"].endswith("nothing is done twice."))
        resume_id = resume["options"]["messageId"]
        self.a["rows"].append(
            dict(type="user_message", text=resume["text"], messageId=resume_id)
        )
        self.a["rows"].append(
            self.delivery(self.PARENT, "Also update the docs", self.LATER)
        )
        self.a["rows"].append(dict(type="assistant_message", text="Done."))
        self.a["info"]["Status"] = self.a["seat"]["status"] = "idle"
        self.seq = len(self.a["rows"])
        result = self.advance()
        self.assertEqual(result["status"], "reply_observed")
        project = d.guidance._config(self.owner.root)[0]
        state = d._read_state(project, fixture.GOAL)
        self.assertEqual(state["phase"], "accepted")
        self.assertEqual(state["recovery"]["attempts"][-1]["accepted_id"], resume_id)
        self.assertNotIn("reply_proof", state)
        self.assertEqual(len(self.request_lines()), 2)
        self.assertTrue(watcher.pending(project))
        recorded = self.record_result()
        self.assertTrue(recorded["recorded"])
        with patch.dict(os.environ, {"PASEO_AGENT_ID": ""}):
            d.supervision.sweep(
                self.owner.root,
                lambda *_: None,
                lambda: None,
                watch_grant=lambda *_: fixture.DIGEST,
            )
        self.assertFalse(watcher.pending(project))

    def test_lead_message_during_final_read_prevents_resume(self):
        self.start_world("opencode", lead=True)
        self.commit_file()
        self.a["rows"].append(
            self.delivery(self.PARENT, "Please correct the work", self.CORRECTION)
        )
        self.fail_turn("The operation timed out.", code="unknown")
        save = d._save
        injected = []

        def add_message(*args, **kwargs):
            save(*args, **kwargs)
            if args[3] == "resuming" and not injected:
                injected.append(True)
                self.a["rows"].append(
                    self.delivery(self.PARENT, "One more note", self.LATER)
                )
                self.write_host()

        with patch.object(d, "_save", add_message):
            result = self.advance()
        self.assertEqual(injected, [True])
        self.assertEqual(
            (result["status"], result.get("reason")), ("held", "changed_before_send")
        )
        self.assertEqual(len(self.request_lines()), 1)
        state = d._read_state(d.guidance._config(self.owner.root)[0], fixture.GOAL)
        self.assertEqual(state["recovery"]["attempts"], [])
        self.assertEqual(state["phase"], "accepted")


@unittest.skipUnless(
    os.environ.get("PASEO_HANDOFF_FORMATTER") and shutil.which("node"),
    "needs the qualified Paseo formatter and Node",
)
class ChainedProviderSwitch(unittest.TestCase):
    def run_chain(
        self, excluded=(), codex=None, real_git=False, worker_commit=False,
        detail=SAVED_MODEL_GONE, preferences=None,
    ):
        owner = fixture.Dispatch()
        owner.setUp()
        self.addCleanup(owner.doCleanups)
        anchor = "anchor"
        if real_git:
            real = patch.object(subprocess, "check_output", REAL_CHECK_OUTPUT)
            real.start()
            self.addCleanup(real.stop)
        cli = fake_cli(self)
        if real_git:
            repo = owner.cwd
            shutil.rmtree(repo)
            origin = owner.root / "source-repo"
            origin.mkdir()

            def git(cwd, *args):
                return subprocess.check_output(
                    [
                        "git", "-C", str(cwd),
                        "-c", "user.name=Test", "-c", "user.email=test@example.org",
                        "-c", "commit.gpgsign=false", *args,
                    ],
                    stderr=subprocess.DEVNULL,
                ).decode().strip()

            git(origin, "init", "-q", "-b", "test")
            (origin / "base.txt").write_text("base\n")
            git(origin, "add", "--", "base.txt")
            git(origin, "commit", "-qm", "Base")
            git(origin, "worktree", "add", "-q", "-b", "task", str(repo))
            base = git(repo, "rev-parse", "HEAD")
            owner.placement["commit"] = base
            owner.place.write_text(json.dumps(owner.placement))
            anchor = d.continuation.snapshot(dict(cwd=str(repo), commit=base))[0]
        config = owner.root / "orchestration/tooling.yml"
        config.write_text(
            "direct_delivery:\n  recovery_scope: fleet\n  slot_roles: {make: DEV}\n"
            "  modes: {claude: auto-review, codex: auto-review, opencode: build}\n"
        )
        (owner.root / "orchestration/fleet.yml").write_text(
            "schema_version: 2\nbindings: {team/example/make: configured}\n"
        )
        owner.host.write_text(
            "provider_accounts:\n"
            "  one: {provider: claude, native_alias: claude}\n"
            "  two: {provider: codex, native_alias: codex}\n"
            "  three: {provider: opencode, native_alias: opencode}\n"
        )
        owner.reject = False
        work = d._sha("")
        session_hash = d.guidance._hash(
            ["host", "12345678-0000-0000-0000-000000000000", "claude-session", "generation", 0]
        )
        calls = []

        def resolve(path, host, binding, *, unavailable_accounts, excluded_vendors):
            calls.append(
                dict(
                    unavailable=tuple(unavailable_accounts),
                    excluded=tuple(excluded_vendors),
                )
            )
            chain = (
                ("claude", "one", "a/b", "high"),
                ("codex", "two", "a/b", "high"),
                ("opencode", "three", "deepseek/deepseek-flash", "max"),
            )
            for provider, account, model, effort in chain:
                if account in unavailable_accounts:
                    continue
                if provider == "opencode" and "deepseek" in excluded_vendors:
                    continue
                return dict(
                    provider=provider,
                    account=account,
                    model=model,
                    effort=effort,
                    policy_hash=d._sha((owner.root / "orchestration/fleet.yml").read_text()),
                    host_hash=d._sha(owner.host.read_text()),
                    receipt={
                        "body": {
                            "selected_validity": {"valid_until": owner.placement["expires_at"]}
                        }
                    },
                )
            raise d.direct.DirectRouteError("No eligible route.")

        patches = [
            (d.direct, "resolve_direct", resolve),
            (
                d.continuation,
                "session",
                lambda place, attempt, status, last, input_id, pool=None: (session_hash, 5),
            ),
            (
                d.continuation,
                "enroll",
                lambda place, attempt, last: dict(
                    session=session_hash, seq=2, attempts=[], checkout=anchor, initial=work
                ),
            ),
            (
                d.reply,
                "proof",
                lambda *args, **kwargs: dict(result_sha256=d._sha(args[-1][-1]["text"])),
            ),
            (d.reply, "wait", lambda *args, **kwargs: None),
            (d, "_SWITCH_READBACK_SECONDS", 0),
        ]
        if not real_git:
            patches.append(
                (d.continuation, "snapshot", lambda *a, **kw: ("anchor", work))
            )
        for module, attr, value in patches:
            mock = patch.object(module, attr, value)
            mock.start()
            self.addCleanup(mock.stop)

        def deliver():
            return d.dispatch(
                owner.root,
                owner.host,
                fixture.BINDING,
                owner.assignment,
                owner.place,
                (),
                tuple(excluded),
                lambda *_: None,
                supervise=True,
            )

        self.assertEqual(deliver()["status"], "accepted")
        a = owner.agents[0]
        if worker_commit:
            (repo / "work.txt").write_text("work\n")
            git(repo, "add", "--", "work.txt")
            git(repo, "commit", "-qm", "Worker change")
        agent_id = a["info"]["Id"]
        limit_text = CLAUDE_LIMIT_TEXTS[0]
        limit_row = "[System Error] " + limit_text + "\n\ncode: rate_limit"
        expiry = "2099-12-31T23:59:59.000Z"
        plugin_item = dict(
            type="plugin",
            pluginId="zerosub",
            kind="zerosub-switch",
            version=1,
            id="switch-1735017300000",
            data=dict(
                family="claude",
                reason="exhausted",
                outcome="stayed",
                continued=False,
                continuedIn=None,
                toProvider=None,
                toFamily=None,
                resetsAt=expiry,
                detail=detail,
                at="2024-12-24T05:15:00.000Z",
                **{"from": "Primary", "to": "Primary"},
            ),
        )
        a["rows"].extend(
            [
                dict(type="assistant_message", text=limit_row),
                plugin_item,
            ]
        )
        a["info"].update(
            Status="error", Provider="claude", Model="a/b", Mode="auto-review", Thinking="high"
        )
        a["seat"]["status"] = "error"
        agent = dict(
            id=agent_id,
            title=fixture.TITLE,
            labels=a["seat"]["labels"],
            cwd=str(owner.cwd),
            provider="claude",
            model="a/b",
            currentModeId="auto-review",
            effectiveThinkingOptionId="high",
            workspaceId="w",
            status="error",
            lastError=limit_text,
            waitingOn=0,
            pendingPermissions=[],
            runtimeInfo={"sessionId": "claude-session", "provider": "claude", "model": "a/b"},
            persistence={"sessionId": "claude-session", "provider": "claude"},
        )
        entries = [
            dict(
                seqStart=1,
                seqEnd=1,
                turnId="probe-turn",
                provider="claude",
                timestamp="2024-12-24T05:00:00.000Z",
                item=deepcopy(a["rows"][0]),
            ),
            dict(
                seqStart=2,
                seqEnd=2,
                turnId="probe-turn",
                provider="claude",
                timestamp="2024-12-24T05:00:01.000Z",
                item=deepcopy(a["rows"][1]),
            ),
            dict(
                seqStart=3,
                seqEnd=3,
                turnId="work-turn",
                provider="claude",
                timestamp="2024-12-24T05:00:02.000Z",
                item=deepcopy(a["rows"][2]),
            ),
            dict(
                seqStart=4,
                seqEnd=4,
                turnId=None,
                provider="claude",
                timestamp="2024-12-24T05:15:00.000Z",
                item=deepcopy(a["rows"][3]),
            ),
            dict(
                seqStart=5,
                seqEnd=5,
                turnId=None,
                provider="claude",
                timestamp="2024-12-24T05:15:00.000Z",
                item=deepcopy(a["rows"][4]),
            ),
        ]
        page = dict(
            agentId=agent_id, epoch="generation", activeSegmentStartSeq=0, entries=entries
        )
        page["agent"] = agent
        install = dict(
            identity=dict(kind="npm", packageName="@kapybara/zerosub"),
            currentRevision="1.46.0",
        )
        plugin = dict(id="zerosub", enabled=True, status="running", installation=install)
        pool = dict(
            version=1,
            autoSwitch=True,
            providers={"claude": "claude", "codex": "codex"},
            agents=[
                dict(
                    agentId=agent_id,
                    family="claude",
                    accountId="claude-a",
                    pendingAccountId=None,
                    waiting=None,
                    allowLimited=False,
                )
            ],
            accounts=[
                dict(
                    id="claude-a",
                    label="Primary",
                    family="claude",
                    auth="subscription",
                    status="limited",
                    disabled=False,
                    limitedUntil=expiry,
                    ceilingHit=False,
                ),
                dict(
                    id="codex-a",
                    label="Codex",
                    family="codex",
                    auth="subscription",
                    status="limited",
                    disabled=False,
                    limitedUntil=expiry,
                    ceilingHit=False,
                ),
            ],
        )
        if codex is not None:
            pool["accounts"][1].update(codex)
        (cli / "page.json").write_text(
            json.dumps(
                dict(
                    page=page,
                    agent=agent,
                    agents={agent_id: agent},
                    queue=[],
                    plugin=plugin,
                    pool=pool,
                    **(preferences or {}),
                )
            )
        )
        native = Path(os.environ["PASEO_HANDOFF_FORMATTER"]).resolve(strict=True)
        formatter = (
            cli.parent / "server/dist/server/server/agent/provider-switch/handoff-context.js"
        )
        formatter.parent.mkdir(parents=True)
        formatter.symlink_to(native)
        (cli / "formatter.js").symlink_to(native)
        tool = cli / "opencode"
        tool.write_text(
            "#!" + sys.executable + "\n" + r"""
import json, sys
if sys.argv[1:] == ["api", "server.info"]:
    print(json.dumps({"version": "2.0.0"}))
else:
    sys.exit(1)
"""
        )
        tool.chmod(0o700)
        env = patch.dict(
            os.environ, PATH=str(cli) + os.pathsep + os.environ.get("PATH", "")
        )
        env.start()
        self.addCleanup(env.stop)
        result = deliver()
        state = d._read_state(d.guidance._config(owner.root)[0], fixture.GOAL)
        return result, cli, calls, state

    def test_limited_next_provider_skips_to_deepseek_in_one_switch(self):
        result, cli, calls, state = self.run_chain()
        self.assertEqual(result["status"], "switch_unconfirmed")
        self.assertEqual((cli / "switch-calls").read_text(), ".")
        sent = json.loads((cli / "sent.json").read_text())
        self.assertEqual(
            (
                sent["options"]["provider"],
                sent["options"]["model"],
                sent["options"]["modeId"],
                sent["options"]["thinkingOptionId"],
            ),
            ("opencode", "deepseek/deepseek-flash", "build", "max"),
        )
        switch = state["recovery"]["attempts"][-1]["switch"]
        self.assertEqual(
            (switch["target"]["provider"], switch["target"]["account"]),
            ("opencode", "three"),
        )
        self.assertEqual(state["phase"], "resuming")
        self.assertEqual(calls[-1]["excluded"], ())
        self.assertTrue({"one", "two"} <= set(calls[-1]["unavailable"]))

    def test_usage_limit_after_commit_still_switches(self):
        result, cli, calls, state = self.run_chain(real_git=True, worker_commit=True)
        self.assertEqual(result["status"], "switch_unconfirmed", result)
        self.assertEqual((cli / "switch-calls").read_text(), ".")
        sent = json.loads((cli / "sent.json").read_text())
        self.assertEqual(
            (sent["options"]["provider"], sent["options"]["model"]),
            ("opencode", "deepseek/deepseek-flash"),
        )

    def test_zerosub_accepts_kontor_moves_detail(self):
        result, cli, calls, state = self.run_chain(detail="Kontor moves this session.")
        self.assertEqual(result["status"], "switch_unconfirmed", result)
        self.assertEqual((cli / "switch-calls").read_text(), ".")
        sent = json.loads((cli / "sent.json").read_text())
        self.assertEqual(sent["options"]["provider"], "opencode")
        self.assertFalse((cli / "preference-reads").exists())

    def test_zerosub_fork_setting_not_read(self):
        result, cli, calls, state = self.run_chain(
            preferences=dict(forkOtherProvider=True, preferencesUnreadable=True)
        )
        self.assertEqual(result["status"], "switch_unconfirmed", result)
        self.assertEqual((cli / "switch-calls").read_text(), ".")
        self.assertFalse((cli / "preference-reads").exists())

    def test_checker_that_cannot_use_deepseek_stays_held(self):
        result, cli, calls, state = self.run_chain(excluded=("deepseek",))
        self.assertEqual(
            (result["status"], result["reason"]), ("held", "continuation_preflight")
        )
        self.assertFalse((cli / "switch-calls").exists())
        self.assertFalse((cli / "sent.json").exists())
        self.assertEqual(state["recovery"]["attempts"], [])
        self.assertTrue(
            any(
                call["excluded"] == ("deepseek",)
                and {"one", "two"} <= set(call["unavailable"])
                for call in calls
            )
        )

    def test_other_destination_doubt_stays_held(self):
        result, cli, calls, state = self.run_chain(
            codex=dict(status="ready", auth="api")
        )
        self.assertEqual(
            (result["status"], result["reason"]), ("held", "native_switch_preflight")
        )
        self.assertFalse((cli / "switch-calls").exists())
        self.assertFalse((cli / "sent.json").exists())
        self.assertEqual(state["recovery"]["attempts"], [])


@unittest.skipUnless(
    os.environ.get("PASEO_HANDOFF_FORMATTER"), "needs the qualified Paseo formatter"
)
class NativeHandoff(unittest.TestCase):
    def test_switch_transport_tracks_remaining_time_and_reserves_only_readback(self):
        with (
            patch.dict(os.environ, PASEO_HOST=""),
            patch("time.time", return_value=100),
            patch.object(d.continuation.subprocess, "run") as run,
        ):
            run.return_value.stdout = "{}"
            for seconds, timeout in [(30, 35), (20, 25), (6, 11), (60, 35)]:
                with self.subTest(seconds=seconds):
                    operation = dict(step="terminal", switching=True, deadline=(100 + seconds) * 1000)
                    d.continuation._native(dict(agent_id="id"), operation)
                    self.assertEqual(run.call_args.kwargs["timeout"], timeout)

    def test_first_turn_not_settings_or_acknowledgement(self):
        self.exercise(False)

    def test_exhausted_pool_requires_owner_release_and_live_recheck(self):
        self.exercise(True)

    def test_zerosub_1_46_0_and_codex_api_key_plan(self):
        cli = fake_cli(self)
        native = Path(os.environ["PASEO_HANDOFF_FORMATTER"]).resolve(strict=True)
        formatter = (
            cli.parent / "server/dist/server/server/agent/provider-switch/handoff-context.js"
        )
        formatter.parent.mkdir(parents=True)
        formatter.symlink_to(native)
        rows = [
            dict(
                seqStart=1,
                seqEnd=1,
                turnId="initial",
                provider="claude",
                item=dict(
                    type="user_message",
                    messageId="input",
                    text="Continue the saved draft",
                ),
            ),
            dict(
                seqStart=2,
                seqEnd=2,
                turnId="initial",
                provider="claude",
                item=dict(type="assistant_message", text="KONTOR_HANDOFF test"),
            ),
        ]
        page = dict(agentId="id", epoch="generation", activeSegmentStartSeq=0, entries=rows)
        agent = dict(
            id="id",
            title="Task",
            provider="claude",
            model="source",
            currentModeId="auto-review",
            effectiveThinkingOptionId="xhigh",
            status="idle",
            cwd="/work",
            workspaceId="workspace",
            pendingPermissions=[],
            waitingOn=0,
            runtimeInfo={"sessionId": "before"},
            persistence={"sessionId": "before"},
        )
        install = dict(
            identity=dict(kind="npm", packageName="@kapybara/zerosub"),
            currentRevision="1.46.0",
        )
        plugin = dict(id="zerosub", enabled=True, status="running", installation=install)
        account = dict(
            id="account-1",
            label="Primary",
            family="codex",
            auth="subscription",
            plan="Plus",
            status="ready",
            disabled=False,
            limitedUntil=None,
            ceilingHit=False,
        )
        pool = dict(
            version=1,
            autoSwitch=True,
            agents=[],
            providers={"codex": "codex", "claude": "claude"},
            accounts=[account],
        )
        host = dict(page=page, agent=agent, plugin=plugin, pool=pool, queue=[])

        def save():
            (cli / "page.json").write_text(json.dumps(host))

        save()
        attempt = dict(
            agent_id="id",
            accepted_id="input",
            provider="claude",
            model="source",
            mode="auto-review",
            effort="xhigh",
        )
        place = dict(cwd="/work", workspace_id="workspace")
        session = d.guidance._hash(["host", "id", "before", "generation", 0])
        text = d.continuation.instruction({"message_id": "input"}, "nonce")

        def plan():
            record = dict(
                switch=dict(
                    id="reserved",
                    source=attempt,
                    target=dict(
                        provider="codex", model="destination", mode="auto", effort="xhigh"
                    ),
                    session=session,
                    last=d._sha("KONTOR_HANDOFF test"),
                    error=None,
                    prior_input="input",
                    expiry=4102444800000,
                ),
                nonce="nonce",
                seq=2,
                prompt_hash=d._sha(text),
                reason="handoff",
            )
            return d.continuation.native_switch(attempt, place, "Task", record, "plan")

        self.assertIn("pool", plan())
        for revision in ("1.46.3", "1.100.0"):
            with self.subTest(revision=revision), patch.dict(install, currentRevision=revision):
                save()
                self.assertIn("pool", plan())
        for revision in ("1.35.0", "1.45.9", "1.47.0-beta.1", "2.0.0", None):
            with self.subTest(revision=revision), patch.dict(install, currentRevision=revision):
                save()
                with self.assertRaises(ValueError):
                    plan()
        save()
        with patch.dict(account, plan="API key"):
            save()
            with self.assertRaises(ValueError):
                plan()
        save()
        self.assertIn("pool", plan())

    def test_zerosub_accepts_ready_claude_api_key_plan(self):
        cli = fake_cli(self)
        native = Path(os.environ["PASEO_HANDOFF_FORMATTER"]).resolve(strict=True)
        formatter = (
            cli.parent / "server/dist/server/server/agent/provider-switch/handoff-context.js"
        )
        formatter.parent.mkdir(parents=True)
        formatter.symlink_to(native)
        rows = [
            dict(
                seqStart=1,
                seqEnd=1,
                turnId="initial",
                provider="codex",
                item=dict(
                    type="user_message",
                    messageId="input",
                    text="Continue the saved draft",
                ),
            ),
            dict(
                seqStart=2,
                seqEnd=2,
                turnId="initial",
                provider="codex",
                item=dict(type="assistant_message", text="KONTOR_HANDOFF test"),
            ),
        ]
        page = dict(agentId="id", epoch="generation", activeSegmentStartSeq=0, entries=rows)
        agent = dict(
            id="id",
            title="Task",
            provider="codex",
            model="source",
            currentModeId="auto-review",
            effectiveThinkingOptionId="xhigh",
            status="idle",
            cwd="/work",
            workspaceId="workspace",
            pendingPermissions=[],
            waitingOn=0,
            runtimeInfo={"sessionId": "before"},
            persistence={"sessionId": "before"},
        )
        install = dict(
            identity=dict(kind="npm", packageName="@kapybara/zerosub"),
            currentRevision="1.46.0",
        )
        plugin = dict(id="zerosub", enabled=True, status="running", installation=install)
        account = dict(
            id="account-1",
            label="Primary",
            family="claude",
            auth="subscription",
            plan="API key",
            status="ready",
            disabled=False,
            limitedUntil=None,
            ceilingHit=False,
        )
        pool = dict(
            version=1,
            autoSwitch=True,
            agents=[],
            providers={"codex": "codex", "claude": "claude"},
            accounts=[account],
        )
        (cli / "page.json").write_text(
            json.dumps(dict(page=page, agent=agent, plugin=plugin, pool=pool, queue=[]))
        )
        attempt = dict(
            agent_id="id",
            accepted_id="input",
            provider="codex",
            model="source",
            mode="auto-review",
            effort="xhigh",
        )
        place = dict(cwd="/work", workspace_id="workspace")
        session = d.guidance._hash(["host", "id", "before", "generation", 0])
        text = d.continuation.instruction({"message_id": "input"}, "nonce")
        record = dict(
            switch=dict(
                id="reserved",
                source=attempt,
                target=dict(
                    provider="claude", model="destination", mode="auto", effort="xhigh"
                ),
                session=session,
                last=d._sha("KONTOR_HANDOFF test"),
                error=None,
                prior_input="input",
                expiry=4102444800000,
            ),
            nonce="nonce",
            seq=2,
            prompt_hash=d._sha(text),
            reason="handoff",
        )
        self.assertIn(
            "pool",
            d.continuation.native_switch(attempt, place, "Task", record, "plan"),
        )

    def test_first_job_with_older_page_gets_no_switch_request(self):
        cli = fake_cli(self)
        native = Path(os.environ["PASEO_HANDOFF_FORMATTER"]).resolve(strict=True)
        formatter = (
            cli.parent / "server/dist/server/server/agent/provider-switch/handoff-context.js"
        )
        formatter.parent.mkdir(parents=True)
        formatter.symlink_to(native)
        (cli / "formatter.js").symlink_to(native)
        rows = [
            dict(
                seqStart=1,
                seqEnd=1,
                turnId="initial",
                provider="codex",
                item=dict(
                    type="user_message",
                    messageId="input",
                    text="Start the job",
                ),
            ),
            dict(
                seqStart=2,
                seqEnd=2,
                turnId="initial",
                provider="codex",
                item=dict(
                    type="assistant_message",
                    messageId="reply",
                    text="KONTOR_HANDOFF test",
                ),
            ),
        ]
        page = dict(
            agentId="id",
            epoch="generation",
            activeSegmentStartSeq=0,
            entries=rows,
            hasOlder=True,
        )
        agent = dict(
            id="id",
            title="Task",
            provider="codex",
            model="source",
            currentModeId="auto-review",
            effectiveThinkingOptionId="xhigh",
            status="idle",
            cwd="/work",
            workspaceId="workspace",
            labels={},
            pendingPermissions=[],
            waitingOn=0,
            runtimeInfo={"sessionId": "before", "provider": "codex", "model": "source"},
            persistence={"sessionId": "before", "provider": "codex"},
        )
        (cli / "page.json").write_text(
            json.dumps(dict(page=dict(page, agent=agent), agent=agent, queue=[]))
        )
        attempt = dict(
            agent_id="id",
            accepted_id="input",
            provider="codex",
            model="source",
            mode="auto-review",
            effort="xhigh",
        )
        place = dict(cwd="/work", workspace_id="workspace")
        session = d.guidance._hash(["host", "id", "before", "generation", 0])
        text = d.continuation.instruction({"message_id": "input"}, "nonce")
        record = dict(
            switch=dict(
                id="reserved",
                source=attempt,
                target=dict(
                    provider="claude",
                    model="destination",
                    mode="auto",
                    effort="xhigh",
                ),
                session=session,
                last=d._sha("KONTOR_HANDOFF test"),
                error=None,
                prior_input="input",
                expiry=4102444800000,
            ),
            nonce="nonce",
            seq=2,
            prompt_hash=d._sha(text),
            reason="handoff",
        )
        for step in ("plan", "switch"):
            with self.subTest(step=step):
                with self.assertRaises(ValueError):
                    intent = d.continuation.native_switch(
                        attempt, place, "Task", record, step
                    )
                    if step == "plan":
                        record["switch"]["intent"] = intent
                self.assertFalse((cli / "sent.json").exists())
                self.assertFalse((cli / "switch-calls").exists())

    def exercise(self, pooled):
        cli = fake_cli(self)
        sdk = cli / "node_modules/@anthropic-ai/claude-agent-sdk"
        sdk.mkdir(parents=True)
        (sdk / "package.json").write_text(json.dumps({"type": "module", "exports": "./fixture.js"}))
        (sdk / "fixture.js").write_text(SDK)
        native = Path(os.environ["PASEO_HANDOFF_FORMATTER"]).resolve(strict=True)
        formatter = (
            cli.parent / "server/dist/server/server/agent/provider-switch/handoff-context.js"
        )
        formatter.parent.mkdir(parents=True)
        formatter.symlink_to(native)
        (cli / "formatter.js").symlink_to(native)
        rows = []

        def add(turn, row_type, **options):
            seq = len(rows) + 1
            rows.append(
                dict(
                    seqStart=seq,
                    seqEnd=seq,
                    turnId=turn,
                    timestamp=f"2024-01-01T00:00:{seq:02d}.000Z",
                    item=dict(type=row_type, **options),
                )
            )

        add("initial", "user_message", messageId="input", text="Continue the saved draft")
        last = "[System Error] Quota exceeded"
        add(None, "assistant_message", text=last)
        install = dict(
            identity=dict(kind="npm", packageName="@kapybara/zerosub"), currentRevision="1.46.0"
        )
        owner = dict(id="zerosub", enabled=True, status="running", installation=install)
        plugin = owner if pooled else None
        destination = dict(
            id="account-3",
            family="claude",
            auth="subscription",
            status="ready",
            disabled=False,
            limitedUntil=None,
            ceilingHit=False,
        )
        spare = dict(destination, id="spare", status="disabled", disabled=True)
        pool = dict(
            version=1,
            agents=[],
            providers={"codex": "codex", "claude": "claude"},
            autoSwitch=True,
            accounts=[destination, spare],
        )
        if pooled:
            expiry = "2099-12-31T23:59:59.000Z"
            seat = dict(
                agentId="id",
                family="codex",
                accountId="account-1",
                pendingAccountId=None,
                waiting=None,
                allowLimited=False,
            )
            members = [
                dict(
                    id=f"account-{n}",
                    label=f"label-{n} • 北",
                    family="codex",
                    status="limited",
                    disabled=False,
                    ceilingHit=False,
                    limitedUntil=expiry,
                )
                for n in (1, 2)
            ]
            pool["agents"].append(seat)
            pool["accounts"].extend(members)
            data = dict(
                family="codex",
                reason="exhausted",
                outcome="stayed",
                continued=False,
                continuedIn=None,
                toProvider=None,
                toFamily=None,
                resetsAt=expiry,
                detail=None,
                at="2024-01-01T00:00:02.000Z",
                **{"from": "label-1 • 北", "to": "label-1 • 北"},
            )
            add(
                None,
                "plugin",
                pluginId="zerosub",
                id="switch-1704067202000",
                kind="zerosub-switch",
                version=1,
                data=data,
            )
            for i, row in enumerate(rows):
                row.update(provider="codex", timestamp=f"2024-01-01T00:00:0{i}.000Z")
        page = dict(agentId="id", epoch="generation", activeSegmentStartSeq=0, entries=rows)
        agent = dict(
            id="id",
            title="Task",
            provider="codex",
            model="source",
            currentModeId="auto-review",
            effectiveThinkingOptionId="xhigh",
            status="error",
            lastError="Quota exceeded",
            cwd="/work",
            workspaceId="workspace",
            pendingPermissions=[],
            waitingOn=0,
            runtimeInfo={"sessionId": "before"},
            persistence={"sessionId": "before"},
        )

        def save(queue=None):
            (cli / "page.json").write_text(
                json.dumps(
                    dict(page=page, agent=agent, queue=queue or [], plugin=plugin, pool=pool)
                )
            )

        save()
        place = dict(cwd="/work", workspace_id="workspace")
        attempt = dict(
            agent_id="id",
            accepted_id="input",
            provider="codex",
            model="source",
            mode="auto-review",
            effort="xhigh",
        )
        for state in ("idle", "running"):
            with patch.dict(agent, status=state, lastError=None):
                save()
                parent = d.supervision.parent_identity("id")
                self.assertEqual(len(parent), 64)
                for change in (
                    dict(pendingPermissions=[{}]),
                    dict(persistence={}),
                ):
                    with patch.dict(agent, **change):
                        save()
                        with self.assertRaises(ValueError):
                            d.supervision.parent_identity("id")
                with patch.dict(agent, waitingOn=1):
                    save()
                    self.assertEqual(len(d.supervision.parent_identity("id")), 64)
        save()
        self.assertEqual(len(d.supervision.parent_identity("id")), 64)
        with patch.dict(agent, status="closed"):
            save()
            with self.assertRaises(ValueError):
                d.supervision.parent_identity("id")
        save()

        def read():
            checksum = None
            if pooled:
                item = dict(reversed(rows[-1]["item"].items()))
                item["data"] = dict(reversed(item["data"].items()))
                checksum = d.continuation.pool_hash(item)
            return d.continuation.session(
                place, attempt, "error", rows[1]["item"], "input", checksum
            )

        session, seq = read()
        if pooled:
            for detail in (
                "Or continue on Claude in a new agent from the account button.",
                SAVED_MODEL_GONE,
                "Kontor moves this session.",
            ):
                with patch.dict(data, detail=detail):
                    save()
                    self.assertEqual(read(), (session, seq))
            with patch.dict(data, resetsAt="2099-12-01T00:00:00.000Z"):
                save()
                self.assertEqual(read(), (session, seq))
            extras = [
                dict(
                    id="disabled-account", label="disabled", family="codex",
                    status="disabled", disabled=True, ceilingHit=False, limitedUntil=None,
                ),
                dict(
                    id="signed-out-account", label="signed-out", family="codex",
                    status="signed_out", disabled=False, ceilingHit=False, limitedUntil=None,
                ),
            ]
            pool["accounts"].extend(extras)
            try:
                save()
                self.assertEqual(read(), (session, seq))
            finally:
                del pool["accounts"][-len(extras):]
            for target, field, value in [
                (install, "currentRevision", "1.45.9"),
                (install, "currentRevision", "2.0.0"),
                (plugin, "status", "disabled"),
                (pool, "version", 2),
                (pool, "autoSwitch", False),
                (pool, "agents", [seat, seat]),
                (pool, "accounts", []),
                (pool["providers"], "codex", "other"),
                (seat, "pendingAccountId", "other"),
                (seat, "waiting", "turn"),
                (seat, "allowLimited", True),
                (seat, "accountId", "account-2"),
                (members[1], "status", "ready"),
                (members[1], "status", "checking"),
                (members[1], "ceilingHit", True),
                (members[0], "ceilingHit", True),
                (members[1], "limitedUntil", None),
                (members[1], "limitedUntil", "2001-01-01T00:00:00Z"),
                (members[0], "limitedUntil", "2099-01-01T00:00:00Z"),
                (data, "family", "claude"),
                (data, "to", "other"),
                (data, "outcome", "pending"),
                (data, "reason", "limit"),
                (data, "continued", True),
                (data, "continuedIn", {"agentId": "other"}),
                (data, "delivery", "uncertain"),
                (data, "toFamily", "claude"),
                (data, "toProvider", "opencode"),
                (data, "allowLimited", True),
                (data, "detail", "Couldn't continue on Claude: timeout"),
                (data, "detail", "Or continue on ChatGPT in a new agent from the account button."),
                (data, "detail", "Kontor moves this session"),
                (data, "detail", "Kontor moves this session. Extra"),
                (data, "outcome", "moved"),
                (rows[0]["item"], "messageId", "foreign"),
                (rows[1], "turnId", "foreign"),
                (rows[0], "timestamp", "2024-01-01T00:00:04Z"),
                (rows[2], "timestamp", "2024-01-01T00:00:01Z"),
                (rows[2]["item"], "pluginId", "other"),
                (rows[2]["item"], "version", 2),
                (rows[2]["item"], "id", "switch-unknown"),
                (agent, "activeTurn", {"id": "in-flight"}),
                (agent, "nextTurnPending", True),
            ]:
                with self.subTest(field=field, value=value), patch.dict(target, {field: value}):
                    save()
                    with self.assertRaises(ValueError):
                        read()
            save()
        switch = dict(
            id="reserved",
            source=attempt,
            target=dict(provider="claude", model="destination", mode="auto", effort="xhigh"),
            session=session,
            last=d._sha(last),
            error=d._sha("Quota exceeded"),
            prior_input="input",
            expiry=4102444800000,
        )
        record = dict(
            switch=switch,
            nonce="nonce",
            seq=seq,
            prompt_hash=d._sha(d.continuation.instruction({"message_id": "input"}, "nonce")),
        )
        if pooled:
            switch.update(pool=d.continuation.pool_hash(rows[-1]["item"]))
            record.update(reason="pool_exhausted")

        def call(step):
            return d.continuation.native_switch(attempt, place, "Task", record, step)

        switch["intent"] = call("plan")
        if not pooled:
            self.assertNotIn("pool", switch["intent"])
            plugin = owner
            save()
            with self.assertRaises(ValueError):
                call("switch")  # A plugin appeared since planning.
            with patch.dict(switch, intent=call("plan")):
                self.assertIn("pool", switch["intent"])
                plugin = None
                save()
                with self.assertRaises(ValueError):
                    call("switch")
            plugin = owner
            for reason, status, message in (
                ("handoff", "idle", "KONTOR_HANDOFF test"),
                ("capacity", "error", "[System Error] Provider unavailable"),
            ):
                error = message.removeprefix("[System Error] ") if status == "error" else None
                with (
                    patch.dict(rows[1]["item"], text=message),
                    patch.dict(agent, status=status, lastError=error),
                    patch.dict(record, reason=reason),
                    patch.dict(
                        switch, last=d._sha(message), error=d._sha(error) if error else None
                    ),
                ):
                    save()
                    switch["intent"] = call("plan")
                    self.assertIn("pool", switch["intent"])
                    for member, change in (
                        (destination, dict(id="replaced")),
                        (spare, dict(nextAgentUntil="2099-01-01T00:00:00Z")),
                        (destination, dict(auth="api")),
                    ):
                        with patch.dict(member, **change):
                            save()
                            with self.assertRaises(ValueError):
                                call("switch")
                            self.assertFalse((cli / "sent.json").exists())
            plugin = None
            save()
        if pooled:
            self.assertNotIn("label-1", json.dumps(switch["intent"]))
            self.assertNotIn("account-1", json.dumps(switch["intent"]))
            for member, change in (
                (members[1], dict(status="ready")),
                (members[1], dict(limitedUntil="2099-01-01T00:00:00Z")),
                (destination, dict(status="limited")),
                (destination, dict(auth="api")),
                (destination, dict(id="replacement")),
                (destination, dict(id="")),
                (destination, dict(id=" ")),
                (destination, dict(id=123)),
                (destination, dict(id="account-1")),
                (destination, dict(ceilingHit=True)),
                (destination, dict(api={"configured": True})),
                (destination, dict(nextAgentUntil="not-a-date")),
                (destination, dict(nextAgentUntil="2099-01-01T00:00:00Z")),
                (spare, dict(nextAgentUntil="not-a-date")),
                (spare, dict(nextAgentUntil="2099-01-01T00:00:00Z")),
                (spare, dict(status="ready", disabled=False)),
            ):
                with patch.dict(member, **change):
                    save()
                    with self.assertRaises(ValueError):
                        call("switch")
                    self.assertFalse((cli / "sent.json").exists())
        save()
        self.assertNotEqual(switch["intent"]["composed"], record["prompt_hash"])
        save(["other work"])
        with self.assertRaises(ValueError):
            call("switch")
        self.assertFalse((cli / "sent.json").exists())
        save()

        def veto():
            raise ValueError("Caller stopped before switch")

        def new_work():
            save(["other work"])

        def recovered():
            with patch.dict(pool["accounts"][-1], status="ready", limitedUntil=None):
                save()

        def replaced():
            with patch.dict(pool["accounts"][0], id="replacement"):
                save()

        for change in ([new_work, recovered, replaced] if pooled else [new_work]):
            result = d.continuation.native_switch(
                attempt, place, "Task", record, "switch", reserve=change
            )
            self.assertEqual(result, {"withheld": True})
            self.assertFalse((cli / "sent.json").exists())
            save()
        with self.assertRaisesRegex(ValueError, "Caller stopped"):
            d.continuation.native_switch(attempt, place, "Task", record, "switch", reserve=veto)
        self.assertFalse((cli / "sent.json").exists())
        if pooled:
            with self.assertRaises(ValueError):
                call("switch")
        else:
            gates = []
            d.continuation.native_switch(
                attempt, place, "Task", record, "switch", reserve=lambda: gates.append(True)
            )
            self.assertEqual(gates, [True])
        sent = json.loads((cli / "sent.json").read_text())
        self.assertEqual(sent["options"]["messageId"], "reserved")
        agent.update(
            provider="claude",
            model="destination",
            status="idle",
            currentModeId="auto",
            lastError=None,
            runtimeInfo={"sessionId": "11111111-1111-4111-8111-111111111111"},
            persistence={"sessionId": "11111111-1111-4111-8111-111111111111"},
        )
        add(
            None,
            "provider_switch",
            fromProvider="codex",
            fromModel="source",
            toProvider="claude",
            toModel="destination",
            fromSessionId="before",
            toSessionId="11111111-1111-4111-8111-111111111111",
            context=sent["summary"],
        )
        page["activeSegmentStartSeq"] = seq + 1
        save()
        with self.assertRaises(ValueError):
            call("proof")
        add("next", "user_message", messageId="reserved", text=sent["options"]["text"])
        add("next", "assistant_message", text="Completed")
        save()
        # A correct marker, visible input and reply do not prove provider acceptance.
        with self.assertRaises(ValueError):
            call("proof")
        observed = dict(
            sid=agent["runtimeInfo"]["sessionId"], model="destination", blocks=sent["blocks"]
        )
        for changes in (
            dict(model="wrong"),
            dict(sid="other"),
            dict(blocks=sent["blocks"][::-1]),
            dict(blocks=sent["blocks"][1:]),
        ):
            with self.subTest(changes=list(changes)):
                (cli / "observed.json").write_text(json.dumps(dict(observed, **changes)))
                with self.assertRaises(ValueError):
                    call("proof")
        (cli / "observed.json").write_text(json.dumps(observed))
        proof = call("proof")
        self.assertEqual(proof["destination"]["blocks"], switch["intent"]["blocks"])
        self.assertNotEqual(proof["turn"], proof["destination"]["turn"])
        self.assertEqual((proof["marker"], proof["first"]), (seq + 1, seq + 2))
        self.assertNotEqual(proof["session"], session)
        for target, field, value in [
            (rows[seq + 1], "turnId", None),
            (rows[seq + 1]["item"], "messageId", "foreign"),
            (rows[0]["item"], "text", "changed"),
            (rows[seq]["item"], "fromSessionId", "foreign"),
            (rows[seq]["item"], "toSessionId", "foreign"),
            (page, "activeSegmentStartSeq", 2),
            (agent, "currentModeId", "other"),
            (agent, "pendingPermissions", [{}]),
        ]:
            with self.subTest(field=field), patch.dict(target, {field: value}):
                save()
                with self.assertRaises(ValueError):
                    call("proof")
        if not pooled:
            self.check_running_switch(cli, place, attempt, record, page, agent, observed)
            self.assertEqual((cli / "switch-calls").read_text(), ".")
            self.assertFalse((cli / "requests").exists())

    def test_december_24_replay_switches_once_with_passed_proof(self):
        cli = fake_cli(self)
        native = Path(os.environ["PASEO_HANDOFF_FORMATTER"]).resolve(strict=True)
        formatter = (
            cli.parent / "server/dist/server/server/agent/provider-switch/handoff-context.js"
        )
        formatter.parent.mkdir(parents=True)
        formatter.symlink_to(native)
        (cli / "formatter.js").symlink_to(native)
        tool = cli / "opencode"
        tool.write_text(
            "#!" + sys.executable + "\n" + r"""
import json, sys
from pathlib import Path
if sys.argv[1:] == ["api", "server.info"]:
    print(json.dumps({"version": "2.0.0"}))
else:
    data = json.loads(Path("observed.json").read_text())
    sid = data["sid"]
    if sys.argv[1:] == ["api", "session.get", "--param", "sessionID=" + sid]:
        print(json.dumps(data["info"]))
    elif sys.argv[1:] == ["api", "GET", "/api/session/" + sid + "/message?limit=16&order=asc"]:
        print(json.dumps(data["page"]))
    else:
        sys.exit(1)
"""
        )
        tool.chmod(0o700)
        path = patch.dict(
            os.environ, PATH=str(cli) + os.pathsep + os.environ.get("PATH", "")
        )
        path.start()
        self.addCleanup(path.stop)

        lead_id = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"
        probe_id = "11111111-1111-4111-8111-111111111111"
        work_id = "22222222-2222-4222-8222-222222222222"
        reserved_id = "33333333-3333-4333-8333-333333333333"
        limit_text = CLAUDE_LIMIT_TEXTS[0]
        limit_row_text = "[System Error] " + limit_text + "\n\ncode: rate_limit"
        rows = []

        def push(turn, row_type, provider, timestamp, **item):
            seq = len(rows) + 1
            payload = dict(item)
            if "type" in payload:
                self.assertEqual(payload.pop("type"), row_type)
            rows.append(
                dict(
                    seqStart=seq,
                    seqEnd=seq,
                    turnId=turn,
                    provider=provider,
                    timestamp=timestamp,
                    item=dict(type=row_type, **payload),
                )
            )

        def peer(turn, timestamp, message_id, text):
            return dict(
                type="tool_call",
                callId="paseo-agent-message:" + message_id,
                name="agent_message",
                status="completed",
                error=None,
                agentMessage=dict(
                    event="message",
                    sender=dict(id=lead_id),
                    text=text,
                ),
            )

        push(
            "initial", "tool_call", "claude", "2024-12-24T05:15:00.000Z",
            **peer("initial", "2024-12-24T05:15:00.000Z", probe_id, "Spawn the worker"),
        )
        push("initial", "assistant_message", "claude", "2024-12-24T05:15:01.000Z", text="READY")
        push(
            "initial", "tool_call", "claude", "2024-12-24T05:15:02.000Z",
            **peer("initial", "2024-12-24T05:15:02.000Z", work_id, "Lead assignment"),
        )
        for n in range(3, 138):
            item = (
                dict(type="assistant_message", text=f"Progress {n}")
                if n % 2 == 0
                else dict(
                    type="tool_call",
                    callId=f"read-{n}",
                    name="Read",
                    status="completed",
                    detail=dict(type="unknown"),
                )
            )
            if n == 10:
                item = dict(
                    type="tool_call",
                    callId="grep-missing",
                    name="shell",
                    status="failed",
                    error={"message": "Command exited with code 1"},
                    detail=dict(
                        type="shell",
                        command="grep -rn absent .",
                        cwd="/work",
                        exitCode=1,
                        output="",
                    ),
                )
            push("initial", "assistant_message" if item["type"] == "assistant_message" else "tool_call",
                 "claude", "2024-12-24T05:16:00.000Z", **{k: v for k, v in item.items() if k != "type"})
        push(
            None,
            "assistant_message",
            "claude",
            "2024-12-24T05:17:00.000Z",
            text=limit_row_text,
        )
        expiry = "2099-12-31T23:59:59.000Z"
        plugin_row = dict(
            seqStart=140,
            seqEnd=140,
            turnId=None,
            provider="claude",
            timestamp="2024-12-24T05:17:00.000Z",
            item=dict(
                type="plugin",
                pluginId="zerosub",
                kind="zerosub-switch",
                version=1,
                id="switch-1735017420000",
                data=dict(
                    family="claude",
                    reason="exhausted",
                    outcome="stayed",
                    continued=False,
                    continuedIn=None,
                    toProvider=None,
                    toFamily=None,
                    resetsAt=expiry,
                    detail=SAVED_MODEL_GONE,
                    at="2024-12-24T05:17:00.000Z",
                    **{"from": "Primary", "to": "Primary"},
                ),
            ),
        )
        rows.append(plugin_row)
        self.assertEqual(len(rows), 140)
        self.assertEqual(rows[10]["item"]["status"], "failed")
        page = dict(agentId="agent", epoch="generation", activeSegmentStartSeq=0, entries=rows)
        install = dict(
            identity=dict(kind="npm", packageName="@kapybara/zerosub"),
            currentRevision="1.46.0",
        )
        plugin = dict(id="zerosub", enabled=True, status="running", installation=install)
        account = dict(
            id="claude-a",
            label="Primary",
            family="claude",
            auth="subscription",
            status="limited",
            disabled=False,
            limitedUntil=expiry,
            ceilingHit=False,
        )
        backup = dict(
            account,
            id="claude-b",
            label="Backup",
            limitedUntil="2100-01-01T00:00:00.000Z",
        )
        disabled = dict(
            id="claude-disabled",
            label="Disabled",
            family="claude",
            status="disabled",
            disabled=True,
            limitedUntil=None,
            ceilingHit=False,
        )
        pool = dict(
            version=1,
            autoSwitch=True,
            providers={"claude": "claude", "codex": "codex"},
            agents=[
                dict(
                    agentId="agent",
                    family="claude",
                    accountId="claude-a",
                    pendingAccountId=None,
                    waiting=None,
                    allowLimited=False,
                )
            ],
            accounts=[account, backup, disabled],
        )
        agent = dict(
            id="agent",
            title="Task",
            provider="claude",
            model="claude-sonnet",
            currentModeId="auto-review",
            effectiveThinkingOptionId="xhigh",
            status="error",
            lastError=limit_text,
            cwd="/work",
            workspaceId="workspace",
            pendingPermissions=[],
            waitingOn=0,
            runtimeInfo={"sessionId": "claude-session"},
            persistence={"sessionId": "claude-session"},
            labels={"paseo.parent-agent-id": lead_id},
            parentAgentId=lead_id,
        )
        lead = dict(
            id=lead_id,
            status="error",
            pendingPermissions=[],
            persistence={"sessionId": "lead-session"},
            workspaceId="workspace",
            cwd="/work",
            provider="claude",
            model="claude-opus",
        )
        page["agent"] = agent
        host = dict(
            page=page,
            agent=agent,
            agents={lead_id: lead},
            queue=[],
            plugin=plugin,
            pool=pool,
        )

        def save():
            (cli / "page.json").write_text(json.dumps(host))

        save()
        self.assertEqual(len(d.supervision.parent_identity(lead_id)), 64)
        place = dict(cwd="/work", workspace_id="workspace")
        attempt = dict(
            agent_id="agent",
            ready_id=probe_id,
            parent_input=dict(owner=lead_id, id=work_id),
            accepted_id=work_id,
            provider="claude",
            model="claude-sonnet",
            mode="auto-review",
            effort="xhigh",
            account="claude-a",
        )
        checksum = d.continuation.pool_hash(plugin_row["item"])
        session, seq = d.continuation.session(
            place, attempt, "error", rows[-2]["item"], work_id, checksum
        )
        self.assertEqual(seq, 140)
        fields = dict(goal_id="task", brief="Review the evidence.")
        self.assertEqual(
            d.continuation.trigger(
                fields, "error", [row["item"] for row in rows[3:]], pool="claude"
            ),
            "pool_exhausted",
        )
        brief = "Review the evidence.\nReturn the verified result."
        text = d.continuation.instruction({"message_id": work_id}, "nonce", brief=brief)
        self.assertIn(brief, text)
        switch = dict(
            id=reserved_id,
            source={k: attempt[k] for k in ("provider", "model", "mode", "effort", "account")},
            target=dict(
                account="opencode-deepseek",
                provider="opencode",
                model="deepseek/deepseek-flash",
                mode="build",
                effort="max",
            ),
            session=session,
            last=d._sha(limit_row_text),
            error=d._sha(limit_text),
            prior_input=work_id,
            expiry=4102444800000,
            pool=checksum,
        )
        record = dict(
            switch=switch,
            nonce="nonce",
            seq=seq,
            prompt_hash=d._sha(text),
            brief=brief,
            reason="pool_exhausted",
        )

        def call(step, **kwargs):
            return d.continuation.native_switch(attempt, place, "Task", record, step, **kwargs)

        switch["intent"] = call("plan")

        def release():
            (cli / "reserved").touch(exist_ok=False)
            return lambda: None

        call("switch", reserve=release)
        self.assertEqual((cli / "switch-calls").read_text(), ".")
        sent = json.loads((cli / "sent.json").read_text())
        self.assertEqual(sent["options"]["messageId"], reserved_id)
        self.assertEqual(sent["options"]["text"], text)
        self.assertTrue(sent["summary"]["truncated"])
        self.assertGreater(sent["summary"]["includedItems"], 0)
        new_sid = "ses_" + "a" * 24
        agent.update(
            provider="opencode",
            model=switch["target"]["model"],
            status="idle",
            currentModeId=switch["target"]["mode"],
            effectiveThinkingOptionId=switch["target"]["effort"],
            lastError=None,
            runtimeInfo={"sessionId": new_sid},
            persistence={"sessionId": new_sid},
        )
        rows.append(
            dict(
                seqStart=141,
                seqEnd=141,
                turnId=None,
                provider="opencode",
                timestamp="2024-12-24T05:17:03.000Z",
                item=dict(
                    type="provider_switch",
                    fromProvider="claude",
                    fromModel="claude-sonnet",
                    toProvider="opencode",
                    toModel=switch["target"]["model"],
                    fromSessionId="claude-session",
                    toSessionId=new_sid,
                    context=sent["summary"],
                ),
            )
        )
        page["activeSegmentStartSeq"] = 141
        rows.append(
            dict(
                seqStart=142,
                seqEnd=142,
                turnId="next",
                provider="opencode",
                timestamp="2024-12-24T05:17:04.000Z",
                item=dict(type="user_message", messageId=reserved_id, text=text),
            )
        )
        rows.append(
            dict(
                seqStart=143,
                seqEnd=143,
                turnId="next",
                provider="opencode",
                timestamp="2024-12-24T05:17:05.000Z",
                item=dict(type="assistant_message", messageId="reply", text="Completed"),
            )
        )
        ref = dict(providerID="deepseek", id="deepseek-flash", variant="max")
        (cli / "observed.json").write_text(
            json.dumps(
                dict(
                    sid=new_sid,
                    info=dict(
                        id=new_sid,
                        location=dict(directory="/work"),
                        time=dict(created=1),
                        model=ref,
                    ),
                    page=dict(
                        data=[
                            dict(type="user", id="first", text="\n".join(sent["blocks"])),
                            dict(
                                type="assistant",
                                id="second",
                                model=ref,
                                content=[dict(type="text", text="Completed")],
                            ),
                        ],
                        cursor=dict(previous=None),
                    ),
                )
            )
        )
        save()
        proof = call("proof")
        self.assertEqual((proof["marker"], proof["first"]), (141, 142))
        self.assertEqual(proof["destination"]["blocks"], switch["intent"]["blocks"])
        self.assertNotEqual(proof["session"], session)
        self.assertEqual((cli / "switch-calls").read_text(), ".")
        self.assertFalse((cli / "requests").exists())

    def test_usage_limit_with_four_lead_messages_switches_once(self):
        cli = fake_cli(self)
        native = Path(os.environ["PASEO_HANDOFF_FORMATTER"]).resolve(strict=True)
        formatter = (
            cli.parent / "server/dist/server/server/agent/provider-switch/handoff-context.js"
        )
        formatter.parent.mkdir(parents=True)
        formatter.symlink_to(native)
        (cli / "formatter.js").symlink_to(native)
        tool = cli / "opencode"
        tool.write_text(
            "#!" + sys.executable + "\n" + r"""
import json, sys
from pathlib import Path
if sys.argv[1:] == ["api", "server.info"]:
    print(json.dumps({"version": "2.0.0"}))
else:
    data = json.loads(Path("observed.json").read_text())
    sid = data["sid"]
    if sys.argv[1:] == ["api", "session.get", "--param", "sessionID=" + sid]:
        print(json.dumps(data["info"]))
    elif sys.argv[1:] == ["api", "GET", "/api/session/" + sid + "/message?limit=16&order=asc"]:
        print(json.dumps(data["page"]))
    else:
        sys.exit(1)
"""
        )
        tool.chmod(0o700)
        path = patch.dict(
            os.environ, PATH=str(cli) + os.pathsep + os.environ.get("PATH", "")
        )
        path.start()
        self.addCleanup(path.stop)
        lead_id = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"
        probe_id = "11111111-1111-4111-8111-111111111111"
        work_id = "22222222-2222-4222-8222-222222222222"
        lead_ids = [
            "44444444-4444-4444-8444-444444444444",
            "55555555-5555-4555-8555-555555555555",
            "66666666-6666-4666-8666-666666666666",
            "77777777-7777-4777-8777-777777777777",
        ]
        reserved_id = "33333333-3333-4333-8333-333333333333"
        limit_text = CLAUDE_LIMIT_TEXTS[0]
        limit_row_text = "[System Error] " + limit_text + "\n\ncode: rate_limit"
        lead_texts = [f"Lead note {n}" for n in range(4)]
        rows = []

        def peer_row(seq, turn, timestamp, message_id, text):
            rows.append(
                dict(
                    seqStart=seq,
                    seqEnd=seq,
                    turnId=turn,
                    provider="claude",
                    timestamp=timestamp,
                    item=dict(
                        type="tool_call",
                        callId="paseo-agent-message:" + message_id,
                        name="agent_message",
                        status="completed",
                        error=None,
                        agentMessage=dict(
                            event="message",
                            sender=dict(id=lead_id),
                            text=text,
                        ),
                    ),
                )
            )

        peer_row(1, "initial", "2024-12-24T05:00:00.000Z", probe_id, "Probe")
        rows.append(
            dict(
                seqStart=2,
                seqEnd=2,
                turnId="initial",
                provider="claude",
                timestamp="2024-12-24T05:00:01.000Z",
                item=dict(type="assistant_message", text="READY"),
            )
        )
        peer_row(3, "initial", "2024-12-24T05:00:02.000Z", work_id, "Work assignment")
        for n, (message_id, text) in enumerate(zip(lead_ids, lead_texts)):
            peer_row(
                4 + n,
                "initial",
                f"2024-12-24T05:10:0{n}.000Z",
                message_id,
                text,
            )
        rows.append(
            dict(
                seqStart=8,
                seqEnd=8,
                turnId=None,
                provider="claude",
                timestamp="2024-12-24T05:15:00.000Z",
                item=dict(type="assistant_message", text=limit_row_text),
            )
        )
        expiry = "2099-12-31T23:59:59.000Z"
        plugin_row = dict(
            seqStart=9,
            seqEnd=9,
            turnId=None,
            provider="claude",
            timestamp="2024-12-24T05:15:00.000Z",
            item=dict(
                type="plugin",
                pluginId="zerosub",
                kind="zerosub-switch",
                version=1,
                id="switch-1735017300000",
                data=dict(
                    family="claude",
                    reason="exhausted",
                    outcome="stayed",
                    continued=False,
                    continuedIn=None,
                    toProvider=None,
                    toFamily=None,
                    resetsAt=expiry,
                    detail=SAVED_MODEL_GONE,
                    at="2024-12-24T05:15:00.000Z",
                    **{"from": "Primary", "to": "Primary"},
                ),
            ),
        )
        rows.append(plugin_row)
        page = dict(agentId="agent", epoch="generation", activeSegmentStartSeq=0, entries=rows)
        install = dict(
            identity=dict(kind="npm", packageName="@kapybara/zerosub"),
            currentRevision="1.46.0",
        )
        plugin = dict(id="zerosub", enabled=True, status="running", installation=install)
        account = dict(
            id="claude-a",
            label="Primary",
            family="claude",
            auth="subscription",
            status="limited",
            disabled=False,
            limitedUntil=expiry,
            ceilingHit=False,
        )
        pool = dict(
            version=1,
            autoSwitch=True,
            providers={"claude": "claude", "codex": "codex"},
            agents=[
                dict(
                    agentId="agent",
                    family="claude",
                    accountId="claude-a",
                    pendingAccountId=None,
                    waiting=None,
                    allowLimited=False,
                )
            ],
            accounts=[
                account,
                dict(
                    account,
                    id="claude-b",
                    label="Backup",
                    limitedUntil="2100-01-01T00:00:00.000Z",
                ),
            ],
        )
        agent = dict(
            id="agent",
            title="Task",
            provider="claude",
            model="claude-sonnet",
            currentModeId="auto-review",
            effectiveThinkingOptionId="xhigh",
            status="error",
            lastError=limit_text,
            cwd="/work",
            workspaceId="workspace",
            pendingPermissions=[],
            waitingOn=0,
            runtimeInfo={"sessionId": "claude-session"},
            persistence={"sessionId": "claude-session"},
            labels={"paseo.parent-agent-id": lead_id},
            parentAgentId=lead_id,
        )
        lead = dict(
            id=lead_id,
            status="error",
            pendingPermissions=[],
            persistence={"sessionId": "lead-session"},
            workspaceId="workspace",
            cwd="/work",
            provider="claude",
            model="claude-opus",
        )
        page["agent"] = agent
        host = dict(
            page=page,
            agent=agent,
            agents={lead_id: lead},
            queue=[],
            plugin=plugin,
            pool=pool,
        )
        (cli / "page.json").write_text(json.dumps(host))
        place = dict(cwd="/work", workspace_id="workspace")
        attempt = dict(
            agent_id="agent",
            ready_id=probe_id,
            parent_input=dict(owner=lead_id, id=work_id),
            accepted_id=work_id,
            provider="claude",
            model="claude-sonnet",
            mode="auto-review",
            effort="xhigh",
            account="claude-a",
        )
        checksum = d.continuation.pool_hash(plugin_row["item"])
        session, seq = d.continuation.session(
            place, attempt, "error", rows[-2]["item"], lead_ids[-1], checksum
        )
        self.assertEqual(seq, 9)
        mapped = [
            dict(type="parent_input", messageId=probe_id, text="Probe"),
            dict(type="assistant_message", text="READY"),
            dict(type="parent_input", messageId=work_id, text="Work assignment"),
            *[
                dict(type="parent_input", messageId=message_id, text=text)
                for message_id, text in zip(lead_ids, lead_texts)
            ],
            rows[-2]["item"],
            rows[-1]["item"],
        ]
        state = dict(
            attempts=[attempt],
            recovery=dict(attempts=[], zerosub=True),
        )
        info = dict(Status="error")
        self.assertTrue(d._usage_limit(state, info, mapped))
        receipt = dict(status="accepted")
        accepted = []
        self.assertIsNotNone(
            d._correlate(
                state,
                mapped,
                receipt,
                place,
                "Task",
                lambda: accepted.append(True),
                running=False,
                limit=d._usage_limit(state, info, mapped),
            )
        )
        self.assertEqual((receipt["status"], accepted), ("accepted", []))
        leads = d._lead_messages(mapped, state, attempt)
        self.assertEqual(leads, lead_texts)
        brief = "Review the evidence.\nReturn the verified result."
        text = d.continuation.instruction(
            {"message_id": work_id}, "nonce", brief=brief, leads=leads
        )
        self.assertIn(brief, text)
        for lead_text in lead_texts:
            self.assertIn(lead_text, text)
        switch = dict(
            id=reserved_id,
            source={k: attempt[k] for k in ("provider", "model", "mode", "effort", "account")},
            target=dict(
                account="opencode-deepseek",
                provider="opencode",
                model="deepseek/deepseek-flash",
                mode="build",
                effort="max",
            ),
            session=session,
            last=d._sha(limit_row_text),
            error=d._sha(limit_text),
            prior_input=lead_ids[-1],
            expiry=4102444800000,
            pool=checksum,
        )
        record = dict(
            switch=switch,
            nonce="nonce",
            seq=seq,
            prompt_hash=d._sha(text),
            brief=brief,
            leads=leads,
            reason="pool_exhausted",
        )

        def call(step, **kwargs):
            return d.continuation.native_switch(attempt, place, "Task", record, step, **kwargs)

        switch["intent"] = call("plan")
        call("switch", reserve=lambda: (cli / "reserved").touch(exist_ok=False))
        self.assertEqual((cli / "switch-calls").read_text(), ".")
        sent = json.loads((cli / "sent.json").read_text())
        self.assertEqual(sent["options"]["text"], text)
        for lead_text in lead_texts:
            self.assertIn(lead_text, sent["options"]["text"])
        new_sid = "ses_" + "b" * 24
        agent.update(
            provider="opencode",
            model=switch["target"]["model"],
            status="idle",
            currentModeId=switch["target"]["mode"],
            effectiveThinkingOptionId=switch["target"]["effort"],
            lastError=None,
            runtimeInfo={"sessionId": new_sid},
            persistence={"sessionId": new_sid},
        )
        rows.append(
            dict(
                seqStart=10,
                seqEnd=10,
                turnId=None,
                provider="opencode",
                timestamp="2024-12-24T05:15:03.000Z",
                item=dict(
                    type="provider_switch",
                    fromProvider="claude",
                    fromModel="claude-sonnet",
                    toProvider="opencode",
                    toModel=switch["target"]["model"],
                    fromSessionId="claude-session",
                    toSessionId=new_sid,
                    context=sent["summary"],
                ),
            )
        )
        page["activeSegmentStartSeq"] = 10
        rows.append(
            dict(
                seqStart=11,
                seqEnd=11,
                turnId="next",
                provider="opencode",
                timestamp="2024-12-24T05:15:04.000Z",
                item=dict(type="user_message", messageId=reserved_id, text=text),
            )
        )
        rows.append(
            dict(
                seqStart=12,
                seqEnd=12,
                turnId="next",
                provider="opencode",
                timestamp="2024-12-24T05:15:05.000Z",
                item=dict(type="assistant_message", messageId="reply", text="Completed"),
            )
        )
        ref = dict(providerID="deepseek", id="deepseek-flash", variant="max")
        (cli / "observed.json").write_text(
            json.dumps(
                dict(
                    sid=new_sid,
                    info=dict(
                        id=new_sid,
                        location=dict(directory="/work"),
                        time=dict(created=1),
                        model=ref,
                    ),
                    page=dict(
                        data=[
                            dict(type="user", id="first", text="\n".join(sent["blocks"])),
                            dict(
                                type="assistant",
                                id="second",
                                model=ref,
                                content=[dict(type="text", text="Completed")],
                            ),
                        ],
                        cursor=dict(previous=None),
                    ),
                )
            )
        )
        (cli / "page.json").write_text(json.dumps(host))
        proof = call("proof")
        self.assertEqual((proof["marker"], proof["first"]), (10, 11))
        self.assertEqual((cli / "switch-calls").read_text(), ".")
        self.assertFalse((cli / "requests").exists())

    def check_running_switch(self, cli, place, attempt, record, page, agent, observed):
        # Only a second running snapshot after the SDK read can arm the witness.
        stream = """
          subscribeAgentTimeline(id, callback) {
            this.callback=callback;
            return {subscriptionId:"sub", ready:Promise.resolve(), release:async()=>{}};
          },
          async fetchAgentTimeline() {
            const doc=load();
            if (!this.callback) return doc.page;
            if (this.done) return this.done;
            const reads=fs.readFileSync("provider-reads","utf8").length;
            if (reads && doc.progress) {
              const next=doc.running.entries.at(-1).seqEnd+1;
              doc.running.entries.push({seqStart:next,seqEnd:next,provider:"claude",turnId:"next",
                item:{type:"tool_call",callId:"read",name:"Read",status:"completed"}});
              const tail=doc.page.entries.at(-1);
              doc.page.entries.splice(-1,0,doc.running.entries.at(-1));
              tail.seqStart++;tail.seqEnd++;
              if (reads>1) {
                this.done=doc.page;
                setImmediate(()=>doc.events.forEach(this.callback));
              }
              return doc.running;
            }
            if (reads) {
              if (doc.expanding) doc.running.entries.at(-1).seqEnd++;
              this.done=doc.page;
              if (doc.drift) doc.running.agent.workspaceId="changed";
              if (doc.bound) doc.running.agent.runtimeInfo.sessionId=doc.agent.persistence.sessionId;
              if (doc.early) this.callback(doc.early);
              setImmediate(()=>doc.events.forEach(this.callback));
            }
            return doc.running;
          },
        """
        client = cli / "node_modules/@getpaseo/client/fixture.js"
        client.write_text(CLIENT.replace("fetchAgentTimeline:async()=>load().page,", stream))
        reads = cli / "provider-reads"
        labels = dict(operation="task")
        agent.update(labels=labels)
        agent["runtimeInfo"].update(provider="claude", model="destination")
        agent["persistence"].update(provider="claude")
        page.update(agent=agent, projection="projected", direction="tail", error=None,
                    hasOlder=False, hasNewer=False, gap=False, reset=False, staleCursor=False)
        rows = page["entries"]
        metrics = [dict(label="Model", value="destination")]
        rows[-2].update(provider="claude")
        rows[-1].update(provider="claude", turnMetrics=metrics)
        rows[-1]["item"]["messageId"] = "result"
        seq = rows[-1]["seqEnd"]
        rows[-1].update(seqStart=seq + 1, seqEnd=seq + 1)
        rows.insert(-1, dict(seqStart=seq, seqEnd=seq, provider="claude", turnId="next",
                             item=dict(type="tool_call", callId="edit", name="Edit", status="completed")))
        running = deepcopy(page)
        running["entries"].pop()
        live = running["agent"]
        live.update(status="running", activeTurn=dict(turnId="next"))
        live["runtimeInfo"].pop("sessionId")
        event = dict(type="agent_stream", payload=dict(
            agentId="id", subscriptionId="sub", timestamp="2030-01-01T00:00:00Z",
            event=dict(type="turn_completed", provider="claude", turnId="next", metrics=metrics)))
        state = dict(recovery=dict(attempts=[record], session=record["switch"]["session"]))
        target = {**attempt, **record["switch"]["target"]}
        marker = running["entries"][record["seq"]]["item"]
        thread = deepcopy(event)
        thread["payload"]["event"] = dict(
            type="thread_started", provider="claude", sessionId=observed["sid"]
        )
        for case, subject, change in (
            ("verified", live, {}),
            ("empty before progress", observed, dict(lag="empty")),
            ("input before progress", observed, dict(lag="input")),
            ("changed provider input ID", observed, dict(lag="rotation")),
            ("slow transcript", observed, dict(inputOnly=True)),
            ("input alone", observed, dict(inputOnly=True)),
            ("same growing tool", observed, dict(inputOnly=True)),
            ("wrong input", observed, dict(inputOnly=True, blocks=observed["blocks"][::-1])),
            ("rotation before arming", thread["payload"]["event"], dict(sessionId="other")),
            ("rotation while armed", thread["payload"]["event"], dict(sessionId="other")),
            ("wrong thread provider", thread["payload"]["event"], dict(provider="codex")),
            ("wrong subscription", thread["payload"], dict(subscriptionId="other")),
            ("foreign activity", running["entries"][-1], dict(turnId="other")),
            ("changed history", running["entries"][0]["item"], dict(text="other")),
            ("stale marker", marker, dict(toSessionId="other")),
            ("wrong workspace", live, dict(workspaceId="other")),
            ("reordered blocks", observed, dict(blocks=observed["blocks"][::-1])),
            ("changed after SDK", live, {}),
            ("missing idle ID", agent["runtimeInfo"], dict(sessionId=None)),
        ):
            with self.subTest(case=case), patch.dict(subject, change):
                reads.write_text("")
                (cli / "observed.json").write_text(json.dumps(observed))
                (cli / "page.json").write_text(json.dumps(dict(
                    page=page, running=running, agent=agent,
                    bound=case in ("slow transcript", "wrong input"),
                    early=thread if case == "rotation before arming" else None,
                    events=[event] if case == "rotation before arming" else [thread, event],
                    expanding=case == "same growing tool",
                    queue=[], progress="lag" in observed, drift=case == "changed after SDK")))
                history = [row["item"] for row in running["entries"]]
                terminal = d.reply.wait(state, target, labels, history, 2, place=place, title="Task")
                if "lag" in observed:
                    self.assertEqual(reads.read_text(), "..")
                    if observed["lag"] == "rotation":
                        self.assertFalse(terminal)
                    else:
                        self.assertTrue(terminal)
                        self.assertEqual(terminal["destination"]["turn"], d._sha("native-message"))
                    continue
                self.assertLessEqual(len(reads.read_text()), 1)
                if case == "slow transcript":
                    self.assertTrue(terminal)
                    self.assertNotIn("destination", terminal)
                    self.assertEqual(terminal["pendingTurn"], d._sha("native-message"))
                    self.assertEqual(reads.read_text(), ".")
                elif case == "verified":
                    self.assertTrue(terminal)
                    self.assertEqual(reads.read_text(), ".")
                    admission = d.continuation.native_switch(target, place, "Task", record, "proof")
                    self.assertEqual(terminal["destination"], admission["destination"])
                    self.assertEqual(reads.read_text(), "..")
                else:
                    self.assertFalse(terminal)

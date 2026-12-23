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
from kontor_fleet import dispatch as d  # noqa: E402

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
  fetchAgent:async()=>({agent:load().agent}),
  listAgentQueue:async()=>{
    const {queue,held}=load();
    fs.writeFileSync("queue-read","");
    return {held:held??false,items:queue};
  },
  listPlugins:async()=>load().plugin?[load().plugin]:[],
  invokePluginRpc:async(id,method,input)=>{
    if(id!=="zerosub" || method!=="zerosub.state" || JSON.stringify(input)!=="{}") throw Error();
    return load().pool;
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

    def test_parent_step_accepts_waiting_and_missing_runtime_session(self):
        def proof(agent):
            (self.cli / "page.json").write_text(
                json.dumps(dict(self.host, agent=agent))
            )
            return d.supervision.parent_identity("agent")

        base = proof(self.agent)
        self.assertEqual(len(base), 64)
        self.assertEqual(proof(dict(self.agent, waitingOn=1)), base)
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
        for revision in ("1.35.0", "1.34.0"):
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
                dict(seqStart=seq, seqEnd=seq, turnId=turn, item=dict(type=row_type, **options))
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
        with self.assertRaises(ValueError):
            d.supervision.parent_identity("id")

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
            with patch.dict(
                data, detail="Or continue on Claude in a new agent from the account button."
            ):
                save()
                self.assertEqual(read(), (session, seq))
            for target, field, value in [
                (install, "currentRevision", "1.35.0"),
                (install, "currentRevision", "1.34.0"),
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

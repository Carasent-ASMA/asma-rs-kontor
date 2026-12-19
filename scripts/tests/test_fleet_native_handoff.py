"""Run the native bridge against the qualified formatter and a fully local fake transport."""

import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(
    0, str(Path(__file__).resolve().parents[2] / "workflow/skills/epic-orchestration/scripts")
)
from kontor_fleet import dispatch as d  # noqa: E402

# No connection to a running host or real provider. The SDK client and daemon
# discovery modules are fixtures. Only the installed pure handoff formatter is shared.
CLIENT = r"""
import fs from "node:fs";
import {buildProviderSwitchHandoff} from "../../../formatter.js";
const load=()=>JSON.parse(fs.readFileSync("page.json","utf8"));
export function createHostClient(){
 return {
  connect:async()=>{},close:async()=>{},
  getLastServerInfoMessage:()=>({serverId:"host",features:{providerSwitching:true}}),
  fetchAgentTimeline:async()=>load().page,
  fetchAgent:async()=>({agent:load().agent}),
  listAgentQueue:async()=>({held:false,items:load().queue}),
  switchAgentProvider:async(id,options)=>{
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
export const getSessionMessages=async()=>[
  {type:"user",session_id:data().sid,uuid:"native-message",
   message:{role:"user",content:data().blocks.map(text=>({type:"text",text}))}},
  {type:"assistant",session_id:data().sid,
   message:{role:"assistant",model:data().model,content:[{type:"text",text:"done"}]}}
];
"""

FILES = """
export const readDaemonInstance=async()=>({serverId:"host",listen:"127.0.0.1:1"});
export const resolvePaseoHome=()=>".";
export const readLocalCredentialForTarget=()=>undefined;
export const isSameDaemonInstance=()=>true;
"""


@unittest.skipUnless(
    os.environ.get("PASEO_HANDOFF_FORMATTER"), "needs the qualified Paseo formatter"
)
class NativeHandoff(unittest.TestCase):
    def test_first_turn_not_settings_or_acknowledgement(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        root = Path(folder.name).resolve()
        env = patch.dict(os.environ, XDG_DATA_HOME=str(root), PASEO_HOST="")
        env.start()
        self.addCleanup(env.stop)
        cli = root / "paseo/qualified-runtime/current/source/packages/cli"
        for name, key, source in [("client", "node", CLIENT), ("server", "daemon-files", FILES)]:
            module = cli / "node_modules/@getpaseo" / name
            module.mkdir(parents=True)
            (module / "package.json").write_text(
                json.dumps({"type": "module", "exports": {"./" + key: "./fixture.js"}})
            )
            (module / "fixture.js").write_text(source)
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

        def add(turn, kind, **options):
            seq = len(rows) + 1
            rows.append(
                dict(seqStart=seq, seqEnd=seq, turnId=turn, item=dict(type=kind, **options))
            )

        add("initial", "user_message", messageId="input", text="Continue the saved draft")
        last = "[System Error] Quota exceeded"
        add(None, "assistant_message", text=last)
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
                json.dumps(dict(page=page, agent=agent, queue=queue or []))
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
                for change in (dict(pendingPermissions=[{}]), dict(waitingOn=1), dict(persistence={})):
                    with patch.dict(agent, **change):
                        save()
                        with self.assertRaises(ValueError):
                            d.supervision.parent_identity("id")
        save()
        with self.assertRaises(ValueError):
            d.supervision.parent_identity("id")
        session, _ = d.continuation.session(place, attempt, "error", rows[-1]["item"], "input")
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
            seq=2,
            prompt_hash=d._sha(d.continuation.instruction({"message_id": "input"}, "nonce")),
        )

        def call(step):
            return d.continuation.native_switch(attempt, place, "Task", record, step)

        switch["intent"] = call("plan")
        self.assertNotEqual(switch["intent"]["composed"], record["prompt_hash"])
        save(["other work"])
        with self.assertRaises(ValueError):
            call("switch")
        self.assertFalse((cli / "sent.json").exists())
        save()
        with self.assertRaises(ValueError):
            call("switch")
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
        page["activeSegmentStartSeq"] = 3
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
        self.assertEqual((proof["marker"], proof["first"]), (3, 4))
        self.assertNotEqual(proof["session"], session)
        for target, field, value in [
            (rows[3], "turnId", None),
            (rows[3]["item"], "messageId", "foreign"),
            (rows[0]["item"], "text", "changed"),
            (rows[2]["item"], "fromSessionId", "foreign"),
            (rows[2]["item"], "toSessionId", "foreign"),
            (page, "activeSegmentStartSeq", 2),
            (agent, "currentModeId", "other"),
            (agent, "pendingPermissions", [{}]),
        ]:
            with self.subTest(field=field), patch.dict(target, {field: value}):
                save()
                with self.assertRaises(ValueError):
                    call("proof")

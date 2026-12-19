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
  listPlugins:async()=>load().plugin?[load().plugin]:[],
  invokePluginRpc:async(id,method,input)=>{
    if(id!=="zerosub" || method!=="zerosub.state" || JSON.stringify(input)!=="{}") throw Error();
    return load().pool;
  },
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


@unittest.skipUnless(
    os.environ.get("PASEO_HANDOFF_FORMATTER"), "needs the qualified Paseo formatter"
)
class NativeHandoff(unittest.TestCase):
    def test_first_turn_not_settings_or_acknowledgement(self):
        self.exercise(False)

    def test_exhausted_pool_requires_owner_release_and_live_recheck(self):
        self.exercise(True)

    def exercise(self, pooled):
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

        def add(turn, row_type, **options):
            seq = len(rows) + 1
            rows.append(
                dict(seqStart=seq, seqEnd=seq, turnId=turn, item=dict(type=row_type, **options))
            )

        add("initial", "user_message", messageId="input", text="Continue the saved draft")
        last = "[System Error] Quota exceeded"
        add(None, "assistant_message", text=last)
        install = dict(
            identity=dict(kind="npm", packageName="@kapybara/zerosub"), currentRevision="1.35.0"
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
                    dict(waitingOn=1),
                    dict(persistence={}),
                ):
                    with patch.dict(agent, **change):
                        save()
                        with self.assertRaises(ValueError):
                            d.supervision.parent_identity("id")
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

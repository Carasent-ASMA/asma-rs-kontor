"""A lead correction uses the same worker as a new watched job."""

from __future__ import annotations

import hashlib
import json
import os
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import unittest
import uuid
from contextlib import closing
from copy import deepcopy
from datetime import datetime, timedelta, timezone
from pathlib import Path
from unittest.mock import patch

import yaml

sys.path.insert(
    0, str(Path(__file__).resolve().parents[2] / "workflow/skills/epic-orchestration/scripts")
)
from test_fleet_native_handoff import fake_cli  # noqa: E402
from kontor_fleet import dispatch as d, watcher  # noqa: E402

BINDING_BUILD = "team/example/make"
BINDING_CHECK = "team/example/check"
BINDING_CHAIN = "team/example/chain"
LEAD = "11111111-1111-4111-8111-111111111111"
LEAD_OTHER = "22222222-2222-4222-8222-222222222222"
GRANT = "synthetic-watch-grant"
EXPIRES = "2099-01-01T00:00:00Z"
PROJECT_NAME = "ESW • SYN-1"
SPACE_NAME = "TSW • SYN-2"
BUILD_BRIEF = "DEV • SYN-2 • Build the change\nCommit one synthetic change."
CHECK_BRIEF = "QA • SYN-2 • Check the change\nReview the work and return a verdict."
FIX_BRIEF = "DEV • SYN-2 • Correct the findings\nAddress the checker findings."
PROBE_SUFFIX = (
    "\nPlacement check only. No tools or task effects. Reply READY and end this turn."
)

POLICY = f"""schema_version: 2
domains:
  red_domain: {{provider: codex, accounts: [acct-red, acct-red2]}}
  green_domain: {{provider: opencode, accounts: [acct-green]}}
  blue_domain: {{provider: claude, accounts: [acct-blue]}}
models:
  build-model: {{domain: red_domain, id: model-r, vendor: red, efforts: [high]}}
  check-model: {{domain: green_domain, id: deepseek/deepseek-flash, vendor: green, efforts: [high]}}
  claude-model: {{domain: blue_domain, id: model-c, vendor: claude, efforts: [high]}}
chains:
  build: [[build-model@high]]
  check: [[check-model@high], [build-model@high]]
  chain-claude: [[claude-model@high], [check-model@high], [build-model@high]]
  chain-opencode: [[check-model@high], [claude-model@high], [build-model@high]]
bindings:
  {BINDING_BUILD}: build
  {BINDING_CHECK}: check
  {BINDING_CHAIN}: chain-claude
rules:
  independent_of:
    {BINDING_CHECK}: {BINDING_BUILD}
"""
HOST = """schema_version: 1
provider_accounts:
  acct-red:
    provider: codex
    native_alias: codex
    serves: {build-model: model-r}
    efforts: [high]
  acct-red2:
    provider: codex
    native_alias: codex
    serves: {build-model: model-r}
    efforts: [high]
  acct-green:
    provider: opencode
    native_alias: opencode
    serves: {check-model: deepseek/deepseek-flash}
    efforts: [high]
  acct-blue:
    provider: claude
    native_alias: claude
    serves: {claude-model: model-c}
    efforts: [high]
routes:
  red_domain: [acct-red, acct-red2]
  green_domain: [acct-green]
  blue_domain: [acct-blue]
"""
TOOLING = """direct_delivery:
  recovery_scope: fleet
  slot_roles: {make: DEV, check: QA, chain: DEV}
  modes: {claude: auto-review, codex: auto-review, opencode: build}
"""
LIMIT_TEXT = "You've hit your usage limit"
LIMIT_ROW = "[System Error] " + LIMIT_TEXT + "\n\ncode: rate_limit"
LIMIT_EXPIRY = "2099-12-31T23:59:59.000Z"
WORKER_BUSY = "This worker is still working. Wait until it finishes and run the command again."
SELECTOR = """schema_version: 1
fleet: orchestration/fleet.yml
project: {key: SYN, fleet: orchestration/fleet.yml, resource_roots: {a: example/a}}
"""
REAL_LS_FIELDS = frozenset(
    (
        "id", "shortId", "name", "provider", "thinking", "status", "cwd",
        "created", "createdAt", "updatedAt", "lastUserMessageAt", "archivedAt",
        "backgroundWork", "waitingOn", "background", "labels", "workspaceId",
    )
)
REAL_INSPECT_FIELDS = frozenset(
    (
        "Id", "Name", "Provider", "Model", "Thinking", "Status", "Archived",
        "ArchivedAt", "Mode", "Cwd", "CreatedAt", "UpdatedAt", "LastUsage",
        "Capabilities", "AvailableModes", "PendingPermissions", "Worktree",
        "ParentAgentId",
    )
)

# The bridge's host client is the only SDK surface used here. State lives in
# page.json; requests are appended so Python can project the worker's answer.
CLIENT = r"""
import fs from "node:fs";
const load=()=>JSON.parse(fs.readFileSync("page.json","utf8"));
export function createHostClient(){
 return {
  connect:async()=>{},close:async()=>{},
  getLastServerInfoMessage:()=>({serverId:load().host??"host",features:{
    providerSwitching:true,agentMessageProvenance:true,agentMessageQueue:true,
    committedTurnCompletion:false,timelineRewindOperations:true
  }}),
  fetchAgentTimeline:async(id,options)=>{
    const doc=load();
    const hook=doc.mutateReadyRead;
    if (hook && hook.id===id) {
      const countFile="mutate-reads";
      const count=fs.existsSync(countFile)?Number(fs.readFileSync(countFile,"utf8")):0;
      fs.writeFileSync(countFile,String(count+1));
      if (count+1===(hook.at??2)) {
        const page=doc.pages?.[id] ?? doc.page;
        const change=hook.change;
        if (page.agent) Object.assign(page.agent,change);
        if (doc.agents?.[id]) Object.assign(doc.agents[id],change);
        if (hook.apply) {
          fs.appendFileSync("mutations",JSON.stringify({id,change})+"\n");
        }
        fs.writeFileSync("page.json",JSON.stringify(doc));
      }
    }
    return doc.pages?.[id] ?? doc.page;
  },
  fetchAgent:async(options)=>{
    const doc=load(), id=options?.agentId;
    return {agent:(doc.agents && id && doc.agents[id]) || doc.agent};
  },
  listAgentQueue:async()=>({held:false,items:[]}),
  listPlugins:async()=>load().plugins??[],
  invokePluginRpc:async(id,method,input)=>{
    const doc=load();
    if(id!=="zerosub" || method!=="zerosub.state" || JSON.stringify(input)!=="{}") throw Error();
    return doc.pool;
  },
  sendAgentMessage:async(id,text,options)=>{
    fs.appendFileSync("requests",JSON.stringify({id,text,options})+"\n");
    const doc=load();
    if (doc.loseAck || (doc.loseReadyAck && text.includes("Placement check only.")) ||
        (doc.loseOrderAck && !text.includes("Placement check only.") &&
         !text.startsWith("Continue unfinished work on the original task")))
      throw Error("lost acknowledgement");
    return {deliveryStatus:"queued",messageId:options.messageId,activeTurnBehavior:"queue"};
  },
  switchAgentProvider:async(id,options)=>{
    const {buildProviderSwitchHandoff}=await import("../../../formatter.js");
    const doc=load(), page=doc.pages?.[id] ?? doc.page;
    const agent=doc.agents?.[id] ?? doc.agent;
    const total=doc.historyCounts?.[id] ?? page.entries.length;
    const {summary,attachment}=buildProviderSwitchHandoff({
      rows:page.entries.slice(-80),hasOlder:total>80,
      fromProvider:agent.provider,toProvider:options.provider,
      agentTitle:agent.title,cwd:agent.cwd
    });
    const blocks=attachment?[attachment.text,options.text]:[options.text];
    fs.appendFileSync("switch-requests",JSON.stringify({
      id,options,summary,blocks
    })+"\n");
    return {ok:true};
  }
 };
}
"""
CLAUDE_SDK = r"""
import fs from "node:fs";
const data=()=>JSON.parse(fs.readFileSync("observed.json","utf8"));
export const getSessionInfo=async()=>({sessionId:data().sid,cwd:data().cwd});
export const getSessionMessages=async()=>[
  {type:"user",session_id:data().sid,uuid:"native-message",
   message:{role:"user",content:data().blocks.map(text=>({type:"text",text}))}},
  {type:"assistant",session_id:data().sid,
   message:{role:"assistant",model:data().model,content:[{type:"text",text:"Moved."}]}}
];
"""
OPENCODE_TOOL = r"""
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
FORMATTER_PATH = (
    os.environ.get("PASEO_HANDOFF_FORMATTER")
    or str(
        Path.home()
        / ".local/share/paseo/qualified-runtime/current/source/packages/server"
        / "dist/server/server/agent/provider-switch/handoff-context.js"
    )
)
HAS_FORMATTER = Path(FORMATTER_PATH).is_file()


def sha(text: str) -> str:
    return hashlib.sha256(text.encode()).hexdigest()


class World:
    """Fake Paseo state shared by the CLI boundary and the real Node bridge."""

    def __init__(self, test: unittest.TestCase, root: Path, cli: Path, cwd: Path):
        self.test = test
        self.root = root
        self.cli = cli
        self.cwd = cwd
        self.lead = LEAD
        self.grant = GRANT
        self.hide_workers_in_ls = False
        self.empty_logs_once: str | None = None
        self.dirty_after_inspect = False
        self.dirty_before_checkout = False
        self.agents: dict[str, dict] = {}
        self.parents: dict[str, dict] = {
            LEAD: self.parent(LEAD, "lead-session"),
            LEAD_OTHER: self.parent(LEAD_OTHER, "other-lead-session"),
        }
        self.lead_chats: dict[str, list[dict]] = {}
        self.log_hooks: dict[str, object] = {}
        self.processed = 0
        self.switch_processed = 0
        self.switch_calls: list[dict] = []
        self.plugins: list[dict] = []
        self.pool: dict | None = None
        self.account_override = None
        self.route_force = None
        self.answer_ready = True
        self.auto_resume_answer = True
        self.drop_order = False
        self.lose_ack = False
        self.lose_ready_ack = False
        self.lose_order_ack = False
        self.overflow_after_ready = 0
        self.ready_answer = "READY"
        self.update_calls: list[dict] = []
        self.refuse_update = False
        self.refuse_update_ids: set[str] = set()
        self.update_noop = False
        self.ls_calls = 0
        self.ready_status = "idle"
        self.ready_last_error = None
        self.mutate_ready_read = None
        self.mutation_processed = 0
        self.answer_on_wait = False
        self.real_run = subprocess.run
        self.write()

    def parent(self, identity: str, session: str) -> dict:
        return dict(
            id=identity,
            title="Synthetic lead",
            status="idle",
            archivedAt=None,
            pendingPermissions=[],
            internal=False,
            labels={},
            runtimeInfo=dict(sessionId=session, provider="codex"),
            persistence=dict(sessionId=session, provider="codex"),
            workspaceId="w",
            cwd=str(self.cwd),
            provider="codex",
            model="model-r",
            updatedAt="2026-01-01T00:00:00.000Z",
        )

    def worker(
        self,
        identity: str,
        title: str,
        labels: dict,
        *,
        provider: str,
        model: str,
        mode: str,
        effort: str = "high",
        parent: str | None = None,
    ) -> dict:
        session = "session-" + identity
        agent = dict(
            id=identity,
            title=title,
            cwd=str(self.cwd),
            workspaceId="w",
            labels=deepcopy(labels),
            provider=provider,
            model=model,
            mode=mode,
            effort=effort,
            status="idle",
            attentionReason=None,
            archivedAt=None,
            lastError=None,
            providerUnavailable=False,
            waitingOn=0,
            pendingPermissions=[],
            activeTurn=None,
            nextTurnPending=False,
            internal=False,
            parentAgentId=parent,
            backgroundWork=dict(runningCount=0),
            runtimeInfo=dict(sessionId=session, provider=provider, model=model),
            persistence=dict(sessionId=session, provider=provider),
            createdAt="2026-01-01T00:00:00.000Z",
            updatedAt="2026-01-01T00:00:00.000Z",
            entries=[],
            messages=[],
            current_turn=None,
            pending_ready_turn=None,
            active_segment_start=0,
        )
        if parent:
            agent["labels"]["paseo.parent-agent-id"] = parent
        self.agents[identity] = agent
        return agent

    def add_entry(
        self,
        agent: dict,
        item: dict,
        turn: str | None,
        *,
        metrics=False,
        timestamp: str | None = None,
    ) -> None:
        entries = agent["entries"]
        seq = entries[-1]["seqEnd"] + 1 if entries else 1
        entry = dict(
            item=deepcopy(item),
            seqStart=seq,
            seqEnd=seq,
            provider=agent["provider"],
            timestamp=timestamp or f"2026-01-01T00:00:{seq % 60:02d}.000Z",
            turnId=turn,
            sourceSeqRanges=[dict(startSeq=seq, endSeq=seq)],
        )
        if metrics:
            entry["turnMetrics"] = [dict(label="Time", value="1s")]
        entries.append(entry)

    def peer(self, sender: str, text: str, identity: str) -> dict:
        return dict(
            type="tool_call",
            name="agent_message",
            callId="paseo-agent-message:" + identity,
            status="completed",
            error=None,
            agentMessage=dict(event="message", sender=dict(id=sender), text=text),
        )

    def agent_obj(self, agent: dict) -> dict:
        return dict(
            id=agent["id"],
            title=agent["title"],
            labels=deepcopy(agent["labels"]),
            cwd=agent["cwd"],
            provider=agent["provider"],
            model=agent["model"],
            currentModeId=agent["mode"],
            effectiveThinkingOptionId=agent["effort"],
            thinkingOptionId=agent["effort"],
            workspaceId=agent["workspaceId"],
            status=agent["status"],
            attentionReason=agent["attentionReason"],
            archivedAt=agent["archivedAt"],
            lastError=agent["lastError"],
            providerUnavailable=agent["providerUnavailable"],
            waitingOn=agent["waitingOn"],
            pendingPermissions=deepcopy(agent["pendingPermissions"]),
            activeTurn=agent["activeTurn"],
            nextTurnPending=agent["nextTurnPending"],
            internal=agent["internal"],
            parentAgentId=agent["parentAgentId"],
            backgroundWork=deepcopy(agent["backgroundWork"]),
            runtimeInfo=deepcopy(agent["runtimeInfo"]),
            persistence=deepcopy(agent["persistence"]),
            updatedAt=agent["updatedAt"],
        )

    def page(self, agent: dict, limit: int = 1000) -> dict:
        entries = deepcopy(agent["entries"][-limit:])
        history = agent["entries"]
        window = dict(
            minSeq=history[0]["seqStart"] if history else 0,
            maxSeq=entries[-1]["seqEnd"] if entries else 0,
            nextSeq=(entries[-1]["seqEnd"] if entries else 0) + 1,
        )
        return dict(
            agentId=agent["id"],
            agent=deepcopy(self.agent_obj(agent)),
            epoch="epoch",
            activeSegmentStartSeq=agent.get("active_segment_start", 0),
            entries=entries,
            projection="projected",
            direction="tail",
            retirements=[],
            error=None,
            reset=False,
            gap=False,
            staleCursor=False,
            hasOlder=len(history) > limit,
            hasNewer=False,
            window=window,
        )

    def write(self) -> None:
        agents = {}
        pages = {}
        for identity, agent in self.agents.items():
            obj = self.agent_obj(agent)
            agents[identity] = obj
            pages[identity] = self.page(agent)
        for identity, parent in self.parents.items():
            agents[identity] = deepcopy(parent)
        doc = {
            "host": "host",
            "agents": agents,
            "pages": pages,
            "historyCounts": {
                identity: len(agent["entries"])
                for identity, agent in self.agents.items()
            },
            "queue": [],
            "plugins": deepcopy(self.plugins),
            "pool": deepcopy(self.pool),
            "loseAck": self.lose_ack,
            "loseReadyAck": self.lose_ready_ack,
            "loseOrderAck": self.lose_order_ack,
            "mutateReadyRead": deepcopy(self.mutate_ready_read),
        }
        (self.cli / "page.json").write_text(json.dumps(doc))

    def info(self, agent: dict) -> dict:
        return dict(
            Id=agent["id"],
            Name=agent["title"],
            Provider=agent["provider"],
            Model=agent["model"],
            Thinking=agent.get("effort") or "auto",
            Status=agent["status"],
            Archived=bool(agent["archivedAt"]),
            ArchivedAt=agent.get("archivedAt"),
            Mode=agent["mode"],
            Cwd=agent["cwd"],
            CreatedAt=agent.get("createdAt", "2026-01-01T00:00:00.000Z"),
            UpdatedAt=agent["updatedAt"],
            LastUsage=None,
            Capabilities=None,
            AvailableModes=None,
            PendingPermissions=[
                dict(
                    id=permission.get("id", ""),
                    tool=permission.get("tool")
                    or permission.get("toolName")
                    or "unknown",
                )
                for permission in agent["pendingPermissions"]
            ],
            Worktree=agent.get("worktree"),
            ParentAgentId=agent["parentAgentId"],
        )

    def seat(self, agent: dict) -> dict:
        row = dict(
            id=agent["id"],
            shortId=agent["id"][:7],
            name=agent["title"],
            provider=agent["provider"] + "/" + agent["model"],
            thinking=agent.get("effort") or "auto",
            status=agent["status"],
            cwd=agent["cwd"],
            created="just now",
            createdAt=agent.get("createdAt", "2026-01-01T00:00:00.000Z"),
            updatedAt=agent["updatedAt"],
            lastUserMessageAt=agent.get("lastUserMessageAt"),
            archivedAt=agent.get("archivedAt"),
            waitingOn=agent["waitingOn"],
            background=agent.get("background", False),
            labels=deepcopy(agent["labels"]),
            workspaceId=agent.get("workspaceId"),
        )
        work = agent.get("backgroundWork")
        active = (
            isinstance(work, dict)
            and any(
                type(work.get(key)) is int and work[key] > 0
                for key in ("runningCount", "count")
            )
        ) or (isinstance(work, list) and bool(work))
        if active:
            row["backgroundWork"] = deepcopy(work)
        return row

    def run_cli(self, command, **kwargs):
        if not command or command[0] not in ("paseo", "kontor"):
            return self.real_run(command, **kwargs)
        args = list(command)
        while args and args[-1] == "--json":
            args.pop()
        if args[0] == "kontor":
            return self.kontor(args, kwargs)
        return self.paseo(args[1:])

    def paseo(self, args):
        def done(data, code=0):
            return subprocess.CompletedProcess(args, code, json.dumps(data), "")

        if not args:
            return done({}, 1)
        if args[0] == "status":
            return subprocess.CompletedProcess(args, 1, "", "")
        if args[0] in ("project", "workspace") and self.dirty_before_checkout:
            self.dirty_before_checkout = False
            (self.cwd / "checkout-race.txt").write_text("changed\n")
        if args[0] == "project":
            if args[1] == "ls":
                return done([dict(name=PROJECT_NAME, projectId="p")])
            return done({})
        if args[0] == "workspace":
            if args[1] == "ls":
                return done([
                    dict(
                        name=SPACE_NAME,
                        project=PROJECT_NAME,
                        workspaceId="w",
                        isolation="worktree",
                        cwd=str(self.cwd),
                    )
                ])
            return done({})
        if args[0] == "provider":
            if args[1] == "ls":
                return done([
                    dict(provider="codex", status="available", enabled="Enabled"),
                    dict(provider="opencode", status="available", enabled="Enabled"),
                    dict(provider="claude", status="available", enabled="Enabled"),
                ])
            if args[1] == "models":
                alias = args[2]
                if alias == "codex":
                    return done([dict(id="model-r", thinkingOptionIds=["high"])])
                if alias == "opencode":
                    return done([
                        dict(id="deepseek/deepseek-flash", thinkingOptionIds=["high"])
                    ])
                if alias == "claude":
                    return done([dict(id="model-c", thinkingOptionIds=["high"])])
                return done([])
        if args[0] == "ls":
            self.ls_calls += 1
            self.process_requests()
            if self.hide_workers_in_ls:
                return done([])
            labels = []
            for index, token in enumerate(args):
                if token == "--label" and index + 1 < len(args):
                    key, value = args[index + 1].split("=", 1)
                    labels.append((key, value))
            rows = []
            show_archived = "-a" in args or "--all" in args
            for agent in self.agents.values():
                if not show_archived and agent.get("archivedAt"):
                    continue
                if any(agent["labels"].get(k) != v for k, v in labels):
                    continue
                rows.append(self.seat(agent))
            return done(rows)
        if args[0] == "inspect":
            self.process_requests()
            agent = self.agents.get(args[1])
            if agent is None:
                return done({"status": 404}, 1)
            if self.dirty_after_inspect:
                self.dirty_after_inspect = False
                self.dirty_before_checkout = True
            return done(self.info(agent))
        if args[0] == "logs":
            self.process_requests()
            agent = self.agents.get(args[1])
            if agent is None:
                if args[1] in self.parents:
                    items = deepcopy(self.lead_chats.get(args[1], []))
                    hook = self.log_hooks.pop(args[1], None)
                    if hook is not None:
                        hook()
                    return done(dict(agentId=args[1], items=items))
                return done({"status": 404}, 1)
            if self.empty_logs_once == args[1]:
                self.empty_logs_once = None
                return done({})
            tail = 1000
            if "--tail" in args:
                tail = int(args[args.index("--tail") + 1])
            return done(
                dict(
                    agentId=agent["id"],
                    items=[
                        deepcopy(entry["item"]) for entry in agent["entries"][-tail:]
                    ],
                )
            )
        if args[0] == "wait":
            self.process_requests()
            agent = self.agents.get(args[1])
            if self.answer_on_wait and agent and agent.get("pending_ready_turn"):
                self.say_ready(args[1])
            return done({})
        if args[0] == "run":
            return done(self.start_worker(args[1:]))
        if args[0] == "send":
            prompt_file = args[args.index("--prompt-file") + 1]
            text = Path(prompt_file).read_text()
            self.react(dict(id=args[1], text=text, options={}))
            return done({"status": 200})
        if args[0] == "agent" and len(args) >= 3 and args[1] == "update":
            identity = args[2]
            agent = self.agents.get(identity)
            if agent is None:
                return done({"error": "missing"}, 1)
            labels = {}
            index = 3
            while index < len(args):
                if args[index] == "--label" and index + 1 < len(args):
                    key, value = args[index + 1].split("=", 1)
                    labels[key] = value
                    index += 2
                else:
                    index += 1
            self.update_calls.append(dict(id=identity, labels=labels))
            if self.refuse_update or identity in self.refuse_update_ids:
                return done({"error": "refused"}, 1)
            if not self.update_noop:
                agent["labels"].update(labels)
                agent["parentAgentId"] = agent["labels"].get(
                    "paseo.parent-agent-id"
                ) or None
                self.write()
            return done({"id": identity, "labels": deepcopy(agent["labels"])})
        return done({"status": 404}, 1)

    def start_worker(self, args) -> dict:
        options = {}
        labels = {}
        index = 0
        flags = {"--no-wait"}
        valued = {
            "--title", "--workspace", "--cwd", "--provider", "--mode", "--env",
            "--thinking", "--label",
        }
        prompt = None
        while index < len(args):
            token = args[index]
            if token in flags:
                index += 1
                continue
            if token in valued and index + 1 < len(args):
                value = args[index + 1]
                if token == "--label":
                    key, item = value.split("=", 1)
                    labels[key] = item
                elif token == "--thinking":
                    options["effort"] = value
                else:
                    options[token.lstrip("-")] = value
                index += 2
                continue
            prompt = token
            index += 1
        parent = os.environ.get("PASEO_AGENT_ID")
        provider, model = options["provider"].split("/", 1)
        identity = str(uuid.uuid4())
        agent = self.worker(
            identity,
            options["title"],
            labels,
            provider=provider,
            model=model,
            mode=options["mode"],
            effort=options.get("effort"),
            parent=parent,
        )
        agent["workspaceId"] = options["workspace"]
        agent["cwd"] = options["cwd"]
        agent["runtimeInfo"]["model"] = model
        ready_id = str(uuid.uuid4())
        probe = (
            self.peer(parent, prompt, ready_id)
            if parent
            else dict(type="user_message", messageId=ready_id, text=prompt)
        )
        self.add_entry(agent, probe, "probe-turn")
        self.add_entry(agent, dict(type="assistant_message", text="READY"), "probe-turn")
        agent["messages"].append(
            dict(kind="ready", text=prompt, message_id=ready_id, source=parent)
        )
        self.write()
        return {"agentId": identity}

    def kontor(self, args, kwargs):
        def done(data):
            return subprocess.CompletedProcess(args, 0, json.dumps(data), "")

        if args[1] == "guidance":
            request = json.loads(kwargs["input"])
            prompt = request["brief"] + "\n\nReturn evidence."
            return done(
                {
                    "status": 200,
                    "body": {
                        "profile": sha("synthetic-profile"),
                        "reason": "Synthetic evaluation.",
                        "goal_id": request["goal_id"],
                        "level": "guided",
                        "proposal_only": True,
                        "native_actuation_authorized": False,
                        "prompt": prompt,
                        "prompt_hash": sha(prompt),
                    },
                }
            )
        if "fleet-policy-resolve" not in args:
            return done({"status": 404})
        options = {}
        start = args.index("fleet-policy-resolve") + 1
        index = start
        while index < len(args):
            token = args[index]
            if token.startswith("--") and index + 1 < len(args):
                options[token] = args[index + 1]
                index += 2
            else:
                index += 1
        payload = json.loads(kwargs["input"])
        policy_hash = payload["policy_sha256"]
        if hashlib.sha256(payload["policy_yaml"].encode()).hexdigest() != policy_hash:
            return done({"status": 409})
        health = json.loads(options["--route-health"])
        observations = health["observations"]
        binding = options["--binding-key"]
        if self.route_force is not None:
            rung = dict(self.route_force)
        else:
            policy = yaml.safe_load(payload["policy_yaml"])
            unavailable = set(json.loads(options["--unavailable-accounts"]))
            excluded = set(json.loads(options["--excluded-vendors"]))
            by_key = {
                (o["account"], o["model"], o.get("effort")): o for o in observations
            }
            rung = None
            chain = policy["bindings"][binding]
            for step in policy["chains"][chain]:
                for entry in step:
                    model_name, _, effort = entry.partition("@")
                    model = policy["models"][model_name]
                    if model["vendor"] in excluded:
                        continue
                    domain = policy["domains"][model["domain"]]
                    if domain.get("provider") in policy.get("unavailable", {}).get(
                        "domains", []
                    ):
                        continue
                    for account in domain["accounts"]:
                        if account in unavailable:
                            continue
                        if self.account_override and account != self.account_override:
                            continue
                        pick = by_key.get(
                            (account, model["id"], effort or None)
                        )
                        if pick is not None:
                            rung = {"provider": pick["account"], "model": pick["model"]}
                            if pick.get("effort") is not None:
                                rung["effort"] = pick["effort"]
                            break
                    if rung is not None:
                        break
                if rung is not None:
                    break
            if rung is None:
                return done({"status": 409})
        observed = observations[0]["observed_at"] if observations else health["as_of"]
        end = datetime.strptime(observed, "%Y-%m-%dT%H:%M:%SZ") + timedelta(
            seconds=health["max_age_seconds"]
        )
        return done(
            {
                "status": 200,
                "body": {
                    "proposal_only": True,
                    "native_actuation_authorized": False,
                    "provenance": {"policy_hash": policy_hash, "binding_key": binding},
                    "selected": {"rung": rung},
                    "selected_validity": {
                        "observed_at": observed,
                        "valid_until": end.strftime("%Y-%m-%dT%H:%M:%SZ"),
                    },
                },
            }
        )

    def process_requests(self) -> None:
        path = self.cli / "requests"
        if path.exists():
            lines = path.read_text().splitlines()
            while self.processed < len(lines):
                request = json.loads(lines[self.processed])
                self.processed += 1
                self.react(request)
        switches = self.cli / "switch-requests"
        if switches.exists():
            lines = switches.read_text().splitlines()
            while self.switch_processed < len(lines):
                request = json.loads(lines[self.switch_processed])
                self.switch_processed += 1
                self.react_switch(request)
        mutations = self.cli / "mutations"
        if mutations.exists():
            lines = mutations.read_text().splitlines()
            while self.mutation_processed < len(lines):
                change = json.loads(lines[self.mutation_processed])
                self.mutation_processed += 1
                agent = self.agents.get(change["id"])
                if agent is not None:
                    agent.update(deepcopy(change["change"]))
        self.write()

    def react(self, request: dict) -> None:
        agent = self.agents.get(request["id"])
        if agent is None:
            return
        text = request["text"]
        options = request.get("options", {})
        message_id = options.get("messageId")
        parent = os.environ.get("PASEO_AGENT_ID")
        if message_id is None and not parent:
            message_id = str(uuid.uuid4())
        source = options.get("sourceAgentId") or parent or self.lead
        if "Placement check only. No tools or task effects. Reply READY and end this turn." in text:
            kind = "ready"
        elif text.startswith("Continue unfinished work on the original task"):
            kind = "resume"
        else:
            kind = "order"

        def input_row() -> dict:
            if parent:
                return self.peer(source, text, message_id)
            return dict(type="user_message", text=text, messageId=message_id)

        agent["messages"].append(
            dict(kind=kind, text=text, message_id=message_id, source=source)
        )
        turn = f"{kind}-{str(message_id)[:8]}"
        if kind == "ready":
            self.add_entry(agent, input_row(), turn)
            if not self.answer_ready:
                agent["pending_ready_turn"] = turn
                return
            self.add_entry(
                agent, dict(type="assistant_message", text=self.ready_answer), turn
            )
            if self.overflow_after_ready:
                for _ in range(self.overflow_after_ready):
                    self.add_entry(
                        agent,
                        dict(type="assistant_message", text="Filler row"),
                        None,
                    )
            agent["status"] = self.ready_status
            agent["attentionReason"] = None
            agent["archivedAt"] = None
            agent["lastError"] = self.ready_last_error
            agent["pending_ready_turn"] = None
        elif kind == "order":
            if self.drop_order:
                return
            self.add_entry(agent, input_row(), turn)
            agent["current_turn"] = turn
            agent["status"] = "running"
        else:
            self.add_entry(agent, input_row(), turn)
            agent["current_turn"] = turn
            if self.auto_resume_answer:
                self.add_entry(
                    agent,
                    dict(type="assistant_message", text="Correction verified."),
                    turn,
                    metrics=True,
                )
                agent["status"] = "idle"
                agent["lastError"] = None
            else:
                agent["status"] = "running"

    def react_switch(self, request: dict) -> None:
        agent = self.agents.get(request["id"])
        if agent is None:
            return
        options = request["options"]
        old_provider, old_model = agent["provider"], agent["model"]
        old_session = agent["runtimeInfo"]["sessionId"]
        provider = options["provider"]
        model = options["model"]
        sid = (
            "ses_" + uuid.uuid4().hex[:24]
            if provider == "opencode"
            else str(uuid.uuid4())
        )
        blocks = request["blocks"]
        if provider == "opencode":
            provider_id, _, model_id = model.partition("/")
            ref = {
                "providerID": provider_id,
                "id": model_id,
                "variant": options.get("thinkingOptionId"),
            }
            self.write_observed(
                dict(
                    sid=sid,
                    info=dict(
                        id=sid,
                        location=dict(directory=str(self.cwd)),
                        time=dict(created=1),
                        model=ref,
                    ),
                    page=dict(
                        data=[
                            dict(type="user", id="first", text="\n".join(blocks)),
                            dict(
                                type="assistant",
                                id="second",
                                model=ref,
                                content=[dict(type="text", text="Moved.")],
                            ),
                        ],
                        cursor=dict(previous=None),
                    ),
                )
            )
        elif provider == "claude":
            self.write_observed(
                dict(
                    sid=sid,
                    cwd=str(self.cwd),
                    model=model,
                    blocks=blocks,
                )
            )
        else:
            raise AssertionError(f"Unsupported synthetic switch target: {provider}")
        agent.update(
            provider=provider,
            model=model,
            mode=options["modeId"],
            effort=options.get("thinkingOptionId"),
            status="idle",
            lastError=None,
            activeTurn=None,
            nextTurnPending=False,
        )
        agent["runtimeInfo"].update(
            provider=provider, model=model, sessionId=sid
        )
        agent["persistence"].update(provider=provider, sessionId=sid)
        timestamp = f"2026-01-01T00:00:{len(agent['entries']) % 60:02d}.000Z"
        self.add_entry(
            agent,
            dict(
                type="provider_switch",
                fromProvider=old_provider,
                fromModel=old_model,
                toProvider=provider,
                toModel=model,
                fromSessionId=old_session,
                toSessionId=sid,
                context=request["summary"],
            ),
            None,
            timestamp=timestamp,
        )
        agent["active_segment_start"] = agent["entries"][-1]["seqStart"]
        turn = "switch-turn-" + uuid.uuid4().hex[:8]
        self.add_entry(
            agent,
            dict(
                type="user_message",
                messageId=options["messageId"],
                text=options["text"],
            ),
            turn,
            timestamp=timestamp,
        )
        self.add_entry(
            agent,
            dict(
                type="assistant_message",
                messageId=str(uuid.uuid4()),
                text="Correction moved.",
            ),
            turn,
            metrics=True,
            timestamp=timestamp,
        )
        agent["current_turn"] = None
        self.switch_calls.append(request)
        agent.setdefault("switches", []).append(
            dict(provider=provider, model=model, account=options.get("account"))
        )

    def write_observed(self, data: dict) -> None:
        (self.cli / "observed.json").write_text(json.dumps(data))

    def usage_limit(
        self, identity: str, *, kind: str | None = None, timestamp: str | None = None
    ) -> None:
        agent = self.agents[identity]
        provider = agent["provider"]
        kind = kind or ("claude" if provider == "claude" else "opencode")
        if kind == "claude":
            seq = agent["entries"][-1]["seqEnd"] + 1
            at = timestamp or f"2026-01-01T00:00:{seq % 60:02d}.000Z"
            self.add_entry(
                agent,
                dict(type="assistant_message", text=LIMIT_ROW),
                None,
                timestamp=at,
            )
            millis = int(
                datetime.strptime(at, "%Y-%m-%dT%H:%M:%S.%fZ")
                .replace(tzinfo=timezone.utc)
                .timestamp()
                * 1000
            )
            plugin_item = dict(
                type="plugin",
                pluginId="zerosub",
                kind="zerosub-switch",
                version=1,
                id=f"switch-{millis}",
                data=dict(
                    family="claude",
                    reason="exhausted",
                    outcome="stayed",
                    continued=False,
                    continuedIn=None,
                    toProvider=None,
                    toFamily=None,
                    resetsAt=LIMIT_EXPIRY,
                    detail=None,
                    at=at,
                    **{"from": "Primary", "to": "Primary"},
                ),
            )
            self.add_entry(agent, plugin_item, None, timestamp=at)
            agent["status"] = "error"
            agent["lastError"] = d.continuation.error_text(LIMIT_ROW)
            self.plugins = [
                dict(
                    id="zerosub",
                    enabled=True,
                    status="running",
                    installation=dict(
                        identity=dict(
                            kind="npm", packageName="@kapybara/zerosub"
                        ),
                        currentRevision="1.46.0",
                    ),
                )
            ]
            self.pool = dict(
                version=1,
                autoSwitch=True,
                providers={"claude": "claude", "codex": "codex"},
                agents=[
                    dict(
                        agentId=identity,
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
                        limitedUntil=LIMIT_EXPIRY,
                        ceilingHit=False,
                    ),
                    dict(
                        id="claude-b",
                        label="Backup",
                        family="claude",
                        auth="subscription",
                        status="limited",
                        disabled=False,
                        limitedUntil="2100-01-01T00:00:00.000Z",
                        ceilingHit=False,
                    ),
                ],
            )
        else:
            row = "[System Error] Quota exceeded\n\ncode: quota"
            self.add_entry(
                agent,
                dict(type="assistant_message", text=row),
                None,
                timestamp=timestamp,
            )
            agent["status"] = "error"
            agent["lastError"] = d.continuation.error_text(row)
        self.write()

    def fill_entries(self, identity: str, count: int) -> None:
        agent = self.agents[identity]
        for index in range(count):
            self.add_entry(
                agent,
                dict(type="assistant_message", text=f"Earlier progress {index}"),
                None,
            )
        self.write()

    def say_ready(self, identity: str, text: str = "READY") -> None:
        agent = self.agents[identity]
        turn = agent["pending_ready_turn"]
        self.add_entry(agent, dict(type="assistant_message", text=text), turn)
        agent["status"] = "idle"
        agent["attentionReason"] = None
        agent["archivedAt"] = None
        agent["pending_ready_turn"] = None
        self.write()

    def archive_worker(self, identity: str) -> None:
        agent = self.agents[identity]
        agent["archivedAt"] = "2026-01-01T00:00:00.000Z"
        self.write()

    def delete_worker(self, identity: str) -> None:
        self.agents.pop(identity, None)
        self.write()

    def drop_parent_labels(self, identity: str) -> None:
        agent = self.agents[identity]
        agent["labels"].pop("paseo.parent-agent-id", None)
        agent["labels"].pop("paseo.parent-server-id", None)
        agent["parentAgentId"] = None
        self.write()

    def operator_message(
        self, owner: str, text: str, identity: str, *, client: str | None = None
    ) -> None:
        self.lead_chats.setdefault(owner, []).append(
            dict(
                type="user_message",
                messageId=identity,
                clientMessageId=identity if client is None else client,
                text=text,
            )
        )

    def worker_message(
        self,
        identity: str,
        text: str,
        message_id: str,
        *,
        client: str | None = None,
        turn: str | None = None,
    ) -> None:
        agent = self.agents[identity]
        self.add_entry(
            agent,
            dict(
                type="user_message",
                messageId=message_id,
                clientMessageId=message_id if client is None else client,
                text=text,
            ),
            agent.get("current_turn") if turn is None else turn,
        )
        self.write()

    def arm_checkout_change(self) -> None:
        self.dirty_after_inspect = True
        self.write()

    def finish_turn(self, identity: str, text: str) -> None:
        agent = self.agents[identity]
        self.add_entry(
            agent,
            dict(type="assistant_message", text=text),
            agent["current_turn"],
            metrics=True,
        )
        agent["status"] = "idle"
        agent["lastError"] = None
        self.write()

    def fail_turn(self, identity: str, text: str) -> None:
        agent = self.agents[identity]
        self.add_entry(agent, dict(type="assistant_message", text=text), None)
        agent["status"] = "error"
        agent["lastError"] = d.continuation.error_text(text)
        self.write()

    def close_worker(self, identity: str) -> None:
        agent = self.agents[identity]
        agent["status"] = "closed"
        agent["attentionReason"] = "finished"
        agent["waitingOn"] = 0
        agent["archivedAt"] = None
        agent["lastError"] = None
        agent["providerUnavailable"] = False
        self.write()

    def loose(self, identity: str, texts: list[str]) -> None:
        agent = self.agents[identity]
        for index, text in enumerate(texts, 1):
            identity_message = str(uuid.uuid4())
            self.add_entry(
                agent,
                self.peer(self.lead, text, identity_message),
                f"loose-{index}",
            )
        self.write()

    def add_extra_worker(self, role: str = "DEV") -> str:
        identity = str(uuid.uuid4())
        self.worker(
            identity,
            "DEV • SYN-2 • Extra",
            dict(
                task="SYN-2",
                role=role,
                orchestration="paseo-direct",
                operation="other-goal",
                fleet=d._sha(POLICY),
                attempt="other-nonce",
                guidance="guided",
            ),
            provider="codex",
            model="model-r",
            mode="auto-review",
            parent=self.lead,
        )
        self.write()
        return identity

    def requests(self) -> list[dict]:
        path = self.cli / "requests"
        if not path.exists():
            return []
        return [json.loads(line) for line in path.read_text().splitlines() if line]

    def git(self, *args: str) -> str:
        return subprocess.check_output(
            [
                "git",
                "-C",
                str(self.cwd),
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.org",
                "-c",
                "commit.gpgsign=false",
                *args,
            ],
            stderr=subprocess.DEVNULL,
        ).decode().strip()

    def commit_file(self, name: str = "change.txt", text: str = "change\n") -> str:
        (self.cwd / name).write_text(text)
        self.git("add", "--", name)
        self.git("commit", "-qm", "Synthetic worker change")
        return self.git("rev-parse", "HEAD")


@unittest.skipUnless(shutil.which("node"), "needs Node for the qualified client bridge")
class LeadCorrections(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.enterContext(patch.dict(os.environ, {"XDG_STATE_HOME": str(self.root / "state")}))
        self.cli = fake_cli(self)
        sdk = self.cli / "node_modules/@getpaseo/client/fixture.js"
        sdk.write_text(CLIENT)
        self.enterContext(patch.object(d, "_SEND_READBACK_SECONDS", 0))
        self.enterContext(patch.object(d, "_SWITCH_READBACK_SECONDS", 0))
        # One sweep with real programs takes over a minute on a busy computer.
        self.enterContext(patch.object(d.direct, "MAX_AGE", 600))
        self.enterContext(patch.dict(os.environ, {"PASEO_AGENT_ID": LEAD}))
        config = self.root / "orchestration"
        config.mkdir()
        (config / "orchestration.yml").write_text(SELECTOR)
        (config / "fleet.yml").write_text(POLICY)
        (config / "tooling.yml").write_text(TOOLING)
        self.host = self.root / "host.yml"
        self.host.write_text(HOST)

        self.cwd = self.root / "checkout"
        origin = self.root / "source-repo"
        origin.mkdir()
        self.git_at(origin, "init", "-q", "-b", "test")
        (origin / "base.txt").write_text("base\n")
        self.git_at(origin, "add", "--", "base.txt")
        self.git_at(origin, "commit", "-qm", "Base")
        self.git_at(origin, "worktree", "add", "-q", "-b", "task", str(self.cwd))

        self.world = World(self, self.root, self.cli, self.cwd)
        self.enterContext(patch.object(d.direct.subprocess, "run", self.world.run_cli))
        self.goals: dict[str, tuple[Path, Path, str, str, str]] = {}
        if Path(FORMATTER_PATH).is_file() and shutil.which("node"):
            native = Path(FORMATTER_PATH).resolve(strict=True)
            (self.cli / "formatter.js").symlink_to(native)
            formatter = (
                self.cli.parent
                / "server/dist/server/server/agent/provider-switch/handoff-context.js"
            )
            formatter.parent.mkdir(parents=True, exist_ok=True)
            formatter.symlink_to(native)
            sdk = self.cli / "node_modules/@anthropic-ai/claude-agent-sdk"
            sdk.mkdir(parents=True)
            (sdk / "package.json").write_text(
                json.dumps({"type": "module", "exports": "./fixture.js"})
            )
            (sdk / "fixture.js").write_text(CLAUDE_SDK)
            tool = self.cli / "opencode"
            tool.write_text("#!" + sys.executable + "\n" + OPENCODE_TOOL)
            tool.chmod(0o700)
            self.enterContext(
                patch.dict(
                    os.environ,
                    PATH=str(self.cli) + os.pathsep + os.environ.get("PATH", ""),
                )
            )

    def git_at(self, cwd: Path, *args: str) -> str:
        return subprocess.check_output(
            [
                "git",
                "-C",
                str(cwd),
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.org",
                "-c",
                "commit.gpgsign=false",
                *args,
            ],
            stderr=subprocess.DEVNULL,
        ).decode().strip()

    @property
    def project(self) -> str:
        return d.guidance._config(self.root)[0]

    def state(self, goal: str) -> dict:
        return d._read_state(self.project, goal, observe=True)

    def define_goal(
        self,
        goal: str,
        role: str,
        binding: str,
        brief: str,
        excluded: tuple[str, ...] = (),
    ) -> None:
        head = self.world.git("rev-parse", "HEAD")
        assignment = self.root / f"{goal}.assignment.json"
        assignment.write_text(
            json.dumps(
                dict(
                    goal_id=goal,
                    role=role,
                    operation="synthetic",
                    risk="routine",
                    brief=brief,
                )
            )
        )
        placement = self.root / f"{goal}.placement.json"
        placement.write_text(
            json.dumps(
                dict(
                    cwd=str(self.cwd),
                    commit=head,
                    project_id="p",
                    workspace_id="w",
                    epic="SYN-1",
                    task="SYN-2",
                    expires_at=EXPIRES,
                )
            )
        )
        self.goals[goal] = (assignment, placement, binding, role, brief)
        self.world.write()

    @staticmethod
    def recent_time(seconds: float = 5) -> str:
        moment = datetime.now(timezone.utc) - timedelta(seconds=seconds)
        return moment.strftime("%Y-%m-%dT%H:%M:%S.%f")[:-3] + "Z"

    def deliver(self, goal: str, *, side_work: bool = False):
        assignment, placement, binding, role, brief = self.goals[goal]
        excluded = ("red",) if binding == BINDING_CHECK else ()
        self.world.write()
        return d.dispatch(
            self.root,
            self.host,
            binding,
            assignment,
            placement,
            (),
            excluded,
            lambda *_: None,
            supervise=True,
            watch_grant=lambda *_: self.world.grant,
            side_work=side_work,
        )

    def record(self, goal: str, outcome: str = "verified") -> dict:
        assignment_id = self.state(goal)["attempts"][-1]["assignment_id"]
        fields = dict(
            assignment_id=assignment_id,
            outcome=outcome,
            executor="synthetic-worker",
            verifier="synthetic-checker",
        )
        evidence = self.root / f"{goal}.evidence.json"
        evidence.write_text(json.dumps(dict(fields, evidence={"check": goal})))
        report = self.root / f"{goal}.result.json"
        report.write_text(
            json.dumps(dict(fields, evidence_path=str(evidence)))
        )
        return d.guidance.record(self.root, report)

    def prepare_build(self, goal: str = "build-1", *, record: bool = True) -> str:
        self.define_goal(goal, "DEV", BINDING_BUILD, BUILD_BRIEF)
        self.assertEqual(self.deliver(goal)["status"], "accepted")
        worker = next(iter(self.world.agents))
        self.world.commit_file(f"{goal}.txt", "built\n")
        self.world.finish_turn(worker, "Built and committed one change.")
        if record:
            self.assertTrue(self.record(goal)["recorded"])
        return worker

    def test_fake_paseo_ls_and_inspect_fields_match_real_rows(self):
        worker = self.world.add_extra_worker("DEV")
        agent = self.world.agents[worker]
        self.assertEqual(
            set(self.world.seat(agent)), REAL_LS_FIELDS - {"backgroundWork"}
        )
        self.assertEqual(set(self.world.info(agent)), REAL_INSPECT_FIELDS)
        agent["backgroundWork"] = dict(count=1, runningCount=1)
        self.assertEqual(set(self.world.seat(agent)), REAL_LS_FIELDS)

    def _writer_pair(self, outcome, *, closed=False, archived=False, next_role="SWE"):
        tooling = self.root / "orchestration/tooling.yml"
        tooling.write_text(TOOLING.replace("make: DEV", "make: SWE"))
        self.define_goal("build-01", "SWE", BINDING_BUILD, "SWE • SYN-2 • First\nBuild it.")
        self.assertEqual(self.deliver("build-01")["status"], "accepted")
        worker = next(iter(self.world.agents))
        self.world.commit_file("first.txt", "change\n")
        self.world.finish_turn(worker, "Committed.")
        self.assertTrue(self.record("build-01", outcome)["recorded"])
        if closed or archived:
            self.world.close_worker(worker)
        if archived:
            self.world.archive_worker(worker)
        if next_role == "DEV":
            tooling.write_text(TOOLING)
        self.define_goal("build-02", next_role, BINDING_BUILD, f"{next_role} • SYN-2 • Next\nDo the next job.")
        count = len(self.world.requests())
        if outcome == "failed":
            with self.assertRaisesRegex(d.DispatchError, "explicit correction"):
                self.deliver("build-02")
            self.assertEqual(len(self.world.requests()), count)
            self.assertEqual(len(self.world.agents), 1)
        else:
            self.assertEqual(self.deliver("build-02")["status"], "accepted")
            self.assertEqual(len(self.world.agents), 2 if archived else 1)

    def test_archived_failure_cannot_start_a_new_writer(self):
        self._writer_pair("failed", archived=True)

    def test_archived_failure_cannot_move_to_dev(self):
        self._writer_pair("failed", archived=True, next_role="DEV")

    def test_archived_success_allows_new_work(self):
        self._writer_pair("verified", archived=True)

    def test_verified_writer_followup_closed(self):
        self._writer_pair("verified", closed=True)

    def test_verified_writer_followup_idle(self):
        self._writer_pair("verified")

    def test_failed_writer_followup_idle(self):
        self._writer_pair("failed")

    def test_correction_to_closed_worker_with_cleared_attention(self):
        worker = self.prepare_build("build-cleared")
        self.world.close_worker(worker)
        self.world.agents[worker]["attentionReason"] = None
        self.world.write()
        self.define_goal("fix-cleared", "DEV", BINDING_BUILD, FIX_BRIEF)
        self.assertEqual(self.deliver("fix-cleared")["status"], "accepted")
        self.assertEqual(len(self.world.agents), 1)
        self.assertEqual(self.state("fix-cleared")["attempts"][-1]["agent_id"], worker)
        self.assertEqual(
            [m["kind"] for m in self.world.agents[worker]["messages"]],
            ["ready", "order", "ready", "order"],
        )
        self.finish_correction("fix-cleared", worker)

    def build_as(self, goal: str, owner: str) -> str:
        self.define_goal(goal, "DEV", BINDING_BUILD, BUILD_BRIEF)
        with patch.dict(os.environ, {"PASEO_AGENT_ID": owner}):
            self.assertEqual(self.deliver(goal)["status"], "accepted")
        worker = next(iter(self.world.agents))
        self.world.commit_file(f"{goal}.txt", "built\n")
        self.world.finish_turn(worker, "Built one change.")
        self.assertTrue(self.record(goal)["recorded"])
        return worker

    def assert_fresh_build(self, goal: str, old: tuple[str, ...]) -> str:
        before = {
            identity: len(self.world.agents[identity]["messages"]) for identity in old
        }
        self.define_goal(goal, "DEV", BINDING_BUILD, BUILD_BRIEF)
        self.assertEqual(self.deliver(goal)["status"], "accepted")
        fresh = next(
            identity for identity in self.world.agents if identity not in old
        )
        self.assertEqual(len(self.world.agents), len(old) + 1)
        self.assertEqual(self.state(goal)["attempts"][-1]["agent_id"], fresh)
        self.assertEqual(
            [m["kind"] for m in self.world.agents[fresh]["messages"]],
            ["ready", "order"],
        )
        for identity in old:
            self.assertEqual(len(self.world.agents[identity]["messages"]), before[identity])
        return fresh

    def test_first_order_with_closed_worker_from_another_lead_starts_fresh(self):
        worker = self.build_as("build-foreign", LEAD_OTHER)
        self.world.close_worker(worker)
        self.assert_fresh_build("build-first", (worker,))

    def test_first_order_with_closed_worker_on_another_route_starts_fresh(self):
        worker = self.prepare_build("build-route")
        self.world.close_worker(worker)
        self.world.account_override = "acct-red2"
        self.world.write()
        self.assert_fresh_build("build-route-next", (worker,))
        self.assertEqual(
            self.state("build-route-next")["attempts"][-1]["account"], "acct-red2"
        )

    def test_first_order_with_closed_worker_without_a_job_record_starts_fresh(self):
        worker = self.world.add_extra_worker("DEV")
        self.world.close_worker(worker)
        self.world.write()
        self.assert_fresh_build("build-no-record", (worker,))

    def test_inconclusive_writer_cannot_be_replaced_without_settlement(self):
        worker = self.prepare_build("build-inconclusive", record=False)
        self.assertTrue(
            self.record("build-inconclusive", outcome="inconclusive")["recorded"]
        )
        self.world.close_worker(worker)
        self.define_goal("build-after-inconclusive", "DEV", BINDING_BUILD, BUILD_BRIEF)
        before = len(self.world.requests())
        with self.assertRaisesRegex(d.DispatchError, "reconciliation"):
            self.deliver("build-after-inconclusive")
        self.assertEqual(before, len(self.world.requests()))
        self.assertEqual(set(self.world.agents), {worker})

    def test_first_order_with_two_closed_workers_uses_newest_job(self):
        older = self.prepare_build("build-older")
        self.world.close_worker(older)
        self.world.account_override = "acct-red2"
        self.world.write()
        self.define_goal("build-newer", "DEV", BINDING_BUILD, BUILD_BRIEF)
        self.assertEqual(self.deliver("build-newer")["status"], "accepted")
        newer = next(identity for identity in self.world.agents if identity != older)
        self.world.commit_file("build-newer.txt", "built\n")
        self.world.finish_turn(newer, "Built one change.")
        self.assertTrue(self.record("build-newer")["recorded"])
        self.world.close_worker(newer)
        self.world.account_override = None
        self.world.write()
        self.assert_fresh_build("build-first", (older, newer))

    def test_newest_closed_lets_a_ledger_read_error_through(self):
        place = dict(project_id="p", workspace_id="w")
        seats = [dict(id="worker-1"), dict(id="worker-2")]
        with patch.object(
            d.guidance, "_state_file", side_effect=OSError("unreadable")
        ):
            with self.assertRaises(OSError):
                d._newest_closed("project", place, seats)

    def two_closed(self) -> tuple[str, str]:
        older = self.prepare_build("build-older")
        self.world.close_worker(older)
        self.world.account_override = "acct-red2"
        self.world.write()
        self.define_goal("build-newer", "DEV", BINDING_BUILD, BUILD_BRIEF)
        self.assertEqual(self.deliver("build-newer")["status"], "accepted")
        newer = next(i for i in self.world.agents if i != older)
        self.world.commit_file("build-newer.txt", "built\n")
        self.world.finish_turn(newer, "Built one change.")
        self.assertTrue(self.record("build-newer")["recorded"])
        return older, newer

    def test_correction_to_newest_closed_beside_an_older_closed(self):
        older, newer = self.two_closed()
        self.world.close_worker(newer)
        self.define_goal("fix-1", "DEV", BINDING_BUILD, FIX_BRIEF)
        self.assertEqual(self.deliver("fix-1")["status"], "accepted")
        self.assertEqual(self.state("fix-1")["attempts"][-1]["agent_id"], newer)
        self.assertEqual(len(self.world.agents), 2)
        self.assertEqual(
            [m["kind"] for m in self.world.agents[newer]["messages"]],
            ["ready", "order", "ready", "order"],
        )
        self.assertEqual(
            [m["kind"] for m in self.world.agents[older]["messages"]],
            ["ready", "order"],
        )
        self.finish_correction("fix-1", newer)

    def test_correction_to_idle_worker_beside_an_older_closed(self):
        older, newer = self.two_closed()
        self.define_goal("fix-1", "DEV", BINDING_BUILD, FIX_BRIEF)
        self.assertEqual(self.deliver("fix-1")["status"], "accepted")
        self.assertEqual(self.state("fix-1")["attempts"][-1]["agent_id"], newer)
        self.assertEqual(len(self.world.agents), 2)
        self.assertEqual(
            [m["kind"] for m in self.world.agents[newer]["messages"]],
            ["ready", "order", "ready", "order"],
        )
        self.assertEqual(
            [m["kind"] for m in self.world.agents[older]["messages"]],
            ["ready", "order"],
        )
        self.finish_correction("fix-1", newer)

    def assert_closed_worker_sdk_failure_starts_fresh(
        self, goal: str, field: str, value
    ) -> None:
        worker = self.prepare_build(f"build-{goal}")
        self.world.close_worker(worker)
        self.world.agents[worker][field] = value
        self.world.write()
        before = len(self.world.agents[worker]["messages"])
        self.define_goal(goal, "DEV", BINDING_BUILD, FIX_BRIEF)
        self.assertEqual(self.deliver(goal)["status"], "accepted")
        fresh = next(i for i in self.world.agents if i != worker)
        self.assertEqual(len(self.world.agents), 2)
        self.assertEqual(self.state(goal)["attempts"][-1]["agent_id"], fresh)
        self.assertEqual(len(self.world.agents[worker]["messages"]), before)
        self.assertEqual(
            [m["kind"] for m in self.world.agents[fresh]["messages"]],
            ["ready", "order"],
        )
        self.finish_correction(goal, fresh)

    def test_first_order_beside_closed_worker_with_stored_error_starts_fresh(self):
        self.assert_closed_worker_sdk_failure_starts_fresh(
            "fix-stored-error", "lastError", "Synthetic crash"
        )

    def test_first_order_beside_closed_worker_with_unavailable_provider_starts_fresh(
        self,
    ):
        self.assert_closed_worker_sdk_failure_starts_fresh(
            "fix-provider-unavailable", "providerUnavailable", True
        )

    def prepare_new_build(self, goal: str) -> str:
        known = set(self.world.agents)
        self.define_goal(goal, "DEV", BINDING_BUILD, BUILD_BRIEF)
        self.assertEqual(self.deliver(goal)["status"], "accepted")
        worker = next(i for i in self.world.agents if i not in known)
        self.world.commit_file(f"{goal}.txt", "built\n")
        self.world.finish_turn(worker, "Built and committed one change.")
        self.assertTrue(self.record(goal)["recorded"])
        return worker

    def test_first_order_beside_closed_worker_with_changed_identity_starts_fresh(self):
        def parent(agent):
            agent["parentAgentId"] = LEAD_OTHER
            agent["labels"]["paseo.parent-agent-id"] = LEAD_OTHER

        cases = (
            ("parent", parent),
            ("folder", lambda agent: agent.__setitem__("cwd", str(self.root / "x"))),
            ("model", lambda agent: agent.__setitem__("model", "model-other")),
            ("mode", lambda agent: agent.__setitem__("mode", "build")),
            ("effort", lambda agent: agent.__setitem__("effort", "low")),
        )
        for name, mutate in cases:
            with self.subTest(field=name):
                worker = self.prepare_new_build(f"build-{name}")
                mutate(self.world.agents[worker])
                self.world.close_worker(worker)
                self.world.write()
                before = len(self.world.agents[worker]["messages"])
                known = set(self.world.agents)
                goal = f"fix-{name}"
                self.define_goal(goal, "DEV", BINDING_BUILD, FIX_BRIEF)
                self.assertEqual(self.deliver(goal)["status"], "accepted")
                fresh = next(i for i in self.world.agents if i not in known)
                self.assertEqual(len(self.world.agents), len(known) + 1)
                self.assertEqual(self.state(goal)["attempts"][-1]["agent_id"], fresh)
                self.assertEqual(len(self.world.agents[worker]["messages"]), before)
                self.assertEqual(
                    [m["kind"] for m in self.world.agents[fresh]["messages"]],
                    ["ready", "order"],
                )
                self.finish_correction(goal, fresh)
                for identity in (worker, fresh):
                    self.world.archive_worker(identity)

    def test_retry_after_stopped_correction_with_closed_worker_error_uses_archive_text(
        self,
    ):
        worker = self.prepare_build("build-stopped")
        self.world.close_worker(worker)
        self.world.agents[worker]["lastError"] = "Synthetic crash"
        self.world.write()
        self.define_goal("fix-stopped", "DEV", BINDING_BUILD, FIX_BRIEF)
        with patch.object(d, "_send_ready", side_effect=RuntimeError("stopped")):
            with self.assertRaisesRegex(RuntimeError, "stopped"):
                self.deliver("fix-stopped")
        state = self.state("fix-stopped")
        self.assertEqual(state["phase"], "placing")
        self.assertEqual(state["attempts"][-1]["agent_id"], worker)
        before_requests = len(self.world.requests())
        before_messages = len(self.world.agents[worker]["messages"])
        with self.assertRaises(ValueError) as caught:
            self.deliver("fix-stopped")
        self.assertEqual(str(caught.exception), d._WORKER_FRESH)
        self.assertEqual(len(self.world.agents), 1)
        self.assertEqual(len(self.world.requests()), before_requests)
        self.assertEqual(len(self.world.agents[worker]["messages"]), before_messages)

    def test_living_worker_with_stored_error_uses_archive_text(self):
        worker = self.prepare_build("build-living-error")
        self.world.agents[worker]["lastError"] = "Synthetic crash"
        self.world.write()
        self.define_goal("fix-living-error", "DEV", BINDING_BUILD, FIX_BRIEF)
        error = self.refused("fix-living-error")
        self.assertEqual(str(error), d._WORKER_FRESH)

    def test_replay_build_checker_rejection_and_closed_worker_correction(self):
        build = "build-1"
        check = "check-1"
        fix = "fix-1"
        worker = self.prepare_build(build)
        build_commit = self.world.git("rev-parse", "HEAD")
        self.assertEqual(len(self.world.agents), 1)

        self.define_goal(check, "QA", BINDING_CHECK, CHECK_BRIEF)
        self.assertEqual(self.deliver(check)["status"], "accepted")
        checker = next(
            identity for identity in self.world.agents if identity != worker
        )
        self.world.finish_turn(checker, "Synthetic review\nREJECT\n")
        self.assertTrue(self.record(check)["recorded"])
        self.assertEqual(len(self.world.agents), 2)

        self.world.close_worker(worker)
        self.world.loose(worker, ["Loose hint one", "Loose hint two"])
        self.define_goal(fix, "DEV", BINDING_BUILD, FIX_BRIEF)
        self.assertEqual(self.world.git("rev-parse", "HEAD"), build_commit)
        self.assertEqual(self.deliver(fix)["status"], "accepted")
        state = self.state(fix)
        self.assertEqual(state["attempts"][-1]["agent_id"], worker)
        self.assertEqual(len(self.world.agents), 2)
        self.assertEqual(state["attempts"][-1]["correction"]["labels"]["role"], "DEV")

        self.world.commit_file("fix.txt", "fixed\n")
        self.world.fail_turn(
            worker, "[System Error] Connection reset by peer\n\ncode: unknown"
        )
        resumed = self.deliver(fix)
        self.assertIn(resumed["status"], ("accepted", "history_unconfirmed"))
        state = self.state(fix)
        self.assertEqual(len(state["recovery"]["attempts"]), 1)
        self.assertIn("accepted_id", state["recovery"]["attempts"][-1])
        self.assertTrue(self.record(fix)["recorded"])

        with patch.dict(os.environ, {}, clear=False):
            os.environ.pop("PASEO_AGENT_ID", None)
            self.assertEqual(
                d.supervision.sweep(
                    self.root,
                    lambda *_: None,
                    lambda *_: GRANT,
                    watch_grant=lambda *_: GRANT,
                ),
                [],
            )
        self.assertFalse(watcher.pending(self.project))
        with closing(
            sqlite3.connect(
                (self.root / "state/kontor/guidance" / f"{self.project}.sqlite3").as_uri()
                + "?mode=ro",
                uri=True,
            )
        ) as db:
            self.assertEqual(
                db.execute("SELECT count(*) FROM supervised").fetchone()[0], 0
            )

        # One build worker across both rounds: one readiness message and one
        # order per round, plus the single resume after the connection error.
        messages = self.world.agents[worker]["messages"]
        kinds = [message["kind"] for message in messages]
        self.assertEqual(kinds, ["ready", "order", "ready", "order", "resume"])
        self.assertEqual(
            messages[0]["text"], BUILD_BRIEF.splitlines()[0] + PROBE_SUFFIX
        )
        self.assertEqual(
            messages[2]["text"], FIX_BRIEF.splitlines()[0] + PROBE_SUFFIX
        )
        self.assertTrue(messages[1]["text"].startswith(BUILD_BRIEF))
        self.assertTrue(messages[3]["text"].startswith(FIX_BRIEF))
        self.assertTrue(
            messages[4]["text"].startswith(
                "Continue unfinished work on the original task"
            )
        )
        self.assertEqual(
            [message["kind"] for message in self.world.agents[checker]["messages"]],
            ["ready", "order"],
        )
        # The two loose lead messages stayed before the new readiness input and
        # were never treated as the correction's order.
        entry_texts = [
            entry["item"].get("agentMessage", {}).get("text", entry["item"].get("text"))
            for entry in self.world.agents[worker]["entries"]
        ]
        self.assertIn("Loose hint one", entry_texts)
        self.assertLess(
            entry_texts.index("Loose hint two"),
            entry_texts.index(messages[2]["text"]),
        )
        self.assertEqual(len(self.world.requests()), 5)

    def test_idle_worker_receives_correction_without_a_new_worker(self):
        worker = self.prepare_build()
        self.define_goal("fix-idle", "DEV", BINDING_BUILD, FIX_BRIEF)
        self.assertEqual(self.deliver("fix-idle")["status"], "accepted")
        self.assertEqual(len(self.world.agents), 1)
        state = self.state("fix-idle")
        self.assertEqual(state["attempts"][-1]["agent_id"], worker)
        self.assertEqual(
            [message["kind"] for message in self.world.agents[worker]["messages"]],
            ["ready", "order", "ready", "order"],
        )
        self.assertEqual(len(self.world.requests()), 3)

    def test_session_key_runs_once_for_new_and_correction_never_for_observe_repeat_or_recovery(
        self,
    ):
        keys: list[str] = []
        self.enterContext(patch.object(d, "_session_key", keys.append))
        self.define_goal("build-key", "DEV", BINDING_BUILD, BUILD_BRIEF)
        with patch.object(
            d, "_supervise", side_effect=RuntimeError("process died after send")
        ):
            with self.assertRaisesRegex(RuntimeError, "process died after send"):
                self.deliver("build-key")
        assignment, placement, binding, _, _ = self.goals["build-key"]
        self.world.write()
        observed = d.dispatch(
            self.root,
            self.host,
            binding,
            assignment,
            placement,
            (),
            (),
            lambda *_: None,
            observe=True,
        )
        self.assertEqual(observed["status"], "accepted")
        self.assertEqual(keys, [])

        self.assertEqual(self.deliver("build-key")["status"], "accepted")
        self.assertEqual(keys, ["SYN-1"])
        self.assertEqual(self.deliver("build-key")["status"], "accepted")
        self.assertEqual(keys, ["SYN-1"])

        worker = next(iter(self.world.agents))
        self.world.commit_file("build-key.txt", "built\n")
        self.world.finish_turn(worker, "Built one change.")
        self.assertTrue(self.record("build-key")["recorded"])
        self.define_goal("fix-key", "DEV", BINDING_BUILD, FIX_BRIEF)
        self.assertEqual(self.deliver("fix-key")["status"], "accepted")
        self.assertEqual(keys, ["SYN-1", "SYN-1"])
        self.assertEqual(self.state("fix-key")["attempts"][-1]["agent_id"], worker)

        self.world.commit_file("fix-key.txt", "fixed\n")
        self.world.fail_turn(
            worker, "[System Error] Connection reset by peer\n\ncode: unknown"
        )
        resumed = self.deliver("fix-key")
        self.assertIn(resumed["status"], ("accepted", "history_unconfirmed"))
        self.assertIn("accepted_id", self.state("fix-key")["recovery"]["attempts"][-1])
        self.assertEqual(keys, ["SYN-1", "SYN-1"])

    def test_side_work_new_restart_correction_and_recovery_never_set_the_key(self):
        keys: list[str] = []
        self.enterContext(patch.object(d, "_session_key", keys.append))
        self.define_goal("build-side", "DEV", BINDING_BUILD, BUILD_BRIEF)
        with patch.object(
            d, "_supervise", side_effect=RuntimeError("process died after send")
        ):
            with self.assertRaisesRegex(RuntimeError, "process died after send"):
                self.deliver("build-side", side_work=True)
        self.assertEqual(keys, [])
        self.assertEqual(self.deliver("build-side", side_work=True)["status"], "accepted")
        self.assertEqual(keys, [])
        worker = next(iter(self.world.agents))
        self.world.commit_file("build-side.txt", "built\n")
        self.world.finish_turn(worker, "Built one change.")
        self.assertTrue(self.record("build-side")["recorded"])

        self.define_goal("fix-side", "DEV", BINDING_BUILD, FIX_BRIEF)
        self.assertEqual(self.deliver("fix-side", side_work=True)["status"], "accepted")
        self.assertEqual(self.state("fix-side")["attempts"][-1]["agent_id"], worker)
        self.assertEqual(keys, [])

        self.world.commit_file("fix-side.txt", "fixed\n")
        self.world.fail_turn(
            worker, "[System Error] Connection reset by peer\n\ncode: unknown"
        )
        resumed = self.deliver("fix-side", side_work=True)
        self.assertIn(resumed["status"], ("accepted", "history_unconfirmed"))
        self.assertIn("accepted_id", self.state("fix-side")["recovery"]["attempts"][-1])
        self.assertEqual(keys, [])

    def test_side_work_watcher_sweep_accept_does_not_set_the_key(self):
        keys: list[str] = []
        self.enterContext(patch.object(d, "_session_key", keys.append))
        self.define_goal("sweep-side", "DEV", BINDING_BUILD, BUILD_BRIEF)
        with patch.object(
            d, "_supervise", side_effect=RuntimeError("process died after send")
        ):
            with self.assertRaisesRegex(RuntimeError, "process died after send"):
                self.deliver("sweep-side", side_work=True)
        self.assertEqual(keys, [])
        with patch.dict(os.environ, {}, clear=False):
            os.environ.pop("PASEO_AGENT_ID", None)
            results = d.supervision.sweep(
                self.root,
                lambda *_: None,
                lambda *_: GRANT,
                watch_grant=lambda *_: GRANT,
            )
        self.assertEqual(results, [{"goal_id": "sweep-side", "status": "accepted"}])
        self.assertEqual(keys, [])
        self.assertEqual(len(self.world.agents), 1)

    def test_master_watcher_record_without_side_work_loads_and_sets_the_key(self):
        keys: list[str] = []
        self.enterContext(patch.object(d, "_session_key", keys.append))
        self.define_goal("sweep-plain", "DEV", BINDING_BUILD, BUILD_BRIEF)
        with patch.object(
            d, "_supervise", side_effect=RuntimeError("process died after send")
        ):
            with self.assertRaisesRegex(RuntimeError, "process died after send"):
                self.deliver("sweep-plain")
        self.assertEqual(keys, [])
        with closing(
            sqlite3.connect(
                (self.root / "state/kontor/guidance" / f"{self.project}.sqlite3").as_uri()
                + "?mode=ro",
                uri=True,
            )
        ) as db:
            raw = db.execute(
                "SELECT request FROM supervised WHERE goal=?", ("sweep-plain",)
            ).fetchone()[0]
        self.assertNotIn("side_work", json.loads(raw))
        with patch.dict(os.environ, {}, clear=False):
            os.environ.pop("PASEO_AGENT_ID", None)
            results = d.supervision.sweep(
                self.root,
                lambda *_: None,
                lambda *_: GRANT,
                watch_grant=lambda *_: GRANT,
            )
        self.assertEqual(results, [{"goal_id": "sweep-plain", "status": "accepted"}])
        self.assertEqual(keys, ["SYN-1"])

    def chain_correction(
        self,
        chain: str,
        source: str,
        target: str,
        *,
        first_job_rows: int | None = None,
        correction_rows: int | None = None,
        minimum_total: int = 0,
        late_rows: int = 0,
        age_seconds: float | None = None,
    ) -> tuple[str, dict]:
        policy = self.root / "orchestration/fleet.yml"
        policy.write_text(
            POLICY.replace(
                f"{BINDING_CHAIN}: chain-claude", f"{BINDING_CHAIN}: {chain}"
            )
        )
        build, fix = "build-chain", "fix-chain"
        self.define_goal(build, "DEV", BINDING_CHAIN, BUILD_BRIEF)
        self.assertEqual(self.deliver(build)["status"], "accepted")
        worker = next(iter(self.world.agents))
        self.assertEqual(self.world.agents[worker]["provider"], source)
        self.world.commit_file(f"{build}.txt", "built\n")
        entries = self.world.agents[worker]["entries"]
        if first_job_rows is not None:
            extra = first_job_rows - len(entries) - 1
            self.assertGreaterEqual(extra, 0)
            self.world.fill_entries(worker, extra)
            self.assertEqual(len(entries), first_job_rows - 1)
        self.world.finish_turn(worker, "Built one change.")
        if first_job_rows is not None:
            self.assertEqual(len(entries), first_job_rows)
        self.assertTrue(self.record(build)["recorded"])
        before_title = self.world.agents[worker]["title"]
        before_labels = deepcopy(self.world.agents[worker]["labels"])
        self.assertEqual(before_title, BUILD_BRIEF.splitlines()[0])
        self.assertEqual(before_labels["operation"], build)
        self.assertEqual(before_labels["role"], "DEV")

        before_fix = len(entries)
        self.define_goal(fix, "DEV", BINDING_CHAIN, FIX_BRIEF)
        self.assertEqual(self.deliver(fix)["status"], "accepted")
        self.assertEqual(self.state(fix)["attempts"][-1]["agent_id"], worker)
        if correction_rows is not None:
            limit_rows = 2 if source == "claude" else 1
            extra = correction_rows - (len(entries) - before_fix) - limit_rows
            self.assertGreaterEqual(extra, 0)
            self.world.fill_entries(worker, extra)
        stamp = self.recent_time(age_seconds) if age_seconds is not None else None
        self.world.usage_limit(worker, timestamp=stamp)
        if late_rows:
            agent = self.world.agents[worker]
            for index in range(late_rows):
                self.world.add_entry(
                    agent,
                    dict(
                        type="tool_call",
                        name="late_probe",
                        callId=f"late-tool-{index}",
                        status="completed",
                        error=None,
                        detail=dict(type="unknown", input="late"),
                    ),
                    None,
                    timestamp=stamp,
                )
            self.world.write()
        if correction_rows is not None:
            self.assertEqual(
                len(entries) - before_fix, correction_rows + late_rows
            )
        self.assertLess(len(entries) - before_fix, 80)
        self.assertGreaterEqual(len(entries), minimum_total)
        with patch.dict(os.environ, {}, clear=False):
            os.environ.pop("PASEO_AGENT_ID", None)
            results = d.supervision.sweep(
                self.root,
                lambda *_: None,
                lambda *_: GRANT,
                watch_grant=lambda *_: GRANT,
            )
        result = {"status": results[0]["status"] if results else "missing"}
        state = self.state(fix)
        self.assertEqual(len(self.world.agents), 1)
        self.assertEqual(
            self.world.agents[worker]["title"], before_title
        )
        self.assertEqual(self.world.agents[worker]["labels"], before_labels)
        self.assertEqual(len(self.world.switch_calls), 1)
        self.assertEqual(self.world.agents[worker]["provider"], target)
        self.assertEqual(len(state["recovery"]["attempts"]), 1)
        step = state["recovery"]["attempts"][0]
        self.assertEqual(step["switch"]["target"]["provider"], target)
        self.assertEqual(step["switch"]["source"]["provider"], source)
        self.assertEqual(step["accepted_id"], step["switch"]["id"])
        self.assertIsInstance(step["switch"].get("admission"), dict)
        self.assertEqual(
            step["switch"]["admission"]["composed"],
            step["switch"]["intent"]["composed"],
        )
        self.assertEqual(
            [entry["item"]["type"] for entry in self.world.agents[worker]["entries"]].count(
                "provider_switch"
            ),
            1,
        )
        self.assertEqual(
            [message["kind"] for message in self.world.agents[worker]["messages"]],
            ["ready", "order", "ready", "order"],
        )
        self.assertIn(result["status"], ("history_unconfirmed", "accepted"))
        self.assertTrue(self.record(fix)["recorded"])
        with patch.dict(os.environ, {}, clear=False):
            os.environ.pop("PASEO_AGENT_ID", None)
            self.assertEqual(
                d.supervision.sweep(
                    self.root,
                    lambda *_: None,
                    lambda *_: GRANT,
                    watch_grant=lambda *_: GRANT,
                ),
                [],
            )
        self.assertFalse(watcher.pending(self.project))
        self.assertEqual(len(self.world.switch_calls), 1)
        return worker, state

    def test_correction_after_1500_rows_still_reaches_the_same_worker(self):
        worker = self.prepare_build("build-long")
        self.world.fill_entries(worker, 1500 - len(self.world.agents[worker]["entries"]))
        self.assertEqual(len(self.world.agents[worker]["entries"]), 1500)
        page = self.world.page(self.world.agents[worker])
        self.assertTrue(page["hasOlder"])
        self.assertEqual(page["window"]["minSeq"], 1)
        self.assertLess(page["window"]["minSeq"], page["entries"][0]["seqStart"])
        self.define_goal("fix-long", "DEV", BINDING_BUILD, FIX_BRIEF)
        self.assertEqual(self.deliver("fix-long")["status"], "accepted")
        self.assertEqual(len(self.world.agents), 1)
        self.assertEqual(
            self.state("fix-long")["attempts"][-1]["agent_id"], worker
        )
        messages = self.world.agents[worker]["messages"]
        self.assertEqual(
            [message["kind"] for message in messages],
            ["ready", "order", "ready", "order"],
        )
        self.assertEqual(len(self.world.requests()), 3)
        self.world.finish_turn(worker, "Corrected after a long history.")
        self.assertTrue(self.record("fix-long")["recorded"])

    def test_correction_refuses_when_readiness_leaves_the_page_read_afterwards(self):
        worker = self.prepare_build("build-over")
        self.world.overflow_after_ready = 1000
        self.define_goal("fix-over", "DEV", BINDING_BUILD, FIX_BRIEF)
        before = len(self.world.requests())
        with self.assertRaisesRegex(ValueError, "Readiness message missing"):
            self.deliver("fix-over")
        self.assertEqual(len(self.world.agents), 1)
        self.assertEqual(
            [message["kind"] for message in self.world.agents[worker]["messages"]],
            ["ready", "order", "ready"],
        )
        self.assertEqual(len(self.world.requests()), before + 1)

    @unittest.skipUnless(
        HAS_FORMATTER and shutil.which("node"),
        "needs the qualified Paseo formatter and Node",
    )
    def test_correction_claude_usage_limit_moves_worker_once_in_same_chat(self):
        self.chain_correction(
            "chain-claude",
            "claude",
            "opencode",
            first_job_rows=30,
            correction_rows=6,
        )

    @unittest.skipUnless(
        HAS_FORMATTER and shutil.which("node"),
        "needs the qualified Paseo formatter and Node",
    )
    def test_correction_opencode_usage_limit_moves_worker_once_in_same_chat(self):
        self.chain_correction(
            "chain-opencode",
            "opencode",
            "claude",
            first_job_rows=30,
            correction_rows=6,
        )

    @unittest.skipUnless(
        HAS_FORMATTER and shutil.which("node"),
        "needs the qualified Paseo formatter and Node",
    )
    def test_correction_usage_limit_with_late_rows_keeps_paseo_handover_text(self):
        # A connection error never moves: _SWITCH_REASONS in dispatch.py is
        # {"capacity", "handoff", "pool_exhausted"} and `switching = reason in
        # _SWITCH_REASONS` excludes transport. Use a usage limit with late rows
        # behind the error row instead, after a first job in the same chat.
        worker, state = self.chain_correction(
            "chain-opencode",
            "opencode",
            "claude",
            first_job_rows=30,
            correction_rows=6,
            late_rows=2,
        )
        step = state["recovery"]["attempts"][0]
        paseo = self.world.switch_calls[0]
        expected = hashlib.sha256(
            json.dumps(
                paseo["blocks"], ensure_ascii=False, separators=(",", ":")
            ).encode()
        ).hexdigest()
        self.assertEqual(step["switch"]["intent"]["blocks"], expected)
        text = paseo["blocks"][0]
        self.assertIn("Built one change.", text)
        self.assertIn("Address the checker findings.", text)
        self.assertIn("Quota exceeded", text)
        self.assertIn("[Late probe]", text)
        self.assertLess(text.index("Quota exceeded"), text.index("[Late probe]"))

    @unittest.skipUnless(
        HAS_FORMATTER and shutil.which("node"),
        "needs the qualified Paseo formatter and Node",
    )
    def test_usage_limit_five_seconds_old_moves_in_one_watched_scan(self):
        self.chain_correction(
            "chain-claude",
            "claude",
            "opencode",
            first_job_rows=30,
            correction_rows=6,
            age_seconds=5,
        )

    @unittest.skipUnless(
        HAS_FORMATTER and shutil.which("node"),
        "needs the qualified Paseo formatter and Node",
    )
    def test_usage_limit_five_seconds_old_moves_in_one_foreground_run(self):
        tooling = self.root / "orchestration/tooling.yml"
        tooling.write_text(
            "direct_delivery:\n"
            "  roles: {team/example/chain: DEV}\n"
            "  modes: {claude: auto-review, codex: auto-review, opencode: build}\n"
            "  native_switch_bindings: [team/example/chain]\n"
        )
        policy = self.root / "orchestration/fleet.yml"
        policy.write_text(
            POLICY.replace(
                f"{BINDING_CHAIN}: chain-claude", f"{BINDING_CHAIN}: chain-opencode"
            )
        )
        self.define_goal("fix-foreground-limit", "DEV", BINDING_CHAIN, FIX_BRIEF)
        assignment, placement, binding, _, _ = self.goals["fix-foreground-limit"]

        def deliver():
            self.world.write()
            return d.dispatch(
                self.root,
                self.host,
                binding,
                assignment,
                placement,
                (),
                (),
                lambda *_: None,
                supervise=True,
            )

        with patch.dict(os.environ, {}, clear=False):
            os.environ.pop("PASEO_AGENT_ID", None)
            with (
                patch.object(d.reply, "wait", return_value=None),
                patch.object(d, "_wait_turn", return_value=False),
            ):
                self.assertEqual(deliver()["status"], "accepted")
                worker = next(iter(self.world.agents))
                stamp = self.recent_time(5)
                self.world.usage_limit(worker, timestamp=stamp)
                for index in range(2):
                    self.world.add_entry(
                        self.world.agents[worker],
                        dict(
                            type="tool_call",
                            name="late_probe",
                            callId=f"late-tool-{index}",
                            status="completed",
                            error=None,
                            detail=dict(type="unknown", input="late"),
                        ),
                        None,
                        timestamp=stamp,
                    )
                self.world.write()
                result = deliver()
        self.assertIn(result["status"], ("accepted", "history_unconfirmed"))
        self.assertEqual(len(self.world.switch_calls), 1)
        self.assertEqual(self.world.agents[worker]["provider"], "claude")
        state = self.state("fix-foreground-limit")
        self.assertEqual(len(state["recovery"]["attempts"]), 1)
        self.assertEqual(
            state["recovery"]["attempts"][0]["switch"]["target"]["provider"],
            "claude",
        )

    @unittest.skipUnless(
        HAS_FORMATTER and shutil.which("node"),
        "needs the qualified Paseo formatter and Node",
    )
    def test_correction_with_first_job_and_correction_above_80_rows_moves_after_limit(
        self,
    ):
        self.chain_correction(
            "chain-claude",
            "claude",
            "opencode",
            first_job_rows=60,
            correction_rows=40,
            minimum_total=81,
        )

    @unittest.skipUnless(
        HAS_FORMATTER and shutil.which("node"),
        "needs the qualified Paseo formatter and Node",
    )
    def test_correction_after_more_than_1000_rows_moves_after_limit(self):
        self.chain_correction(
            "chain-claude",
            "claude",
            "opencode",
            first_job_rows=1100,
            correction_rows=6,
            minimum_total=1001,
        )

    def arm_ready_mutation(
        self, worker: str, change: dict, *, apply: bool = True, at: int = 2
    ):
        count = self.cli / "mutate-reads"
        if count.exists():
            count.unlink()
        self.world.mutate_ready_read = dict(
            id=worker, change=change, apply=apply, at=at
        )
        self.world.write()

    def finish_correction(self, goal: str, worker: str) -> None:
        self.world.finish_turn(worker, "Corrected after recovery.")
        self.assertTrue(self.record(goal)["recorded"])

    def test_correction_retries_readiness_after_crash_before_send(self):
        worker = self.prepare_build("build-crash")
        self.define_goal("fix-crash", "DEV", BINDING_BUILD, FIX_BRIEF)
        before = len(self.world.requests())
        with patch.object(d, "_send_ready", side_effect=RuntimeError("process died")):
            with self.assertRaisesRegex(RuntimeError, "process died"):
                self.deliver("fix-crash")
        state = self.state("fix-crash")
        self.assertEqual(state["phase"], "placing")
        saved = state["attempts"][-1]["correction"]["message_id"]
        self.assertEqual(len(self.world.requests()), before)
        self.assertEqual(
            [message["kind"] for message in self.world.agents[worker]["messages"]],
            ["ready", "order"],
        )
        self.assertEqual(self.deliver("fix-crash")["status"], "accepted")
        messages = self.world.agents[worker]["messages"]
        self.assertEqual(
            [message["kind"] for message in messages],
            ["ready", "order", "ready", "order"],
        )
        self.assertNotEqual(messages[2]["message_id"], saved)
        fix_orders = [
            message
            for message in messages
            if message["kind"] == "order" and message["text"].startswith(FIX_BRIEF)
        ]
        self.assertEqual(len(fix_orders), 1)
        self.assertEqual(len(self.world.agents), 1)
        self.finish_correction("fix-crash", worker)

    def test_correction_waits_then_retries_after_worker_changes_between_reads(self):
        worker = self.prepare_build("build-change")
        self.arm_ready_mutation(
            worker,
            dict(status="running", activeTurn=dict(turnId="changed")),
        )
        self.define_goal("fix-change", "DEV", BINDING_BUILD, FIX_BRIEF)
        before = len(self.world.requests())
        with self.assertRaisesRegex(
            ValueError,
            "^The worker changed just before the message; nothing was sent\\. "
            "Run the command again\\.$",
        ):
            self.deliver("fix-change")
        self.assertEqual(len(self.world.requests()), before)
        self.assertEqual(self.state("fix-change")["phase"], "placing")
        self.assertEqual(
            [message["kind"] for message in self.world.agents[worker]["messages"]],
            ["ready", "order"],
        )
        # The same command while the worker still works sends nothing.
        self.world.mutate_ready_read = None
        self.world.write()
        with self.assertRaisesRegex(ValueError, "^" + WORKER_BUSY.replace(".", r"\.") + "$"):
            self.deliver("fix-change")
        self.assertEqual(len(self.world.requests()), before)
        self.world.agents[worker]["status"] = "idle"
        self.world.agents[worker]["activeTurn"] = None
        self.world.write()
        self.assertEqual(self.deliver("fix-change")["status"], "accepted")
        messages = self.world.agents[worker]["messages"]
        self.assertEqual(
            [message["kind"] for message in messages],
            ["ready", "order", "ready", "order"],
        )
        self.assertEqual(len(self.world.agents), 1)
        self.finish_correction("fix-change", worker)

    def test_correction_waits_then_retries_after_background_work_between_reads(self):
        worker = self.prepare_build("build-background")
        self.arm_ready_mutation(
            worker,
            dict(backgroundWork=dict(count=1, runningCount=1)),
        )
        self.define_goal("fix-background", "DEV", BINDING_BUILD, FIX_BRIEF)
        before = len(self.world.requests())
        with self.assertRaisesRegex(
            ValueError,
            "^The worker changed just before the message; nothing was sent\\. "
            "Run the command again\\.$",
        ):
            self.deliver("fix-background")
        self.assertEqual(len(self.world.requests()), before)
        self.assertEqual(self.state("fix-background")["phase"], "placing")
        self.assertEqual(
            [message["kind"] for message in self.world.agents[worker]["messages"]],
            ["ready", "order"],
        )
        self.world.mutate_ready_read = None
        self.world.write()
        with self.assertRaisesRegex(ValueError, "^" + WORKER_BUSY.replace(".", r"\.") + "$"):
            self.deliver("fix-background")
        self.assertEqual(len(self.world.requests()), before)
        self.world.agents[worker]["backgroundWork"] = dict(runningCount=0)
        self.world.write()
        self.assertEqual(self.deliver("fix-background")["status"], "accepted")
        messages = self.world.agents[worker]["messages"]
        self.assertEqual(
            [message["kind"] for message in messages],
            ["ready", "order", "ready", "order"],
        )
        self.assertEqual(len(self.world.agents), 1)
        self.finish_correction("fix-background", worker)

    def test_correction_continues_after_crash_before_readiness_answer(self):
        worker = self.prepare_build("build-answer")
        self.world.answer_ready = False
        self.world.write()
        self.define_goal("fix-answer", "DEV", BINDING_BUILD, FIX_BRIEF)
        before = len(self.world.requests())
        real = d._send_ready

        def send_then_die(*args, **kwargs):
            real(*args, **kwargs)
            self.world.process_requests()
            raise RuntimeError("process died before answer")

        with patch.object(d, "_send_ready", side_effect=send_then_die):
            with self.assertRaisesRegex(RuntimeError, "process died before answer"):
                self.deliver("fix-answer")
        state = self.state("fix-answer")
        self.assertEqual(state["phase"], "placing")
        old_ready = state["attempts"][-1]["correction"]["message_id"]
        self.assertEqual(
            [message["kind"] for message in self.world.agents[worker]["messages"]],
            ["ready", "order", "ready"],
        )
        self.assertIsNotNone(self.world.agents[worker]["pending_ready_turn"])
        self.assertEqual(len(self.world.requests()), before + 1)
        self.world.answer_ready = True
        self.world.write()
        self.assertEqual(self.deliver("fix-answer")["status"], "accepted")
        messages = self.world.agents[worker]["messages"]
        self.assertEqual(
            [message["kind"] for message in messages],
            ["ready", "order", "ready", "ready", "order"],
        )
        fix_ready = [
            message
            for message in messages
            if message["kind"] == "ready"
            and message["text"].startswith(FIX_BRIEF.splitlines()[0])
        ]
        self.assertEqual(len(fix_ready), 2)
        self.assertEqual(len({message["message_id"] for message in fix_ready}), 2)
        self.assertNotEqual(fix_ready[1]["message_id"], old_ready)
        self.assertEqual(
            len(
                [
                    message
                    for message in messages
                    if message["kind"] == "order"
                    and message["text"].startswith(FIX_BRIEF)
                ]
            ),
            1,
        )
        self.assertEqual(len(self.world.requests()), before + 3)
        self.assertEqual(len(self.world.agents), 1)
        self.finish_correction("fix-answer", worker)

    def test_archived_worker_after_readiness_limit_starts_fresh_worker(self):
        worker = self.prepare_build("build-limit")
        self.world.ready_answer = "[System Error] Quota exceeded"
        self.world.ready_status = "error"
        self.world.ready_last_error = "Quota exceeded"
        self.world.write()
        self.define_goal("fix-limit", "DEV", BINDING_BUILD, FIX_BRIEF)
        before = len(self.world.requests())
        with self.assertRaisesRegex(ValueError, "^" + d._WORKER_LIMIT.replace(".", r"\.") + "$"):
            self.deliver("fix-limit")
        state = self.state("fix-limit")
        self.assertEqual(state["phase"], "placing")
        self.assertEqual(state["attempts"][-1]["agent_id"], worker)
        self.assertEqual(
            [message["kind"] for message in self.world.agents[worker]["messages"]],
            ["ready", "order", "ready"],
        )
        self.assertEqual(len(self.world.requests()), before + 1)
        self.world.ready_answer = "READY"
        self.world.ready_status = "idle"
        self.world.ready_last_error = None
        self.world.archive_worker(worker)
        self.assertEqual(self.deliver("fix-limit")["status"], "accepted")
        self.assertEqual(len(self.world.agents), 2)
        fresh = next(identity for identity in self.world.agents if identity != worker)
        self.assertTrue(self.world.agents[worker]["archivedAt"])
        self.assertEqual(
            [message["kind"] for message in self.world.agents[worker]["messages"]],
            ["ready", "order", "ready"],
        )
        self.assertEqual(
            [message["kind"] for message in self.world.agents[fresh]["messages"]],
            ["ready", "order"],
        )
        self.assertEqual(self.state("fix-limit")["attempts"][-1]["agent_id"], fresh)
        fix_orders = [
            message
            for message in self.world.agents[worker]["messages"]
            if message["kind"] == "order" and message["text"].startswith(FIX_BRIEF)
        ]
        self.assertEqual(fix_orders, [])
        self.finish_correction("fix-limit", fresh)

    def test_correction_works_after_never_sent_job_recorded_failed(self):
        worker = self.prepare_build("build-send")
        self.define_goal("fix-unsent", "DEV", BINDING_BUILD, FIX_BRIEF)
        before = len(self.world.requests())
        with patch.object(d, "_send_ready", side_effect=RuntimeError("stopped before send")):
            with self.assertRaisesRegex(RuntimeError, "stopped before send"):
                self.deliver("fix-unsent")
        self.assertEqual(self.state("fix-unsent")["phase"], "placing")
        self.assertEqual(len(self.world.requests()), before)
        self.define_goal("fix-after", "DEV", BINDING_BUILD, FIX_BRIEF)
        error = self.refused("fix-after")
        self.assertIn("fix-unsent", str(error))
        self.assertIn(
            "run the command of that job again, or record it as failed.", str(error)
        )
        self.assertTrue(self.record("fix-unsent", outcome="failed")["recorded"])
        before_messages = len(self.world.agents[worker]["messages"])
        self.assertEqual(self.deliver("fix-after")["status"], "accepted")
        self.assertEqual(len(self.world.agents), 1)
        self.assertEqual(self.state("fix-after")["attempts"][-1]["agent_id"], worker)
        messages = self.world.agents[worker]["messages"][before_messages:]
        self.assertEqual([message["kind"] for message in messages], ["ready", "order"])
        self.assertIn(FIX_BRIEF.splitlines()[0], messages[0]["text"])
        self.assertTrue(messages[1]["text"].startswith(FIX_BRIEF))
        self.finish_correction("fix-after", worker)

    def test_probe_recognises_quota_with_code_line_and_claude_usage_limit(self):
        check = FIX_BRIEF.splitlines()[0] + PROBE_SUFFIX
        ready_row = dict(
            type="parent_input", messageId="m1", text=check
        )
        for provider, status, answer in (
            ("opencode", "error", "[System Error] Quota exceeded\n\ncode: quota"),
            ("claude", "idle", "You've hit your usage limit"),
            ("claude", "error", "[System Error] You've hit your usage limit\n\ncode: rate_limit"),
        ):
            with self.subTest(provider=provider, answer=answer):
                rows = [
                    ready_row,
                    dict(type="assistant_message", text=answer),
                ]
                self.assertEqual(
                    d._probe(dict(Status=status, Provider=provider), rows, check, provider),
                    "capacity",
                )

    def test_correction_recognises_quota_with_code_line_at_readiness(self):
        worker = self.prepare_build("build-code-limit")
        self.world.ready_answer = "[System Error] Quota exceeded\n\ncode: quota"
        self.world.ready_status = "error"
        self.world.ready_last_error = "Quota exceeded"
        self.world.write()
        self.define_goal("fix-code-limit", "DEV", BINDING_BUILD, FIX_BRIEF)
        before = len(self.world.requests())
        with self.assertRaisesRegex(ValueError, "^" + d._WORKER_LIMIT.replace(".", r"\.") + "$"):
            self.deliver("fix-code-limit")
        self.assertEqual(
            [m["kind"] for m in self.world.agents[worker]["messages"]],
            ["ready", "order", "ready"],
        )
        self.assertEqual(len(self.world.requests()), before + 1)
        self.assertEqual(self.state("fix-code-limit")["phase"], "placing")

    @unittest.skipUnless(
        HAS_FORMATTER and shutil.which("node"),
        "needs the qualified Paseo formatter and Node",
    )
    def test_correction_recognises_claude_usage_limit_at_readiness(self):
        self.define_goal("build-claude-ready", "DEV", BINDING_CHAIN, BUILD_BRIEF)
        self.assertEqual(self.deliver("build-claude-ready")["status"], "accepted")
        worker = next(iter(self.world.agents))
        self.assertEqual(self.world.agents[worker]["provider"], "claude")
        self.world.commit_file("build-claude-ready.txt", "built\n")
        self.world.finish_turn(worker, "Built one change.")
        self.assertTrue(self.record("build-claude-ready")["recorded"])
        self.world.ready_answer = "You've hit your usage limit"
        self.world.ready_status = "idle"
        self.world.write()
        self.define_goal("fix-claude-ready", "DEV", BINDING_CHAIN, FIX_BRIEF)
        before = len(self.world.requests())
        with self.assertRaisesRegex(ValueError, "^" + d._WORKER_LIMIT.replace(".", r"\.") + "$"):
            self.deliver("fix-claude-ready")
        self.assertEqual(len(self.world.agents), 1)
        self.assertEqual(len(self.world.requests()), before + 1)
        self.assertEqual(
            [m["kind"] for m in self.world.agents[worker]["messages"]],
            ["ready", "order", "ready"],
        )

    def test_refuses_correction_from_another_lead_when_worker_parent_matches(self):
        worker = self.prepare_build("build-parent")
        self.world.agents[worker]["parentAgentId"] = LEAD_OTHER
        self.world.agents[worker]["labels"]["paseo.parent-agent-id"] = LEAD_OTHER
        self.world.write()
        self.define_goal("fix-parent", "DEV", BINDING_BUILD, FIX_BRIEF)
        with patch.dict(os.environ, {"PASEO_AGENT_ID": LEAD_OTHER}):
            error = self.refused("fix-parent")
        self.assertIn("Preserve this worker", str(error))
        self.assertEqual(self.world.agents[worker]["parentAgentId"], LEAD_OTHER)

    def test_refuses_correction_after_non_settling_outcome(self):
        worker = self.prepare_build("build-outcome", record=False)
        self.assertTrue(self.record("build-outcome", outcome="inconclusive")["recorded"])
        self.define_goal("fix-outcome", "DEV", BINDING_BUILD, FIX_BRIEF)
        error = self.refused("fix-outcome")
        self.assertIn("Preserve this worker", str(error))
        self.assertEqual(self.state("build-outcome")["attempts"][-1]["agent_id"], worker)

    def test_withholds_correction_when_worker_changes_between_bridge_reads(self):
        worker = self.prepare_build("build-bridge")
        self.arm_ready_mutation(worker, dict(status="running"), apply=False)
        self.define_goal("fix-bridge", "DEV", BINDING_BUILD, FIX_BRIEF)
        before = len(self.world.requests())
        with self.assertRaisesRegex(
            ValueError,
            "^The worker changed just before the message; nothing was sent\\. "
            "Run the command again\\.$",
        ):
            self.deliver("fix-bridge")
        self.assertEqual(len(self.world.requests()), before)
        self.assertEqual(
            [m["kind"] for m in self.world.agents[worker]["messages"]],
            ["ready", "order"],
        )
        self.assertEqual(self.state("fix-bridge")["phase"], "placing")
        self.world.mutate_ready_read = None
        self.world.write()
        self.assertEqual(self.deliver("fix-bridge")["status"], "accepted")
        messages = self.world.agents[worker]["messages"]
        self.assertEqual(
            [m["kind"] for m in messages],
            ["ready", "order", "ready", "order"],
        )
        self.assertEqual(
            len(
                [
                    m
                    for m in messages
                    if m["kind"] == "order" and m["text"].startswith(FIX_BRIEF)
                ]
            ),
            1,
        )
        self.assertEqual(len(self.world.agents), 1)
        self.finish_correction("fix-bridge", worker)

    def test_correction_crash_after_ready_waits_while_busy_then_resends_readiness(self):
        worker = self.prepare_build("build-after-ready")
        self.define_goal("fix-after-ready", "DEV", BINDING_BUILD, FIX_BRIEF)
        before = len(self.world.requests())
        real = d._send_ready

        def send_and_die(*args, **kwargs):
            real(*args, **kwargs)
            self.world.process_requests()
            raise RuntimeError("process died after READY")

        with patch.object(d, "_send_ready", side_effect=send_and_die):
            with self.assertRaisesRegex(RuntimeError, "process died after READY"):
                self.deliver("fix-after-ready")
        state = self.state("fix-after-ready")
        self.assertEqual(state["phase"], "placing")
        first_ready = state["attempts"][-1]["correction"]["message_id"]
        self.assertEqual(
            [m["kind"] for m in self.world.agents[worker]["messages"]],
            ["ready", "order", "ready"],
        )
        self.assertEqual(len(self.world.requests()), before + 1)
        self.world.agents[worker]["status"] = "running"
        self.world.agents[worker]["activeTurn"] = dict(turnId="still-working")
        self.world.write()
        with self.assertRaisesRegex(ValueError, "^" + WORKER_BUSY.replace(".", r"\.") + "$"):
            self.deliver("fix-after-ready")
        self.assertEqual(len(self.world.requests()), before + 1)
        self.world.agents[worker]["status"] = "idle"
        self.world.agents[worker]["activeTurn"] = None
        self.world.write()
        self.assertEqual(self.deliver("fix-after-ready")["status"], "accepted")
        messages = self.world.agents[worker]["messages"]
        self.assertEqual(
            [m["kind"] for m in messages],
            ["ready", "order", "ready", "ready", "order"],
        )
        fix_ready = [
            m
            for m in messages
            if m["kind"] == "ready"
            and m["text"].startswith(FIX_BRIEF.splitlines()[0])
        ]
        self.assertEqual(len(fix_ready), 2)
        self.assertNotEqual(fix_ready[1]["message_id"], first_ready)
        self.assertEqual(
            len(
                [
                    m
                    for m in messages
                    if m["kind"] == "order" and m["text"].startswith(FIX_BRIEF)
                ]
            ),
            1,
        )
        self.assertEqual(len(self.world.requests()), before + 3)
        self.assertEqual(len(self.world.agents), 1)
        self.finish_correction("fix-after-ready", worker)

    def test_correction_states_give_their_own_text_not_archive(self):
        worker = self.prepare_build("build-states")
        permission = (
            "This worker waits for an answer to a permission request. "
            "Answer it and run the command again."
        )
        for case, expected in (
            ("permission", permission),
            ("initializing", WORKER_BUSY),
            ("waiting", WORKER_BUSY),
        ):
            with self.subTest(case=case):
                goal = f"fix-{case}"
                self.define_goal(goal, "DEV", BINDING_BUILD, FIX_BRIEF)
                if case == "permission":
                    self.world.agents[worker]["pendingPermissions"] = [
                        dict(id="permission-1", toolName="bash")
                    ]
                elif case == "initializing":
                    self.world.agents[worker]["status"] = "initializing"
                else:
                    self.world.agents[worker]["status"] = "idle"
                    self.world.agents[worker]["waitingOn"] = 1
                self.world.write()
                before_requests = len(self.world.requests())
                before_messages = len(self.world.agents[worker]["messages"])
                with self.assertRaises(ValueError) as caught:
                    self.deliver(goal)
                self.assertEqual(str(caught.exception), expected)
                self.assertNotIn("Archive this worker", str(caught.exception))
                self.assertEqual(len(self.world.requests()), before_requests)
                self.assertEqual(
                    len(self.world.agents[worker]["messages"]), before_messages
                )
                self.assertEqual(len(self.world.agents), 1)
                self.world.agents[worker]["pendingPermissions"] = []
                self.world.agents[worker]["status"] = "idle"
                self.world.agents[worker]["waitingOn"] = 0
                self.world.write()
                self.assertEqual(self.deliver(goal)["status"], "accepted")
                messages = self.world.agents[worker]["messages"][before_messages:]
                self.assertEqual([m["kind"] for m in messages], ["ready", "order"])
                self.assertEqual(len(self.world.agents), 1)
                self.assertEqual(self.state(goal)["attempts"][-1]["agent_id"], worker)
                self.finish_correction(goal, worker)
        with self.subTest(case="empty logs"):
            goal = "fix-empty-logs"
            self.define_goal(goal, "DEV", BINDING_BUILD, FIX_BRIEF)
            before_messages = len(self.world.agents[worker]["messages"])
            with patch.object(d, "_send_ready", side_effect=RuntimeError("stopped")):
                with self.assertRaisesRegex(RuntimeError, "stopped"):
                    self.deliver(goal)
            self.assertEqual(self.state(goal)["phase"], "placing")
            self.world.empty_logs_once = worker
            self.world.write()
            with self.assertRaises(ValueError) as caught:
                self.deliver(goal)
            self.assertIn("Missing correlated timeline.", str(caught.exception))
            self.assertNotIn("Archive this worker", str(caught.exception))
            self.assertEqual(len(self.world.agents), 1)
            self.assertEqual(self.deliver(goal)["status"], "accepted")
            messages = self.world.agents[worker]["messages"][before_messages:]
            self.assertEqual([m["kind"] for m in messages], ["ready", "ready", "order"])
            self.assertEqual(len(self.world.agents), 1)
            self.assertEqual(self.state(goal)["attempts"][-1]["agent_id"], worker)
            self.finish_correction(goal, worker)

    def test_archived_worker_after_stopped_correction_starts_fresh_worker(self):
        worker = self.prepare_build("build-archived")
        self.define_goal("fix-archived", "DEV", BINDING_BUILD, FIX_BRIEF)
        before = len(self.world.requests())
        with patch.object(d, "_send_ready", side_effect=RuntimeError("stopped")):
            with self.assertRaisesRegex(RuntimeError, "stopped"):
                self.deliver("fix-archived")
        self.world.archive_worker(worker)
        self.assertEqual(self.deliver("fix-archived")["status"], "accepted")
        self.assertEqual(len(self.world.agents), 2)
        fresh = next(identity for identity in self.world.agents if identity != worker)
        self.assertTrue(self.world.agents[worker]["archivedAt"])
        self.assertEqual(
            [m["kind"] for m in self.world.agents[worker]["messages"]],
            ["ready", "order"],
        )
        self.assertEqual(
            [m["kind"] for m in self.world.agents[fresh]["messages"]],
            ["ready", "order"],
        )
        self.assertEqual(self.state("fix-archived")["attempts"][-1]["agent_id"], fresh)
        self.assertEqual(len(self.world.requests()), before + 1)
        self.finish_correction("fix-archived", fresh)

    def test_deleted_worker_refuses_then_new_goal_starts_fresh_worker(self):
        worker = self.prepare_build("build-deleted")
        self.define_goal("fix-deleted", "DEV", BINDING_BUILD, FIX_BRIEF)
        before = len(self.world.requests())
        with patch.object(d, "_send_ready", side_effect=RuntimeError("stopped")):
            with self.assertRaisesRegex(RuntimeError, "stopped"):
                self.deliver("fix-deleted")
        self.world.delete_worker(worker)
        with self.assertRaises(ValueError) as caught:
            self.deliver("fix-deleted")
        self.assertEqual(
            str(caught.exception),
            "Paseo does not show this worker as archived, so no second worker "
            "starts. Run the command again. If the worker was deleted, record "
            "this job as failed and dispatch a new goal.",
        )
        self.assertEqual(self.state("fix-deleted")["phase"], "placing")
        self.assertEqual(len(self.world.requests()), before)
        self.assertEqual(len(self.world.agents), 0)
        self.assertTrue(self.record("fix-deleted", outcome="failed")["recorded"])
        self.define_goal("fix-after-delete", "DEV", BINDING_BUILD, FIX_BRIEF)
        self.assertEqual(self.deliver("fix-after-delete")["status"], "accepted")
        self.assertEqual(len(self.world.agents), 1)
        fresh = next(iter(self.world.agents))
        self.assertNotEqual(fresh, worker)
        self.assertEqual(
            [m["kind"] for m in self.world.agents[fresh]["messages"]],
            ["ready", "order"],
        )
        self.assertEqual(
            self.state("fix-after-delete")["attempts"][-1]["agent_id"], fresh
        )
        orders = [
            m
            for m in self.world.agents[fresh]["messages"]
            if m["kind"] == "order" and m["text"].startswith(FIX_BRIEF)
        ]
        self.assertEqual(len(orders), 1)
        self.assertEqual(len(self.world.requests()), before + 1)
        self.finish_correction("fix-after-delete", fresh)

    def test_both_lists_empty_never_starts_a_second_worker(self):
        worker = self.prepare_build("build-empty-list")
        self.define_goal("fix-empty-list", "DEV", BINDING_BUILD, FIX_BRIEF)
        before = len(self.world.requests())
        with patch.object(d, "_send_ready", side_effect=RuntimeError("stopped")):
            with self.assertRaisesRegex(RuntimeError, "stopped"):
                self.deliver("fix-empty-list")
        self.assertEqual(self.state("fix-empty-list")["phase"], "placing")
        self.world.hide_workers_in_ls = True
        self.world.write()
        with self.assertRaisesRegex(
            ValueError,
            "^Paseo does not show this worker as archived, so no second worker "
            "starts\\. Run the command again\\. If the worker was deleted, record "
            "this job as failed and dispatch a new goal\\.$",
        ):
            self.deliver("fix-empty-list")
        self.assertEqual(len(self.world.requests()), before)
        self.assertEqual(len(self.world.agents), 1)
        self.assertEqual(
            [m["kind"] for m in self.world.agents[worker]["messages"]],
            ["ready", "order"],
        )
        self.world.hide_workers_in_ls = False
        self.world.write()
        self.assertEqual(self.deliver("fix-empty-list")["status"], "accepted")
        self.assertEqual(len(self.world.agents), 1)
        self.assertEqual(
            self.state("fix-empty-list")["attempts"][-1]["agent_id"], worker
        )
        messages = self.world.agents[worker]["messages"]
        self.assertEqual(
            [m["kind"] for m in messages],
            ["ready", "order", "ready", "order"],
        )
        self.assertEqual(
            len(
                [
                    m
                    for m in messages
                    if m["kind"] == "order" and m["text"].startswith(FIX_BRIEF)
                ]
            ),
            1,
        )
        self.assertEqual(len(self.world.requests()), before + 2)
        self.finish_correction("fix-empty-list", worker)

    def test_living_worker_missing_from_list_never_starts_a_second_worker(self):
        worker = self.prepare_build("build-hidden")
        self.define_goal("fix-hidden", "DEV", BINDING_BUILD, FIX_BRIEF)
        before = len(self.world.requests())
        with patch.object(d, "_send_ready", side_effect=RuntimeError("stopped")):
            with self.assertRaisesRegex(RuntimeError, "stopped"):
                self.deliver("fix-hidden")
        self.world.agents[worker]["workspaceId"] = "other"
        self.world.write()
        with self.assertRaisesRegex(
            ValueError,
            "^Paseo does not show this worker as archived, so no second worker "
            "starts\\. Run the command again\\. If the worker was deleted, record "
            "this job as failed and dispatch a new goal\\.$",
        ):
            self.deliver("fix-hidden")
        self.assertEqual(len(self.world.requests()), before)
        self.assertEqual(len(self.world.agents), 1)
        self.assertEqual(
            [m["kind"] for m in self.world.agents[worker]["messages"]],
            ["ready", "order"],
        )
        self.world.agents[worker]["workspaceId"] = "w"
        self.world.write()
        self.assertEqual(self.deliver("fix-hidden")["status"], "accepted")
        self.assertEqual(len(self.world.agents), 1)
        self.assertEqual(self.state("fix-hidden")["attempts"][-1]["agent_id"], worker)
        self.assertEqual(
            [m["kind"] for m in self.world.agents[worker]["messages"]],
            ["ready", "order", "ready", "order"],
        )
        self.finish_correction("fix-hidden", worker)

    def test_checkout_changed_inside_last_check_keeps_its_error_and_recovers(self):
        worker = self.prepare_build("build-checkout")
        self.world.arm_checkout_change()
        self.define_goal("fix-checkout", "DEV", BINDING_BUILD, FIX_BRIEF)
        before = len(self.world.requests())
        with self.assertRaisesRegex(ValueError, "^Checkout changed\\. Preserve work\\.$"):
            self.deliver("fix-checkout")
        self.assertEqual(len(self.world.requests()), before)
        self.assertEqual(self.state("fix-checkout")["phase"], "placing")
        self.assertEqual(
            [m["kind"] for m in self.world.agents[worker]["messages"]],
            ["ready", "order"],
        )
        self.assertNotIn("Archive this worker", str(self.state("fix-checkout")))
        (self.cwd / "checkout-race.txt").unlink()
        self.assertEqual(self.deliver("fix-checkout")["status"], "accepted")
        self.assertEqual(len(self.world.agents), 1)
        self.assertEqual(self.state("fix-checkout")["attempts"][-1]["agent_id"], worker)
        messages = self.world.agents[worker]["messages"]
        self.assertEqual(
            [m["kind"] for m in messages],
            ["ready", "order", "ready", "order"],
        )
        self.assertEqual(
            len(
                [
                    m
                    for m in messages
                    if m["kind"] == "order" and m["text"].startswith(FIX_BRIEF)
                ]
            ),
            1,
        )
        self.finish_correction("fix-checkout", worker)

    def test_order_held_back_after_sending_leaves_one_order_after_retry(self):
        worker = self.prepare_build("build-held")
        self.define_goal("fix-held", "DEV", BINDING_BUILD, FIX_BRIEF)
        self.arm_ready_mutation(worker, dict(status="running"), at=5)
        before = len(self.world.requests())
        with self.assertRaisesRegex(ValueError, "Seat no longer ready"):
            self.deliver("fix-held")
        state = self.state("fix-held")
        self.assertEqual(state["phase"], "placing")
        self.assertIn("unissued", state["attempts"][-1])
        self.assertEqual(len(self.world.requests()), before + 1)
        self.assertEqual(
            [m["kind"] for m in self.world.agents[worker]["messages"]],
            ["ready", "order", "ready"],
        )
        self.world.mutate_ready_read = None
        self.world.process_requests()
        self.world.agents[worker]["status"] = "idle"
        self.world.agents[worker]["activeTurn"] = None
        self.world.write()
        self.assertEqual(self.deliver("fix-held")["status"], "accepted")
        self.assertEqual(len(self.world.agents), 1)
        self.assertEqual(self.state("fix-held")["attempts"][-1]["agent_id"], worker)
        messages = self.world.agents[worker]["messages"]
        self.assertEqual(
            [m["kind"] for m in messages],
            ["ready", "order", "ready", "ready", "order"],
        )
        self.assertEqual(
            len(
                [
                    m
                    for m in messages
                    if m["kind"] == "order" and m["text"].startswith(FIX_BRIEF)
                ]
            ),
            1,
        )
        self.assertEqual(len(self.world.requests()), before + 3)
        self.finish_correction("fix-held", worker)

    def test_new_watcher_grant_between_tries_gives_clear_text(self):
        worker = self.prepare_build("build-grant")
        self.define_goal("fix-grant", "DEV", BINDING_BUILD, FIX_BRIEF)
        before = len(self.world.requests())
        with patch.object(d, "_send_ready", side_effect=RuntimeError("stopped")):
            with self.assertRaisesRegex(RuntimeError, "stopped"):
                self.deliver("fix-grant")
        self.assertEqual(self.state("fix-grant")["phase"], "placing")
        self.world.grant = "synthetic-watch-grant-2"
        self.world.write()
        with self.assertRaisesRegex(
            ValueError,
            "^The watcher authorization changed\\. Record this job as failed "
            "and dispatch a new goal\\.$",
        ):
            self.deliver("fix-grant")
        self.assertEqual(len(self.world.requests()), before)
        self.assertEqual(len(self.world.agents), 1)
        self.assertTrue(self.record("fix-grant", outcome="failed")["recorded"])
        self.define_goal("fix-after-grant", "DEV", BINDING_BUILD, FIX_BRIEF)
        self.assertEqual(self.deliver("fix-after-grant")["status"], "accepted")
        self.assertEqual(len(self.world.agents), 1)
        self.assertEqual(
            self.state("fix-after-grant")["attempts"][-1]["agent_id"], worker
        )
        fix_orders = [
            m
            for m in self.world.agents[worker]["messages"]
            if m["kind"] == "order" and m["text"].startswith(FIX_BRIEF)
        ]
        self.assertEqual(len(fix_orders), 1)
        self.finish_correction("fix-after-grant", worker)

    def test_refuses_correction_when_the_worker_is_busy(self):
        worker = self.prepare_build()
        self.world.agents[worker]["status"] = "running"
        self.world.write()
        self.define_goal("fix-busy", "DEV", BINDING_BUILD, FIX_BRIEF)
        error = self.refused("fix-busy")
        self.assertEqual(str(error), WORKER_BUSY)
        self.world.agents[worker]["status"] = "idle"
        self.world.write()
        self.assertEqual(self.deliver("fix-busy")["status"], "accepted")
        self.assertEqual(
            [m["kind"] for m in self.world.agents[worker]["messages"]],
            ["ready", "order", "ready", "order"],
        )
        self.assertEqual(len(self.world.agents), 1)

    def test_refuses_correction_when_the_worker_has_background_work(self):
        worker = self.prepare_build("build-bg")
        self.world.agents[worker]["backgroundWork"] = dict(count=1, runningCount=1)
        self.world.write()
        self.define_goal("fix-bg", "DEV", BINDING_BUILD, FIX_BRIEF)
        error = self.refused("fix-bg")
        self.assertEqual(str(error), WORKER_BUSY)
        self.world.agents[worker]["backgroundWork"] = dict(runningCount=0)
        self.world.write()
        self.assertEqual(self.deliver("fix-bg")["status"], "accepted")
        self.assertEqual(
            [m["kind"] for m in self.world.agents[worker]["messages"]],
            ["ready", "order", "ready", "order"],
        )
        self.assertEqual(len(self.world.agents), 1)

    def refused(self, goal: str) -> ValueError:
        before_requests = len(self.world.requests())
        before_messages = {
            identity: len(agent["messages"])
            for identity, agent in self.world.agents.items()
        }
        before_agents = set(self.world.agents)
        with self.assertRaises(ValueError) as caught:
            self.deliver(goal)
        self.assertEqual(len(self.world.requests()), before_requests)
        self.assertEqual(set(self.world.agents), before_agents)
        for identity, count in before_messages.items():
            self.assertEqual(len(self.world.agents[identity]["messages"]), count)
        return caught.exception

    def test_refuses_correction_when_the_job_has_no_recorded_result(self):
        worker = self.prepare_build("build-open", record=False)
        self.define_goal("fix-open", "DEV", BINDING_BUILD, FIX_BRIEF)
        error = self.refused("fix-open")
        self.assertIn("Record the result of job build-open first.", str(error))
        self.assertEqual(self.state("build-open")["attempts"][-1]["agent_id"], worker)
        self.assertFalse(self.world.agents[worker]["status"] == "running")

    def test_refuses_correction_from_another_lead(self):
        worker = self.prepare_build()
        self.define_goal("fix-other-lead", "DEV", BINDING_BUILD, FIX_BRIEF)
        self.world.write()
        with patch.dict(os.environ, {"PASEO_AGENT_ID": LEAD_OTHER}):
            error = self.refused("fix-other-lead")
        self.assertIn("Preserve this worker", str(error))
        self.assertEqual(self.world.agents[worker]["parentAgentId"], LEAD)

    def test_refuses_correction_on_another_route(self):
        worker = self.prepare_build()
        self.world.account_override = "acct-red2"
        self.define_goal("fix-route", "DEV", BINDING_BUILD, FIX_BRIEF)
        error = self.refused("fix-route")
        self.assertIn("Preserve this worker", str(error))
        self.assertEqual(self.world.agents[worker]["parentAgentId"], LEAD)

    def test_refuses_correction_with_a_dirty_checkout(self):
        self.prepare_build()
        (self.cwd / "uncommitted.txt").write_text("dirty\n")
        self.define_goal("fix-dirty", "DEV", BINDING_BUILD, FIX_BRIEF)
        error = self.refused("fix-dirty")
        self.assertIn("not clean; nothing was started", str(error))

    def test_refuses_correction_with_two_workers_in_the_role(self):
        worker = self.prepare_build()
        other = self.world.add_extra_worker("DEV")
        self.define_goal("fix-two", "DEV", BINDING_BUILD, FIX_BRIEF)
        error = self.refused("fix-two")
        self.assertEqual(
            str(error),
            "This workspace has more than one worker with this role. "
            "Preserve every worker until the original placement owner reconciles the orders.",
        )
        self.assertNotEqual(worker, other)

    def test_refuses_checker_route_with_the_builders_vendor(self):
        self.prepare_build()
        self.define_goal("check-vendor", "QA", BINDING_CHECK, CHECK_BRIEF)
        before = len(self.world.requests())

        def deliver_with(excluded):
            assignment, placement, binding, _, _ = self.goals["check-vendor"]
            self.world.write()
            return d.dispatch(
                self.root,
                self.host,
                binding,
                assignment,
                placement,
                (),
                excluded,
                lambda *_: None,
                supervise=True,
                watch_grant=lambda *_: GRANT,
            )

        with self.assertRaisesRegex(ValueError, "contributor"):
            deliver_with(())
        self.assertEqual(len(self.world.requests()), before)
        self.assertEqual(len(self.world.agents), 1)

        self.world.route_force = {
            "provider": "acct-red",
            "model": "model-r",
            "effort": "high",
        }
        self.world.write()
        with self.assertRaisesRegex(ValueError, "matching native evidence"):
            deliver_with(("red",))
        self.assertEqual(len(self.world.requests()), before)
        self.assertEqual(len(self.world.agents), 1)

    def test_lost_readiness_answer_starts_over_with_one_order(self):
        worker = self.prepare_build()
        self.world.answer_ready = False
        self.world.write()
        self.define_goal("fix-lost-ready", "DEV", BINDING_BUILD, FIX_BRIEF)
        before = len(self.world.requests())
        with self.assertRaisesRegex(ValueError, "Placement is not settled"):
            self.deliver("fix-lost-ready")
        self.assertEqual(len(self.world.requests()), before + 1)
        with self.assertRaisesRegex(ValueError, "Placement is not settled"):
            self.deliver("fix-lost-ready")
        self.assertEqual(len(self.world.requests()), before + 2)
        self.world.answer_ready = True
        self.world.write()
        self.assertEqual(self.deliver("fix-lost-ready")["status"], "accepted")
        messages = self.world.agents[worker]["messages"]
        fix_ready = [
            message
            for message in messages
            if message["kind"] == "ready"
            and message["text"].startswith(FIX_BRIEF.splitlines()[0])
        ]
        self.assertEqual(len(fix_ready), 3)
        self.assertEqual(len({m["message_id"] for m in fix_ready}), 3)
        fix_orders = [
            message
            for message in messages
            if message["kind"] == "order" and message["text"].startswith(FIX_BRIEF)
        ]
        self.assertEqual(len(fix_orders), 1)
        self.assertEqual(len(self.world.requests()), before + 4)

    def test_lost_order_acknowledgement_never_sends_a_second_order(self):
        worker = self.prepare_build()
        self.world.lose_order_ack = True
        self.world.drop_order = True
        self.world.write()
        self.define_goal("fix-lost-order", "DEV", BINDING_BUILD, FIX_BRIEF)
        receipt = self.deliver("fix-lost-order")
        self.assertIn(receipt["status"], ("uncertain", "history_unconfirmed"))
        self.assertEqual(self.state("fix-lost-order")["phase"], "sending")
        self.assertEqual(len(self.world.requests()), 3)
        again = self.deliver("fix-lost-order")
        self.assertEqual(again["status"], "uncertain")
        self.assertEqual(len(self.world.requests()), 3)
        orders = [
            message
            for message in self.world.agents[worker]["messages"]
            if message["kind"] == "order"
        ]
        self.assertEqual(len(orders), 2)


if __name__ == "__main__":
    unittest.main()

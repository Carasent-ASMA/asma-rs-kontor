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
from datetime import datetime, timedelta
from pathlib import Path
from unittest.mock import patch

sys.path.insert(
    0, str(Path(__file__).resolve().parents[2] / "workflow/skills/epic-orchestration/scripts")
)
from test_fleet_native_handoff import fake_cli  # noqa: E402
from kontor_fleet import dispatch as d, watcher  # noqa: E402

BINDING_BUILD = "team/example/make"
BINDING_CHECK = "team/example/check"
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

POLICY = """schema_version: 2
domains:
  red_domain: {provider: codex, accounts: [acct-red, acct-red2]}
  green_domain: {provider: opencode, accounts: [acct-green]}
models:
  build-model: {domain: red_domain, id: model-r, vendor: red, efforts: [high]}
  check-model: {domain: green_domain, id: model-g, vendor: green, efforts: [high]}
chains:
  build: [[build-model@high]]
  check: [[check-model@high], [build-model@high]]
bindings:
  team/example/make: build
  team/example/check: check
rules:
  independent_of:
    team/example/check: team/example/make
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
    serves: {check-model: model-g}
    efforts: [high]
routes:
  red_domain: [acct-red, acct-red2]
  green_domain: [acct-green]
"""
TOOLING = f"""direct_delivery:
  roles: {{{BINDING_BUILD}: DEV, {BINDING_CHECK}: QA}}
  modes: {{claude: auto-review, codex: auto-review, opencode: build}}
  watch_bindings: [{BINDING_BUILD}, {BINDING_CHECK}]
"""
SELECTOR = """schema_version: 1
fleet: orchestration/fleet.yml
project: {key: SYN, fleet: orchestration/fleet.yml, resource_roots: {a: example/a}}
"""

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
    return doc.pages?.[id] ?? doc.page;
  },
  fetchAgent:async(options)=>{
    const doc=load(), id=options?.agentId;
    return {agent:(doc.agents && id && doc.agents[id]) || doc.agent};
  },
  listAgentQueue:async()=>({held:false,items:[]}),
  listPlugins:async()=>[],
  invokePluginRpc:async()=>{ throw Error("Unexpected plugin read"); },
  sendAgentMessage:async(id,text,options)=>{
    fs.appendFileSync("requests",JSON.stringify({id,text,options})+"\n");
    const doc=load();
    if (doc.loseAck || (doc.loseReadyAck && text.includes("Placement check only.")) ||
        (doc.loseOrderAck && !text.includes("Placement check only.") &&
         !text.startsWith("Continue unfinished work on the original task")))
      throw Error("lost acknowledgement");
    return {deliveryStatus:"queued",messageId:options.messageId,activeTurnBehavior:"queue"};
  }
 };
}
"""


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
        self.agents: dict[str, dict] = {}
        self.parents: dict[str, dict] = {
            LEAD: self.parent(LEAD, "lead-session"),
            LEAD_OTHER: self.parent(LEAD_OTHER, "other-lead-session"),
        }
        self.processed = 0
        self.account_override = None
        self.route_force = None
        self.answer_ready = True
        self.auto_resume_answer = True
        self.drop_order = False
        self.lose_ack = False
        self.lose_ready_ack = False
        self.lose_order_ack = False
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
            updatedAt="2026-01-01T00:00:00.000Z",
            entries=[],
            messages=[],
            current_turn=None,
            pending_ready_turn=None,
        )
        if parent:
            agent["labels"]["paseo.parent-agent-id"] = parent
        self.agents[identity] = agent
        return agent

    def add_entry(self, agent: dict, item: dict, turn: str | None, *, metrics=False) -> None:
        entries = agent["entries"]
        seq = entries[-1]["seqEnd"] + 1 if entries else 1
        entry = dict(
            item=deepcopy(item),
            seqStart=seq,
            seqEnd=seq,
            provider=agent["provider"],
            timestamp=f"2026-01-01T00:00:{seq % 60:02d}.000Z",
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

    def page(self, agent: dict) -> dict:
        entries = deepcopy(agent["entries"])
        window = dict(
            minSeq=entries[0]["seqStart"] if entries else 0,
            maxSeq=entries[-1]["seqEnd"] if entries else 0,
            nextSeq=(entries[-1]["seqEnd"] if entries else 0) + 1,
        )
        return dict(
            agentId=agent["id"],
            agent=deepcopy(self.agent_obj(agent)),
            epoch="epoch",
            activeSegmentStartSeq=0,
            entries=entries,
            projection="projected",
            direction="tail",
            retirements=[],
            error=None,
            reset=False,
            gap=False,
            staleCursor=False,
            hasOlder=False,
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
            "queue": [],
            "loseAck": self.lose_ack,
            "loseReadyAck": self.lose_ready_ack,
            "loseOrderAck": self.lose_order_ack,
        }
        (self.cli / "page.json").write_text(json.dumps(doc))

    def info(self, agent: dict) -> dict:
        return dict(
            Id=agent["id"],
            Name=agent["title"],
            Cwd=agent["cwd"],
            Archived=bool(agent["archivedAt"]),
            ParentAgentId=agent["parentAgentId"],
            PendingPermissions=deepcopy(agent["pendingPermissions"]),
            Status=agent["status"],
            Mode=agent["mode"],
            Thinking=agent["effort"],
            Model=agent["model"],
            Provider=agent["provider"],
        )

    def seat(self, agent: dict) -> dict:
        row = dict(
            id=agent["id"],
            workspaceId=agent["workspaceId"],
            labels=deepcopy(agent["labels"]),
            status=agent["status"],
            waitingOn=agent["waitingOn"],
        )
        for key in (
            "attentionReason",
            "lastError",
            "providerUnavailable",
            "archivedAt",
        ):
            if agent.get(key) not in (None, False):
                row[key] = agent[key]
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
                ])
            if args[1] == "models":
                alias = args[2]
                if alias == "codex":
                    return done([dict(id="model-r", thinkingOptionIds=["high"])])
                if alias == "opencode":
                    return done([dict(id="model-g", thinkingOptionIds=["high"])])
                return done([])
        if args[0] == "ls":
            self.process_requests()
            labels = []
            for index, token in enumerate(args):
                if token == "--label" and index + 1 < len(args):
                    key, value = args[index + 1].split("=", 1)
                    labels.append((key, value))
            rows = []
            for agent in self.agents.values():
                if any(agent["labels"].get(k) != v for k, v in labels):
                    continue
                rows.append(self.seat(agent))
            return done(rows)
        if args[0] == "inspect":
            self.process_requests()
            agent = self.agents.get(args[1])
            if agent is None:
                return done({"status": 404}, 1)
            return done(self.info(agent))
        if args[0] == "logs":
            self.process_requests()
            agent = self.agents.get(args[1])
            if agent is None:
                return done({"status": 404}, 1)
            return done(
                dict(
                    agentId=agent["id"],
                    items=[deepcopy(entry["item"]) for entry in agent["entries"]],
                )
            )
        if args[0] == "wait":
            self.process_requests()
            return done({})
        if args[0] == "run":
            return done(self.start_worker(args[1:]))
        if args[0] == "send":
            return done({"status": 500}, 1)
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
        self.add_entry(agent, self.peer(parent, prompt, ready_id), "probe-turn")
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
            choices = (
                [self.account_override] if self.account_override else
                ["acct-red", "acct-red2"]
                if binding == BINDING_BUILD
                else ["acct-green", "acct-red"]
            )
            pick = None
            for account in choices:
                pick = next((o for o in observations if o["account"] == account), None)
                if pick is not None:
                    break
            if pick is None:
                return done({"status": 409})
            rung = {"provider": pick["account"], "model": pick["model"]}
            if pick.get("effort") is not None:
                rung["effort"] = pick["effort"]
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
        if not path.exists():
            return
        lines = path.read_text().splitlines()
        while self.processed < len(lines):
            request = json.loads(lines[self.processed])
            self.processed += 1
            self.react(request)
        self.write()

    def react(self, request: dict) -> None:
        agent = self.agents.get(request["id"])
        if agent is None:
            return
        text = request["text"]
        options = request.get("options", {})
        message_id = options.get("messageId")
        source = options.get("sourceAgentId") or self.lead
        if "Placement check only. No tools or task effects. Reply READY and end this turn." in text:
            kind = "ready"
        elif text.startswith("Continue unfinished work on the original task"):
            kind = "resume"
        else:
            kind = "order"
        agent["messages"].append(
            dict(kind=kind, text=text, message_id=message_id, source=source)
        )
        turn = f"{kind}-{str(message_id)[:8]}"
        if kind == "ready":
            self.add_entry(agent, self.peer(source, text, message_id), turn)
            if not self.answer_ready:
                agent["pending_ready_turn"] = turn
                return
            self.add_entry(agent, dict(type="assistant_message", text="READY"), turn)
            agent["status"] = "idle"
            agent["attentionReason"] = None
            agent["archivedAt"] = None
            agent["lastError"] = None
            agent["pending_ready_turn"] = None
        elif kind == "order":
            if self.drop_order:
                return
            self.add_entry(agent, self.peer(source, text, message_id), turn)
            agent["current_turn"] = turn
            agent["status"] = "running"
        else:
            self.add_entry(agent, self.peer(source, text, message_id), turn)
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

    def say_ready(self, identity: str) -> None:
        agent = self.agents[identity]
        turn = agent["pending_ready_turn"]
        self.add_entry(agent, dict(type="assistant_message", text="READY"), turn)
        agent["status"] = "idle"
        agent["attentionReason"] = None
        agent["archivedAt"] = None
        agent["pending_ready_turn"] = None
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

    def deliver(self, goal: str):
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
            watch_grant=lambda *_: GRANT,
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

    def test_refuses_correction_when_the_worker_is_busy(self):
        worker = self.prepare_build()
        self.world.agents[worker]["status"] = "running"
        self.world.write()
        self.define_goal("fix-busy", "DEV", BINDING_BUILD, FIX_BRIEF)
        error = self.refused("fix-busy")
        self.assertIn("Archive this worker", str(error))

    def test_refuses_correction_from_another_lead(self):
        worker = self.prepare_build()
        self.define_goal("fix-other-lead", "DEV", BINDING_BUILD, FIX_BRIEF)
        self.world.write()
        with patch.dict(os.environ, {"PASEO_AGENT_ID": LEAD_OTHER}):
            error = self.refused("fix-other-lead")
        self.assertIn("Archive this worker", str(error))
        self.assertEqual(self.world.agents[worker]["parentAgentId"], LEAD)

    def test_refuses_correction_on_another_route(self):
        worker = self.prepare_build()
        self.world.account_override = "acct-red2"
        self.define_goal("fix-route", "DEV", BINDING_BUILD, FIX_BRIEF)
        error = self.refused("fix-route")
        self.assertIn("Archive this worker", str(error))
        self.assertEqual(self.world.agents[worker]["parentAgentId"], LEAD)

    def test_refuses_correction_with_a_dirty_checkout(self):
        worker = self.prepare_build()
        (self.cwd / "uncommitted.txt").write_text("dirty\n")
        self.define_goal("fix-dirty", "DEV", BINDING_BUILD, FIX_BRIEF)
        error = self.refused("fix-dirty")
        self.assertIn("not clean; nothing was started", str(error))

    def test_refuses_correction_with_two_workers_in_the_role(self):
        worker = self.prepare_build()
        other = self.world.add_extra_worker("DEV")
        self.define_goal("fix-two", "DEV", BINDING_BUILD, FIX_BRIEF)
        error = self.refused("fix-two")
        self.assertIn("Archive this worker", str(error))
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

    def test_lost_readiness_answer_never_sends_a_second_readiness_message(self):
        worker = self.prepare_build()
        self.world.answer_ready = False
        self.world.write()
        self.define_goal("fix-lost-ready", "DEV", BINDING_BUILD, FIX_BRIEF)
        with self.assertRaisesRegex(ValueError, "Placement is not settled"):
            self.deliver("fix-lost-ready")
        ready_messages = [
            message
            for message in self.world.agents[worker]["messages"]
            if message["kind"] == "ready"
        ]
        self.assertEqual(len(ready_messages), 2)
        self.assertEqual(len(self.world.requests()), 2)
        with self.assertRaisesRegex(ValueError, "Placement is not settled"):
            self.deliver("fix-lost-ready")
        self.assertEqual(len(self.world.requests()), 2)
        self.world.say_ready(worker)
        self.assertEqual(self.deliver("fix-lost-ready")["status"], "accepted")
        ready_messages = [
            message
            for message in self.world.agents[worker]["messages"]
            if message["kind"] == "ready"
        ]
        order_messages = [
            message
            for message in self.world.agents[worker]["messages"]
            if message["kind"] == "order"
        ]
        self.assertEqual(len(ready_messages), 2)
        self.assertEqual(len(order_messages), 2)
        self.assertEqual(len(self.world.requests()), 3)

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

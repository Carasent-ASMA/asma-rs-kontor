"""A disposable machine, registered watcher, SDK stream and independent review readback."""

import json
import os
import plistlib
import shutil
import sys
import time
import unittest
import uuid
from copy import deepcopy
from pathlib import Path
from unittest.mock import patch

import test_fleet_lifecycle as scenario
from kontor_fleet import dispatch, guidance, lifecycle, review_processes, review_witness
from kontor_fleet.__main__ import _watch_owner
from kontor_fleet.project import Project


def end_notice(name="agent_finished"):
    return dict(type="tool_call", name=name, callId="paseo-agent-message:" + str(uuid.uuid4()),
                status="completed", error=None,
                detail=dict(type="plain_text", icon="bot", label="Another task", text="Finished."))


def install(h):
    # Files for a synthetic watcher, never loaded or started by launchd.
    home = h.root / "home"
    folder = home / "job"
    folder.mkdir(mode=0o700, parents=True)
    worker = folder / "watcher.py"
    worker.touch()
    delegation = folder / "STANDING-RETRY-DELEGATION.json"
    delegation.write_text(json.dumps(dict(status="active", holders={"programme_coordinator": "owner"})))
    checkpoint = folder / "checkpoint.json"
    checkpoint.write_text(json.dumps(dict(status="active", owner=dict(native_id="owner", session_id="one"))))
    checkpoint.chmod(0o600)
    label = "example.review"
    job = home / "Library/LaunchAgents" / (label + ".plist")
    job.parent.mkdir(parents=True)
    job.write_bytes(plistlib.dumps(dict(
        Label=label, ProgramArguments=[str(worker)],
        EnvironmentVariables=dict(
            AUTONOMY_DELEGATION=str(delegation), AUTONOMY_COORDINATOR="owner",
            AUTONOMY_SUPERVISION=str(folder), XDG_STATE_HOME=os.environ["XDG_STATE_HOME"],
        ),
    )))
    root = home / "config"
    shutil.copytree(h.config, root / "orchestration")
    config = root / "orchestration/tooling.yml"
    schema = "example/supervision@1"
    config.write_text(config.read_text() + f"  watcher: {{label: {label}, schema: {schema}}}\n")
    with patch.dict(os.environ, HOME=str(home)):
        os.environ.pop("PASEO_AGENT_ID", None)
        machine = Project(root)
        pin = machine.bind()
        owner = _watch_owner(machine, label, schema)
        stop = folder / "DISABLED"
        stop.touch()
        h.world.grant = owner.authorize(pin, owner.standing().digest, (scenario.AUD,))["digest"]
        stop.unlink()
        assert owner.registration(pin, scenario.AUD, retained=True) == h.world.grant
    return pin, home, owner


class ReviewProcess(unittest.TestCase):
    def setUp(self):
        self.case = scenario.LifecycleTests()
        self.case.setUp()
        self.addCleanup(self.case.doCleanups)
        self.h = h = self.case.h
        self.pin, home, self.owner = install(h)
        # Never fall back to the machine CLI if the test stalls into a recheck.
        fake_cli = h.cli / "paseo"
        fake_cli.write_text("#!/bin/sh\nexit 1\n")
        fake_cli.chmod(0o700)
        self.enterContext(patch.dict(os.environ, HOME=str(home), PATH=str(h.cli)+os.pathsep+os.environ["PATH"]))
        self.case.terms.update(grant=h.world.grant)
        self.case.goal.write_text(json.dumps(dict(status="active", terms=self.case.terms)))
        self.case.extension.update(terms_hash=guidance._hash(self.case.terms))
        self.case.adopt()
        self.case.case.start()
        self.case.settle(self.case.case.root, 1)
        proposal = self.case.propose()
        self.goal = proposal["assignment"]["goal_id"]
        self.files = self.case.files(proposal)
        # This test has a detached subscriber reading while World publishes.
        # Give it either complete frame, never a truncated page.json.
        stage = h.cli / "publish"
        stage.mkdir()
        write = h.world.write

        def publish():
            with patch.object(h.world, "cli", stage):
                write()
            (stage / "page.json").replace(h.cli / "page.json")

        self.enterContext(patch.object(h.world, "write", publish))
        sdk = h.cli / "node_modules/@getpaseo/client/fixture.js"
        start = "  fetchAgentTimeline:async(id,options)=>{"
        sdk.write_text(sdk.read_text().replace(start, """
  subscribeAgentTimeline(id, callback){
    fs.appendFileSync("subscribed",".");
    fs.writeFileSync("listener-environment",JSON.stringify({
      unrelated:"FLEET_UNUSED_TEST" in process.env,
      identity:"PASEO_AGENT_ID" in process.env
    }));
    this.callback=callback;
    const timer=setInterval(()=>{
      if(!fs.existsSync("terminal")) return;
      clearInterval(timer);
      callback(JSON.parse(fs.readFileSync("terminal","utf8")));
    },20);
    return {subscriptionId:"sub",ready:Promise.resolve(),release:async()=>clearInterval(timer)};
  },
  async fetchAgentTimeline(id,options){
    const observed=load().pages?.[id];
    if(this.callback && observed?.agent?.status==="running"){
      const work=observed.entries[2],provider=work.provider;
      observed.agent.activeTurn={turnId:work.turnId};
      if(!this.started){
        this.started=true;
        for(const event of [{type:"timeline",item:work.item,provider},
                            {type:"turn_started",turnId:work.turnId,provider}])
          this.callback({type:"agent_stream",payload:{subscriptionId:"sub",agentId:id,event}});
        fs.writeFileSync("armed","");
      }
      return observed;
    }
"""))

    def deliver(self, *, observe=False):
        h = self.h
        h.world.write()
        return dispatch.dispatch(
            self.pin, h.host, scenario.AUD, *self.files, (), ("red",),
            lambda *_: None, supervise=True, observe=observe, watch_grant=self.owner.registration,
        )

    def wait_for(self, check):
        until = time.monotonic() + 12
        while not check():
            if time.monotonic() >= until:
                self.fail("Timed out waiting for the isolated event.")
            time.sleep(0.05)

    def test_listener_timeout_before_release_never_sends_an_order(self):
        with patch.object(review_witness.socket.socket, "recv", side_effect=TimeoutError("private")), \
                patch.object(dispatch.reply, "send") as send, \
                self.assertRaisesRegex(ValueError, "Review listener unavailable. No order sent."):
            self.deliver()
        send.assert_not_called()
        self.assertEqual(self.h.state(self.goal)["phase"], "placing")

    def finish_review(self, verdict, *, lost_ack=False):
        h = self.h
        h.world.lose_order_ack = h.world.drop_order = lost_ack
        with patch.dict(os.environ, FLEET_UNUSED_TEST="sentinel"), patch.object(
            dispatch, "_SEND_READBACK_SECONDS", 0 if lost_ack else dispatch._SEND_READBACK_SECONDS
        ):
            result = self.deliver()
        self.assertEqual(result["status"], "uncertain" if lost_ack else "accepted")
        self.assertTrue(result["review_observer"])
        h.world.process_requests()
        worker = h.state(self.goal)["attempts"][0]["agent_id"]
        seat = h.world.agents[worker]
        if lost_ack:
            # The first request reached the seat but its projection appeared
            # after the owner stopped waiting. Never issue a second request.
            order = seat["messages"][-1]
            seat["current_turn"] = "order-" + order["message_id"][:8]
            h.world.add_entry(seat, h.world.peer(order["source"], order["text"], order["message_id"]),
                              seat["current_turn"])
            seat["status"] = "running"
            h.world.write()
        self.wait_for(lambda: (h.cli / "armed").exists())
        h.world.add_entry(seat, dict(
            type="tool_call", name="read", callId="tool", status="completed", error=None,
            detail={"type":"read", "filePath":"example"},
        ), seat["current_turn"])
        h.finish(worker, "Reviewed\n" + verdict)
        tail = h.world.page(seat)["entries"][-1]
        signal = dict(type="agent_stream", payload=dict(
            agentId=worker, subscriptionId="sub", timestamp="2030-01-01T00:00:00.000Z",
            event=dict(type="turn_completed", provider=seat["provider"], turnId=tail["turnId"],
                       metrics=tail["turnMetrics"])))
        message = h.cli / "message"
        message.write_text(json.dumps(signal))
        message.rename(h.cli / "terminal")
        self.wait_for(lambda: not review_witness.pending(h.project, h.state(self.goal)))
        saved = h.state(self.goal)
        self.assertEqual(json.loads((h.cli / "listener-environment").read_text()),
                         dict(unrelated=False, identity=False))
        self.assertIn("review_witness", list(saved))
        self.assertNotIn("reply_proof", saved)
        self.assertNotIn("Reviewed", json.dumps(saved["review_witness"]))
        return seat, saved

    def test_lost_ack_before_a_late_notice_requires_the_exact_original_order(self):
        seat, original = self.finish_review("REJECT", lost_ack=True)
        self.assertEqual(original["phase"], "sending")
        attempt, = original["attempts"]
        self.assertNotIn("accepted_id", attempt)
        world = self.h.world
        world.add_entry(seat, end_notice(), "later-notice")
        # A projected notification can cover two native sequence numbers.
        seat["entries"][-1]["seqEnd"] += 1
        seat["entries"][-1]["sourceSeqRanges"][0]["endSeq"] += 1
        world.write()
        order = seat["entries"][2]["item"]
        for row, change in ((order, dict(callId="paseo-agent-message:" + str(uuid.uuid4()))),
                            (order["agentMessage"]["sender"], dict(id="other"))):
            with self.subTest(change=change), patch.dict(row, change), self.assertRaises(ValueError):
                self.deliver()
            self.assertEqual(self.h.state(self.goal), original)
        with patch.dict(order["agentMessage"], text="changed"):
            self.assertEqual(self.deliver()["status"], "history_unconfirmed")
        self.assertEqual(self.h.state(self.goal), original)
        with patch.dict(seat["entries"][-1], rejected=True):
            self.assertEqual(self.deliver()["status"], "history_unconfirmed")
        self.assertEqual(self.h.state(self.goal), original)
        self.assertEqual(self.deliver()["status"], "review_unconfirmed")
        saved = self.h.state(self.goal)
        self.assertEqual(saved["phase"], "accepted")
        self.assertEqual(saved["attempts"][0]["accepted_id"], attempt["parent_input"]["id"])
        self.assertEqual(saved["review_witness"], original["review_witness"])
        self.assertTrue(saved["review_end"].get("adverse"))
        self.assertNotIn("reply_proof", saved)
        self.assertEqual(self.deliver(observe=True)["status"], "review_unconfirmed")
        self.assertEqual(self.h.state(self.goal), saved)
        self.assertEqual([m["kind"] for m in seat["messages"]], ["ready", "order"])

    def test_notice_after_a_witness_retains_the_original_rejection(self):
        seat, saved = self.finish_review("REJECT")
        world = self.h.world
        for name in ("agent_finished", "agent_closed"):
            world.add_entry(seat, end_notice(name), seat["current_turn"])
        world.write()
        for _ in range(2):
            receipt = self.deliver()
            self.assertEqual(receipt["status"], "review_unconfirmed")
            result = self.h.state(self.goal)
            self.assertEqual(result["review_witness"], saved["review_witness"])
            self.assertTrue(result["review_end"].get("adverse"))
            self.assertNotIn("reply_proof", result)
        self.assertEqual([m["kind"] for m in seat["messages"]], ["ready", "order"])

    def test_dispatch_returns_before_event_and_owner_replays_once(self):
        seat, saved = self.finish_review("PASS")
        h = self.h
        for _ in range(2):
            receipt = self.deliver()
            self.assertEqual(receipt["status"], "reply_observed")
            proof = h.state(self.goal)["reply_proof"]
            self.assertEqual(proof["terminal_event_sha256"], saved["review_witness"]["terminal"]["event"])
            self.assertNotIn("terminal_commit_sha256", proof)
        self.assertEqual((h.cli / "subscribed").read_text(), ".")
        self.assertEqual([m["kind"] for m in seat["messages"]], ["ready", "order"])


class NativeEvent(unittest.TestCase):
    def setUp(self):
        from test_fleet_review_end import ReviewEnd

        case = self.case = ReviewEnd()
        case.setUp()
        self.addCleanup(case.doCleanups)
        case.attempt.pop("correction")
        case.state.update(review_observer=True, revision=3)
        case.state["recovery"]["initial"] = "work"
        sdk = case.cli / "node_modules/@getpaseo/client/fixture.js"
        sdk.write_text(sdk.read_text().replace("fetchAgentTimeline:async()=>load().page,", """
            subscribeAgentTimeline(id,cb){
                this.send=event=>cb({type:"agent_stream",payload:{agentId:id,event,
                  subscriptionId:"sub",timestamp:"2030-01-01T00:00:00.000Z"}});
                return {subscriptionId:"sub",ready:Promise.resolve(),release:async()=>{}};
            },
            async fetchAgentTimeline(){
                const {initial,before,page,events,mode}=load();
                if(!this.send || this.done) return page;
                if(!this.ready){this.ready=true;return initial;}
                const work=before.entries[2], provider=work.provider;
                if(!this.began){
                  this.began=true;
                  if(mode!=="lost-input") this.send({type:"timeline",provider,item:work.item});
                  if(mode!=="lost-start") this.send({type:"turn_started",provider,turnId:work.turnId});
                  if(mode==="late"){
                    delete before.agent.activeTurn;
                    return before;
                  }
                }
                this.done=true;
                if(mode==="stopped") this.send({type:"turn_canceled",provider,turnId:work.turnId});
                if(mode==="interleaved") this.send({type:"timeline",provider,item:{type:"user_message"}});
                const event=events[0].payload.event;
                if(mode.startsWith("paired")) {
                  for (const {item, turnId} of page.entries.slice(3)) {
                    if(item.type!=="tool_call") continue;
                    if(mode.startsWith("paired-shell-") && item.detail?.type==="shell") {
                      const command=mode==="paired-shell-changed" ? "git diff" : "";
                      const name=mode==="paired-shell-name" ? "other" : item.name;
                      this.send({type:"timeline",provider,turnId,item:{...item,name,status:"running",error:null,
                                 detail:{...item.detail,command}}});
                      if(mode==="paired-shell-empty") {
                        this.send({type:"timeline",provider,turnId,item});
                        continue;
                      }
                    }
                    this.send({type:"timeline",provider,turnId:mode==="paired-absent" ? undefined : turnId,
                               item:{...item,status:"running",error:null}});
                    if(mode==="paired-missing") break;
                    this.send({type:"timeline",provider,turnId,item});
                    if(mode==="paired-conflict") this.send({type:"timeline",provider,turnId,item:{...item,status:"failed"}});
                  }
                }
                if(mode==="fast"){this.send(event);return page;}
                setTimeout(()=>this.send(event),10);
                return before;
            },"""))

    def event(self, provider, mode, *, verdict="PASS", command=None, stderr=None, failure_row=None, cleanup=None, extra=(), promoted=None):
        import socket
        import test_fleet_reply as native
        from kontor_fleet import continuation
        from test_fleet_intermediate_tools import failure

        case = self.case
        case.attempt["provider"] = case.a["info"]["Provider"] = provider
        row = failure()
        row["error"]["content"] = "Exit code 101\ntest assertion failed"
        row["detail"]["command"] = "cargo test"
        if provider != "claude":
            row.update(name="shell", error={"message": "Command exited with code 1"})
            row["detail"]["exitCode"] = 1
            if provider == "opencode":
                row["detail"].pop("exitCode")
                row["error"] = {"type": "permission.rejected", "message": "Permission denied: shell"}
        later = dict(type="tool_call", name="Read" if provider == "claude" else "read",
                     callId="later", status="completed", error=None, detail={"type":"read"})
        if stderr:
            if provider == "claude":
                row["error"]["content"] = "Exit code 2\n" + stderr
            else:
                row["error"]["message"] = stderr
        if mode == "parallel":
            later = dict(row, callId="parallel")
        if mode == "shell":
            later.update(name="shell", metadata=dict(status="running", shellID="sh_123456789abc", pid=52),
                         detail=dict(type="shell", command="test-server --port 8000"))
            if promoted:
                later = promoted

        def setup(doc):
            doc["mode"] = mode
            if mode.startswith("paired"):
                for key in ("before", "page"):
                    for index, entry in enumerate(doc[key]["entries"]):
                        entry["timestamp"] = f"2020-01-01T00:00:{index:02}.000Z"
            if mode == "parallel":
                page = doc["page"]
                first, second, tail = page["entries"][-3:]
                for entry, end in ((first, 6), (second, 7)):
                    entry.update(seqEnd=end)
                    entry["sourceSeqRanges"].append(dict(startSeq=end, endSeq=end))
                tail.update(seqStart=8, seqEnd=8, sourceSeqRanges=[dict(startSeq=8, endSeq=8)])
                page["window"].update(maxSeq=8, nextSeq=9)
            if mode == "shell":
                for key in ("before", "page"):
                    doc[key]["entries"][2]["timestamp"] = "2030-01-01T00:00:00.000Z"
                if cleanup:
                    doc["page"]["entries"][-2]["timestamp"] = "2030-01-01T00:00:03.000Z"
                doc["page"]["entries"][-1]["timestamp"] = "2030-01-01T00:00:04.000Z"
            page = doc["initial"] = deepcopy(doc["page"])
            page["entries"] = page["entries"][:2]
            page["window"].update(maxSeq=2, nextSeq=3)
            if mode in ("auto-close", "auto-close-zero", "broken-close"):
                reason = "finished" if mode.startswith("auto-close") else "interrupted"
                for agent in (doc["page"]["agent"], doc["agent"]):
                    agent.update(status="closed", attentionReason=reason)
                    if mode == "auto-close-zero":
                        agent["backgroundWork"] = {"count": 0}
        if command is not None:
            row.update(status="completed", error=None, detail=dict(type="shell", command=command, output="done"))
        if failure_row is not None:
            row = failure_row
        activity = [later, row] if mode == "last" else [row, later]
        activity.extend(extra)
        if cleanup:
            activity.append(dict(later, callId="cleanup", metadata=dict(status="completed", exit=0),
                                 detail=dict(type="shell", command=cleanup)))
        if mode in ("compacted", "paired-compacted"):
            activity.extend(dict(type="compaction", status=s) for s in ("loading", "completed"))
        native.NativeReply.write(self.case, *activity, native.answer("Review\n"+verdict), stream=setup)
        self.rows = [dispatch._parent_input(r, case.attempt["parent_input"]["owner"])
                     if dispatch.reply.peer(r) else r for r in case.a["rows"]]
        left, right = socket.socketpair()
        with left, right:
            operation = dict(step="terminal", switching=False, session=case.state["recovery"]["session"],
                             provider=provider, model=case.attempt["model"], labels=case.labels,
                             input=case.attempt["accepted_id"], prompt=case.attempt["prompt_hash"],
                             readySeq=2, deadline=int(time.time()*1000)+3500)
            result = continuation.foreground(case.attempt, operation, lambda: "running",
                                             ready_fd=right.fileno())
            left.settimeout(1)
            self.assertEqual(left.recv(1), b"+")
        return result

    def test_delayed_and_fast_events_replay_closed_and_cannot_move(self):
        for provider, mode in (("claude", "fast"), ("opencode", "late"), ("codex", "ordinary")):
            with self.subTest(provider=provider):
                case = self.case
                state = deepcopy(case.state)
                event = self.event(provider, mode)
                self.assertTrue(event)
                state["attempts"] = [case.attempt]
                state["review_witness"] = dict(terminal=event, binding=review_witness._digest(state, event))
                args = (case.attempt, case.place, case.title, case.labels, self.rows)
                proof = dispatch.reply.proof(state, *args, parent_final=True)
                self.assertEqual(proof["terminal_event_sha256"], event["event"])
                self.assertNotIn("terminal_commit_sha256", proof)
                state["reply_proof"] = proof
                path = case.cli / "page.json"
                doc = json.loads(path.read_text())
                for agent in (doc["agent"], doc["page"]["agent"]):
                    agent.update(status="closed", attentionReason="finished")
                path.write_text(json.dumps(doc))
                self.assertEqual(dispatch.reply.proof(state, *args, parent_final=True, closed=True), proof)
                lifecycle.verify_reply(state, case.attempt, dict(answer="Review\nPASS", verdict="pass"))
                for key in ("scope", "watch_intent"):
                    with self.assertRaises(ValueError):
                        dispatch.reply.proof(dict(state, **{key: "wrong"}), *args, parent_final=True, closed=True)
                for key in ("agent_id", "assignment_id", "prompt_hash", "nonce"):
                    with patch.dict(case.attempt, {key: "other"}), self.assertRaises(ValueError):
                        dispatch.reply.proof(state, *args, parent_final=True, closed=True)
                with patch.dict(self.rows[3], callId="changed"), self.assertRaises(ValueError):
                    dispatch.reply.proof(state, *args, parent_final=True, closed=True)
                self.assertFalse((case.cli / "requests").exists())

    def scan(self, *, closed=False, witnessed=True):
        case = self.case
        path = case.cli / "page.json"
        if closed:
            doc = json.loads(path.read_text())
            for agent in (doc["agent"], doc["page"]["agent"]):
                agent.update(status="closed", attentionReason="finished")
            path.write_text(json.dumps(doc))
        state = deepcopy(case.state)
        if witnessed:
            state["review_witness"] = dict(terminal=self.observed, binding=review_witness._digest(state, self.observed))
        else:
            state.pop("review_observer")
        info = dict(case.a["info"], Name=case.title, Status="closed" if closed else "idle",
                    PendingPermissions=[], placement_unchanged=True)
        def retain(proof):
            target = "review_end" if "review_end_sha256" in proof else "reply_proof"
            state[target] = proof
        with patch.object(dispatch.reply, "_registration", return_value={"grant": "1" * 64}):
            result = dispatch._supervise(
                "example", dict(goal_id=case.labels["operation"], brief=case.title),
                case.place, state, case.labels, "Ready?", info, self.rows, False, None, retain,
                owner=case.attempt["parent_input"]["owner"], parent_watched=True,
            )
        return result, state

    def test_final_failed_shell_requires_a_witness_and_a_definitive_verdict(self):
        for provider in ("claude", "opencode", "codex"):
            with self.subTest(provider=provider):
                self.observed = self.event(provider, "last", verdict="REJECT")
                for closed in (False, True):
                    missing, _ = self.scan(closed=closed, witnessed=False)
                    self.assertEqual(missing["status"], "history_unconfirmed")
                    result, state = self.scan(closed=closed)
                    self.assertEqual(result["status"], "reply_observed", result.get("note"))
                    lifecycle.verify_reply(state, self.case.attempt, dict(verdict="reject", answer="Review\nREJECT"))
                    self.assertNotIn("review_end", state)
        self.observed = self.event("codex", "last", verdict="undecided")
        self.assertEqual(self.scan()[0]["status"], "history_unconfirmed")

    def test_claude_silent_exit_requires_an_exact_ordinary_code(self):
        from test_fleet_intermediate_tools import failure

        row = failure()
        row["detail"]["command"] = "git diff --quiet A B"
        for text in ("Exit code 1", "Exit code 128", "Exit code 124", "Exit code 137",
                     "Exit code 128extra", "Exit code 1 interrupted"):
            with self.subTest(text=text):
                row["error"]["content"] = text
                self.observed = self.event("claude", "ordinary", failure_row=row)
                if text in ("Exit code 1", "Exit code 128"):
                    self.assertEqual(self.scan()[0]["status"], "reply_observed")
                    self.assertEqual(self.scan(witnessed=False)[0]["status"], "review_unconfirmed")
                else:
                    for witnessed in (False, True):
                        self.assertEqual(self.scan(witnessed=witnessed)[0]["status"], "history_unconfirmed")

    def test_codex_adapter_names_preserve_failed_shell_checks(self):
        row = dict(type="tool_call", callId="tool", status="failed", error={"message":"assertion failed"},
                   detail=dict(type="shell", command="cargo test", exitCode=101))
        for name in ("Bash", "shell", "bash", "exec", "exec_command", "command"):
            with self.subTest(name=name):
                self.observed = self.event("codex", "ordinary", failure_row=dict(row, name=name))
                self.assertEqual(self.scan()[0]["status"], "reply_observed")
                self.assertEqual(self.scan(witnessed=False)[0]["status"], "review_unconfirmed")
        for wrong in (dict(name="unknown"), dict(name="command", mcp={"server":"unknown"}),
                      dict(name="exec_command", detail=dict(row["detail"], exitCode=137))):
            with self.subTest(wrong=wrong):
                self.observed = self.event("codex", "ordinary", failure_row=dict(row, **wrong))
                for witnessed in (False, True):
                    self.assertEqual(self.scan(witnessed=witnessed)[0]["status"], "history_unconfirmed")

    def test_reading_previous_activity_does_not_supply_a_verdict(self):
        import contextlib
        import sqlite3
        from kontor_fleet import delivery

        target = str(uuid.uuid4())
        token = self.case.state["delivery"]
        token.update(id="1" * 64, task="SYN-3")
        token["review"].update(predecessor="earlier", writer="writer")
        db = self.enterContext(contextlib.closing(sqlite3.connect(":memory:")))
        db.executescript("""
            CREATE TABLE dispatch (goal, body);
            CREATE TABLE pins (goal_id, assignment_id);
            CREATE TABLE results (assignment_id);
            INSERT INTO pins VALUES ('prior', 'earlier');
            INSERT INTO results VALUES ('earlier');
        """)
        prior = dict(delivery=token, attempts=[dict(assignment_id="earlier", agent_id=target)])
        db.execute("INSERT INTO dispatch VALUES ('prior', ?)", (json.dumps(prior),))
        self.enterContext(patch.object(delivery, "_raw", return_value={"terms": {"project": "example"}}))
        self.enterContext(patch.object(delivery, "_reader", return_value=contextlib.nullcontext(db)))
        detail = dict(type="unknown", input=dict(agentId=target, limit=200),
                      output=json.dumps(dict(agentId=target, updateCount=1, content="Previous report: PASS")))
        row = dict(type="tool_call", name="paseo_get_agent_activity", status="completed", error=None,
                   metadata=dict(paseoTool="get_agent_activity", truncated=False), callId="activity", detail=detail)
        for verdict in ("PASS", "REJECT"):
            self.observed = self.event("opencode", "ordinary", verdict=verdict, failure_row=row)
            self.assertEqual(self.scan()[0]["status"], "reply_observed")
            result, state = self.scan(closed=True, witnessed=False)
            self.assertEqual(result["status"], "review_unconfirmed", result)
            self.assertNotIn("reply_proof", state)
            self.assertEqual(bool(state["review_end"].get("adverse")), verdict == "REJECT")

        other = dict(detail, input=dict(agentId="other"), output=json.dumps(dict(agentId="other")))
        self.observed = self.event("opencode", "ordinary", failure_row=dict(row, detail=other))
        for witnessed in (True, False):
            self.assertEqual(self.scan(witnessed=witnessed)[0]["status"], "history_unconfirmed")
        def activity(item):
            return dispatch.reply._review_activity([{}, {}, {}, item], "opencode", delivery=token)

        self.assertFalse(activity(row)[1])
        mcp = dict(row, mcp=dict(server="paseo", tool="get_agent_activity"))
        self.observed = self.event("opencode", "ordinary", failure_row=mcp)
        self.assertEqual(self.scan(closed=True)[0]["status"], "reply_observed")
        self.assertEqual(self.scan(closed=True, witnessed=False)[0]["status"], "review_unconfirmed")
        with self.assertRaises(ValueError):
            dispatch.reply._review_activity([{}, {}, {}, mcp, dict(mcp, callId="second")], "opencode", delivery=token)
        for changed in (dict(mcp=dict(server="other", tool="get_agent_activity")),
                        dict(metadata=dict(paseoTool="get_agent_activity", toolCalls=[dict(tool="send_agent_message")])),
                        dict(mcp=dict(server="paseo", tool="send_agent_message")),
                        dict(metadata=dict(paseoTool="get_agent_activity", truncated=True)),
                        dict(detail=dict(detail, input=dict(agentId=target, message="send"))),
                        dict(detail=dict(detail, output=detail["output"][:-1]+', "agentId":"other"}'))):
            with self.subTest(changed=changed), self.assertRaises(ValueError):
                activity(dict(mcp, **changed))
        for wrong in (dict(name="paseo_send_agent_message"), dict(metadata={}), dict(status="running"),
                      dict(detail=dict(detail, output=json.dumps(dict(agentId="other")))),
                      dict(detail=dict(detail, output="{}")), dict(error={"message": "failed"}),
                      dict(detail=dict(detail, input=dict(agentId="different")))):
            with self.subTest(change=wrong), self.assertRaises(ValueError):
                activity(dict(row, **wrong))

    def test_auto_close_during_terminal_read_preserves_complete_event_only(self):
        self.observed = self.event("claude", "auto-close", verdict="REJECT")
        self.assertTrue(self.observed)
        receipt, state = self.scan(closed=True)
        self.assertEqual(receipt["status"], "reply_observed")
        facts = dict(verdict="reject", answer="Review\nREJECT")
        lifecycle.verify_reply(state, self.case.attempt, facts)
        self.assertEqual(self.scan(closed=True)[1]["reply_proof"], state["reply_proof"])
        self.assertFalse(self.event("claude", "broken-close", verdict="PASS"))

    def test_zero_total_is_a_complete_inventory(self):
        self.observed = self.event("claude", "ordinary", verdict="REJECT")
        path = self.case.cli / "page.json"
        doc = json.loads(path.read_text())
        for agent in (doc["agent"], doc["page"]["agent"]):
            agent["backgroundWork"] = {"count": 0}
        path.write_text(json.dumps(doc))
        result, state = self.scan(closed=True)
        self.assertEqual(result["status"], "reply_observed")
        self.assertIn("reply_proof", state)

    def test_compact_zero_inventory_during_automatic_close(self):
        self.observed = self.event("claude", "auto-close-zero", verdict="REJECT")
        self.assertTrue(self.observed)
        result, state = self.scan(closed=True)
        self.assertEqual(result["status"], "reply_observed")
        self.assertIn("reply_proof", state)

    def test_no_guess_at_background_count(self):
        self.observed = self.event("claude", "ordinary", verdict="REJECT")
        path = self.case.cli / "page.json"
        original = json.loads(path.read_text())
        for missing in (None, {}, {"count": 1}, {"count": None}, {"count": 0, "runningCount": None},
                        {"count": 0, "heartbeatCount": 1}, {"count": 0, "runningCount": 1},
                        {"runningCount": 1}, {"runningCount": 0, "count": 1}):
            doc = deepcopy(original)
            for agent in (doc["agent"], doc["page"]["agent"]):
                agent["backgroundWork"] = missing
            path.write_text(json.dumps(doc))
            for witnessed in (True, False):
                with self.subTest(inventory=missing, witnessed=witnessed):
                    result, state = self.scan(closed=True, witnessed=witnessed)
                    self.assertEqual(result["status"], "history_unconfirmed")
                    self.assertNotIn("reply_proof", state)
                    self.assertNotIn("review_end", state)

    def test_an_unlisted_chat_can_only_retire_without_a_witness(self):
        self.observed = self.event("claude", "ordinary", verdict="REJECT")
        path = self.case.cli / "page.json"
        doc = json.loads(path.read_text())
        for agent in (doc["agent"], doc["page"]["agent"]):
            del agent["backgroundWork"]
        path.write_text(json.dumps(doc))
        result, state = self.scan(closed=True)
        self.assertEqual(result["status"], "history_unconfirmed")
        self.assertNotIn("reply_proof", state)
        result, state = self.scan(closed=True, witnessed=False)
        self.assertEqual(result["status"], "review_unconfirmed", result.get("note"))
        self.assertTrue(state["review_end"]["adverse"])

    @patch.object(review_processes, "_starts", return_value=({1: 100}, {}, set()))
    @patch.object(review_processes.sys, "platform", "darwin")
    def test_paired_terminal_results_survive_compaction_without_erasing_failures(self, starts):
        from test_fleet_intermediate_tools import failure

        missing = dict(failure(), name="Read", detail=dict(type="read"))
        missing["error"]["content"] = "File does not exist."
        calls = []
        for code in (2, 1):
            row = failure()
            row.update(callId=f"exit-{code}", detail=dict(type="shell", command="git diff --quiet A B"))
            row["error"].update(content=f"Exit code {code}", tool_use_id=row["callId"])
            calls.append(row)
        calls.extend(dict(type="tool_call", name="Bash", callId=f"compare-{index}", status="completed",
                          error=None, detail=dict(type="shell", command="diff <(git show HEAD:a) <(git show HEAD:b)",
                                                  output="done")) for index in range(12))
        report = "\n".join(f"Finding {n}: preserve evidence" for n in range(1, 7)) + "\nREJECT"
        self.observed = self.event("claude", "paired-compacted", verdict=report, failure_row=missing, extra=calls)
        result, state = self.scan(closed=True)
        self.assertEqual(result["status"], "review_unconfirmed", result.get("note"))
        self.assertTrue(state["review_end"]["adverse"])
        self.assertNotIn("reply_proof", state)
        lifecycle.verify_reply(state, self.case.attempt, dict(verdict="unconfirmed_reject", answer="Review\n"+report))
        self.assertEqual(self.scan(closed=True)[1]["review_end"], state["review_end"])
        self.assertEqual(review_witness.read(json.loads(json.dumps(state))), self.observed)
        # Without the witness a closed rejection still retires. No wording is judged, so no process census runs.
        result, unwitnessed = self.scan(closed=True, witnessed=False)
        self.assertEqual(result["status"], "review_unconfirmed", result.get("note"))
        self.assertTrue(unwitnessed["review_end"]["adverse"] and unwitnessed["review_end"]["cleanup"])
        self.assertNotIn("review_processes_sha256", unwitnessed["review_end"])
        starts.return_value = ({1: 100, 2: 1577836808}, {2: 1}, set())
        self.assertEqual(self.scan(closed=True)[0]["status"], "history_unconfirmed")

    def test_shell_placeholder_needs_a_matching_nonempty_start(self):
        for provider in ("claude", "opencode"):
            with self.subTest(provider=provider):
                event = self.event(provider, "paired-shell-start", verdict="REJECT", command="git status")
                self.assertTrue(event)
                self.assertIn("reviewCalls", event)
        for mode in ("paired-shell-name", "paired-shell-changed", "paired-shell-empty"):
            with self.subTest(mode=mode):
                self.assertFalse(self.event("claude", mode, verdict="REJECT", command="git status"))

    def test_paired_tool_must_settle_once_on_its_own_turn(self):
        for mode in ("paired-missing", "paired-conflict", "paired-absent"):
            with self.subTest(mode=mode):
                self.assertFalse(self.event("claude", mode, verdict="REJECT", command="git status"))

    def test_opencode_denied_local_request_must_be_exact(self):
        def denied(name, **detail):
            return dict(type="tool_call", callId="denied", name=name, status="failed", detail=detail,
                        error=dict(type="permission.rejected", message=f"Permission denied: {name}"))

        read = denied("read", type="read", filePath="README.md")
        for row in (read, denied("grep", type="search", toolName="grep", query="fn main"),
                    denied("glob", type="search", toolName="glob", query="*.py"),
                    denied("edit", type="edit", filePath="file", oldString="a", newString="b"),
                    denied("write", type="write", filePath="file", content="data")):
            with self.subTest(name=row["name"]):
                self.observed = self.event("opencode", "ordinary", failure_row=row)
                self.assertEqual(self.scan()[0]["status"], "reply_observed")
                self.assertEqual(self.scan(witnessed=False)[0]["status"], "review_unconfirmed")
        for wrong in (dict(error={"message":"File not found"}), dict(status="canceled"),
                      dict(error=denied("write")["error"]), dict(metadata={"status":"running"}),
                      dict(detail=dict(read["detail"], content="output")), dict(name="other")):
            with self.subTest(wrong=wrong):
                self.observed = self.event("opencode", "ordinary", failure_row=dict(read, **wrong))
                for witnessed in (False, True):
                    self.assertEqual(self.scan(witnessed=witnessed)[0]["status"], "history_unconfirmed")

    def test_confirmed_shell_exits_and_interruptions(self):
        from test_fleet_intermediate_tools import failure

        for provider in ("claude", "codex", "opencode"):
            for code in (126, 127, 128, 124, 125, 129, 137):
                with self.subTest(provider=provider, code=code):
                    row = failure()
                    row["error"]["content"] = f"Exit code {code}\nfatal: missing file"
                    if provider == "codex":
                        row.update(name="shell", error={"message": f"Command exited with code {code}"})
                        row["detail"]["exitCode"] = code
                    if provider == "opencode":
                        row.update(name="shell", status="completed", error=None,
                                   metadata={"status":"completed", "exit":code})
                    if code not in (126, 127, 128):
                        with self.assertRaises(ValueError):
                            dispatch.reply._review_shell(row, provider)
                        continue
                    self.observed = self.event(provider, "ordinary", failure_row=row)
                    self.assertEqual(self.scan()[0]["status"], "reply_observed")
                    self.assertEqual(self.scan(witnessed=False)[0]["status"], "review_unconfirmed")
        row = dict(name="shell", status="completed", detail=dict(type="shell", command="git show"))
        for wrong in (True, "128", 128.0, 127, None):
            with self.subTest(inconsistent=wrong), self.assertRaises(ValueError):
                row.update(metadata={"status":"completed", "exit":128})
                row["detail"]["exitCode"] = wrong
                dispatch.reply._review_shell(row, "opencode")

    def test_witnessed_final_read_error_requires_a_matching_terminal_result(self):
        from test_fleet_intermediate_tools import failure

        row = dict(failure(), name="Read", detail={"type":"read"})
        row["error"]["content"] = "File does not exist."
        self.observed = self.event("claude", "last", verdict="REJECT", failure_row=row)
        for closed in (False, True):
            self.assertEqual(self.scan(closed=closed, witnessed=False)[0]["status"], "history_unconfirmed")
            receipt, state = self.scan(closed=closed)
            self.assertEqual(receipt["status"], "reply_observed", receipt.get("note"))
            lifecycle.verify_reply(state, self.case.attempt, dict(verdict="reject", answer="Review\nREJECT"))
        for wrong in (dict(tool_use_id="wrong"), dict(content="User interrupted the call"),
                      dict(content="timed out"), dict(content=""), dict(is_error=False)):
            with self.subTest(wrong=wrong):
                changed = dict(row, error=dict(row["error"], **wrong))
                self.observed = self.event("claude", "last", verdict="REJECT", failure_row=changed)
                self.assertEqual(self.scan()[0]["status"], "history_unconfirmed")

    def add_notices(self, *items):
        path = self.case.cli / "page.json"
        doc = json.loads(path.read_text())
        page = doc["page"]
        for item in items:
            seq = page["window"]["nextSeq"]
            entry = dict(item=item, provider=self.case.attempt["provider"], seqStart=seq, seqEnd=seq,
                         turnId="notice", sourceSeqRanges=[dict(startSeq=seq, endSeq=seq)])
            page["entries"].append(entry)
            page["window"].update(maxSeq=seq, nextSeq=seq+1)
            self.rows.append(deepcopy(item))
        path.write_text(json.dumps(doc))

    def test_exact_terminal_notice_is_retirement_only(self):
        for verdict in ("PASS", "REJECT"):
            with self.subTest(verdict=verdict):
                self.observed = self.event("codex", "ordinary", verdict=verdict)
                self.add_notices(end_notice(), end_notice("agent_closed"))
                for closed in (False, True):
                    for witnessed in (False, True):
                        result, state = self.scan(closed=closed, witnessed=witnessed)
                        self.assertEqual(result["status"], "review_unconfirmed", result.get("note"))
                        end = state["review_end"]
                        self.assertTrue(end.get("review_notices_sha256"))
                        self.assertEqual(end.get("adverse", False), verdict == "REJECT")
                        self.assertNotIn("terminal_event_sha256", end)
                        self.assertNotIn("reply_proof", state)
                        self.assertEqual("review_witness" in state, witnessed)
                        retirement = "unconfirmed_reject" if verdict == "REJECT" else "unconfirmed"
                        payload = dict(verdict=retirement, answer="Review\n"+verdict)
                        lifecycle.verify_reply(state, self.case.attempt, payload)
                        with self.assertRaises(ValueError):
                            lifecycle.verify_reply(state, self.case.attempt, dict(payload, verdict=verdict.lower()))

    def test_multisequence_notices_must_cover_the_entire_suffix(self):
        self.observed = self.event("codex", "ordinary", verdict="REJECT")
        self.add_notices(end_notice(), end_notice("agent_closed"))
        path = self.case.cli / "page.json"
        doc = json.loads(path.read_text())
        first, second = doc["page"]["entries"][-2:]
        start = first["seqStart"]
        first.update(seqEnd=start+3, sourceSeqRanges=[dict(startSeq=start, endSeq=start+1),
                                                     dict(startSeq=start+3, endSeq=start+3)])
        second.update(seqStart=start+2, seqEnd=start+4, sourceSeqRanges=[
            dict(startSeq=start+2, endSeq=start+2), dict(startSeq=start+4, endSeq=start+4)])
        doc["page"]["window"].update(maxSeq=start+4, nextSeq=start+5)
        for offset in (0, 1, 2):
            first["sourceSeqRanges"][0]["endSeq"] = start+offset
            path.write_text(json.dumps(doc))
            for witnessed in (False, True):
                with self.subTest(offset=offset, witnessed=witnessed):
                    result, state = self.scan(witnessed=witnessed)
                    self.assertEqual(result["status"], "review_unconfirmed" if offset == 1 else "history_unconfirmed")
                    self.assertNotIn("reply_proof", state)

    def test_notice_cannot_hide_other_work_or_replace_proof(self):
        self.observed = self.event("claude", "ordinary")
        _, sealed = self.scan()
        self.add_notices(end_notice())
        with patch.dict(self.case.state, reply_proof=sealed["reply_proof"]):
            self.assertNotIn("review_end", self.scan()[1])
        for bad in ("gap", "rejected", "altered", "duplicate", "input", "ambiguous", "later", "inside",
                    "colliding", "mixed", "source", "witness"):
            with self.subTest(bad=bad):
                self.observed = self.event("claude", "ordinary")
                item = end_notice()
                if bad == "colliding":
                    item["callId"] = "paseo-agent-message:" + self.case.attempt["accepted_id"]
                self.add_notices(item)
                if bad == "mixed":
                    self.add_notices(dict(end_notice(), agentMessage={"event":"message"}))
                if bad == "duplicate":
                    self.add_notices(item)
                if bad == "input":
                    self.add_notices(dict(type="user_message", text="Something else", messageId="later"))
                if bad == "later":
                    self.add_notices(dict(type="assistant_message", text="PASS", messageId="later"))
                if bad == "ambiguous":
                    self.rows[-1]["agentMessage"] = {}
                if bad == "inside":
                    self.rows[-2:] = self.rows[-2:][::-1]
                path = self.case.cli / "page.json"
                doc = json.loads(path.read_text())
                last = doc["page"]["entries"][-1]
                if bad == "source":
                    last["sourceSeqRanges"][0]["startSeq"] -= 1
                if bad == "witness":
                    self.observed["last"] = "a" * 64
                    self.assertEqual(self.scan()[0]["status"], "history_unconfirmed")
                    continue
                if bad == "gap":
                    last["seqStart"] += 1
                if bad == "rejected":
                    last["rejected"] = True
                if bad == "altered":
                    last["item"]["detail"]["text"] = "Different"
                path.write_text(json.dumps(doc))
                for witnessed in (False, True):
                    result, state = self.scan(witnessed=witnessed)
                    self.assertNotIn(result["status"], ("review_unconfirmed", "reply_observed"))
                    self.assertNotIn("review_end", state)
                    self.assertNotIn("reply_proof", state)

    def test_parallel_failed_shells_require_witness_and_verdict(self):
        self.observed = self.event("codex", "parallel", verdict="REJECT")
        for closed in (False, True):
            self.assertEqual(self.scan(closed=closed, witnessed=False)[0]["status"], "history_unconfirmed")
            result, state = self.scan(closed=closed)
            self.assertEqual(result["status"], "reply_observed", result.get("note"))
            lifecycle.verify_reply(state, self.case.attempt, dict(verdict="reject", answer="Review\nREJECT"))
        self.observed = self.event("codex", "parallel", verdict="undecided")
        self.assertEqual(self.scan()[0]["status"], "history_unconfirmed")

    def test_exit_code_output_is_data_in_both_routes(self):
        for provider in ("codex", "claude"):
            with self.subTest(provider=provider):
                text = "a.py:3:import signal\nAssertionError: expected timeout, cancelled, killed or timed out"
                self.observed = self.event(provider, "ordinary", stderr=text)
                self.assertEqual(self.scan()[0]["status"], "reply_observed")
                self.assertEqual(self.scan(witnessed=False)[0]["status"], "review_unconfirmed")

    def test_compaction_with_witness_requires_complete_history(self):
        for verdict in ("REJECT", "PASS"):
            with self.subTest(verdict=verdict):
                self.observed = self.event("codex", "compacted", verdict=verdict)
                for closed in (False, True):
                    receipt, state = self.scan(closed=closed)
                    self.assertEqual(receipt["status"], "review_unconfirmed", receipt.get("note"))
                    self.assertEqual(state["review_witness"]["terminal"], self.observed)
                    self.assertNotIn("reply_proof", state)
                    self.assertNotIn("terminal_event_sha256", state["review_end"])
                    self.assertEqual(state["review_end"].get("adverse", False), verdict == "REJECT")
                    retirement = "unconfirmed_reject" if verdict == "REJECT" else "unconfirmed"
                    lifecycle.verify_reply(state, self.case.attempt, dict(verdict=retirement, answer="Review\n"+verdict))
                    review = state["delivery"]["review"]
                    facts = dict(role=review["role"], revision=review["revision"],
                                 verdict=verdict.lower(), answer="Review\n"+verdict)
                    if verdict == "PASS":
                        lifecycle.verify_reply(state, self.case.attempt, facts)
                    else:
                        with self.assertRaises(ValueError):
                            lifecycle.verify_reply(state, self.case.attempt, facts)
                self.observed["last"] = "a" * 64
                self.assertEqual(self.scan(closed=True)[0]["status"], "history_unconfirmed")

    def test_no_terminal_credit_for_unconfirmed_written_pass(self):
        self.event("claude", "ordinary", verdict="PASS")
        result, state = self.scan(closed=True, witnessed=False)
        self.assertEqual(result["status"], "review_unconfirmed")
        self.assertNotIn("reply_proof", state)
        end = state["review_end"]
        self.assertNotIn("terminal_event_sha256", end)
        self.assertNotIn("terminal_commit_sha256", end)
        review = state["delivery"]["review"]
        if not dispatch.reply.clean_pass(end):
            with self.assertRaises(ValueError):
                lifecycle.verify_reply(state, self.case.attempt,
                                       dict(role=review["role"], revision=review["revision"],
                                            verdict="pass", answer="Review\nPASS"))
        lifecycle.verify_reply(state, self.case.attempt, dict(verdict="unconfirmed", answer="Review\nPASS"))

    def test_missing_event_hold_is_inconclusive_only(self):
        self.event("claude", "ordinary", verdict="HOLD")
        for closed in (False, True):
            receipt, state = self.scan(closed=closed, witnessed=False)
            self.assertEqual(receipt["status"], "review_unconfirmed", receipt.get("note"))
            self.assertTrue(state["review_end"].get("hold"))
            lifecycle.verify_reply(state, self.case.attempt, dict(verdict="unconfirmed", answer="Review\nHOLD"))
            for verdict in ("hold", "pass", "unconfirmed_reject"):
                with self.assertRaises(ValueError):
                    lifecycle.verify_reply(state, self.case.attempt, dict(verdict=verdict, answer="Review\nHOLD"))

    def test_ambiguous_executables_and_assignment_prefixes(self):
        for provider in ("claude", "codex", "opencode"):
            for command in ("$'tmux' new -d", '$"nohup" server', "FOO+=1 tmux new -d",
                            "ARGV[0]=x setsid server", "env EDITOR=x $'tmux' new",
                            r"printf $'\''; tmux new-session -d; printf \'"):
                with self.subTest(provider=provider, command=command):
                    row = dict(type="tool_call", callId="test", status="completed", error=None,
                               name="Bash" if provider == "claude" else "shell",
                               detail=dict(type="shell", command=command, exitCode=0))
                    if provider == "opencode":
                        row["metadata"] = dict(status="completed", exit=0)
                    for witnessed in (True, False):
                        with self.assertRaises(ValueError):
                            dispatch.reply._review_activity([None]*3+[row], provider, witnessed=witnessed)
        for command in ("FOO+=1 cargo test", "rg $'tmux' src", 'printf $"nohup"'):
            self.assertFalse(dispatch.reply._detached(command))

    def comparison(self, verdict="PASS"):
        command = "for x in a b; do diff -q <(sed 's/one/two/' a-$x) <(sed 's/one/two/' b-$x) >/dev/null && echo same; done"
        self.observed = self.event("claude", "ordinary", command=command, verdict=verdict)
        path = self.case.cli / "page.json"
        doc = json.loads(path.read_text())
        for index, entry in enumerate(doc["page"]["entries"]):
            entry["timestamp"] = f"2021-01-01T00:00:{index:02}.000Z"
        path.write_text(json.dumps(doc))
        return path

    @patch.object(review_processes, "_starts", return_value=({1: 100}, {}, set()))
    @patch.object(review_processes.sys, "platform", "darwin")
    def test_closed_comparison_requires_local_evidence_and_cannot_grant_a_verdict(self, starts):
        for verdict in ("PASS", "REJECT"):
            self.comparison(verdict)
            for witnessed in (False, True):
                with self.subTest(verdict=verdict, witnessed=witnessed):
                    result, state = self.scan(closed=True, witnessed=witnessed)
                    self.assertEqual(result["status"], "review_unconfirmed", result.get("note"))
                    self.assertNotIn("reply_proof", state)
                    end = state["review_end"]
                    self.assertTrue(end["cleanup"])
                    # Only an unwitnessed rejection skips the command wording, and with it the census.
                    self.assertEqual("review_processes_sha256" in end, witnessed or verdict == "PASS")
                    self.assertNotIn("terminal_event_sha256", end)
                    self.assertEqual(self.scan(closed=True, witnessed=witnessed)[1]["review_end"], end)
                    payload = dict(answer="Review\n"+verdict,
                                   verdict="unconfirmed_reject" if verdict == "REJECT" else "unconfirmed")
                    lifecycle.verify_reply(state, self.case.attempt, payload)
                    with self.assertRaises(ValueError):
                        lifecycle.verify_reply(state, self.case.attempt, dict(payload, verdict=verdict.lower()))
        self.assertTrue(starts.called)

    @patch.object(review_processes, "_starts", return_value=({1: 100}, {}, set()))
    @patch.object(review_processes.sys, "platform", "darwin")
    def test_comparison_holds_on_idle_survivor_bad_clock_later_input_or_incomplete_scan(self, starts):
        path = self.comparison()
        self.assertEqual(self.scan(closed=False, witnessed=False)[0]["status"], "history_unconfirmed")
        starts.assert_not_called()
        for birth in (1609459200, 1609459203, 1609459207):
            starts.return_value = ({1: 100, 42: birth}, {42: 1}, {42})
            self.assertEqual(self.scan(closed=True, witnessed=False)[0]["status"], "history_unconfirmed")
        starts.side_effect = OSError
        self.assertEqual(self.scan(closed=True, witnessed=False)[0]["status"], "history_unconfirmed")
        starts.side_effect = None
        starts.return_value = ({1: 100}, {}, set())
        starts.reset_mock()
        original = json.loads(path.read_text())
        for changed in (None, "2021-01-01", "2021-01-01T00:00:08.000Z", "later"):
            doc = deepcopy(original)
            entries = doc["page"]["entries"]
            if changed == "later":
                entries[-2]["item"] = dict(type="user_message", text="more work", messageId="later")
            else:
                entries[3]["timestamp"] = changed
            path.write_text(json.dumps(doc))
            self.assertEqual(self.scan(closed=True, witnessed=False)[0]["status"], "history_unconfirmed")
        starts.assert_not_called()

    @patch.object(review_processes.sys, "platform", "darwin")
    def test_comparison_late_descendants_and_post_scan_checkout(self):
        self.comparison()
        births = {1: 100, 2: 101, 3: 1609459210, 4: 1609459211}
        for parent, services, expected in (
                ({3: 2, 4: 3}, set(), "review_unconfirmed"),
                ({3: 1, 4: 3}, {3}, "review_unconfirmed"),
                ({3: 1, 4: 3}, set(), "history_unconfirmed"),
                ({3: 1, 4: 3}, {4}, "history_unconfirmed"),
                ({3: 5, 4: 3}, set(), "history_unconfirmed"),
                ({3: 4, 4: 2}, set(), "history_unconfirmed"),
                ({3: 2, 4: 4}, set(), "history_unconfirmed")):
            with self.subTest(parent=parent, services=services), patch.object(
                    review_processes, "_starts", return_value=(births, parent, services)):
                self.assertEqual(self.scan(closed=True, witnessed=False)[0]["status"], expected)

        # Change only the final snapshot while the process inventory runs.
        original = dispatch.continuation.snapshot
        changed = False

        def inventory():
            nonlocal changed
            changed = True
            return {1: 100}, {}, set()

        def snapshot(place):
            return ("other", "work") if changed else original(place)

        with patch.object(dispatch.continuation, "snapshot", side_effect=snapshot), patch.object(
                review_processes, "_starts", side_effect=inventory):
            result, state = self.scan(closed=True, witnessed=False)
            self.assertTrue(changed)
            self.assertEqual(result["status"], "history_unconfirmed")
            self.assertNotIn("review_end", state)

    def test_comparison_ancestry_requires_matching_service_or_independent_account(self):
        # No live commands. Process 5 started late and is now parented by PID 1.
        def check(group, real, effective, first, last):
            listing = (
                "1 0 1 0 0 Mon Jan 01 00:00:00 2018\n"
                "2 1 2 501 501 Tue Jan 01 00:00:00 2019\n"
                "3 2 2 501 501 Sat Jan 01 00:00:00 2022\n"
                f"5 1 {group} {real} {effective} Fri Jan 01 00:00:20 2021\n"
            )
            with (patch.object(review_processes.os, "getuid", return_value=501),
                  patch.object(review_processes.os, "geteuid", return_value=501),
                  patch.object(review_processes.os, "getpid", return_value=2),
                  patch.object(review_processes.time, "time", return_value=1640995200),
                  patch.object(review_processes, "_pids", return_value={1, 2, 5}),
                  patch.object(review_processes, "_services", side_effect=[first, last]),
                  patch.object(review_processes.subprocess, "Popen") as mock):
                child = mock.return_value.__enter__.return_value
                child.pid, child.returncode = 3, 0
                child.communicate.return_value = listing, ""
                births, parents, services = review_processes._starts()
                review_processes._lineage(births, parents, services, 1609459200)

        check(5, 501, 501, {5}, {5})
        check(5, 502, 502, set(), set())
        for args in ((5, 501, 501, set(), {5}), (5, 501, 501, {5}, set()),
                     (5, 501, 502, set(), set()), (5, 502, 501, set(), set()),
                     (2, 502, 502, set(), set())):
            with self.subTest(args=args), self.assertRaises(ValueError):
                check(*args)

    def test_comparison_cannot_retire_a_turn_with_scheduled_work(self):
        # A completed submitter can leave work that has not even started.
        # The scheduling call can precede or follow the comparison.
        pair = "diff <(sed 's/old/new/' a) <(sed 's/old/new/' b)"
        def call(key, command):
            return dict(type="tool_call", name="Bash", callId=key, status="completed", error=None,
                        detail=dict(type="shell", command=command, output="done"))

        for command in ("launchctl submit job", "env /bin/launchctl kickstart job",
                        "bash -c 'crontab jobs'", "at noon", "batch", "open file",
                        "python -c 'print(\"launchctl\")'", "laun'chct'l submit job"):
            for before in (True, False):
                rows = [call("submit", command), call("comparison", pair)]
                with self.subTest(command=command, before=before), self.assertRaisesRegex(
                        ValueError, "Scheduled work"):
                    dispatch.reply._review_activity([None]*3 + (rows if before else rows[::-1]),
                                                    "claude", comparisons=[])
        self.assertFalse(dispatch.reply._scheduled("python -c 'print(open(path))'"))

    def test_comparison_scope_is_limited_to_two_plain_sed_inputs(self):
        pair = "<(sed 's/old/new/' a) <(sed 's/old/new/' b)"
        self.assertTrue(dispatch.reply._detached("diff " + pair))
        for command in ("cat " + pair, "diff " + pair + " &", "diff " + pair.replace("<(", ">("),
                        "diff " + pair + " c", "diff " + pair + " --help", "diff " + pair + " $(printf c)",
                        "diff " + pair + " >/dev/null extra", "diff " + pair + " >other",
                        "diff " + pair.replace(" a)", " $(echo a))"), "diff " + pair.replace("sed", "sh"),
                        "diff " + pair.replace(" a)", " a; sleep 10)"), "diff " + pair.replace("/' a", "/w' a")):
            with self.subTest(command=command):
                self.assertTrue(dispatch.reply._detached(command, scope={"closed_comparison": True}))

    @unittest.skipUnless(sys.platform == "darwin", "Darwin process inventory")
    def test_comparison_process_inventory_includes_live_caller_and_rejects_partial_listing(self):
        # Check the live kernel and ps independently. Other tests can
        # spawn new processes between snapshots on a busy build host.
        fixed = {1, os.getpid()}
        self.assertLessEqual(fixed, review_processes._pids())
        with patch.object(review_processes, "_pids", return_value=fixed):
            births, _, _ = review_processes._starts()
            self.assertLessEqual(fixed, births.keys())
        with patch.object(review_processes, "_inventory", return_value=None) as changing:
            with self.assertRaises(ValueError):
                review_processes._starts()
            self.assertEqual(changing.call_count, 3)
        with patch.object(review_processes, "_pids", return_value={1, os.getpid(), 2**31}):
            with self.assertRaises(ValueError):
                review_processes._starts()

    def test_stopped_claude_command_can_only_retire(self):
        moved = dict(type="tool_call", name="Bash", callId="call", status="completed", error=None,
                     detail=dict(type="shell", command="test-server", output="Command running in background with ID: bg1"))
        notice = dict(type="tool_call", name="task_notification", callId="task_notification_bg1",
                      status="completed", error=None, detail=dict(type="plain_text", label="Task", text="Task"),
                      metadata=dict(synthetic=True, source="claude_task_notification", taskId="bg1",
                                    toolUseId="call", status="stopped"))
        for verdict in ("PASS", "REJECT"):
            with self.subTest(verdict=verdict):
                self.observed = self.event("claude", "ordinary", verdict=verdict, failure_row=moved, extra=[notice])
                for closed in (False, True):
                    for witnessed in (False, True):
                        result, state = self.scan(witnessed=witnessed, closed=closed)
                        self.assertEqual(result["status"], "review_unconfirmed")
                        self.assertTrue(state["review_end"].get("cleanup"))
                        self.assertNotIn("reply_proof", state)
                        self.assertNotIn("terminal_event_sha256", state["review_end"])
                        retirement = "unconfirmed_reject" if verdict == "REJECT" else "unconfirmed"
                        payload = dict(verdict=retirement, answer="Review\n"+verdict)
                        lifecycle.verify_reply(state, self.case.attempt, payload)
                        with self.assertRaises(ValueError):
                            lifecycle.verify_reply(state, self.case.attempt, dict(payload, verdict=verdict.lower()))
        def failed(summary):
            return dict(notice, metadata=dict(notice["metadata"], status="failed"), status="failed",
                        detail=dict(type="plain_text", label=summary, text=summary), error={"message": summary})

        completed = dict(notice, metadata=dict(notice["metadata"], status="completed"))
        foreground = dict(moved, detail=dict(moved["detail"], output="done"))
        for call, final in ((foreground, completed), (moved, failed("Background task failed")),
                            (moved, failed('Background command "server" failed with exit code 124')),
                            (moved, failed('Background command "server" failed with exit code 143')),
                            (moved, failed('Background command "server" failed with exit code 0')),
                            (moved, failed('unknown exit code 1'))):
            with self.subTest(call=call, final=final):
                self.observed = self.event("claude", "ordinary", verdict="REJECT", failure_row=call, extra=[final])
                for witnessed in (False, True):
                    result, state = self.scan(witnessed=witnessed)
                    self.assertEqual(result["status"], "review_unconfirmed")
                    self.assertTrue(state["review_end"].get("adverse"))
                    self.assertNotIn("reply_proof", state)
                    with self.assertRaises(ValueError):
                        lifecycle.verify_reply(state, self.case.attempt, dict(verdict="reject", answer="Review\nREJECT"))
        for final in (completed, failed('Background command "server" failed with exit code 1')):
            self.observed = self.event("claude", "ordinary", failure_row=moved, extra=[final])
            result, state = self.scan()
            self.assertEqual(result["status"], "reply_observed")
            self.assertEqual(self.scan(witnessed=False)[0]["status"], "review_unconfirmed")
            with patch.dict(self.case.state, reply_proof=state["reply_proof"]):
                result, closed = self.scan(closed=True)
                self.assertEqual(result["status"], "reply_observed")
                self.assertEqual(closed["reply_proof"], state["reply_proof"])
                lifecycle.verify_reply(closed, self.case.attempt, dict(verdict="pass", answer="Review\nPASS"))
        for extra in ([dict(notice, status="failed")], [dict(notice, metadata=dict(notice["metadata"], taskId="bad"))],
                      [notice, dict(notice, callId="second")],
                      [dict(notice, metadata=dict(notice["metadata"], status="canceled"))]):
            with self.subTest(extra=extra):
                self.observed = self.event("claude", "ordinary", failure_row=moved, extra=extra)
                for witnessed in (False, True):
                    self.assertEqual(self.scan(witnessed=witnessed)[0]["status"], "history_unconfirmed")

    def test_shell_arguments_are_data_in_both_routes(self):
        for command in ("rg -n '&self' crates", "rg screen apps", 'curl "https://example.invalid/?a=1&b=2"',
                        r"printf \& && rg nohup src 2>&1", "cargo test |& tail", "# don't rerun\ncargo test",
                        "gi\\\nt status", "[ -f Cargo.toml ] || { echo missing; exit 1; }; cargo test",
                        'env HOME="$tmp" cargo test', 'env CARGO_TARGET_DIR="$PWD/target" cargo test',
                        'env -u DEBUG HOME="${tmp}/home" cargo test', "bash -euoc pipefail 'cargo test'",
                        "git show A:f > left && git show B:f > right && diff left right",
                        "printf '%s' 'case x in x) tmux ;; esac' '<(git show A:f)'", 'echo ">(cat)"',
                        "if false; then true; elif rg screen apps; then true; fi",
                        "cat <<'EOF'\n>(sleep 1)\nEOF", "command -v tmux", "command -V nohup",
                        """trap 'rm -rf "$tmp"' EXIT""", "trap - EXIT", "builtin command -v tmux",
                        "zsh --login -c 'cargo test'", "zsh --no-rcs -c 'cargo test'",
                        "sh -euo pipefail scripts/verify.sh", "zsh -o pipefail -c 'cargo test'",
                        "bash --version", "bash --help", "timeout 60 bash -c 'cargo test | tee log'",
                        "timeout --signal=TERM -k 5s 2m sh -c 'rg screen apps'",
                        "bash scripts/verify.sh --check", "python3 - <<'PY'\nprint(6 & 3)\nPY",
                        "bash -o pipefail -c 'cargo test | tee report'", "bash -lc -- 'cargo test 2>&1'",
                        'out="$(cargo test 2>&1)"; echo "$out"', 'echo "$(git rev-parse HEAD 2>&1)"',
                        'echo "$(true && echo "$(rg screen apps)")"', "cargo test # don't detach &"):
            with self.subTest(command=command):
                self.observed = self.event("claude", "ordinary", command=command)
                self.assertEqual(self.scan()[0]["status"], "reply_observed")
                self.assertEqual(self.scan(witnessed=False)[0]["status"], "review_unconfirmed")
        for command in ("if false; then true; elif tmux new-session -d 'server'; then true; fi",
                        "cat <<'EOF' | (cat\na\nEOF\n)\ntmux new-session -d server\ncat <<'EOF'\ndone\nEOF",
                        r'bash -c "echo \"\$(sleep 600 >/dev/null 2>&1 &)\""',
                        r'bash -c "echo \`tmux new-session -d server\`"',
                        "a=tmux; $a new-session -d server", 'a=tmux; "$a" new-session -d server',
                        "bash -euoc pipefail 'sleep 600 >/dev/null 2>&1 &'",
                        "zsh --emulate sh -c 'tmux new-session -d server'",
                        "zsh -opipefail -c 'tmux new-session -d server'",
                        "zsh -oerrexit -c 'tmux new-session -d server'",
                        "=tmux new-session -d server", "command =tmux new-session -d server",
                        "cat <<EOF\nEO\\\nF\ntmux new -d\nEOF",
                        "ksh -c 'sleep 600 |&'", "dash -c 'sleep 600 &>/dev/null'",
                        "(cat <<'EOF')\ndon't wait\nEOF\ntmux new-session -d server # don't wait",
                        r"echo `echo \`tmux new-session -d server\``", ">! /dev/null tmux new-session -d server",
                        "f() { tmux new-session -d 'server'; }; f", "function f { nohup server; }; f",
                        "case x in x) nohup server ;; esac", "case x in (x|y) setsid server ;; esac",
                        "bash -c 'case x in x) tmux new -d ;; esac'",
                        ": >(sleep 600 >/dev/null 2>&1)", "cat < <(sleep 600 >/dev/null 2>&1)",
                        "diff <(git show A:f) <(git show B:f)", "diff f <(git show B:f)", "tee >(cat)",
                        'echo "$(cat <(sleep 600))"', "server &", "nohup server", "command screen -dm test", "rg data; /bin/setsid server",
                        "trap 'sleep 600 &' EXIT", "builtin eval 'sleep 600 &'", "builtin trap -- 'nohup srv' EXIT",
                        "bash --norc", "timeout 60 bash -c 'server >/dev/null 2>&1 &'",
                        "timeout --foreground -s TERM --kill-after=5s 1m sh -c 'server &'",
                        "timeout -- 30 tmux new", "timeout --unknown 3 tmux new",
                        "echo 'sleep 60 &' | bash", "bash < commands", "cat file | sh -s -- arg",
                        "exec -a x bash -c 'sleep 1000 >/dev/null 2>&1 &'", "env -u X bash -c 'server &'",
                        "cat <(server &)", "tee >(nohup server)", "command -v tmux; tmux new", "coproc server",
                        "env TERM=x tmux new", "bash -c 'server &'", "echo \"$(server &)\"",
                        "cd app && \\\n  tmux new-session -d 'server'", "no\\\nhup server",
                        "bash -o pipefail -c 'server &'", "bash -c -e 'server &'", "bash +o nounset -lc 'server &'",
                        "sh -c -- 'server &'", 'echo "$(true && echo "$(server &)")"',
                        "cat <<EOF\n$(server &)\nEOF", "sh <<'EOF'\nserver &\nEOF",
                        "cat <<'EOF'\nhello\nEOF\nserver &"):
            with self.subTest(command=command):
                self.observed = self.event("claude", "ordinary", command=command)
                for witnessed in (False, True):
                    self.assertEqual(self.scan(witnessed=witnessed)[0]["status"], "history_unconfirmed")

    def test_literal_executable_boundaries(self):
        ordinary = ("python3 - <<'PY'\nprint('ok')\nPY", "cat > result <<EOF\ndata\nEOF", "cat > $file <<'END'\nx\nEND",
                    "(cat <<'EOF'\nhello\nEOF\n)", "echo \"$(cat <<'EOF'\nhello\nEOF\n)\"",
                    "rg '$needle' *.rs", "rg \"$needle\" src", "PATH=$HOME/bin:$PATH cargo test",
                    "env -u X /bin/bash -o pipefail -c 'cargo test | tee log'",
                    r"""bash -c "awk '{print \$1}' f" """, """trap 'rm -rf "$tmp"' EXIT""",
                    "[ -f file ] && ./tools/check", "'/path with spaces/check' --version")
        held = ("env HOME=$tmp cargo test", 'env HOME="$tmp" "$cmd"', 'env HOME="$tmp" tmux new',
                'env -u "$var" echo ok', 'env EDITOR="$(echo x)" cargo test',
                "bash -eOoc extglob pipefail 'server &'", "env =tmux new", "env =printf ok",
                "cat <<EOF | (cat)\nx\nEOF", "cat <<EOF; echo x\nx\nEOF",
                "cat <<EOF > \"$(mktemp)\"\nx\nEOF", "cat <<EOF && echo ok\nx\nEOF",
                "cat <<EOF $(echo\nx\nEOF\n)\nx\nEOF", "(cat <<EOF)\nx\nEOF",
                "cat <<EOF\nx\nEOF\n$a new", "a=tmux; command $a new", "env XYZ=1 $a new",
                "a=tmux; sudo \"$a\" new", "X=1 env -u A /usr/bin/${tool} new",
                "/usr/bin/tm*x new", "t?ux new", "t[mu]ux new", "{tm,tm}ux new", "t$((1))mux new",
                "command \"$opt\" tmux new", "env -u \"$var\" true", "sudo -u $account true",
                "timeout --signal=$sig 5 true", "sh \"$flag\" 'tmux new'", "bash -o $option -c 'true'",
                'bash --rcfile "$startup" -c true', "bash \"$script\"", 'bash -c "echo $payload"', 'trap "echo $payload" EXIT',
                r'trap "echo \`tmux new\`" EXIT', r'trap "echo \$(sleep 1 &)" EXIT')
        for command in ordinary + held:
            with self.subTest(command=command):
                self.assertEqual(dispatch.reply._detached(command), command in held)

    def test_indirect_probe_needs_ordinary_exit_and_can_only_retire(self):
        cmd = 'for exe in /opt/*/tool*; do [ -x "$exe" ] && echo "$exe" && "$exe" --version; done'
        row = dict(type="tool_call", callId="probe", name="shell", status="completed", error=None,
                   detail=dict(type="shell", command=cmd), metadata=dict(status="completed", exit=1))
        display = 'for exe in /opt/*/tool*; do echo path="$exe"; "$exe" --version; done'
        for verdict, command in (("PASS", cmd), ("REJECT", cmd), ("PASS", display), ("REJECT", display)):
            call = dict(row, detail=dict(row["detail"], command=command))
            self.observed = self.event("opencode", "ordinary", verdict=verdict, failure_row=call)
            for closed in (False, True):
                for witnessed in (True, False):
                    receipt, state = self.scan(witnessed=witnessed, closed=closed)
                    self.assertEqual(receipt["status"], "review_unconfirmed", receipt.get("note"))
                    self.assertEqual(bool(state["review_end"].get("adverse")), verdict == "REJECT")
                    self.assertNotIn("reply_proof", state)
                    with self.assertRaises(ValueError):
                        lifecycle.verify_reply(state, self.case.attempt, dict(verdict=verdict.lower(), answer="Review\n"+verdict))
        with self.assertRaises(ValueError):
            dispatch.reply._review_shell(dict(row, name="Bash", metadata={}), "claude")
        for wrong in (dict(status="running", shellID="sh_123456789abc", pid=52),
                      dict(status="completed"), dict(status="completed", exit=124),
                      dict(status="completed", exit=1, signal="SIGTERM")):
            with self.subTest(wrong=wrong), self.assertRaises(ValueError):
                dispatch.reply._review_shell(dict(row, metadata=wrong), "opencode")
        for unsafe in (display.replace('path="$exe"', 'path="$other"'),
                       display.replace('path="$exe"', 'path="$exe2"'),
                       cmd.replace("tool*", "tm*"), cmd.replace("tool*", "bash"),
                       cmd.replace("echo", "exe=tmux; echo"), cmd.replace("echo", "read exe; echo"),
                       cmd.replace("--version", "--version & echo ok"), cmd + "; nohup server",
                       cmd.replace('&& "$exe"', '&& env "$exe"')):
            with self.subTest(unsafe=unsafe), self.assertRaises(ValueError):
                dispatch.reply._review_shell(dict(row, detail=dict(row["detail"], command=unsafe)), "opencode")

    def test_shell_dialect_boundary(self):
        ordinary = ("zsh --login -lc 'cargo test'", "zsh -f -o pipefail -c 'cargo test'",
                    "sh -euo pipefail scripts/verify.sh", "sh scripts/verify.sh -o out",
                    "zsh --no-rcs --login -c 'rg screen src'", "bash --rcfile startup -c 'rg screen src'",
                    "bash --noprofile --norc -euoc pipefail 'cargo test'", "bash -eOoc extglob pipefail 'cargo test'",
                    "cargo test |& tail", "cargo test &> report", "cargo test 2>&1",
                    "bash -c 'cargo test |& tail'", "bash -lc -- 'cargo test &>> report'",
                    "cat <<'EOF'\n`tmux` >!\nEOF", "printf '%s' '`echo hi`' '>!'",
                    "echo \"$(git status)\"", "(cat <<'EOF'\nhello\nEOF\n)")
        held = ("zsh --emulate sh -c 'tmux new'", "env zsh --unknown value -c 'tmux new'",
                "bash --unknown value -c 'tmux new'", "zsh -o -c 'tmux new'",
                "sh -euo pipefail -c 'tmux new'", "zsh -o pipefail -c 'server &'",
                "zsh -f -opipefail -c 'tmux new'", "zsh +oerrexit -c 'tmux new'",
                "env -u X /bin/zsh -oPIPE_FAIL -c 'tmux new'", "ksh -Oname -c 'tmux new'",
                "echo `git status`", 'echo "$(cat <<EOF)"\nhello\nEOF',
                "env -u X timeout 60 bash -c \"dash -c 'sleep 1 &>log'\"",
                "env -u X ksh -o pipefail -c 'sleep 1 |&'", "bash -c \"$(printf data)\"",
                "bash -c \"$cmd\"", ">\\\n! /dev/null tmux new", ">| file rg test")
        for shell in ("bash", "sh", "dash", "ksh", "zsh"):
            for flag in ("+c", "+ec"):
                ordinary += (f"{shell} {flag} 'cargo test'",)
                held += (f"{shell} {flag} 'tmux new-session -d server'",)
        for shell in ("sh", "dash", "ksh", "zsh"):
            ordinary += (f"{shell} -c 'rg screen apps'",)
            for operator in ("|&", "&>log", "&>>log"):
                held += (f"{shell} -c 'sleep 1 {operator}'",)
        for operator in (">!", ">>!", ">&!", ">>&!", "&>!", "&>>!", ">|", ">>|", ">&|", ">>&|"):
            held += (operator + " /dev/null tmux new -d",)
        for command in ordinary + held:
            with self.subTest(command=command):
                self.assertEqual(dispatch.reply._detached(command), command in held)

    def test_compound_shell_command_positions(self):
        ordinary = ("{ echo ok; }; git status", "{ echo ok; }| cat", "({ echo ok; })",
                    "{ echo ok; }&& git status", "a=(); (rg screen apps)", 'a=(); echo "$(git status)"',
                    "printf '%s' 'f() { tmux new; }' 'function' 'repeat' 'case'",
                    "for i in tmux nohup; do echo \"$i\"; done", "select i in tmux; do echo ok; done",
                    "for ((i=0; i<2; i++)); do rg nohup src; done", "time -p (cargo test)",
                    "repeat 2 rg screen apps", "if [[ -n $x ]]; then rg tmux apps; fi")
        held = ("function f { echo ok }", "f() { tmux new -d; }; f", "function f { nohup server; }; f",
                "f ( ) { setsid server; }; f", "bash -c 'f(){ tmux new -d; }; f'",
                "time -p tmux new", "coproc NAME { sleep 1; }", "select i do nohup server; done",
                "for i do setsid server; done", "for i in a; do tmux new; done",
                "for ((i=0; i<2; i++)) do nohup server; done", "foreach i (a) tmux new; end",
                "repeat 2 nohup server", "nocorrect noglob tmux new", "if [[ -n $x ]] { tmux new; }",
                "{ true } always { setsid server; }", "(tmux new -d)", "a=(); tmux new")
        for command in ordinary + held:
            with self.subTest(command=command):
                self.assertEqual(dispatch.reply._detached(command), command in held)

    def test_command_position_after_redirects_and_wrapper_options(self):
        check = dispatch.reply._review_shell
        ordinary = ("2> /dev/null rg screen apps", "sudo -u root rg nohup src",
                    "env -u DEBUG bash 2>&1 -c 'cargo test'", "bash scripts/check.sh --test", "rg test <<< 'a & b'")
        detached = ("2> /dev/null nohup server", "sudo -u root tmux new", "env -u DEBUG setsid server",
                    "bash 2>/dev/null -c 'server &'", "sudo --unknown user nohup server", "sh <<< 'server &'")
        for command in ordinary + detached:
            with self.subTest(command=command):
                row = dict(name="shell", status="completed", detail=dict(command=command, exitCode=0))
                if command in ordinary:
                    check(row, "codex")
                else:
                    with self.assertRaises(ValueError):
                        check(row, "codex")

    def promoted_shell(self):
        import test_fleet_reply as native

        case = self.case
        sid = "ses_123456789abc"
        case.state["recovery"]["session"] = guidance._hash(
            ["host", case.attempt["agent_id"], sid, "epoch", 0]
        )
        cli = case.cli / "opencode"
        cli.write_text("#!" + sys.executable + "\n" + """
import os, sys
from pathlib import Path
from urllib.parse import quote
path = "/api/shell/sh_123456789abc?location[directory]=" + quote(os.getcwd(), safe="")
if sys.argv[1:] != ["api", "GET", path]:
    sys.exit(2)
record = Path("shell.json").read_text()
print(record)
if "ShellNotFoundError" in record:
    sys.exit(1)
""")
        cli.chmod(0o700)
        self.enterContext(patch.dict(os.environ, PATH=str(case.cli) + os.pathsep + os.environ["PATH"]))
        self.enterContext(patch.object(native, "SESSION", sid))
        path = case.cli / "shell.json"
        shell = dict(id="sh_123456789abc", status="exited", pid=52, command="test-server --port 8000",
                     metadata=dict(sessionID=sid, callID="later", background=True),
                     time=dict(started=1893456001000, completed=1893456002000))

        def store(**changes):
            path.write_text(json.dumps(dict(location=dict(directory=str(case.cli)),
                                            data=dict(shell, **changes))))
        return path, store

    def test_missing_search_requires_cleanup_and_empty_process_group(self):
        path, _ = self.promoted_shell()
        shell = "sh_123456789abc"
        path.write_text(json.dumps(dict(_tag="ShellNotFoundError", id=shell)))
        search = 'grep -Rl "keyword" /tmp/files 2>/dev/null | head -n 20'
        def run(pid, cleanup, cmd=search):
            row = dict(type="tool_call", name="shell", status="completed", error=None, callId="later",
                       metadata=dict(status="running", shellID=shell, pid=pid),
                       detail=dict(type="shell", command=cmd))
            self.assertFalse(self.event("opencode", "shell", promoted=row, cleanup=cleanup))
            self.assertEqual(self.scan(witnessed=False)[0]["status"], "history_unconfirmed")
            return self.scan(witnessed=False, closed=True)

        pid = 2147483646  # outside the local PID space, only used in synthetic timeline data
        cleanup = f"kill {pid} 2>&1; echo killed"
        result, state = run(pid, cleanup)
        self.assertEqual(result["status"], "review_unconfirmed", result)
        self.assertTrue(state["review_end"]["cleanup"])
        self.assertNotIn("reply_proof", state)
        for args in ((pid, None), (pid, "kill 42 2>&1; echo killed"),
                     (pid, cleanup, "test-server --port 8000"), (pid, cleanup, search+"; touch file"),
                     (os.getpid(), f"kill {os.getpid()} 2>&1; echo killed")):
            with self.subTest(args=args):
                self.assertEqual(run(*args)[0]["status"], "history_unconfirmed")
        path.write_text(json.dumps(dict(_tag="ShellNotFoundError", id="wrong")))
        self.assertEqual(run(pid, cleanup)[0]["status"], "history_unconfirmed")

    def test_file_list_comparison_is_closed_retirement_only(self):
        listing = f"<(git diff --name-only {'a'*40} {'b'*40} | sort)"
        command = f"comm -12 {listing} {listing}; echo OVERLAP"
        row = dict(type="tool_call", name="shell", status="completed", error=None, callId="overlap",
                   detail=dict(type="shell", command=command), metadata=dict(status="completed", exit=0))
        self.observed = self.event("opencode", "ordinary", failure_row=row)
        self.assertEqual(self.scan(witnessed=False)[0]["status"], "history_unconfirmed")
        for witnessed in (False, True):
            result, state = self.scan(witnessed=witnessed, closed=True)
            self.assertEqual(result["status"], "review_unconfirmed", result)
            self.assertTrue(state["review_end"]["cleanup"])
            self.assertNotIn("reply_proof", state)
        for cmd in (command+" &", command.replace("sort", "touch bad"), command+"; echo ok"):
            with self.subTest(cmd=cmd), self.assertRaises(ValueError):
                dispatch.reply._review_shell(dict(row, detail=dict(type="shell", command=cmd)),
                                             "opencode", comparisons=[])

    def test_background_shell_must_exit_first_and_remains_bound_after_unload(self):
        case = self.case
        path, store = self.promoted_shell()
        for wrong in (dict(status="running"), dict(pid=53), dict(metadata=dict(sessionID="other")),
                      dict(time=dict(started=1893456001000, completed=1893456005000))):
            store(exit=0, **wrong)
            self.assertFalse(self.event("opencode", "shell"))
        for code in (126, 127, 128):
            store(exit=code)
            self.assertTrue(self.event("opencode", "shell"))
        store(exit=0)
        event = self.event("opencode", "shell")
        self.assertTrue(event)
        self.assertNotEqual(event["shells"], dispatch.continuation.pool_hash([]))
        path.unlink()
        case.state["review_witness"] = dict(terminal=event, binding=review_witness._digest(case.state, event))
        proof = dispatch.reply.proof(case.state, case.attempt, case.place, case.title, case.labels,
                                     self.rows, parent_final=True)
        self.assertEqual(proof["review_shells_sha256"], event["shells"])

    def test_promoted_interruptions_cannot_finish_a_review(self):
        _, store = self.promoted_shell()
        cleanup = 'pkill -f "test-server --port 8000"; git status'
        for wrong in ({}, dict(exit=None), dict(exit=124), dict(exit=137), dict(exit="0"), dict(signal="SIGKILL"),
                      dict(signal="SIGTERM", exit=0), dict(exit=143, metadata=dict(
                          sessionID="ses_123456789abc", callID="other", background=True))):
            with self.subTest(wrong=wrong):
                store(**wrong)
                self.assertFalse(self.event("opencode", "shell", cleanup=cleanup))
                self.assertEqual(self.scan(witnessed=False)[0]["status"], "history_unconfirmed")
        for wrong in (None, 'pkill -f "other --port 8000"', 'echo pkill -f "test-server --port 8000"'):
            with self.subTest(command=wrong):
                store(exit=143)
                self.assertFalse(self.event("opencode", "shell", cleanup=wrong))
                self.assertEqual(self.scan(witnessed=False)[0]["status"], "history_unconfirmed")

    def test_promoted_cleanup_can_only_retire_with_or_without_a_witness(self):
        path, store = self.promoted_shell()
        for result, verdict in ((dict(signal="SIGTERM"), "REJECT"), (dict(exit=143), "PASS")):
            with self.subTest(result=result):
                store(**result)
                self.observed = self.event("opencode", "shell", verdict=verdict,
                                           cleanup='pkill -f "test-server --port 8000"; git status')
                self.assertTrue(self.observed)
                for closed in (False, True):
                    for witnessed in (False, True):
                        if witnessed and closed:
                            path.unlink()  # retained event must carry the restriction after unload
                        receipt, state = self.scan(witnessed=witnessed, closed=closed)
                        self.assertEqual(receipt["status"], "review_unconfirmed", receipt.get("note"))
                        self.assertTrue(state["review_end"].get("cleanup"))
                        self.assertNotIn("reply_proof", state)
                        self.assertNotIn("terminal_event_sha256", state["review_end"])
                        self.assertEqual("review_witness" in state, witnessed)
                        retirement = "unconfirmed_reject" if verdict == "REJECT" else "unconfirmed"
                        payload = dict(verdict=retirement, answer="Review\n"+verdict)
                        lifecycle.verify_reply(state, self.case.attempt, payload)
                        with self.assertRaises(ValueError):
                            lifecycle.verify_reply(state, self.case.attempt, dict(payload, verdict=verdict.lower()))

    def test_missing_or_changed_native_event_cannot_be_substituted(self):
        for mode in ("lost-input", "lost-start", "stopped", "interleaved"):
            with self.subTest(mode=mode):
                self.assertFalse(self.event("opencode", mode))

    def test_codex_exit_is_bound_even_when_stderr_replaces_the_message(self):
        shell = dict(name="shell", status="failed", detail=dict(command="run tests", exitCode=1))
        for error in (None, {"message":"one assertion failed"}, {"message":"Command exited with code 1"}):
            dispatch.reply._review_shell(dict(shell, error=error), "codex")
        for error in ({"message":"Command exited with code 2"}, {"message":"timed out"}, {"type":"stop"},
                      {"message":"Command timed out after 30 seconds"}, {"message":"interrupted by signal 15"},
                      {"message":"Command cancelled by user"}):
            with self.assertRaises(ValueError):
                dispatch.reply._review_shell(dict(shell, error=error), "codex")

        for meta in (dict(signal="SIGTERM"), dict(status="canceled"), dict(timedOut=True)):
            with self.assertRaises(ValueError):
                dispatch.reply._review_shell(dict(shell, metadata=meta), "codex")

    def test_a_failed_shell_must_be_terminal(self):
        from test_fleet_intermediate_tools import failure
        for command, content in (
            ("server & false", "Exit code 1\nfailed"),
            ("run test", "Exit code 137\nkilled"),
            ("run test", "Exit code 124\ntimed out"),
            ("run test", "Exit code 1\nCommand running in background with ID: xx"),
        ):
            row = failure()
            row["detail"]["command"] = command
            row["error"]["content"] = content
            with self.assertRaises(ValueError):
                dispatch.reply._review_shell(row, "claude")


class NativeRace(unittest.TestCase):
    def setUp(self):
        import tempfile
        from kontor_fleet import supervision

        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.enterContext(patch.dict(os.environ, XDG_STATE_HOME=str(Path(folder.name).resolve())))
        self.project, self.goal = "a" * 64, "audit"
        self.watch = {"goal_id": self.goal, "grant": "b" * 64}
        digest = guidance._hash(self.watch)
        self.original = dict(
            phase="sending", revision=3, slot="checkout", scope="revision", parent_delivery=True,
            watch_rechecks=True, watch_intent=digest, review_observer=True,
            recovery=dict(attempts=[], watch=digest), delivery=dict(
                goal=self.goal, lifecycle="version", review=dict(role="QA")),
            attempts=[dict(parent_input=dict(id="accepted"), nonce="one", provider="opencode")],
        )
        with guidance._history(self.project) as db:
            db.execute("CREATE TABLE dispatch (goal TEXT PRIMARY KEY, revision INTEGER, body TEXT)")
            db.execute("CREATE TABLE slots (goal TEXT,slot TEXT PRIMARY KEY)")
            db.execute("INSERT INTO slots VALUES(?,?)", (self.goal, "checkout"))
            db.execute("INSERT INTO dispatch VALUES(?,?,?)",
                       (self.goal, 3, json.dumps(self.original, sort_keys=True)))
            supervision.register(db, self.goal, self.watch)

    def persist(self):
        with patch.object(dispatch.delivery, "check"):
            review_witness._persist(self.project, self.goal, self.original, self.watch, {"event": "bound"})

    def test_event_first_and_duplicate_cannot_replace_it(self):
        self.persist()
        with self.assertRaises(ValueError):
            self.persist()
        state = deepcopy(self.original)
        state["attempts"][0]["accepted_id"] = "accepted"
        dispatch._save(self.project, self.goal, state, "accepted")
        self.assertEqual(state, dispatch._read_state(self.project, self.goal, observe=True))
        self.assertEqual(state["revision"], 5)
        self.assertEqual(review_witness.read(state), {"event": "bound"})

    def test_acceptance_first_and_lease_release_during_owner_read(self):
        state = deepcopy(self.original)
        state["attempts"][0]["accepted_id"] = "accepted"
        dispatch._save(self.project, self.goal, state, "accepted")
        self.persist()
        self.assertFalse(review_witness.pending(self.project, state))
        self.assertEqual(state["revision"], 5)
        self.assertEqual(review_witness.read(state), {"event": "bound"})

    def test_revoked_watch_cannot_write(self):
        with guidance._history(self.project) as db:
            db.execute("DELETE FROM supervised")
        with self.assertRaises(ValueError):
            self.persist()
        self.assertEqual(self.original, dispatch._read_state(self.project, self.goal, observe=True))

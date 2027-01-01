"""A supervised assignment, the actual SDK bridge and disposable native pages."""

import json
import sqlite3
import time
import unittest
from copy import deepcopy
from unittest.mock import patch

import test_fleet_dispatch as fixture
from test_fleet_native_handoff import fake_cli
from kontor_fleet import dispatch as d, reply, watcher


ANSWER = "Synthetic review\nREJECT\n"
SESSION = "00000000-0000-4000-8000-000000000004"
PEER = dict(
    type="tool_call",
    name="agent_message",
    callId="paseo-agent-message:other",
    agentMessage={"event": "message"},
    status="completed",
)
READ = dict(type="tool_call", name="Read", callId="read", status="completed")


def delivery(parent, text, identity):
    return dict(
        PEER, callId="paseo-agent-message:" + identity,
        agentMessage=dict(event="message", sender=dict(id=parent), text=text),
    )


def answer(body=ANSWER, name="return"):
    return dict(type="assistant_message", text=body, messageId=name)


class NativeReply(unittest.TestCase):
    def setUp(self):
        self.paseo = d._paseo
        owner = fixture.Dispatch()
        owner.setUp()
        self.addCleanup(owner.doCleanups)
        self.cli = fake_cli(self)
        sdk = self.cli / "node_modules/@getpaseo/client/fixture.js"
        sdk.write_text(
            sdk.read_text().replace(
                "fetchAgentTimeline:async()=>load().page,",
                """
            subscribeAgentTimeline(id,callback){
              this.callback=callback;
              fs.appendFileSync("listening",".");
              return {subscriptionId:"sub",ready:Promise.resolve(),
                      release:async()=>fs.writeFileSync("released","")};
            },
            async fetchAgentTimeline(){
              const doc=load();
              if (this.callback && !this.starting && doc.starting) {
                this.starting=true;
                if (doc.bindDelay) await new Promise(resolve=>setTimeout(resolve,doc.bindDelay));
                return doc.starting;
              }
              if (!this.callback || this.requested) return doc.page;
              this.requested=true;
              if(doc.duringInspection) {
                let polls=0;
                const interval=setInterval(()=>{
                  if(!fs.existsSync("inspecting") && ++polls<300) return;
                  clearInterval(interval);
                  doc.events.forEach(this.callback);
                },10);
              }
              else if(doc.early) doc.events.forEach(this.callback);
              else setTimeout(()=>doc.events.forEach(this.callback),10);
              return doc.before;
            },""",
            )
        )
        self.owner = owner
        self.goal = fixture.GOAL
        self.project = d.guidance._config(owner.root)[0]
        self.grant = fixture.DIGEST
        config = owner.root / "orchestration/tooling.yml"
        config.write_text(config.read_text() + "  watch_bindings: [team/example/make]\n")
        owner.reject = False

        def enroll(place, attempt, last):
            session = d.guidance._hash(["host", attempt["agent_id"], SESSION, "epoch", 0])
            return dict(session=session, seq=2, attempts=[], checkout="anchor")

        send = d._send

        def lost(*args):
            send(*args)
            raise SystemExit()

        with (
            patch.object(d.continuation, "enroll", enroll),
            patch.object(d, "_send", lost),
        ):
            with self.assertRaises(SystemExit):
                self.deliver()
        self.a = owner.agents[-1]
        self.inputs = deepcopy(self.a["rows"])
        self.assertEqual(self.state()["phase"], "sending")

    def state(self):
        return d._read_state(self.project, self.goal, observe=True)

    def deliver(self):
        return self.owner.deliver(supervise=True, watch_grant=lambda *_: self.grant)

    def scan(self):
        return d.supervision.sweep(
            self.owner.root,
            lambda *_: None,
            lambda: None,
            watch_grant=lambda *_: self.grant,
        )

    def write(self, *extra, alter=lambda doc: None, stream=lambda doc: None):
        rows = self.a["rows"] = self.inputs + list(extra)
        info = self.a["info"]
        agent = dict(
            id=info["Id"],
            title=fixture.TITLE,
            labels=self.a["seat"]["labels"],
            cwd=info["Cwd"],
            provider=info["Provider"],
            model=info["Model"],
            currentModeId=info["Mode"],
            thinkingOptionId=info["Thinking"],
            workspaceId="w",
            status="idle",
            waitingOn=0,
            backgroundWork=dict(runningCount=0),
            pendingPermissions=[],
            runtimeInfo=dict(sessionId=SESSION, provider=info["Provider"], model=info["Model"]),
            persistence=dict(sessionId=SESSION, provider=info["Provider"]),
        )
        entries = [
            dict(
                item=deepcopy(row),
                seqStart=i,
                seqEnd=i,
                provider=info["Provider"],
                sourceSeqRanges=[dict(startSeq=i, endSeq=i)],
                turnId="probe-turn" if i <= 2 else "work-turn",
            )
            for i, row in enumerate(rows, 1)
        ]
        page = dict(
            agentId=info["Id"],
            agent=deepcopy(agent),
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
            window=dict(minSeq=1, maxSeq=len(rows), nextSeq=len(rows) + 1),
        )
        document = dict(agent=agent, queue=[], page=page)
        metrics = [dict(label="Model", value=agent["model"])]
        entries[-1]["turnMetrics"] = metrics
        alter(document)
        turn = entries[-1].get("turnId")
        document["events"] = [
            dict(
                type="agent_stream",
                payload=dict(
                    agentId=agent["id"],
                    subscriptionId="sub",
                    timestamp="2030-01-01T00:00:00.000Z",
                    event=dict(
                        type="turn_completed",
                        provider=agent["provider"],
                        turnId=turn,
                        metrics=metrics,
                    ),
                ),
            )
        ]
        before = document["before"] = deepcopy(page)
        before["agent"].update(status="running", activeTurn=dict(turnId=turn))
        before["entries"].pop()
        before["window"].update(maxSeq=len(entries) - 1, nextSeq=len(entries))
        stream(document)
        (self.cli / "page.json").write_text(json.dumps(document))

    def finish(self):
        # Simulate the CLI seeing the active turn before a native foreground
        # wait. SDK subscription and both independent page reads use real JS.
        wait = reply.wait

        def observe(*args, **kwargs):
            result = wait(*args, **kwargs)
            self.a["info"]["Status"] = self.a["seat"]["status"] = "idle"
            return result

        self.a["info"]["Status"] = self.a["seat"]["status"] = "running"
        with patch.object(reply, "wait", observe), patch.object(d, "_wait_turn", return_value=True):
            return self.deliver()

    def assert_unresolved(self):
        self.assertTrue(watcher.pending(self.project))
        self.assertEqual(self.owner.sends, [fixture.PROMPT])
        self.assertEqual(len(self.owner.agents), 1)
        self.assertFalse((self.cli / "requests").exists())
        self.assertNotIn("reply_proof", self.state())

    def during_inspection(self, change=lambda: None, recheck=3):
        # `recheck` limits one whole look at the seat. A busy computer needs a second or more for it.
        self.write(READ, answer(), stream=lambda doc: doc.update(duringInspection=True))
        self.a["info"]["Status"] = self.a["seat"]["status"] = "running"
        inspect = d._inspect
        listening = self.cli / "listening"
        inspecting = self.cli / "inspecting"
        released = self.cli / "released"

        def poll(*args):
            if listening.exists() and not inspecting.exists():
                self.assertFalse(released.exists(), "detached before the assignment check")
                inspecting.touch()
                limit = time.monotonic() + 60
                while not released.exists() and time.monotonic() < limit:
                    time.sleep(0.01)
                self.assertTrue(released.exists())
                self.a["info"]["Status"] = self.a["seat"]["status"] = "idle"
                change()
            return inspect(*args)

        with (
            patch.object(d.continuation, "FOREGROUND_RECHECK", recheck),
            patch.object(d, "_inspect", poll),
            patch.object(d, "_wait_turn", side_effect=AssertionError("lost live listener")),
        ):
            return self.deliver()

    def test_completion_during_foreground_inspection(self):
        result = self.during_inspection()
        self.assertEqual(result["status"], "reply_observed")
        self.assertIn("terminal_event_sha256", self.state()["reply_proof"])
        self.assertEqual(self.owner.sends, [fixture.PROMPT])
        self.assertEqual((self.cli / "listening").read_text(), ".")
        self.assertEqual(self.owner.deliver(observe=True)["reply_proof"], result["reply_proof"])

    def test_revocation_during_foreground_inspection(self):
        with self.assertRaisesRegex(ValueError, "Watch authorization changed"):
            self.during_inspection(lambda: setattr(self, "grant", None))
        self.assertEqual(self.state()["phase"], "accepted")
        self.assert_unresolved()

    def test_permission_during_foreground_inspection(self):
        result = self.during_inspection(lambda: self.a["info"].update(PendingPermissions=["hold"]))
        self.assertEqual(result["status"], "held")
        self.assert_unresolved()

    def test_interruption_during_foreground_inspection(self):
        def interrupt():
            self.a["info"]["Status"] = self.a["seat"]["status"] = "error"

        self.assertEqual(self.during_inspection(interrupt)["status"], "interrupted")
        self.assert_unresolved()

    def test_lost_foreground_stream_does_not_wait_or_subscribe_again(self):
        self.write(READ, answer(), stream=lambda doc: doc.update(early=True))
        self.a["info"]["Status"] = self.a["seat"]["status"] = "running"
        with patch.object(d, "_wait_turn", side_effect=AssertionError("blind wait")):
            self.assertEqual(self.deliver()["status"], "history_unconfirmed")
        self.assertEqual((self.cli / "listening").read_text(), ".")
        self.assert_unresolved()

    def test_foreground_retries_share_the_inspection_deadline(self):
        def stall():
            with patch.object(d.direct, "_query") as query:
                def slow(*args, timeout):
                    self.assertLessEqual(timeout, 2)
                    time.sleep(2.25)
                    raise d.direct.DirectRouteError("timeout")

                query.side_effect = slow
                try:
                    self.paseo("inspect", "seat")
                finally:
                    query.assert_called_once()

        with self.assertRaisesRegex(ValueError, "Foreground inspection expired"):
            self.during_inspection(stall, recheck=2)
        self.assertEqual(d.continuation.read_timeout(60), 60)
        self.assert_unresolved()

    def paged_parent_turn(self, change=None):
        parent = "00000000-0000-4000-8000-000000000041"
        probe = "00000000-0000-4000-8000-000000000042"
        work = "00000000-0000-4000-8000-000000000043"
        state = self.state()
        attempt = state["attempts"][-1]
        attempt.update(ready_id=probe, accepted_id=work, parent_input={"owner": parent, "id": work})
        labels = self.a["seat"]["labels"]
        labels.update({"paseo.parent-agent-id": parent})
        self.inputs[0] = delivery(parent, self.inputs[0]["text"], probe)
        self.inputs[2] = delivery(parent, fixture.PROMPT, work)
        self.write(*(dict(READ, callId=f"t{i}") for i in range(1100)), answer())
        rows = [d._parent_input(r, parent) if reply.peer(r) else r for r in self.a["rows"]]
        sdk = self.cli / "node_modules/@getpaseo/client/fixture.js"
        sdk.write_text(sdk.read_text().replace(
            "async fetchAgentTimeline(){",
            """
            async fetchAgentTimeline(id, options){
              const page = await this.snapshot();
              const before = options.direction === "before";
              const end = before ? options.cursor.seq - 1 : page.entries.length;
              const entries = page.entries.slice(Math.max(0, end - options.limit), end);
              const startCursor = {epoch: page.epoch, seq: entries[0].seqStart};
              return {...page, entries, retirements: [], startCursor, direction: options.direction,
                hasOlder: startCursor.seq > 1, hasNewer: before, ...(before ? load().older : {})};
            },
            async snapshot(){
              if (this.callback && this.requested && !this.done) {
                this.done = true;
                return load().before;
              }
            """
        ))
        path = self.cli / "page.json"
        if change is not None:
            doc = json.loads(path.read_text())
            change(doc)
            path.write_text(json.dumps(doc))
        return state, attempt, labels, rows, path

    @staticmethod
    def parallel_border(document):
        for name in ("page", "before"):
            page = document[name]
            entries = page["entries"]
            entries[103].update(
                seqStart=104,
                seqEnd=106,
                sourceSeqRanges=[
                    dict(startSeq=104, endSeq=104),
                    dict(startSeq=106, endSeq=106),
                ],
            )
            entries[104].update(
                seqStart=105,
                seqEnd=107,
                sourceSeqRanges=[
                    dict(startSeq=105, endSeq=105),
                    dict(startSeq=107, endSeq=107),
                ],
            )
            for index in range(105, len(entries)):
                seq = index + 3
                entries[index].update(
                    seqStart=seq,
                    seqEnd=seq,
                    sourceSeqRanges=[dict(startSeq=seq, endSeq=seq)],
                )
            page["window"].update(
                maxSeq=entries[-1]["seqEnd"], nextSeq=entries[-1]["seqEnd"] + 1
            )

    @classmethod
    def missing_border_row(cls, document):
        cls.parallel_border(document)
        for name in ("page", "before"):
            document[name]["entries"][103]["sourceSeqRanges"] = [
                dict(startSeq=106, endSeq=106)
            ]

    @classmethod
    def earlier_page_entry_at_border(cls, document):
        cls.parallel_border(document)
        for name in ("page", "before"):
            document[name]["entries"][103]["seqStart"] = 105

    def test_parent_turn_pages_back_to_probe_on_one_snapshot(self):
        state, attempt, labels, rows, path = self.paged_parent_turn()
        event = reply.wait(state, attempt, labels, rows, 8)
        self.assertTrue(event)
        def prove():
            return reply.proof(state, attempt, self.owner.placement, fixture.TITLE,
                               labels, rows, terminal=event)
        self.assertEqual(prove()["through"], len(rows))
        doc = json.loads(path.read_text())
        for change in (dict(epoch="changed"), dict(reset=True), dict(gap=True),
                       dict(agentId="different"), dict(hasNewer=False)):
            path.write_text(json.dumps(dict(doc, older=change)))
            with self.subTest(change=change), self.assertRaises(ValueError):
                prove()

    def test_parent_turn_pages_over_parallel_calls_at_border_and_seals_reply(self):
        state, attempt, labels, rows, _ = self.paged_parent_turn(self.parallel_border)
        event = reply.wait(state, attempt, labels, rows, 8)
        self.assertTrue(event)
        proof = reply.proof(
            state, attempt, self.owner.placement, fixture.TITLE, labels, rows, terminal=event
        )
        self.assertEqual(proof["through"], len(rows) + 2)

    def test_session_read_pages_over_parallel_calls_at_border(self):
        _, attempt, _, _, _ = self.paged_parent_turn(self.parallel_border)
        proof = d.continuation._native(attempt, {"step": "session", "requireIdle": True})
        self.assertIs(proof["started"], True)
        self.assertEqual(proof["seq"], 1106)

    def test_parent_turn_requires_row_immediately_before_page_border(self):
        _, attempt, _, _, _ = self.paged_parent_turn(self.missing_border_row)
        with self.assertRaisesRegex(
            ValueError, "Native queue or provider session unavailable"
        ):
            d.continuation._native(attempt, {"step": "session", "requireIdle": True})

    def test_parent_turn_refuses_earlier_page_entry_starting_at_border(self):
        _, attempt, _, _, _ = self.paged_parent_turn(self.earlier_page_entry_at_border)
        with self.assertRaisesRegex(
            ValueError, "Native queue or provider session unavailable"
        ):
            d.continuation._native(attempt, {"step": "session", "requireIdle": True})

    def test_watched_parent_work_requires_both_native_inputs_and_real_completion(self):
        # A native peer delivery uses the queue UUID as its call ID suffix.
        # Never infer a review decision or a durable completion from it.
        state = self.state()
        attempt = state["attempts"][-1]
        parent = "00000000-0000-4000-8000-000000000041"
        probe = "00000000-0000-4000-8000-000000000042"
        work = "00000000-0000-4000-8000-000000000043"
        self.a["info"]["ParentAgentId"] = parent
        # Check host identity independently of the requested placement labels.
        labels = self.a["seat"]["labels"].copy()
        self.a["seat"]["labels"].update(
            {"paseo.parent-agent-id": parent, "paseo.parent-server-id": "host"}
        )
        check = self.inputs[0]["text"]
        attempt.update(ready_id=probe, parent_input={"owner": parent, "id": work})

        def inspect():
            return d._inspect(self.owner.placement, attempt, labels, fixture.TITLE, parent)

        self.inputs[0] = delivery(parent, check, probe)
        self.inputs[2] = delivery(parent, fixture.PROMPT, work)
        self.write(answer())
        info, rows = inspect()
        self.assertEqual(d._probe(info, rows[:2], check), "ready")
        result = d._observe(state, info, rows, check, self.owner.placement, fixture.TITLE, lambda: None)
        self.assertEqual(result["status"], "reply_candidate")
        self.assertEqual(attempt["accepted_id"], work)
        event = reply.wait(state, attempt, labels, rows, 20)
        self.assertTrue(event)
        proof = reply.proof(state, attempt, self.owner.placement, fixture.TITLE, labels, rows,
                            terminal=event)
        self.assertEqual(proof["input_id"], work)
        self.assertNotIn("terminal_commit_sha256", proof)
        with self.assertRaises(ValueError):
            reply.proof(state, attempt, self.owner.placement, fixture.TITLE, labels, rows)
        self.write(answer(), alter=lambda doc: doc["page"]["agent"]["labels"].update(
            {"paseo.parent-server-id": "other"}
        ))
        with self.assertRaises(ValueError):
            reply.proof(state, attempt, self.owner.placement, fixture.TITLE, labels, rows,
                        terminal=event)
        for alter in (
            lambda m: m["agentMessage"]["sender"].update(id="other"),
            lambda m: m.update(type="parent_input", messageId=work, text=fixture.PROMPT),
            lambda m: (m.clear(), m.update(type="user_message", messageId=work, text=fixture.PROMPT)),
            lambda m: m["agentMessage"].update(event="finished"),
            lambda m: m.update(callId="paseo-agent-message:" + probe),
            lambda m: m.update(status="failed"),
        ):
            with self.subTest(alter=alter):
                self.write(answer())
                alter(self.a["rows"][2])
                with self.assertRaises(ValueError):
                    inspect()
                self.inputs[2] = delivery(parent, fixture.PROMPT, work)
                self.write(answer(), alter=lambda doc: alter(doc["page"]["entries"][2]["item"]))
                with self.assertRaises(ValueError):
                    reply.proof(state, attempt, self.owner.placement, fixture.TITLE, labels, rows,
                                terminal=event)

    def test_later_peer_and_human_input_never_count_as_the_assigned_reply(self):
        for earlier in ([], [answer("PASS")], [answer("REJECT")]):
            for event in (
                PEER,
                dict(type="user_message", messageId="next", text="other"),
            ):
                self.write(*earlier, event, answer("another task", "foreign"))
                self.assertEqual(self.scan()[0]["status"], "later_input")
                self.assertEqual(self.state()["attempts"][-1]["accepted_id"], "task")
                self.assert_unresolved()
        self.a["rows"] = [answer()]
        self.assertEqual(self.scan()[0]["status"], "history_unconfirmed")
        self.assert_unresolved()

    def test_native_drift_or_missing_identity_never_proves_a_reply(self):
        for key, change in (
            ("page", dict(epoch="different")),
            ("page", dict(hasOlder=True)),
            ("page", dict(gap=True)),
            ("page", dict(activeSegmentStartSeq=2)),
            ("agent", dict(model="different")),
            ("agent", dict(labels={})),
            ("agent", dict(updatedAt="changed")),
            ("agent", dict(usageScopeKey="changed")),
            (
                0,
                dict(item=dict(type="user_message", text="different", messageId="wrong")),
            ),
            (1, dict(seqEnd=3)),
            (1, dict(item=PEER)),
            ("agent", dict(pendingPermissions=["one"])),
            ("agent", dict(activeTurn={})),
            (2, dict(turnId="wrong")),
            (2, dict(provider="other")),
            (2, dict(item=dict(type="user_message", messageId="task", text="wrong"))),
            (
                2,
                dict(item=dict(type="user_message", messageId="other", text=fixture.PROMPT)),
            ),
            (3, dict(item=PEER)),
            (3, dict(turnId="foreign")),
            (3, dict(sourceSeqRanges=[])),
            (4, dict(turnId=None)),
            (4, dict(turnId="other")),
            (4, dict(provider="other")),
            (4, dict(item=answer("different"))),
            (4, dict(item=answer(name="task"))),
            (4, dict(item=answer(name="different"))),
            (4, dict(rejected=True)),
        ):

            def change_one(doc):
                target = doc["page"]["entries"][key] if isinstance(key, int) else doc[key]
                target.update(change)

            with self.subTest(key=key, change=change):
                self.write(READ, answer(), alter=change_one)
                self.assertEqual(self.finish()["status"], "history_unconfirmed")
                self.assert_unresolved()
        for item in (
            dict(type="assistant_message", text=ANSWER),
            answer("…[truncated 1 KB]"),
        ):
            self.write(item)
            self.assertEqual(self.finish()["status"], "history_unconfirmed")
            self.assert_unresolved()

    def guarded_calls(self, command="python3 -I -B check.py"):
        state = self.state()
        state["initiator"] = fixture.DIGEST
        state["recovery"].pop("watch", None)
        state["recovery"]["initial"] = "initial"
        attempt = state["attempts"][-1]
        attempt["accepted_id"] = "task"
        shell = dict(type="shell", cwd=self.owner.placement["cwd"], command=command)
        failed = dict(
            type="tool_call", name="shell", callId="first", status="failed",
            detail=dict(shell, exitCode=1, output="AssertionError"),
            error={"message": "Command exited with code 1"},
        )
        passed = dict(
            type="tool_call", name="shell", callId="second", status="completed",
            detail=dict(shell, exitCode=0, output="OK"),
        )
        return state, attempt, self.a["seat"]["labels"], self.owner.placement, failed, passed

    def test_split_recheck_cannot_combine_commands_from_different_directories(self):
        _, _, _, place, failed, passed = self.guarded_calls()
        native = "/fixture/catalog"
        self.assertNotEqual(native, place["cwd"])
        start = dict(type="user_message")
        def run(first, last):
            rows = [start, dict(failed, detail=dict(failed["detail"], cwd=first)),
                    dict(passed, detail=dict(passed["detail"], cwd=last))]
            return reply._rechecked_tools(rows, place["cwd"], native)
        for path in (native, place["cwd"]):
            self.assertTrue(run(path, path))
        for paths in ((native, place["cwd"]), ("/unknown", "/unknown")):
            with self.assertRaisesRegex(ValueError, "Unresolved tool failure"):
                run(*paths)

    def test_guarded_recheck_requires_the_same_finished_command_on_both_surfaces(self):
        state, attempt, labels, place, failed, passed = self.guarded_calls()
        shell = passed["detail"]

        def observe(*tools, mutate=lambda doc: None, live=True, anchor="anchor"):
            self.write(*tools, answer(), alter=mutate)
            rows = self.a["rows"]
            event = reply.wait(state, attempt, labels, rows, 20) if live else None
            if live:
                self.assertTrue(event)
            with patch.object(d.continuation, "snapshot", return_value=(anchor, "changed")):
                return reply.proof(
                    state, attempt, place, fixture.TITLE, labels, rows,
                    terminal=event, guarded_final=True,
                )

        observed = observe(failed, READ, passed, dict(passed, callId="third"))
        self.assertIn("terminal_event_sha256", observed)
        self.assertNotIn("check.py", json.dumps(observed))
        for calls in (
            (failed,), (passed, failed), (failed, dict(failed, callId="again"), passed),
            (failed, dict(passed, callId="first")), (dict(failed, status="pending"), passed),
            (dict(failed, error={"message": "Interrupted"}), passed),
            (failed, dict(passed, error={"message": "Denied"})),
            (failed, dict(passed, detail=dict(shell, exitCode=False))),
            (failed, dict(passed, detail=dict(shell, exitCode=0, cwd="/other"))),
            (failed, dict(passed, detail=dict(shell, exitCode=0, command="other"))),
            (failed, passed, dict(passed, callId="third", detail=dict(shell, exitCode=1))),
        ):
            with self.subTest(calls=calls), self.assertRaises(ValueError):
                observe(*calls)
        with self.assertRaises(ValueError):
            observe(failed, passed, live=False)
        with self.assertRaisesRegex(ValueError, "Checkout changed"):
            observe(failed, passed, anchor="other")

        def mismatch(doc):
            doc["page"]["entries"][4]["item"]["detail"]["command"] = "different"

        def overlap(doc):
            entries = doc["page"]["entries"]
            entries[3]["seqEnd"] = 6
            entries[3]["sourceSeqRanges"].append(dict(startSeq=6, endSeq=6))
            entries[5].update(seqStart=7, seqEnd=7, sourceSeqRanges=[dict(startSeq=7, endSeq=7)])
            doc["page"]["window"].update(maxSeq=7, nextSeq=8)

        for change in (mismatch, overlap):
            with self.subTest(case=change.__name__), self.assertRaises(ValueError):
                observe(failed, passed, mutate=change)
        with patch.dict(state, review_required=True, review_input="task"), self.assertRaises(ValueError):
            observe(failed, passed)
        del state["initiator"]
        with self.assertRaises(ValueError):
            observe(failed, passed)
        self.assert_unresolved()

    def test_guarded_recheck_requires_exact_assignment_commit(self):
        state, attempt, labels, place, failed, passed = self.guarded_calls()
        self.write(failed, passed, answer())
        rows = self.a["rows"]
        event = reply.wait(state, attempt, labels, rows, 20)
        self.assertTrue(event)
        seen = []

        def snapshot(target, *args, **kwargs):
            seen.append(kwargs)
            if kwargs.get("allow_descendant"):
                return "anchor", "changed"
            raise ValueError("Checkout or branch changed.")

        with patch.object(d.continuation, "snapshot", snapshot):
            with self.assertRaisesRegex(ValueError, "Checkout or branch changed"):
                reply.proof(
                    state, attempt, place, fixture.TITLE, labels, rows,
                    terminal=event, guarded_final=True,
                )
        self.assertEqual(seen, [{}])

    def test_repaired_probe_cannot_authorize_a_checkpoint_or_handoff(self):
        state, attempt, labels, place, failed, passed = self.guarded_calls(
            "python3 -I -B - <<'PY'\nassert ok\nPY"
        )
        failed["detail"]["output"] = (
            'Traceback (most recent call last):\n  File "<stdin>", line 1, in <module>\nAssertionError\n'
        )
        for marker in ("KONTOR_CHECKPOINT", "KONTOR_HANDOFF"):
            message = f"{marker} {self.goal}"
            fields = dict(goal_id=self.goal, brief=fixture.TITLE + "\n" + message)
            self.write(failed, passed, answer(message))
            rows = self.a["rows"]
            event = reply.wait(state, attempt, labels, rows, 20)
            self.assertTrue(event)
            self.assertTrue(d.continuation.trigger(fields, "idle", rows[3:], cwd=place["cwd"]))
            with (
                patch.object(d, "_guard_work", return_value=("changed", 6)),
                patch.object(d.continuation, "snapshot", return_value=("anchor", "changed")),
            ):
                result = d._supervise(
                    self.project, fields, place, state, labels, rows[0]["text"],
                    dict(self.a["info"], Status="idle", placement_unchanged=True), rows,
                    True, lambda *_: self.fail("renewed"), lambda *_: self.fail("retained"),
                    owner=None, authorize=lambda **_: None, terminal=event,
                )
            self.assertEqual(result["status"], "history_unconfirmed")
        self.assert_unresolved()

    def test_recheck_cannot_cross_the_admitted_input(self):
        state, attempt, labels, place, failed, passed = self.guarded_calls("make check")
        later = dict(type="user_message", text="Continue", messageId="follow")

        def admit(doc):
            for row in doc["page"]["entries"][5:]:
                row["turnId"] = "later-turn"

        admission = dict(first=6, turn=d._sha("later-turn"), session=state["recovery"]["session"])
        state["recovery"]["attempts"] = [
            dict(accepted_id="follow", seq=5, prompt_hash=d._sha("Continue"),
                 resume=dict(id="follow", admission=admission))
        ]

        def observe(before, *after):
            self.write(before, answer("earlier", "old"), later, *after, answer(), alter=admit)
            rows = self.a["rows"]
            event = reply.wait(state, attempt, labels, rows, 20)
            self.assertTrue(event)
            return reply.proof(
                state, attempt, place, fixture.TITLE, labels, rows,
                terminal=event, guarded_final=True,
            )

        self.assertEqual(observe(READ, failed, passed)["input_id"], "follow")
        with self.assertRaises(ValueError):
            observe(passed, failed)
        self.assert_unresolved()

    def test_watched_recheck_needs_issuing_event_then_identical_sealed_trace(self):
        state, attempt, labels, place, failed, passed = self.guarded_calls()
        del state["initiator"]
        recovery = state["recovery"]
        recovery["watch"] = state["watch_intent"]
        later = dict(type="user_message", text="Continue", messageId="follow")
        admission = dict(first=6, turn=d._sha("later-turn"), session=recovery["session"])
        step = dict(accepted_id="follow", seq=5, prompt_hash=d._sha("Continue"),
                    resume=dict(id="follow", admission=admission))
        recovery["attempts"] = [step]

        def write(*tools, change=False, result=ANSWER):
            def admit(doc):
                for row in doc["page"]["entries"][5:]:
                    row["turnId"] = "later-turn"
                if change:
                    doc["page"]["entries"][6]["item"]["callId"] = "substituted"

            self.write(READ, answer("earlier", "old"), later, *tools, answer(result), alter=admit)

        def read(**kw):
            return reply.proof(state, attempt, place, fixture.TITLE, labels, self.a["rows"], **kw)

        write(failed, passed)
        event = reply.wait(state, attempt, labels, self.a["rows"], 20)
        self.assertTrue(event)
        with self.assertRaises(ValueError):
            read(terminal=event)
        for marker in ("KONTOR_CHECKPOINT", "KONTOR_HANDOFF"):
            text = f"{marker} {self.goal}"
            write(failed, passed, result=text)
            fields = dict(goal_id=self.goal, brief=fixture.TITLE + "\n" + text)
            rows = self.a["rows"]
            marker_event = reply.wait(state, attempt, labels, rows, 20)
            self.assertTrue(marker_event)
            with self.assertRaises(ValueError):
                read(terminal=marker_event, issuing_final=not d.continuation.checkpoint(fields, rows[-1]))
        write(failed, passed)
        with self.assertRaises(ValueError):
            read()
        for change in (
            dict(watch_rechecks=False), dict(watch_intent="changed"),
            dict(review_required=True, review_input="follow"), dict(initiator=fixture.DIGEST),
        ):
            with patch.dict(state, change), self.assertRaises(ValueError):
                read(terminal=event, issuing_final=True)
        with patch.dict(recovery, attempts=[{"switch": {}}, step]), self.assertRaises(ValueError):
            read(terminal=event, issuing_final=True)
        write(failed, passed, change=True)
        with self.assertRaises(ValueError):
            read(terminal=event, issuing_final=True)
        write(failed, passed)
        sealed = read(terminal=event, issuing_final=True)
        self.assertEqual(sealed["rechecked_sha256"], d.continuation.pool_hash([failed, passed]))
        self.assertNotIn("check.py", json.dumps(sealed))
        state["reply_proof"] = sealed
        self.assertEqual(read(), sealed)
        with patch.dict(state, reply_proof={k: v for k, v in sealed.items() if k != "rechecked_sha256"}):
            with self.assertRaises(ValueError):
                read()
        for tools in ((failed,), (failed, dict(passed, callId="other")), (READ, passed)):
            write(*tools)
            with self.assertRaises(ValueError):
                read()
        self.assert_unresolved()

    def test_exact_admitted_continuation_only(self):
        for kind in ("resume", "switch"):
            with self.subTest(kind=kind):
                marker = [dict(type="provider_switch")] if kind == "switch" else []
                marker_seq = 5 if marker else 0
                first = 5 + len(marker)
                later = dict(type="user_message", text="Continue", messageId="follow")

                def admit(doc):
                    page = doc["page"]
                    page["activeSegmentStartSeq"] = marker_seq
                    for row in page["entries"][first - 1 :]:
                        row["turnId"] = "later-turn"

                self.write(answer("earlier", "old"), *marker, later, answer(), alter=admit)
                state = self.state()
                attempt = state["attempts"][-1]
                admission = dict(
                    first=first,
                    turn=d._sha("later-turn"),
                    session=d.guidance._hash(
                        ["host", attempt["agent_id"], SESSION, "epoch", marker_seq]
                    ),
                )
                track = dict(id="follow", admission=admission)
                record = dict(
                    accepted_id="follow",
                    seq=4,
                    prompt_hash=d._sha("Continue"),
                    **{kind: track},
                )
                state["recovery"].update(session=admission["session"], attempts=[record])

                terminal = reply.wait(state, attempt, self.a["seat"]["labels"], self.a["rows"], 20)

                def observe():
                    return reply.proof(
                        state,
                        attempt,
                        self.owner.placement,
                        fixture.TITLE,
                        self.a["seat"]["labels"],
                        self.a["rows"],
                        terminal=terminal,
                    )

                self.assertEqual(observe()["input_id"], "follow")
                destination = dict(session=d._sha("provider-session"), turn=d._sha("first-action"))
                admission["destination"] = destination
                with patch.dict(terminal, pendingTurn=destination["turn"]):
                    if kind == "switch":
                        self.assertEqual(observe()["input_id"], "follow")
                        terminal["pendingTurn"] = d._sha("different-input")
                    with self.assertRaisesRegex(ValueError, "Destination changed"):
                        observe()
                with patch.dict(terminal, destination=destination):
                    if kind == "switch":
                        self.assertEqual(observe()["input_id"], "follow")
                        admission["destination"] = dict(destination, turn=d._sha("other-action"))
                    with self.assertRaisesRegex(ValueError, "Destination changed"):
                        observe()
                for key, value in (
                    ("first", first + 1),
                    ("turn", d._sha("work-turn")),
                    ("session", d._sha("other")),
                ):
                    track["admission"] = dict(admission, **{key: value})
                    with self.assertRaises(ValueError):
                        observe()
                self.assert_unresolved()

    def test_transient_change_on_the_saved_row_invalidates_the_event(self):
        state = self.state()
        attempt = state["attempts"][-1]
        attempt["accepted_id"] = "task"
        for case in ("model", "provider", "labels", "workspace", "permission", "input", "rejected"):
            with self.subTest(case=case):

                def change(doc):
                    agent = doc["page"]["agent"]
                    user = doc["page"]["entries"][2]
                    if case == "model":
                        agent["model"] = agent["runtimeInfo"]["model"] = "other"
                    elif case == "provider":
                        agent["runtimeInfo"]["provider"] = "other"
                    elif case == "labels":
                        agent["labels"] = {}
                    elif case == "workspace":
                        agent["workspaceId"] = "other"
                    elif case == "permission":
                        agent["pendingPermissions"] = ["hold"]
                    elif case == "input":
                        user["item"]["text"] = "other"
                    else:
                        user["rejected"] = True

                self.write(READ, answer(), stream=change)
                event = reply.wait(state, attempt, self.a["seat"]["labels"], self.a["rows"], 20)
                self.assertIsNone(event)
                self.assert_unresolved()

    def test_switch_can_bind_a_late_session_only_to_the_same_running_input(self):
        state = self.state()
        attempt = state["attempts"][-1]
        state["recovery"]["attempts"] = [
            dict(switch=dict(id="follow"), prompt_hash=d._sha("Continue"))
        ]
        for case in (
            "bound", "epoch", "turn", "mismatch", "permission", "segment", "early",
            "cwd", "images", "peer", "reused", "late_binding", "late_conflict",
        ):
            with self.subTest(case=case):

                def start(doc):
                    page = doc["starting"] = deepcopy(doc["before"])
                    agent = page["agent"]
                    agent["runtimeInfo"]["sessionId"] = None
                    agent["persistence"]["sessionId"] = None
                    if case == "epoch":
                        page["epoch"] = "old"
                    elif case == "turn":
                        agent["activeTurn"]["turnId"] = page["entries"][-1]["turnId"] = "old"
                    elif case == "mismatch":
                        agent["persistence"]["sessionId"] = "other"
                    elif case == "permission":
                        agent["pendingPermissions"] = ["hold"]
                    elif case == "segment":
                        page["activeSegmentStartSeq"] = 3
                    elif case == "early":
                        doc["early"] = True
                    elif case == "cwd":
                        agent["cwd"] = "/elsewhere"
                    elif case == "images":
                        page["entries"][-1]["item"]["images"] = ["synthetic"]
                    elif case == "peer":
                        page["entries"].append(dict(item=PEER))
                    elif case == "reused":
                        page["entries"][2]["item"]["messageId"] = "follow"
                    elif case in ("late_binding", "late_conflict"):
                        doc["bindDelay"] = 4100
                        if case == "late_conflict":
                            agent["persistence"]["sessionId"] = "other"

                self.write(
                    answer("earlier", "old"),
                    dict(type="provider_switch"),
                    dict(type="user_message", text="Continue", messageId="follow"),
                    answer(),
                    stream=start,
                )
                event = reply.wait(state, attempt, self.a["seat"]["labels"], self.a["rows"], 20)
                if case in ("bound", "late_binding"):
                    self.assertTrue(event)
                    self.assertEqual(event["input"], "follow")
                else:
                    self.assertIsNone(event)
                self.assertTrue((self.cli / "released").exists())
                self.assert_unresolved()

    def test_durable_return_is_private_scoped_and_independent_of_disposition(self):
        self.write(READ, answer())
        before = self.state()
        passive = self.owner.deliver(observe=True)
        self.assertEqual(passive["status"], "history_unconfirmed")
        self.assertEqual(self.state(), before)
        self.assertEqual(self.scan(), [dict(goal_id=self.goal, status="history_unconfirmed")])
        self.assertFalse((self.cli / "listening").exists())
        self.assert_unresolved()
        self.assertEqual(self.finish()["status"], "reply_observed")
        self.assertTrue((self.cli / "released").exists())
        state = self.state()
        with patch.object(reply, "wait", side_effect=AssertionError("passive subscription")):
            passive = self.owner.deliver(observe=True)
        self.assertEqual(passive["reply_hash"], d._sha(ANSWER))
        meta = state["reply_proof"]
        self.assertEqual(meta, passive["reply_proof"])
        self.assertEqual(meta["input_id"], "task")
        self.assertEqual(meta["message_id"], "return")
        self.assertEqual(meta["turn_id"], "work-turn")
        self.assertEqual(meta["reviewer"]["session_id"], SESSION)
        self.assertEqual(meta["result_sha256"], d._sha(ANSWER))
        self.assertNotIn("Synthetic review", json.dumps(state))
        self.assertTrue(watcher.pending(self.project))
        self.a["rows"] = [answer("clipped")]
        with patch.object(d, "_dispatch", side_effect=AssertionError("unnecessary native read")):
            self.assertEqual(self.scan(), [])
        uncertain = self.owner.deliver(observe=True)
        self.assertEqual(uncertain["status"], "history_unconfirmed")
        self.assertNotIn("reply_proof", uncertain)
        self.assertEqual(self.state(), state)

        start = dict(
            source="paseo-direct",
            request_key="request",
            assignment_sha256=d._sha("assignment"),
            placement_id="place",
            reviewer=meta["reviewer"],
            turn_id="work-turn",
            input_id="task",
            input_sha256=d._sha(fixture.PROMPT),
            send_response_sha256=d._sha("send"),
            turn_readback_sha256=d._sha("start"),
        )
        association = d._sha(json.dumps(start, sort_keys=True, separators=(",", ":")) + "\n")

        def packet(**changes):
            args = dict(
                project=self.project,
                goal=self.goal,
                scope=state["scope"],
                assignment_id=meta["assignment_id"],
                start=start,
                association=association,
                read_result=lambda: ANSWER,
            )
            return reply.review_return(**{**args, **changes})

        # An ordinary watch cannot inherit a formal review after the send.
        with self.assertRaisesRegex(ValueError, "bound review"):
            packet(read_result=lambda: self.fail("read without a binding"))
        self.assertEqual(self.state(), state)
        self.assertTrue(watcher.pending(self.project))
        self.assertEqual(self.owner.sends, [fixture.PROMPT])
        with d.guidance._history(self.project) as db:
            self.assertEqual(db.execute("SELECT COUNT(*) FROM results").fetchone()[0], 0)
            db.execute(
                "INSERT INTO pins (assignment_id,goal_id) VALUES (?,?)",
                (meta["assignment_id"], self.goal),
            )
        independent = dict(
            assignment_id=meta["assignment_id"],
            executor=meta["reviewer"]["native_id"],
            verifier="independent",
            outcome="failed",
        )
        evidence = self.owner.root / "evidence.json"
        report = self.owner.root / "result.json"
        evidence.write_text(json.dumps(dict(independent, evidence=dict(check="synthetic"))))
        report.write_text(json.dumps(dict(independent, evidence_path=str(evidence))))
        with self.assertRaisesRegex(ValueError, "independent native verifier"):
            d.guidance.record(self.owner.root, report)
        independent["verifier"] = "00000000-0000-4000-8000-000000000099"
        evidence.write_text(json.dumps(dict(independent, evidence=dict(check="synthetic"))))
        report.write_text(json.dumps(dict(independent, evidence_path=str(evidence))))
        self.assertTrue(d.guidance.record(self.owner.root, report)["recorded"])
        self.assertEqual(self.scan(), [])
        self.assertFalse(watcher.pending(self.project))

    def test_revocation_during_proof_keeps_acceptance_and_prevents_sealing(self):
        self.write(READ, answer())
        prove = reply.proof

        def revoked(*args, **kw):
            observation = prove(*args, **kw)
            self.grant = None
            return observation

        with patch.object(reply, "proof", revoked), self.assertRaises(ValueError):
            self.finish()
        self.assert_unresolved()
        self.grant = fixture.DIGEST
        # The earlier unsealed event cannot be recovered by assuming idle means success.
        self.assertEqual(self.deliver()["status"], "history_unconfirmed")
        self.assertTrue(watcher.pending(self.project))
        self.assertEqual(self.owner.sends, [fixture.PROMPT])

    def test_identical_idle_history_requires_the_live_outcome_and_saved_footer(self):
        def mutate(doc, case):
            evt = doc["events"][0]
            payload = evt["payload"]
            outcome = payload["event"]
            if case == "canceled":
                outcome.update(type="turn_canceled", reason="Interrupted")
            elif case == "failed":
                outcome.update(type="turn_failed", error="failure")
            elif case == "early":
                doc["early"] = True
            elif case == "lost_save":
                doc["page"]["entries"][-1].pop("turnMetrics")
            elif case == "different_footer":
                outcome["metrics"] = [dict(label="Model", value="other")]
            elif case == "already_stamped":
                doc["before"]["entries"][-1]["turnMetrics"] = outcome["metrics"]
            elif case == "no_metrics":
                outcome.pop("metrics")
            elif case == "pending":
                outcome["nextTurnPending"] = True
            elif case == "other_seat":
                payload["agentId"] = "other"
            elif case == "other_subscription":
                payload["subscriptionId"] = "other"
            elif case == "wrong_provider":
                outcome["provider"] = "other"
            elif case == "other_turn":
                outcome["turnId"] = "other"
            elif case == "no_turn":
                outcome.pop("turnId")
            elif case == "duplicate":
                doc["events"].append(deepcopy(evt))
            elif case == "stale_session":
                doc["before"]["epoch"] = "other"
            elif case == "inactive":
                doc["before"]["agent"].update(status="idle", activeTurn=None)
            else:
                doc["events"].append(dict(type=case, payload={"agentId": payload["agentId"]}))

        for case in (
            "canceled",
            "failed",
            "early",
            "lost_save",
            "different_footer",
            "already_stamped",
            "no_metrics",
            "pending",
            "other_seat",
            "other_subscription",
            "wrong_provider",
            "other_turn",
            "no_turn",
            "duplicate",
            "stale_session",
            "inactive",
            "agent.timeline.subscription_restored",
            "agent.timeline.replacement",
            "agent.timeline.rewind",
            "agent.timeline.error",
        ):
            with self.subTest(case=case):
                self.write(READ, answer(), stream=lambda d: mutate(d, case))
                self.assertEqual(self.finish()["status"], "history_unconfirmed")
                self.assert_unresolved()
                self.assertTrue((self.cli / "released").exists())

    def test_probe_metadata_is_one_contiguous_same_turn_row(self):
        def add_row(doc):
            page = doc["page"]
            rows = page["entries"]
            rows.insert(
                1,
                dict(
                    item=dict(type="reasoning", text="synthetic"),
                    turnId="probe-turn",
                    provider=doc["agent"]["provider"],
                ),
            )
            for n, row in enumerate(rows, 1):
                row.update(seqStart=n, seqEnd=n, sourceSeqRanges=[dict(startSeq=n, endSeq=n)])
            page["window"].update(maxSeq=len(rows), nextSeq=len(rows) + 1)

        state = self.state()
        attempt = state["attempts"][-1]
        attempt["accepted_id"] = "task"
        state["recovery"]["seq"] = 3
        labels = self.a["seat"]["labels"]
        self.write(READ, answer(), alter=add_row)
        event = reply.wait(state, attempt, labels, self.a["rows"], 20)

        def observe():
            return reply.proof(
                state,
                attempt,
                self.owner.placement,
                fixture.TITLE,
                labels,
                self.a["rows"],
                terminal=event,
            )

        self.assertEqual(observe()["first"], 4)
        for change in (
            dict(item=PEER),
            dict(item=READ),
            dict(item=answer()),
            dict(turnId="work-turn"),
            dict(provider="other"),
            dict(rejected=True),
            dict(seqEnd=3),
            dict(sourceSeqRanges=[]),
        ):

            def alter(doc):
                add_row(doc)
                doc["page"]["entries"][1].update(change)

            with self.subTest(change=change):
                self.write(READ, answer(), alter=alter)
                with self.assertRaises(ValueError):
                    observe()
        self.assert_unresolved()

    def test_running_orphan_remains_nonblocking_until_its_owner_reattaches(self):
        self.write(READ, answer())
        self.a["info"]["Status"] = self.a["seat"]["status"] = "running"
        with patch.object(reply, "wait", side_effect=AssertionError("blocking scan")):
            self.assertEqual(self.scan()[0]["status"], "accepted")
        self.assert_unresolved()
        self.assertEqual(self.finish()["status"], "reply_observed")
        sealed = self.state()["reply_proof"]
        self.assertEqual(len(sealed["terminal_event_sha256"]), 64)
        self.assertEqual(len(sealed["terminal_footer_sha256"]), 64)
        self.assertEqual(self.owner.deliver(observe=True)["reply_proof"], sealed)
        self.assertEqual(self.scan(), [])
        self.assertTrue(watcher.pending(self.project))
        self.assertEqual(self.owner.sends, [fixture.PROMPT])

    def committed(self, *, alter=lambda doc: None, body=ANSWER):
        sdk = self.cli / "node_modules/@getpaseo/client/fixture.js"
        sdk.write_text(
            sdk.read_text().replace(
                "features:{\n    providerSwitching:",
                "features:{committedTurnCompletion:load().supported,timelineRewindOperations:true,\n    providerSwitching:",
            )
        )

        def inject(document):
            document["supported"] = True
            agent = document["agent"]
            page = document["page"]
            page["retirements"] = []
            entry, _, tail = page["entries"][-3:]
            item = entry["item"]
            item["clientMessageId"] = item["messageId"]
            binding = [
                "paseo.completed-turn.v1",
                agent["id"],
                page["epoch"],
                0,
                SESSION,
                agent["provider"],
                agent["model"],
                entry["turnId"],
                entry["seqStart"],
                item["messageId"],
                item["clientMessageId"],
                item["text"],
                d._sha(item["text"]),
                tail["seqStart"],
                tail["seqEnd"],
                tail["item"]["messageId"],
                tail["item"]["text"],
                [["Model", agent["model"], None]],
            ]
            tail["turnCompletionSha256"] = d._sha(
                json.dumps(binding, ensure_ascii=False, separators=(",", ":"))
            )
            alter(document)

        self.write(READ, answer(body), alter=inject)

    def closed(self, *, alter=lambda doc: None, body=ANSWER):
        self.a["info"]["Status"] = self.a["seat"]["status"] = "closed"
        self.a["seat"]["waitingOn"] = 0

        def finish(doc):
            for agent in (doc["agent"], doc["page"]["agent"]):
                agent.update(status="closed", attentionReason="finished")
            alter(doc)

        self.committed(alter=finish, body=body)

    def test_registered_closed_reply_after_restart_only_seals_the_original_turn(self):
        self.closed()
        with (
            patch.object(reply, "wait", side_effect=AssertionError("subscription")),
            patch.object(d, "_wait_turn", side_effect=AssertionError("wait")),
            patch.object(d.continuation, "trigger", side_effect=AssertionError("continuation")),
            patch.object(d.direct, "resolve_direct", side_effect=AssertionError("placement")),
        ):
            self.assertEqual(self.scan()[0]["status"], "reply_observed")
            state = self.state()
            proof = state["reply_proof"]
            self.assertIn("terminal_commit_sha256", proof)
            self.assertNotIn("terminal_event_sha256", proof)
            self.assertEqual(state["phase"], "accepted")
            self.assertEqual(state["attempts"][-1]["accepted_id"], proof["input_id"])
            self.assertEqual(self.scan(), [])
            self.assertEqual(self.owner.deliver(observe=True)["reply_proof"], proof)
            self.assertEqual(self.state(), state)
        self.assertTrue(watcher.pending(self.project))
        self.assertEqual(self.owner.sends, [fixture.PROMPT])
        self.assertFalse((self.cli / "requests").exists())
        self.assertFalse((self.cli / "listening").exists())

    def test_closed_after_accepted_input_uses_exactly_the_same_identity(self):
        self.assertEqual(self.scan()[0]["status"], "accepted")
        accepted = self.state()["attempts"][-1]["accepted_id"]
        self.closed()
        self.assertEqual(self.scan()[0]["status"], "reply_observed")
        self.assertEqual(self.state()["reply_proof"]["input_id"], accepted)
        self.assertEqual(self.owner.sends, [fixture.PROMPT])

    def test_closed_cannot_upgrade_a_live_only_event(self):
        self.write(READ, answer())
        self.finish()
        saved = self.state()
        self.assertIn("terminal_event_sha256", saved["reply_proof"])
        self.closed()
        held = self.owner.deliver(observe=True)
        self.assertEqual(held["status"], "history_unconfirmed")
        self.assertNotIn("reply_proof", held)
        self.assertEqual(self.state(), saved)

    def test_closed_reply_requires_consistent_finished_snapshots_and_commit(self):
        original = self.state()
        for change in (
            lambda doc: doc["agent"].update(status="idle"),
            lambda doc: doc["page"]["agent"].update(status="idle"),
            lambda doc: doc["agent"].pop("attentionReason"),
            lambda doc: doc["page"]["agent"].update(attentionReason="error"),
            lambda doc: doc["agent"].update(providerUnavailable=True),
            lambda doc: doc["agent"].update(lastError="failed"),
            lambda doc: doc["agent"].update(nextTurnPending=True),
            lambda doc: doc["agent"].update(pendingPermissions=[{}]),
            lambda doc: doc["page"]["agent"].update(activeTurn={"id": "work"}),
            lambda doc: doc["page"]["agent"].update(waitingOn=1),
            lambda doc: doc["agent"].update(backgroundWork={"runningCount": 1}),
            lambda doc: doc.update(queue=[{"id": "pending"}]),
            lambda doc: doc.update(held=True),
            lambda doc: doc["agent"]["persistence"].update(sessionId="different"),
            lambda doc: doc["page"]["agent"]["runtimeInfo"].update(sessionId="different"),
            lambda doc: doc["page"]["entries"][-1].pop("turnCompletionSha256"),
            lambda doc: doc["page"]["entries"][2].update(turnId="another"),
            lambda doc: doc["page"]["entries"][1]["item"].update(text="changed"),
            lambda doc: doc["page"]["entries"][3]["item"].update(PEER),
            lambda doc: doc.update(supported=False),
        ):
            with self.subTest(change=change):
                self.closed(alter=change)
                self.assertNotEqual(self.scan()[0]["status"], "reply_observed")
                self.assertEqual(self.state(), original)
                self.assert_unresolved()

    def test_closed_readback_cannot_repair_missing_authority_or_continue_a_checkpoint(self):
        self.closed()
        original = self.state()
        self.a["seat"]["status"] = "idle"
        self.assertNotEqual(self.scan()[0]["status"], "reply_observed")
        self.a["seat"]["status"] = "closed"
        with patch.object(d.continuation, "checkpoint", return_value=True):
            self.assertNotEqual(self.scan()[0]["status"], "reply_observed")
        self.a["seat"]["waitingOn"] = 1
        self.assertNotEqual(self.scan()[0]["status"], "reply_observed")
        self.a["seat"]["waitingOn"] = 0
        self.grant = None
        self.assertNotEqual(self.scan()[0]["status"], "reply_observed")
        self.assertEqual(self.state(), original)
        self.assert_unresolved()

    def test_closed_readback_cannot_adopt_unregistered_work_or_seal_on_revocation(self):
        self.closed()
        original = self.state()
        passive = self.owner.deliver(observe=True)
        self.assertNotIn("reply_proof", passive)
        self.assertNotEqual(passive["status"], "reply_observed")
        prove = reply.proof

        def revoke(*args, **kwargs):
            proof = prove(*args, **kwargs)
            self.grant = None
            return proof

        with patch.object(reply, "proof", revoke):
            self.assertEqual(self.scan()[0]["status"], "held")
        self.assertEqual(self.state(), original)
        self.grant = fixture.DIGEST
        d.supervision.retire(self.project, self.goal)
        with patch.object(d.continuation, "_native", side_effect=AssertionError("withdrawn")):
            self.assertNotEqual(self.deliver()["status"], "reply_observed")
        self.assertEqual(self.state(), original)
        self.assertEqual(self.owner.sends, [fixture.PROMPT])

    def test_closed_ordinary_assignment_still_expires(self):
        self.closed()
        original = self.state()
        with (
            patch.object(d, "_deadline", side_effect=d.DispatchError("expired")),
            patch.object(d.continuation, "_native", side_effect=AssertionError("late work")),
        ):
            self.assertEqual(self.scan()[0]["status"], "expired")
        self.assertEqual(self.state(), original)
        self.assert_unresolved()

    def test_closed_readback_rejects_later_inputs_and_unresolved_pool_events(self):
        self.closed()
        original = self.state()
        rows = self.a["rows"]
        for row in (
            PEER,
            dict(type="user_message", messageId="extra", text="later"),
            dict(type="plugin", pluginId="zerosub"),
            dict(type="provider_switch"),
        ):
            with self.subTest(row=row["type"]):
                self.a["rows"] = [*rows[:-1], row, rows[-1]]
                self.assertNotEqual(self.scan()[0]["status"], "reply_observed")
                self.assertEqual(self.state(), original)
                self.assert_unresolved()

    def test_closed_readback_requires_the_original_cli_input_and_terminal_row(self):
        original = self.state()
        for row, key in ((0, "messageId"), (1, "text"), (2, "text"), (-1, "messageId")):
            with self.subTest(row=row):
                self.closed()
                self.a["rows"] = deepcopy(self.a["rows"])
                self.a["rows"][row][key] = "changed"
                self.assertNotEqual(self.scan()[0]["status"], "reply_observed")
                self.assertEqual(self.state(), original)
                self.assert_unresolved()

    def test_committed_result_after_supervisor_loss_needs_no_second_input(self):
        self.committed()
        with patch.object(reply, "wait", side_effect=AssertionError("no live subscription")):
            self.assertEqual(self.scan()[0]["status"], "reply_observed")
            sealed = self.state()["reply_proof"]
            self.assertEqual(self.scan(), [])
            self.assertEqual(self.owner.deliver(observe=True)["reply_proof"], sealed)
        self.assertEqual(len(sealed["terminal_commit_sha256"]), 64)
        self.assertNotIn("terminal_event_sha256", sealed)
        self.assertEqual(self.owner.sends, [fixture.PROMPT])
        self.assertEqual(len(self.owner.agents), 1)
        self.assertFalse((self.cli / "requests").exists())
        self.assertFalse((self.cli / "listening").exists())
        self.assertNotIn(ANSWER, json.dumps(sealed))
        self.assertTrue(watcher.pending(self.project))

    def test_committed_result_rejects_late_or_unbound_evidence(self):
        for name, change in [
            ("old server", lambda doc: doc.update(supported=False)),
            ("wrong host", lambda doc: doc.update(host="different")),
            (
                "rewound",
                lambda doc: doc["page"].update(retirements=[dict(seq=7, retireFromSeq=6)]),
            ),
            ("later", lambda doc: doc["page"]["window"].update(maxSeq=7, nextSeq=8)),
            (
                "wrong client",
                lambda doc: doc["page"]["entries"][2]["item"].update(clientMessageId="other"),
            ),
            (
                "digest",
                lambda doc: doc["page"]["entries"][-1].update(turnCompletionSha256="0" * 64),
            ),
            (
                "lost",
                lambda doc: doc["page"]["entries"][-1].pop("turnCompletionSha256"),
            ),
            (
                "late metrics",
                lambda doc: doc["page"]["entries"][-1]["turnMetrics"][0].update(value="other"),
            ),
            ("pending", lambda doc: doc["agent"].update(nextTurnPending=True)),
        ]:
            with self.subTest(name=name):
                self.committed(alter=change)
                self.assertEqual(self.scan()[0]["status"], "history_unconfirmed")
                self.assert_unresolved()

    def later(self, count, *, mutate=lambda doc: None):
        path = self.cli / "page.json"
        self.committed()
        doc = json.loads(path.read_text())
        page = doc["page"]
        later_input = dict(type="user_message", messageId="extra", text="Other task")
        rows = [later_input] + [answer("extra reply", "later-" + str(i)) for i in range(count - 1)]
        self.a["rows"] = (self.a["rows"] + rows)[-1000:]
        for seq, item in enumerate(rows, 6):
            page["entries"].append(
                dict(
                    item=deepcopy(item),
                    seqStart=seq,
                    seqEnd=seq,
                    provider=doc["agent"]["provider"],
                    turnId="later-turn",
                    sourceSeqRanges=[dict(startSeq=seq, endSeq=seq)],
                )
            )
        page["window"].update(maxSeq=count + 5, nextSeq=count + 6)
        doc["prefix"] = deepcopy(page)
        doc["prefix"].update(direction="after", entries=page["entries"][:1000], hasNewer=True)
        doc["earlier"] = deepcopy(page)
        doc["earlier"].update(direction="before", entries=page["entries"][:5], hasNewer=True)
        if len(page["entries"]) > 1000:
            page.update(entries=page["entries"][-1000:], hasOlder=True)
        mutate(doc)
        path.write_text(json.dumps(doc))

    def missed_before_first_observation(self):
        self.later(2)
        with patch.object(reply, "wait", side_effect=AssertionError("no live subscription")):
            self.assertEqual(self.scan()[0]["status"], "reply_observed")
        self.assertEqual(self.scan(), [])
        sealed = self.state()["reply_proof"]
        self.assertEqual(sealed["result_sha256"], d._sha(ANSWER))
        self.assertEqual(sealed["through"], 5)
        self.assertEqual(sealed["turn_id"], "work-turn")
        self.assertEqual(sealed["input_id"], "task")
        self.assertIn("terminal_commit_sha256", sealed)
        self.assertEqual(self.owner.sends, [fixture.PROMPT])
        self.assertFalse((self.cli / "requests").exists())
        self.assertNotIn("Other task", json.dumps(self.state()))
        self.assertTrue(watcher.pending(self.project))

    def test_history_before_first_observation_without_send_ack(self):
        self.assertEqual(self.state()["phase"], "sending")
        self.missed_before_first_observation()

    def test_history_before_first_observation_after_send_ack(self):
        self.write(READ)
        self.assertEqual(self.scan()[0]["status"], "accepted")
        self.assertEqual(self.state()["phase"], "accepted")
        self.missed_before_first_observation()

    def test_history_before_first_observation_requires_the_original_grant(self):
        self.later(2)
        state = self.state()
        self.grant = d._sha("another delegation")
        self.assertEqual(self.scan()[0]["status"], "held")
        self.assertEqual(self.state(), state)
        self.assert_unresolved()

    def test_history_before_first_observation_refuses_mixed_sessions(self):
        for alter in (
            lambda doc: doc.update(supported=False),
            lambda doc: doc["page"].update(epoch="other"),
            lambda doc: doc["agent"].update(status="running"),
            lambda doc: doc.update(queue=[dict(text="other")]),
            lambda doc: doc["page"]["agent"].update(pendingPermissions=["other"]),
        ):
            self.later(2, mutate=alter)
            self.assertEqual(self.scan()[0]["status"], "later_input")
            self.assert_unresolved()

    def test_history_before_first_observation_requires_matching_boundary(self):
        for change in (
            lambda page: page["entries"][4].pop("turnCompletionSha256"),
            lambda page: page["entries"][5].update(turnId="work-turn"),
            lambda page: page["entries"][5].update(seqStart=7),
            lambda page: page["entries"][5].update(rejected=True),
            lambda page: page["entries"][5]["item"].update(messageId="other"),
            lambda page: page["entries"][5]["item"].update(text="out of sync"),
            lambda page: page["entries"][6]["item"].update(messageId="task"),
            lambda page: page["entries"][6].update(turnId="work-turn"),
            lambda page: page["entries"][6].update(item=PEER),
            lambda page: page["entries"][3].update(item=PEER),
            lambda page: page["entries"][4]["item"].update(text="PASS"),
            lambda page: page.update(gap=True),
            lambda page: page.update(hasOlder=True),
            lambda page: page.update(retirements=[dict(seq=8, retireFromSeq=3)]),
        ):
            self.later(2, mutate=lambda doc: change(doc["page"]))
            self.assertEqual(self.scan()[0]["status"], "later_input")
            self.assert_unresolved()
        self.later(1200)
        self.assertEqual(self.scan()[0]["status"], "history_unconfirmed")
        self.assert_unresolved()

    def first_page_reader(self):
        sdk = self.cli / "node_modules/@getpaseo/client/fixture.js"
        sdk.write_text(
            sdk.read_text().replace(
                "async fetchAgentTimeline(){",
                """async fetchAgentTimeline(id,params){
              if(params?.direction==="after"){
                if(params.cursor.epoch!=="epoch" || params.cursor.seq!==0 || params.limit!==1000) throw Error();
                return load().prefix;
              }
              if(params?.direction==="before"){
                if(params.cursor.epoch!=="epoch" || params.cursor.seq!==6) throw Error();
                return load().earlier;
              }""",
            )
        )

    def test_first_page_without_ack(self):
        self.first_page_reader()
        self.later(996)
        self.assertEqual(self.state()["phase"], "sending")
        self.assertEqual(self.scan()[0]["status"], "reply_observed")
        state = self.state()
        self.assertEqual(state["phase"], "accepted")
        self.assertEqual(state["attempts"][-1]["accepted_id"], "task")
        self.assertEqual(state["reply_proof"]["result_sha256"], d._sha(ANSWER))
        self.assertEqual(self.scan(), [])
        self.assertEqual(self.owner.sends, [fixture.PROMPT])

    def test_first_page_with_ack(self):
        self.first_page_reader()
        self.write(READ)
        self.assertEqual(self.scan()[0]["status"], "accepted")
        self.later(1200)
        self.assertEqual(self.scan()[0]["status"], "reply_observed")
        self.assertEqual(self.state()["reply_proof"]["through"], 5)
        self.assertEqual(self.state()["reply_proof"]["result_sha256"], d._sha(ANSWER))
        self.assertEqual(self.owner.sends, [fixture.PROMPT])
        self.assertTrue(watcher.pending(self.project))

    def test_first_page_changed_or_unavailable_stays_held(self):
        self.first_page_reader()
        original = self.state()
        for alter in (
            lambda doc: doc["prefix"].update(staleCursor=True),
            lambda doc: doc["prefix"].update(epoch="changed"),
            lambda doc: doc["prefix"].update(gap=True),
            lambda doc: doc["prefix"].update(hasOlder=True),
            lambda doc: doc["prefix"]["entries"][0]["item"].update(text="other"),
            lambda doc: doc["prefix"]["entries"][4].pop("turnCompletionSha256"),
            lambda doc: doc["prefix"]["entries"][5].update(turnId="work-turn"),
            lambda doc: doc["page"]["entries"][-1]["item"].update(text="different"),
            lambda doc: doc["page"].update(retirements=[dict(seq=1204, retireFromSeq=2)]),
            lambda doc: doc["page"].update(window=dict(minSeq=1, maxSeq=111, nextSeq=112)),
            lambda doc: doc["page"].update(hasOlder=False),
            lambda doc: doc["page"]["agent"].update(status="running"),
            lambda doc: doc["prefix"].update(entries=doc["prefix"]["entries"][:5]),
            lambda doc: doc["prefix"]["agent"].update(status="running"),
            lambda doc: doc["page"]["entries"][-1].update(turnId="work-turn"),
        ):
            self.later(1200, mutate=alter)
            self.assertEqual(self.scan()[0]["status"], "uncertain")
            self.assertEqual(self.state(), original)
            self.assert_unresolved()

    def test_first_page_changes_between_native_reads_do_not_admit_work(self):
        self.first_page_reader()
        self.later(1200)
        state = self.state()
        native = d.continuation._native
        steps = []

        def replace(attempt, operation=None, **kw):
            steps.append(operation["step"])
            result = native(attempt, operation, **kw)
            if operation["step"] == "prefix":
                path = self.cli / "page.json"
                doc = json.loads(path.read_text())
                doc["prefix"]["entries"][4].pop("turnCompletionSha256")
                path.write_text(json.dumps(doc))
            return result

        with patch.object(d.continuation, "_native", replace):
            self.assertEqual(self.scan()[0]["status"], "uncertain")
        self.assertEqual(steps, ["prefix", "reply"])
        self.assertEqual(self.state(), state)
        self.assert_unresolved()

    def test_first_page_exit_before_seal_is_safe_to_reobserve(self):
        self.first_page_reader()
        self.later(1200)
        state = self.state()
        original = reply.before_next_input

        def stop(*args, **kwargs):
            original(*args, **kwargs)
            raise SystemExit()

        with patch.object(reply, "before_next_input", stop):
            with self.assertRaises(SystemExit):
                self.scan()
        self.assertEqual(self.state(), state)
        self.assert_unresolved()
        self.assertEqual(self.scan()[0]["status"], "reply_observed")
        self.assertEqual(self.state()["revision"], state["revision"] + 1)
        self.assertEqual(self.state()["reply_proof"]["result_sha256"], d._sha(ANSWER))
        self.assertEqual(self.scan(), [])
        self.assertEqual(self.owner.sends, [fixture.PROMPT])

    def long_review(self, end, *, change=lambda doc: None, current=False, unanswered=False):
        path = self.cli / "page.json"
        self.committed()
        doc = json.loads(path.read_text())
        original = doc["page"]
        entries = original["entries"]
        last = entries.pop()
        for seq in range(5, end):
            entries.append(
                dict(
                    item=answer("partial", f"partial-{seq}"),
                    seqStart=seq,
                    seqEnd=seq,
                    provider=doc["agent"]["provider"],
                    turnId="work-turn",
                    sourceSeqRanges=[dict(startSeq=seq, endSeq=seq)],
                )
            )
        last.update(seqStart=end, seqEnd=end, sourceSeqRanges=[dict(startSeq=end, endSeq=end)])
        binding = [
            "paseo.completed-turn.v1",
            doc["agent"]["id"],
            "epoch",
            0,
            SESSION,
            doc["agent"]["provider"],
            doc["agent"]["model"],
            "work-turn",
            3,
            entries[2]["item"]["messageId"],
            entries[2]["item"]["clientMessageId"],
            fixture.PROMPT,
            d._sha(fixture.PROMPT),
            end,
            end,
            last["item"]["messageId"],
            ANSWER,
            [["Model", doc["agent"]["model"], None]],
        ]
        last["turnCompletionSha256"] = d._sha(
            json.dumps(binding, ensure_ascii=False, separators=(",", ":"))
        )
        entries.append(last)
        for seq, item in enumerate(
            [dict(type="user_message", messageId="later", text="other"), answer("PASS", "foreign")],
            end + 1,
        ):
            entries.append(
                dict(
                    item=item,
                    seqStart=seq,
                    seqEnd=seq,
                    turnId="later-turn",
                    provider=doc["agent"]["provider"],
                    sourceSeqRanges=[dict(startSeq=seq, endSeq=seq)],
                )
            )
        if current:
            del entries[-2:]
        elif unanswered:
            entries.pop()
        limit = len(entries)
        original["window"].update(maxSeq=limit, nextSeq=limit + 1)
        page = dict(original, entries=[])
        self.a["rows"] = [r["item"] for r in entries[-1000:]]
        doc["page"] = dict(page, entries=entries[-1000:], hasOlder=True)
        for direction in ("after", "before"):
            cursor = 0 if direction == "after" else end + 1
            while True:
                chunk = (
                    entries[cursor : cursor + 1000]
                    if direction == "after"
                    else entries[max(cursor - 1001, 0) : cursor - 1]
                )
                start, stop = chunk[0]["seqStart"], chunk[-1]["seqEnd"]
                doc[direction + str(cursor)] = dict(
                    page,
                    entries=chunk,
                    direction=direction,
                    hasOlder=start > 1,
                    hasNewer=stop < limit,
                    startCursor=dict(epoch="epoch", seq=start),
                    endCursor=dict(epoch="epoch", seq=stop),
                )
                if direction == "after" and stop == limit or direction == "before" and start == 1:
                    break
                cursor = stop if direction == "after" else start
        change(doc)
        path.write_text(json.dumps(doc))
        sdk = self.cli / "node_modules/@getpaseo/client/fixture.js"
        sdk.write_text(
            sdk.read_text().replace(
                "async fetchAgentTimeline(){",
                """async fetchAgentTimeline(id,params){
              if(params?.direction!=="tail"){
                if(params.cursor.epoch!=="epoch" || params.limit!==1000) throw Error();
                return load()[params.direction+params.cursor.seq];
              }""",
            )
        )


class ParentDelivery(unittest.TestCase):
    def test_native_queue_lost_ack_reconciles_once_under_existing_watch(self):
        owner = fixture.Dispatch()
        owner.setUp()
        self.addCleanup(owner.doCleanups)
        self.cli = fake_cli(self)
        owner.reject = False
        config = owner.root / "orchestration/tooling.yml"
        config.write_text(config.read_text() + "  watch_bindings: [team/example/make]\n")
        parent = "00000000-0000-4000-8000-000000000041"
        probe = "00000000-0000-4000-8000-000000000042"

        def paseo(*args):
            result = owner.paseo(*args)
            if args[0] == "run":
                self.a = owner.agents[-1]
                # Local CLI launches carry only the parent agent label.
                self.a["seat"]["labels"]["paseo.parent-agent-id"] = parent
                self.inputs = [delivery(parent, args[-1], probe), self.a["rows"][1]]
                NativeReply.write(self, alter=lambda doc: doc.update(loseAck=True))
            return result

        def run():
            return owner.deliver(supervise=True, require_watch=True,
                                 watch_grant=lambda *_: fixture.DIGEST)

        with (
            patch.dict(d.os.environ, PASEO_AGENT_ID=parent),
            patch.object(d, "_paseo", paseo),
            patch.object(d.follow, "subscribe", return_value=True),
            patch.object(d.supervision, "parent_identity", return_value=fixture.DIGEST),
            patch.object(d.continuation, "snapshot", return_value=("anchor", d._sha(""))),
        ):
            self.assertEqual(run()["status"], "uncertain")
            state = d._read_state(d.guidance._config(owner.root)[0], fixture.GOAL)
            self.assertEqual(state["phase"], "sending")
            self.assertEqual(state["recovery"]["watch"], state["watch_intent"])
            work = state["attempts"][-1]["parent_input"]["id"]
            log = self.cli / "requests"
            request = json.loads(log.read_text())
            self.assertEqual(request["options"], dict(
                sourceAgentId=parent, messageId=work, activeTurnBehavior="queue"
            ))
            self.assertEqual(request["text"], fixture.PROMPT)
            self.assertEqual(run()["status"], "uncertain")
            self.a["rows"].append(delivery(parent, request["text"], work))
            self.assertEqual(run()["status"], "accepted")
            self.a["rows"].append(delivery(parent, "another task", probe))
            self.assertEqual(run()["status"], "later_input")
            self.assertEqual(log.read_text().count("\n"), 1)
            self.assertEqual(len(owner.agents), 1)
            self.assertFalse(owner.sends)


class ReviewFixture(unittest.TestCase):
    """A formal observation and its advisory result can race in either order."""

    def setUp(self):
        self.seat = NativeReply()
        self.addCleanup(self.seat.doCleanups)
        self.binding = None
        self.native_calls = []

        def bind(request):
            self.assertFalse(self.seat.owner.sends)
            self.native_calls.append(request)
            # Let the real bridge see the ready native seat before it issues work.
            self.seat.a = self.seat.owner.agents[-1]
            self.seat.inputs = deepcopy(self.seat.a["rows"])
            self.seat.write(alter=lambda doc: doc.update(loseAck=getattr(self, "lose_ack", False)))
            self.binding = dict(
                operation="qa-01",
                generation=1,
                gate="qa",
                request_key="rev",
                epic=request["epic"],
                task=request["task"],
                owner=dict(native_id="lead", session_id="s0"),
                reviewer=dict(
                    native_id=request["native_id"],
                    placement_id=request["assignment_id"]
                    if getattr(self, "with_checkpoint", False)
                    else "seat",
                    session_id=SESSION,
                ),
                input_sha256=request["input_sha256"],
            )
            return self.binding.copy()

        def launch():
            # Stop immediately after the SDK invocation, before any CLI readback.
            inspect = d._inspect

            def interrupt(*args, **kwargs):
                calls = self.seat.cli / "requests"
                if not calls.exists():
                    return inspect(*args, **kwargs)
                (request,) = calls.read_text().splitlines()
                request = json.loads(request)
                identity = self.seat.state()["review_input"]
                self.assertEqual(
                    request["options"], dict(messageId=identity, activeTurnBehavior="queue")
                )
                self.assertEqual(request["id"], self.seat.a["info"]["Id"])
                self.seat.owner.sends.append(request["text"])
                self.seat.a["rows"].append(
                    dict(
                        type="user_message",
                        text=request["text"],
                        messageId=identity,
                        clientMessageId=identity,
                    )
                )
                raise SystemExit()

            def deliver():
                return self.seat.owner.deliver(
                    supervise=True,
                    watch_grant=lambda *_: self.seat.grant,
                    require_watch=True,
                    bind_review=bind,
                    review_target=getattr(self, "review_target", None),
                )

            with patch.object(d, "_inspect", interrupt):
                if getattr(self, "expire_first", False):
                    script = d.continuation._script

                    def expire(operation):
                        # Advance the simulated clock at the final SDK check,
                        # after the owner confirmed but before any invocation.
                        return script(operation).replace(
                            'if (ready) gate("+");',
                            'if (ready) gate("+"); Date.now=()=>operation.expiry;',
                        )

                    with (
                        patch.object(d.continuation, "_script", expire),
                        self.assertRaises(ValueError),
                    ):
                        deliver()
                    saved = self.seat.state()
                    self.assertEqual(saved["phase"], "placing")
                    self.assertIn("unissued", saved["attempts"][-1])
                    self.assertFalse((self.seat.cli / "requests").exists())
                    self.assertFalse(watcher.pending(self.seat.project))
                    self.first = saved
                return deliver()

        self.seat.deliver = launch
        self.seat.setUp()
        self.project = self.seat.project
        self.goal = self.seat.goal
        self.slot = self.seat.state()["slot"]
        self.attempt = self.seat.state()["attempts"][-1]
        self.identity = self.attempt["assignment_id"]
        self.assertEqual(len(self.native_calls), 2 if getattr(self, "expire_first", False) else 1)
        self.assertEqual(self.native_calls[0]["assignment_id"], self.identity)
        self.assertEqual(self.binding["reviewer"]["native_id"], self.attempt["agent_id"])
        with d.guidance._history(self.project) as db:
            db.execute(
                "INSERT INTO pins (assignment_id,goal_id) VALUES (?,?)", (self.identity, self.goal)
            )

    def outcome(self):
        fields = dict(
            assignment_id=self.identity, executor="one", verifier="two", outcome="inconclusive"
        )
        receipt = self.seat.owner.root / "advisory.json"
        receipt.write_text(json.dumps(dict(fields, evidence=dict(check="inconclusive"))))
        report = self.seat.owner.root / "result.json"
        report.write_text(json.dumps(dict(fields, evidence_path=str(receipt))))
        return d.guidance.record(self.seat.owner.root, report)["recorded"]

    def observe(self):
        self.seat.committed()
        self.assertEqual(self.seat.scan()[0]["status"], "reply_observed")
        self.state = self.seat.state()
        self.start = reply.review_start(self.project, self.goal, self.state["scope"], self.identity)
        self.assertEqual(self.start["assignment_sha256"], self.hash(self.binding))
        self.assertEqual(self.start["turn_id"], "work-turn")
        ack = dict(
            deliveryStatus="queued",
            activeTurnBehavior="queue",
            messageId=self.state["review_input"],
        )
        self.assertEqual(
            self.start["send_response_sha256"],
            d._sha(json.dumps(ack, sort_keys=True, separators=(",", ":"))),
        )
        self.assertNotEqual(self.start["send_response_sha256"], self.start["turn_readback_sha256"])
        self.association = self.hash(self.start)

    @staticmethod
    def hash(data):
        return d._sha(json.dumps(data, sort_keys=True, separators=(",", ":")) + "\n")

    def receive(self, body=lambda: ANSWER):
        return reply.review_return(
            self.project,
            self.goal,
            self.state["scope"],
            self.identity,
            self.start,
            self.association,
            body,
        )

    def disposition(self, returned, decision="reject"):
        self.archived = deepcopy(returned)
        evidence = self.hash(returned)
        proof = dict(
            assignment_sha256=self.hash(self.binding),
            association_sha256=self.association,
            return_evidence_sha256=evidence,
        )
        receipt = self.hash(
            dict(proof, message_id=returned["message_id"], result_sha256=returned["result_sha256"])
        )
        return dict(
            proof,
            phase="disposed",
            operation="qa-01",
            generation=1,
            epic=self.binding["epic"],
            owner=self.binding["owner"],
            receipt_sha256=receipt,
            disposition=dict(
                receipt_sha256=receipt,
                decision=decision,
                next_disposition="correction" if decision == "reject" else "independent audit",
            ),
        )

    def confirm(self, audit):
        return reply.confirm_disposition(
            self.project,
            self.goal,
            self.state["scope"],
            self.identity,
            self.start,
            lambda: (deepcopy(audit), deepcopy(self.archived)),
        )

    def held(self):
        with patch.object(d, "_dispatch", side_effect=AssertionError("no idle delivery")):
            self.assertEqual(self.seat.scan(), [])
        self.assertTrue(watcher.pending(self.project))
        self.assertEqual(self.seat.owner.sends, [fixture.PROMPT])


class BoundReview(ReviewFixture):
    def test_interrupted_withdrawal_leaves_no_legacy_write_permission(self):
        with self.assertRaises(KeyboardInterrupt), d.guidance._history(self.project) as db:
            self.assertEqual(d.supervision.withdraw(db, self.goal), 1)
            raise KeyboardInterrupt
        self.assertTrue(watcher.pending(self.project))
        with d.guidance._history(self.project) as db:
            self.assertFalse(db.execute("SELECT 1 FROM review_writes").fetchone())
            with self.assertRaises(sqlite3.IntegrityError):
                db.execute("DELETE FROM supervised WHERE goal=?", (self.goal,))
            db.execute("INSERT INTO supervised VALUES ('ordinary','{}')")
            db.execute("INSERT INTO slots VALUES ('unrelated','ordinary')")
            self.assertEqual(db.execute("DELETE FROM supervised WHERE goal='ordinary'").rowcount, 1)
            self.assertEqual(db.execute("DELETE FROM slots WHERE goal='ordinary'").rowcount, 1)

    def test_legacy_result_cannot_preempt_bound_reply(self):
        with d.guidance._history(self.project) as db:
            with self.assertRaises(sqlite3.IntegrityError):
                db.execute("INSERT INTO results(assignment_id) VALUES (?)", (self.identity,))
            db.execute("INSERT INTO pins(assignment_id,goal_id) VALUES ('other','other')")
            db.execute("INSERT INTO results(assignment_id) VALUES ('other')")
        self.observe()
        self.assertTrue(self.outcome())

    def test_legacy_expiry_cannot_delete_pending_watch(self):
        with d.guidance._history(self.project) as db:
            with self.assertRaises(sqlite3.IntegrityError):
                db.execute("DELETE FROM supervised WHERE goal=?", (self.goal,))
        self.observe()
        self.assertTrue(self.outcome())
        with d.guidance._history(self.project) as db:
            with self.assertRaises(sqlite3.IntegrityError):
                db.execute("DELETE FROM supervised WHERE goal=?", (self.goal,))
        d.supervision.retire(self.project, self.goal)
        self.assertFalse(watcher.pending(self.project))

    def test_legacy_slot_cleanup_waits_for_formal_disposition(self):
        self.observe()
        self.assertTrue(self.outcome())
        with d.guidance._history(self.project) as db:
            with self.assertRaises(sqlite3.IntegrityError):
                db.execute("DELETE FROM slots WHERE slot=?", (self.slot,))
        self.assertTrue(self.confirm(self.disposition(self.receive()))["recorded"])
        with d.guidance._history(self.project) as db:
            self.assertEqual(db.execute("DELETE FROM slots WHERE slot=?", (self.slot,)).rowcount, 1)
        self.assertEqual(self.seat.scan(), [])
        self.assertFalse(watcher.pending(self.project))

    def test_closed_recheck_never_takes_a_different_result(self):
        self.observe()
        self.seat.closed()
        self.assertEqual(self.native_packet()["result"], ANSWER)
        self.seat.closed(body="A different answer")
        with self.assertRaises(ValueError):
            self.native_packet()
        self.assertEqual(len((self.seat.cli / "requests").read_text().splitlines()), 1)

    def test_closed_bound_reply_preserves_the_separate_late_receipt_rule(self):
        self.seat.closed()
        self.receive_expired()

    def test_late_committed_reply_can_be_received_without_extending_the_send_window(self):
        self.seat.committed()
        self.receive_expired()

    def receive_expired(self):
        from datetime import datetime as clock, timezone

        class Later(clock):
            @classmethod
            def now(cls, tz=timezone.utc):
                return cls(2100, 1, 1, tzinfo=tz)

        with (
            patch.object(d, "datetime", Later),
            patch.object(d, "_send", side_effect=AssertionError("expired send")),
            patch.object(d.direct, "resolve_direct", side_effect=AssertionError("expired route")),
        ):
            self.assertEqual(self.seat.scan()[0]["status"], "reply_observed")
            self.state = self.seat.state()
            self.start = reply.review_start(
                self.project, self.goal, self.state["scope"], self.identity
            )
            self.association = self.hash(self.start)
            self.assertEqual(self.native_packet()["result"], ANSWER)
            self.assertTrue(self.confirm(self.disposition(self.receive()))["recorded"])
            self.assertTrue(self.outcome())
            self.assertEqual(self.seat.scan(), [])
        self.assertFalse(watcher.pending(self.project))
        self.assertEqual(self.seat.owner.sends, [fixture.PROMPT])

    def test_interrupt_after_send_preserves_receipt_without_resuming_dispatch(self):
        with (
            patch.object(d, "_inspect", side_effect=KeyboardInterrupt),
            self.assertRaises(KeyboardInterrupt),
        ):
            self.seat.owner.deliver(
                supervise=True, require_watch=True, watch_grant=lambda *_: self.seat.grant
            )
        self.assertTrue(watcher.pending(self.project))
        self.seat.committed()
        self.assertEqual(self.seat.scan()[0]["status"], "reply_observed")
        self.state = self.seat.state()
        self.assertTrue(self.state["review_paused"])
        self.start = reply.review_start(self.project, self.goal, self.state["scope"], self.identity)
        self.association = self.hash(self.start)
        self.assertTrue(self.confirm(self.disposition(self.receive()))["recorded"])
        self.assertTrue(self.outcome())
        self.assertEqual(self.seat.scan(), [])
        self.assertFalse(watcher.pending(self.project))
        self.assertEqual(self.seat.owner.sends, [fixture.PROMPT])

    def native_packet(self, check_authority=lambda: None):
        return reply.review_return(
            self.project,
            self.goal,
            self.state["scope"],
            self.identity,
            self.start,
            self.association,
            check_authority=check_authority,
        )

    def test_native_result_requires_authority_and_only_returns_the_bound_answer(self):
        self.observe()
        expected = self.receive()
        with patch.object(d.continuation, "_native", side_effect=AssertionError("early read")):
            for verify in (None, lambda: False):
                with self.assertRaises(ValueError):
                    self.native_packet(verify)
            with patch.object(
                d, "_read_state", return_value=dict(self.state, review_required=False)
            ):
                with self.assertRaises(ValueError):
                    self.native_packet()
        checks = []
        self.assertEqual(self.native_packet(lambda: checks.append(True)), expected)
        self.assertEqual(checks, [True, True])
        self.assertEqual(self.seat.state(), self.state)
        self.assertNotIn("Synthetic review", json.dumps(self.state))
        self.assertEqual(len((self.seat.cli / "requests").read_text().splitlines()), 1)

    def foreground_reply(self):
        def observe_running():
            return self.seat.owner.deliver(
                supervise=True, require_watch=True, watch_grant=lambda *_: self.seat.grant
            )

        with patch.object(self.seat, "deliver", observe_running):
            return self.seat.finish()

    def test_foreground_review_retains_matching_commit_for_independent_receiver(self):
        self.seat.committed()
        self.assertEqual(self.foreground_reply()["status"], "reply_observed")
        self.state = self.seat.state()
        self.assertIn("terminal_commit_sha256", self.state["reply_proof"])
        self.assertNotIn("terminal_event_sha256", self.state["reply_proof"])
        self.start = reply.review_start(self.project, self.goal, self.state["scope"], self.identity)
        self.association = self.hash(self.start)
        self.assertEqual(self.native_packet()["result"], ANSWER)
        self.held()

    def test_changed_foreground_stamp_cannot_fall_back_to_live_event(self):
        self.seat.committed(
            alter=lambda doc: doc["page"]["entries"][-1].update(
                turnCompletionSha256=d._sha("wrong")
            )
        )
        self.assertEqual(self.foreground_reply()["status"], "history_unconfirmed")
        self.assertNotIn("reply_proof", self.seat.state())

    def test_live_only_review_requires_the_owners_independent_body_reader(self):
        self.seat.write(READ, answer())
        self.assertEqual(self.foreground_reply()["status"], "reply_observed")
        self.state = self.seat.state()
        self.assertIn("terminal_event_sha256", self.state["reply_proof"])
        self.start = reply.review_start(self.project, self.goal, self.state["scope"], self.identity)
        self.association = self.hash(self.start)
        with self.assertRaisesRegex(ValueError, "requires a committed turn"):
            self.native_packet()
        self.assertEqual(self.receive()["result"], ANSWER)
        self.assertEqual(self.seat.state(), self.state)
        self.held()

    def test_native_result_rejects_withdrawal_while_reading_and_after_retirement(self):
        self.observe()
        verify = iter([True, False])
        with self.assertRaises(ValueError):
            self.native_packet(lambda: next(verify))
        native = d.continuation._native

        def retire(*args, **kwargs):
            result = native(*args, **kwargs)
            if "result" in result:
                d.supervision.retire(self.project, self.goal)
            return result

        with patch.object(d.continuation, "_native", retire), self.assertRaises(ValueError):
            self.native_packet()
        self.assertFalse(watcher.pending(self.project))
        with (
            patch.object(d.continuation, "_native", side_effect=AssertionError("retired read")),
            self.assertRaises(ValueError),
        ):
            self.native_packet()
        self.assertEqual(self.seat.state(), self.state)

    def test_native_result_rechecks_the_seal_and_never_substitutes_a_different_body(self):
        self.observe()
        native = d.continuation._native

        def substitute(*args, **kwargs):
            result = native(*args, **kwargs)
            if "result" in result:
                result["result"] = "wrong answer"
            return result

        with patch.object(d.continuation, "_native", substitute), self.assertRaises(ValueError):
            self.native_packet()

        def withdraw(*args, **kwargs):
            result = native(*args, **kwargs)
            if "result" in result:
                self.seat.committed(
                    alter=lambda doc: doc["page"]["entries"][-1].pop("turnCompletionSha256")
                )
            return result

        with patch.object(d.continuation, "_native", withdraw), self.assertRaises(ValueError):
            self.native_packet()
        for change in (
            lambda doc: doc["page"]["entries"][2]["item"].update(clientMessageId="other"),
            lambda doc: doc["page"]["entries"][3].update(item=PEER),
            lambda doc: doc["page"]["entries"][-1]["item"].update(text="other"),
        ):
            self.seat.committed(alter=change)
            with self.assertRaises(ValueError):
                self.native_packet()
        self.assertEqual(self.seat.state(), self.state)
        self.held()

    def long_return(self, end):
        self.seat.long_review(end)
        self.assertEqual(self.seat.scan()[0]["status"], "reply_observed")
        state = self.seat.state()
        meta = state["reply_proof"]
        self.assertEqual(meta["through"], end)
        self.assertEqual(meta["result_sha256"], d._sha(ANSWER))
        expected = self.sealed_packet(state)
        self.assertEqual(expected["result"], ANSWER)
        self.state = state
        self.start = reply.review_start(self.project, self.goal, state["scope"], self.identity)
        self.association = self.hash(self.start)
        self.assertEqual(self.native_packet(), expected)
        self.assertEqual(self.seat.scan(), [])
        self.assertEqual(self.seat.owner.sends, [fixture.PROMPT])

    def test_original_pages_end_on_boundary(self):
        self.long_return(1000)

    def test_original_pages_require_three_pages_and_restart(self):
        self.long_return(2001)

    def test_original_pages_when_the_answer_is_still_current(self):
        self.seat.long_review(1001, current=True)
        self.assertEqual(self.seat.scan()[0]["status"], "reply_observed")
        state = self.seat.state()
        self.assertEqual(self.sealed_packet(state)["result"], ANSWER)
        self.assertEqual(self.seat.owner.sends, [fixture.PROMPT])

    def test_old_verdict_precedes_many_unrelated_turns_ending_in_a_new_input(self):
        self.seat.first_page_reader()

        def conversations(doc):
            for e in doc["page"]["entries"] + doc["prefix"]["entries"]:
                seq = e["seqStart"]
                if seq >= 6:
                    e["turnId"] = f"new-{seq // 2}"
                    e["item"] = dict(
                        type="assistant_message" if seq % 2 else "user_message",
                        text="another verdict" if seq % 2 else "unrelated",
                        messageId=f"extra-{seq}",
                    )
            self.seat.a["rows"] = [entry["item"] for entry in doc["page"]["entries"]]

        self.seat.later(1003, mutate=conversations)
        path = self.seat.cli / "page.json"
        stable = path.read_bytes()
        changed = json.loads(stable)
        changed["page"]["entries"][0]["item"]["text"] = "different overlap"
        path.write_text(json.dumps(changed))
        original = self.seat.state()
        self.assertNotEqual(self.seat.scan()[0]["status"], "reply_observed")
        self.assertEqual(self.seat.state(), original)
        path.write_bytes(stable)
        self.assertEqual(self.seat.scan()[0]["status"], "reply_observed")
        state = self.seat.state()
        self.assertEqual(state["reply_proof"]["through"], 5)
        self.assertEqual(self.sealed_packet(state)["result"], ANSWER)
        self.assertEqual(self.seat.scan(), [])
        self.assertEqual(self.seat.owner.sends, [fixture.PROMPT])

    def test_unanswered_following_input_only_delimits_the_committed_review(self):
        self.seat.long_review(1000, unanswered=True)
        self.assertEqual(self.seat.scan()[0]["status"], "reply_observed")
        state = self.seat.state()
        self.assertEqual(state["reply_proof"]["through"], 1000)
        self.assertEqual(self.sealed_packet(state)["result"], ANSWER)
        self.assertEqual(self.seat.scan(), [])
        self.assertEqual(self.seat.owner.sends, [fixture.PROMPT])

    def test_unanswered_following_input_requires_an_exact_inactive_boundary(self):
        self.seat.long_review(1001, unanswered=True)
        path = self.seat.cli / "page.json"
        doc = json.loads(path.read_bytes())
        original = self.seat.state()
        for change in (
            lambda d: d["page"]["entries"][-1]["item"].update(text="changed"),
            lambda d: d["page"]["entries"][-1]["item"].update(type="assistant_message"),
            lambda d: d["after1000"]["entries"][-1]["item"].update(messageId="different"),
            lambda d: d["after1000"]["entries"][-1].update(rejected=True),
            lambda d: d["page"]["entries"][-1].update(turnId="original"),
            lambda d: d["agent"].update(nextTurnPending=True),
            lambda d: d["after1000"]["entries"][0].pop("turnCompletionSha256"),
        ):
            altered = deepcopy(doc)
            change(altered)
            path.write_text(json.dumps(altered))
            self.assertNotEqual(self.seat.scan()[0]["status"], "reply_observed")
            self.assertEqual(self.seat.state(), original)
        path.write_text(json.dumps(doc))
        self.assertEqual(self.seat.scan()[0]["status"], "reply_observed")
        self.assertEqual(self.seat.state()["reply_proof"]["through"], 1001)
        self.assertEqual(self.seat.owner.sends, [fixture.PROMPT])

    def test_original_pages_must_be_adjacent_and_stable(self):
        state = self.seat.state()
        for change in (
            lambda d: d["after1000"].update(staleCursor=True),
            lambda d: d["after1000"]["entries"].pop(0),
            lambda d: d["after1000"]["agent"].update(status="running"),
            lambda d: d["after1000"].update(epoch="other"),
            lambda d: d["after1000"].update(retirements=[dict(seq=1002, retireFromSeq=4)]),
            lambda d: d["after0"]["endCursor"].update(seq=999),
        ):
            self.seat.long_review(1001, change=change)
            self.assertEqual(self.seat.scan()[0]["status"], "uncertain")
            self.assertEqual(self.seat.state(), state)
            self.assertTrue(watcher.pending(self.project))
        self.seat.long_review(1001, change=lambda d: d["before2"].update(gap=True))
        self.assertEqual(self.seat.scan()[0]["status"], "reply_observed")
        state = self.seat.state()
        with self.assertRaises(ValueError):
            self.sealed_packet(state)
        self.assertEqual(self.seat.owner.sends, [fixture.PROMPT])

    def test_review_receiver_rechecks_a_committed_reply_before_using_it(self):
        self.observe()
        state = self.state
        packet = self.receive

        self.assertEqual(packet(lambda: ANSWER)["result"], ANSWER)

        sdk = self.seat.cli / "node_modules/@getpaseo/client/fixture.js"
        sdk.write_text(
            sdk.read_text().replace(
                "async fetchAgentTimeline(){",
                """async fetchAgentTimeline(id,params){
              if(params?.direction==="before"){
                if(params.cursor.epoch!=="epoch" || params.cursor.seq!==6) throw Error();
                return load().earlier;
              }""",
            )
        )
        for count in (2, 1200):
            with self.subTest(later=count):
                self.seat.later(count)
                expected = packet(lambda: ANSWER)
                self.assertEqual(expected["result"], ANSWER)
                self.assertEqual(self.native_packet(), expected)
                self.assertEqual(self.seat.state(), state)
        for change in (
            lambda doc: doc["earlier"].update(epoch="different"),
            lambda doc: doc["earlier"]["entries"][-1].pop("turnCompletionSha256"),
            lambda doc: doc["earlier"].update(staleCursor=True),
            lambda doc: doc["earlier"].update(retirements=[dict(seq=8, retireFromSeq=3)]),
            lambda doc: doc["earlier"]["window"].update(maxSeq=15),
            lambda doc: doc["earlier"]["entries"][-1]["item"].update(text="changed"),
            lambda doc: doc["page"]["agent"].update(status="running"),
        ):
            self.seat.later(1200, mutate=change)
            with self.assertRaises(ValueError):
                packet(lambda: ANSWER)
        self.seat.committed()

        def withdraw():
            self.seat.committed(
                alter=lambda doc: doc["page"]["entries"][-1].pop("turnCompletionSha256")
            )
            return ANSWER

        with self.assertRaises(ValueError):
            packet(withdraw)
        self.assertEqual(self.seat.state(), state)
        self.assertTrue(watcher.pending(self.project))
        self.assertEqual(self.seat.owner.sends, [fixture.PROMPT])
        self.assertEqual(len((self.seat.cli / "requests").read_text().splitlines()), 1)

    def sealed_packet(self, state, read=lambda: ANSWER):
        start = reply.review_start(self.project, self.goal, state["scope"], self.identity)
        return reply.review_return(
            self.project, self.goal, state["scope"], self.identity, start, self.hash(start), read
        )

    def test_only_an_exact_association_can_return_the_result(self):
        self.observe()
        state = self.state
        start = self.start
        association = self.association

        def packet(**changes):
            args = dict(
                project=self.project,
                goal=self.goal,
                scope=state["scope"],
                assignment_id=self.identity,
                start=start,
                association=association,
                read_result=lambda: ANSWER,
            )
            return reply.review_return(**{**args, **changes})

        # A legacy ledger record remains unproven even with a consistent old readback hash.
        legacy = deepcopy(state)
        old = legacy["reply_proof"]
        for name in ("terminal_commit_sha256", "terminal_footer_sha256", "return_readback_sha256"):
            old.pop(name)
        old["return_readback_sha256"] = d.guidance._hash(old)
        with patch.object(d, "_read_state", return_value=legacy), self.assertRaises(ValueError):
            packet(read_result=lambda: self.fail("read without terminal evidence"))
        body = packet()
        self.assertEqual(body["result"], ANSWER)
        self.assertEqual(body["association_sha256"], association)
        self.assertEqual(len(body), 9)
        for changes in (
            dict(association=d._sha("other")),
            dict(scope="other"),
            dict(assignment_id="other"),
            dict(read_result=lambda: ANSWER.strip()),
            dict(start=dict(start, turn_id="different")),
        ):
            with self.assertRaises(ValueError):
                packet(**changes)
        for altered in (
            dict(start, turn_id="foreign"),
            dict(start, unknown=1),
            {k: v for k, v in start.items() if k != "placement_id"},
        ):
            other = d._sha(json.dumps(altered, sort_keys=True, separators=(",", ":")) + "\n")
            with self.assertRaises(ValueError):
                packet(
                    start=altered,
                    association=other,
                    read_result=lambda: self.fail("unexpected read"),
                )
        changed = deepcopy(state)
        changed["attempts"][-1]["model"] = "different"
        with patch.object(d, "_read_state", side_effect=[state, state, changed]):
            with self.assertRaises(ValueError):
                packet()
        self.assertEqual(self.seat.state(), state)
        self.held()

    def test_before_receipt(self):
        self.observe()
        self.assertTrue(self.outcome())
        self.held()
        self.assertFalse(self.outcome())
        with self.assertRaisesRegex(ValueError, "holds this checkout"):
            d._save(self.project, "other", dict(revision=0, slot=self.slot), "placing")
        packet = self.receive()
        self.assertEqual(packet["result"], ANSWER)
        self.held()
        audit = self.disposition(packet)
        self.assertTrue(self.confirm(audit)["recorded"])
        self.assertFalse(self.confirm(audit)["recorded"])
        self.assertEqual(self.seat.scan(), [])
        self.assertFalse(watcher.pending(self.project))
        self.assertFalse(self.confirm(audit)["recorded"])
        self.assertNotIn("Synthetic review", json.dumps(self.seat.state()))
        self.assertEqual(self.seat.owner.sends, [fixture.PROMPT])
        d._save(self.project, "other", dict(revision=0, slot=self.slot), "placing")

    def test_concurrent_result_and_withdrawal(self):
        self.observe()

        def withdrew():
            self.assertTrue(self.outcome())
            self.held()
            self.seat.committed(
                alter=lambda doc: doc["page"]["entries"][-1].pop("turnCompletionSha256")
            )
            return ANSWER

        with self.assertRaises(ValueError):
            self.receive(withdrew)
        self.assertEqual(self.seat.state(), self.state)
        self.held()

    def test_after_receipt(self):
        self.observe()
        packet = self.receive()
        self.assertTrue(self.outcome())
        self.held()
        audit = self.disposition(packet)
        self.assertTrue(self.confirm(audit)["recorded"])
        self.assertEqual(self.seat.scan(), [])
        self.assertFalse(watcher.pending(self.project))

    def test_decision_before_advisory_result(self):
        self.observe()
        packet = self.receive()
        audit = self.disposition(packet, "accept")
        self.assertTrue(self.confirm(audit)["recorded"])
        self.held()
        self.assertTrue(self.outcome())
        self.assertEqual(self.seat.scan(), [])
        self.assertFalse(watcher.pending(self.project))

    def test_wrong_disposition_or_registration_cannot_release(self):
        self.observe()
        audit = self.disposition(self.receive())
        self.assertTrue(self.outcome())
        for k, v in (
            ("operation", "unrelated"),
            ("owner", dict(native_id="other", session_id="s0")),
            ("generation", 2),
            ("phase", "received"),
            ("receipt_sha256", d._sha("wrong")),
            ("return_evidence_sha256", d._sha("other")),
            ("assignment_sha256", d._sha("other")),
            ("association_sha256", d._sha("other")),
            ("disposition", dict(audit["disposition"], next_disposition="")),
        ):
            with self.subTest(k=k), self.assertRaises(ValueError):
                self.confirm(dict(audit, **{k: v}))
        self.held()
        d.supervision.retire(self.project, self.goal)
        with self.assertRaises(ValueError):
            self.confirm(audit)
        with self.assertRaises(ValueError):
            self.receive()
        self.assertFalse(watcher.pending(self.project))
        self.assertEqual(self.seat.state(), self.state)

    def test_unrelated_start_refused_before_body_read(self):
        self.observe()
        self.start["assignment_sha256"] = d._sha("other")
        self.association = self.hash(self.start)
        with self.assertRaises(ValueError):
            self.receive(lambda: self.fail("unexpected read"))
        self.held()

    def test_outcome_cannot_hide_a_missing_start(self):
        with self.assertRaisesRegex(ValueError, "bound review input"):
            self.outcome()
        self.observe()
        self.assertTrue(self.outcome())
        self.held()

    def test_interrupted_bound_turn_does_not_inherit_a_different_verdict(self):
        self.seat.a["info"]["Status"] = "error"
        with patch.object(d.continuation, "trigger", return_value="capacity"):
            receipt = self.seat.scan()
        self.assertEqual(receipt, [dict(goal_id=self.goal, status="held")])
        self.assertEqual(self.seat.state()["recovery"]["attempts"], [])
        self.assertTrue(watcher.pending(self.project))
        self.assertEqual(self.seat.owner.sends, [fixture.PROMPT])

    def test_disposition_is_exact_even_when_another_owner_confirmed_first(self):
        self.observe()
        packet = self.receive()
        audit = self.disposition(packet)

        def race():
            self.assertTrue(self.confirm(audit)["recorded"])
            return audit, packet

        receipt = reply.confirm_disposition(
            self.project, self.goal, self.state["scope"], self.identity, self.start, race
        )
        self.assertFalse(receipt["recorded"])
        with self.assertRaises(ValueError):
            self.confirm(self.disposition(packet, "accept"))
        self.held()

    def test_invalid_readback_does_not_release_the_checkout(self):
        self.observe()
        packet = self.receive()
        audit = self.disposition(packet)
        self.assertTrue(self.outcome())
        for failed in (
            None,
            (None, packet),
            (audit, {}),
            (audit, dict(packet, result="other")),
            (audit, dict(packet, message_id="other")),
            (dict(audit, generation=True), packet),
            (dict(audit, disposition=dict(audit["disposition"], decision="waiting")), packet),
        ):
            with self.subTest(failed=type(failed)), self.assertRaises(ValueError):
                reply.confirm_disposition(
                    self.project,
                    self.goal,
                    self.state["scope"],
                    self.identity,
                    self.start,
                    lambda: failed,
                )
        self.held()
        self.assertTrue(self.confirm(audit)["recorded"])

    def test_cancellation_before_confirmation_cannot_restore_authority(self):
        self.observe()
        packet = self.receive()
        audit = self.disposition(packet)

        def cancel():
            d.supervision.retire(self.project, self.goal)
            return audit, packet

        with self.assertRaises(ValueError):
            reply.confirm_disposition(
                self.project, self.goal, self.state["scope"], self.identity, self.start, cancel
            )
        self.assertFalse(watcher.pending(self.project))
        self.assertEqual(self.seat.state(), self.state)
        self.assertEqual(self.seat.owner.sends, [fixture.PROMPT])

    def test_changed_send_or_turn_receipt_cannot_join_the_review(self):
        self.observe()
        for name in ("send_response_sha256", "turn_readback_sha256"):
            with self.subTest(name=name), self.assertRaises(ValueError):
                start = dict(self.start, **{name: d._sha("another reply")})
                reply.review_return(
                    self.project,
                    self.goal,
                    self.state["scope"],
                    self.identity,
                    start,
                    self.hash(start),
                    lambda: self.fail("wrong input"),
                )
        self.held()

    def test_same_text_with_unrelated_id_is_not_a_delivery(self):
        self.seat.inputs[-1]["messageId"] = "other"
        self.seat.committed()
        self.assertEqual(self.seat.scan()[0]["status"], "history_unconfirmed")
        self.assertNotIn("reply_proof", self.seat.state())
        self.assertNotIn("accepted_id", self.seat.state()["attempts"][-1])
        self.assertEqual(self.seat.owner.sends, [fixture.PROMPT])


class LostReviewAck(ReviewFixture):
    lose_ack = True

    def test_missing_ack_requires_authorized_queue_receipt_and_matching_rechecks(self):
        self.seat.committed()
        self.assertEqual(self.seat.scan()[0]["status"], "reply_observed")
        state = self.seat.state()
        native = d.continuation._native
        responses = []

        def observe(attempt, operation, **kwargs):
            data = native(attempt, operation, **kwargs)
            if operation.get("queueResponseFor"):
                self.assertEqual(operation["queueResponseFor"], state["review_input"])
                self.assertEqual(operation["reviewId"], state["review_input"])
                self.assertEqual(operation["through"], state["reply_proof"]["through"])
                self.assertNotIn("reviewResult", operation)
                digest = responses.pop(0)
                if digest is not None:
                    data["queueResponseSha256"] = digest
            return data

        def recover(check=lambda: True):
            reply.recover_ack(self.project, self.goal, state, check)

        def start():
            return reply.review_start(self.project, self.goal, state["scope"], self.identity)

        with patch.object(d.continuation, "_native", observe):
            expected = d._sha("actual successful SDK response")
            with self.assertRaises(ValueError):
                recover(lambda: False)
            for digest in (None, "wrong"):
                responses.append(digest)
                with self.assertRaises(ValueError):
                    recover()
            steps = iter([True, False])
            responses.append(expected)
            with self.assertRaises(ValueError):
                recover(lambda: next(steps))
            self.assertEqual(self.seat.state(), state)
            responses.append(expected)
            recover()
            self.assertEqual(state, self.seat.state())
            revision = state["revision"]
            recover()
            self.assertEqual(revision, self.seat.state()["revision"])
            for digest in (None, d._sha("changed SDK response")):
                responses.append(digest)
                with self.assertRaises(ValueError):
                    start()
            responses.append(expected)
            self.assertEqual(start()["send_response_sha256"], expected)
        self.assertFalse(responses)
        self.assertEqual(len((self.seat.cli / "requests").read_text().splitlines()), 1)

    def test_timeline_cannot_replace_an_acknowledgement(self):
        self.seat.committed()
        self.assertEqual(self.seat.scan()[0]["status"], "reply_observed")
        state = self.seat.state()
        self.assertNotIn("review_send_sha256", state)
        with self.assertRaises(ValueError):
            self.outcome()
        for _ in range(2):
            with self.assertRaises(ValueError):
                reply.review_start(self.project, self.goal, state["scope"], self.identity)
            self.held()
        self.assertEqual(len((self.seat.cli / "requests").read_text().splitlines()), 1)


class ReviewAdmission(unittest.TestCase):
    def test_peer_origin_is_refused_before_placement(self):
        owner = fixture.Dispatch()
        owner.setUp()
        self.addCleanup(owner.doCleanups)
        with (
            patch.dict(d.os.environ, PASEO_AGENT_ID="lead"),
            self.assertRaisesRegex(ValueError, "Peer review"),
        ):
            owner.deliver(
                supervise=True, require_watch=True, bind_review=lambda _: self.fail("late")
            )
        self.assertFalse(owner.agents)
        self.assertFalse(owner.sends)


class WithheldReview(ReviewFixture):
    expire_first = True

    def test_proven_expiry_after_release_preserves_the_unsent_reservation(self):
        self.assertEqual(self.native_calls[0], self.native_calls[1])
        self.assertEqual(len(self.seat.owner.agents), 1)
        self.assertEqual(self.seat.owner.sends, [fixture.PROMPT])
        self.observe()
        self.assertEqual(self.state["review_input"], self.first["review_input"])
        self.assertEqual(self.state["review_binding"], self.first["review_binding"])
        self.held()

"""A failed command is distinct from failure of its enclosing native turn."""

import unittest
from copy import deepcopy
from unittest.mock import patch

import test_fleet_reply as base
from kontor_fleet import continuation, dispatch, reply


PARENT = "00000000-0000-4000-8000-000000000041"
PROBE = "00000000-0000-4000-8000-000000000042"
WORK = "00000000-0000-4000-8000-000000000043"


def failure():
    return dict(
        type="tool_call", name="Bash", callId="toolu_probe", status="failed",
        detail=dict(type="shell", command="ls report.json"),
        error=dict(
            type="tool_result", tool_use_id="toolu_probe", is_error=True,
            content="Exit code 1\nqa-rejection.md\nls: report.json: No such file or directory",
        ),
    )


def success():
    return dict(
        type="tool_call", name="Bash", callId="toolu_read", status="completed",
        detail=dict(type="shell", command="ls evidence", output="report.json"), error=None,
    )


class IntermediateTools(unittest.TestCase):
    def setUp(self):
        h = self.host = base.NativeReply()
        h.setUp()
        self.addCleanup(h.doCleanups)
        self.initial = h.state()
        self.state = dict(deepcopy(self.initial), parent_delivery=True)
        self.attempt = self.state["attempts"][-1]
        self.attempt.update(
            provider="claude", ready_id=PROBE, parent_input={"owner": PARENT, "id": WORK}
        )
        h.a["info"].update(ParentAgentId=PARENT, Provider="claude")
        self.labels = h.a["seat"]["labels"].copy()
        h.a["seat"]["labels"].update(
            {"paseo.parent-agent-id": PARENT, "paseo.parent-server-id": "host"}
        )
        self.check = h.inputs[0]["text"]
        h.inputs[0] = base.delivery(PARENT, self.check, PROBE)
        h.inputs[2] = base.delivery(PARENT, base.fixture.PROMPT, WORK)
        self.place = h.owner.placement
        self.enterContext(patch.object(continuation, "snapshot", return_value=("anchor", "work")))

    def tearDown(self):
        self.assertEqual(self.host.owner.sends, [base.fixture.PROMPT])
        self.assertFalse((self.host.cli / "requests").exists())
        self.assertEqual(self.host.state(), self.initial)

    def observe(self, *tools, **kwargs):
        h = self.host
        h.write(*tools, base.answer(), **kwargs)
        self.info, self.rows = dispatch._inspect(
            self.place, self.attempt, self.labels, base.fixture.TITLE, PARENT
        )
        result = dispatch._observe(
            self.state, self.info, self.rows, self.check, self.place, base.fixture.TITLE, lambda: None
        )
        self.assertEqual(result["status"], "reply_candidate")
        self.state["phase"] = "accepted"
        self.event = reply.wait(self.state, self.attempt, self.labels, self.rows, 20)
        self.assertTrue(self.event)

    def supervise(self, event, watched=True):
        return dispatch._supervise(
            self.host.project, dict(goal_id=self.host.goal, brief=base.fixture.TITLE),
            self.place, self.state, self.labels, self.check, self.info, self.rows,
            False, None, lambda proof: None, owner=PARENT, observe=True,
            parent_watched=watched, terminal=event,
        )

    def test_live_turn_and_sealed_readback(self):
        self.observe(failure(), success())
        result = self.supervise(self.event)
        self.assertEqual(result["status"], "reply_observed")
        proof = result["reply_proof"]
        self.assertEqual(proof["intermediate_tools_sha256"], continuation.pool_hash([failure(), success()]))
        self.assertIn("terminal_event_sha256", proof)
        self.assertNotIn("rechecked_sha256", proof)
        self.assertNotIn("terminal_commit_sha256", proof)
        self.state["reply_proof"] = proof
        self.assertEqual(self.supervise(None)["reply_proof"], proof)

    def assert_held(self, event, **kwargs):
        held = self.supervise(event, **kwargs)
        self.assertEqual(held["status"], "history_unconfirmed")
        self.assertNotIn("reply_proof", held)

    def test_only_original_watched_parent_with_real_event(self):
        self.observe(failure(), success())
        self.assert_held(None)
        self.assert_held(self.event, watched=False)
        missing = dict(self.event)
        del missing["intermediate"]
        self.assert_held(missing)
        for field in ("event", "turn", "input", "message", "footer", "intermediate"):
            with self.subTest(field=field):
                self.assert_held(dict(self.event, **{field: "changed"}))
        for field in ("review_binding", "separation_review", "initiator"):
            with self.subTest(field=field), patch.dict(self.state, {field: "bound"}):
                self.assert_held(self.event)
        for field in ("parent_delivery", "watch_rechecks", "watch_intent"):
            with self.subTest(field=field), patch.dict(self.state, {field: False}):
                self.assert_held(self.event)
        with patch.dict(self.state["recovery"], checkout="changed"):
            self.assert_held(self.event)
        with patch.object(continuation, "checkpoint", return_value=True):
            self.assert_held(self.event)

    def test_every_projection_must_bind_the_same_commands(self):
        self.observe(failure(), success())
        proof = self.supervise(self.event)["reply_proof"]
        changed = success()
        changed["detail"]["output"] = "altered"
        self.rows[-2] = changed
        self.assert_held(self.event)
        self.rows[-2] = success()
        self.host.write(failure(), changed, base.answer())
        self.assert_held(self.event)
        self.rows[-2] = changed
        self.assert_held(self.event)
        self.state["reply_proof"] = proof
        self.assert_held(None)

    def test_parallel_success_does_not_prove_continued_execution(self):
        def overlap(doc):
            failed, _, tail = doc["page"]["entries"][-3:]
            failed["seqEnd"] = 6
            failed["sourceSeqRanges"].append(dict(startSeq=6, endSeq=6))
            tail.update(seqStart=7, seqEnd=7, sourceSeqRanges=[dict(startSeq=7, endSeq=7)])
            doc["page"]["window"].update(maxSeq=7, nextSeq=8)

        self.observe(failure(), success(), alter=overlap)
        self.assert_held(self.event)

    def test_unresolved_or_refused_tools(self):
        for calls in (
            [failure()],
            [success(), failure()],
            [dict(failure(), metadata={"denied": True}), success()],
            [dict(failure(), error=dict(failure()["error"], tool_use_id="other")), success()],
            [dict(failure(), error=dict(failure()["error"], content="Exit code 1\nTests failed")), success()],
            [dict(failure(), detail=dict(type="shell", command="ls wrong")), success()],
            [dict(failure(), detail=dict(type="shell", command="false")), success()],
            [failure(), dict(success(), callId="toolu_probe")],
            [failure(), dict(success(), status="running")],
            [failure(), dict(success(), error={"message": "Permission denied"})],
        ):
            with self.subTest(end=calls[-1]["status"]):
                self.observe(*calls)
                self.assert_held(self.event)
        for reason in ("permission denied", "user rejected", "canceled", "interrupted", "timed out", "…[truncated 40]"):
            with self.subTest(reason=reason):
                first = failure()
                error = first["error"]
                error["content"] = error["content"].replace("qa-rejection.md", reason)
                self.observe(first, success())
                self.assert_held(self.event)

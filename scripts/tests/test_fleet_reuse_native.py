"""An idle native seat can accept a new goal only on its last proven turn."""

import json
import os
import shutil
import unittest
from copy import deepcopy
from unittest.mock import patch

import test_fleet_native_handoff as fixture
from kontor_fleet import dispatch as d


NEXT = "7ce41266-e16e-4a34-9123-201c64341209"
LABELS = dict(role="qa", operation="original")
METRICS = [dict(label="Time", value="1s")]


@unittest.skipUnless(shutil.which("node"), "needs Node for the qualified client bridge")
class ReuseNative(unittest.TestCase):
    def setUp(self):
        self.cli = fixture.fake_cli(self)
        os.environ.pop("PASEO_AGENT_ID", None)
        self.requests = self.cli / "requests"
        self.lose_ack = False
        self.agent = dict(
            id="agent", title="Task", cwd="/work", workspaceId="w", labels=LABELS,
            provider="codex", model="source", currentModeId="mode", thinkingOptionId="xhigh",
            status="idle", waitingOn=0, pendingPermissions=[],
            runtimeInfo=dict(sessionId="session", provider="codex", model="source"),
            persistence=dict(sessionId="session", provider="codex"),
        )
        self.entries = []
        self.page = dict(
            agent=deepcopy(self.agent), agentId="agent", epoch="epoch", activeSegmentStartSeq=0,
            entries=self.entries, projection="projected", direction="tail", retirements=[],
            error=None, reset=False, gap=False, staleCursor=False, hasOlder=False, hasNewer=False,
        )
        self.add("probe", "user_message", messageId="probe", text="Placement")
        self.finish("probe", "ready", "READY")
        self.add("previous", "user_message", messageId="old", text="Verify")
        self.add("previous", "tool_call", name="Read", status="completed")
        self.finish("previous", "done", "Verified")
        self.session = d.guidance._hash(["host", "agent", "session", "epoch", 0])
        self.prior = dict(
            input_id="old", input_sha256=d._sha("Verify"), message_id="done",
            result_sha256=d._sha("Verified"), turn_id="previous", first=3,
            through=5, session_sha256=self.session, terminal_footer_sha256=d.guidance._hash(METRICS),
        )
        self.common = dict(predecessor=self.prior, nextInput=NEXT, labels=LABELS)
        self.send = dict(
            **self.common, step="resume", messageId=NEXT, text="Recheck", priorInput="old",
            seq=5, session=self.session, error=None, expiry=4102444800000, last=d._sha("Verified"),
            workspace="w", cwd="/work", title="Task",
            source=dict(provider="codex", model="source", mode="mode", effort="xhigh"),
        )
        self.reply = dict(
            **self.common, step="reply", ready=5,
            inputs=[["old", d._sha("Verify")], [NEXT, d._sha("Recheck")]],
        )

    def add(self, turn, kind, **item):
        seq = len(self.entries) + 1
        self.entries.append(dict(
            item=dict(type=kind, **item), turnId=turn, provider=self.agent["provider"],
            seqStart=seq, seqEnd=seq, sourceSeqRanges=[dict(startSeq=seq, endSeq=seq)],
        ))
        self.page["window"] = dict(minSeq=1, maxSeq=seq, nextSeq=seq + 1)

    def finish(self, turn, message, text):
        self.add(turn, "assistant_message", messageId=message, text=text)
        self.entries[-1]["turnMetrics"] = deepcopy(METRICS)

    def answered(self):
        self.add("next", "user_message", messageId=NEXT, clientMessageId=NEXT, text="Recheck")
        self.finish("next", "result", "Done")

    def write(self):
        (self.cli / "page.json").write_text(json.dumps(dict(
            agent=self.agent, page=self.page, queue=[], loseAck=self.lose_ack,
        )))

    def call(self, operation, reserve=None):
        self.write()
        return d.continuation._native({"agent_id": "agent"}, operation, reserve=reserve)

    def test_lost_ack_once_and_read_back_same_session(self):
        self.lose_ack = True
        self.call(self.send, lambda: (self.cli / "reserved").touch())
        self.answered()
        for _ in range(2):
            proof = self.call(self.reply)
            self.assertEqual((proof["input"], proof["first"], proof["seq"]), (NEXT, 6, 7))
            self.assertEqual((proof["session"], proof["turn"]), (self.session, "next"))
        self.assertEqual(json.loads(self.requests.read_text()), dict(
            id="agent", text="Recheck", reserved=True,
            options=dict(messageId=NEXT, activeTurnBehavior="queue"),
        ))

    def test_invalid_prior_refused_before_reserving(self):
        for key, value in (
            ("input_sha256", d._sha("other")), ("message_id", "other"),
            ("first", 1), ("through", 4), ("turn_id", "other"),
            ("input_id", "probe"), ("session_sha256", d._sha("session")),
            ("result_sha256", d._sha("Done")), ("terminal_footer_sha256", d._sha("other")),
        ):
            with self.subTest(key=key), self.assertRaises(ValueError):
                self.call(dict(self.send, predecessor={**self.prior, key: value}), self.fail)
        self.assertFalse(self.requests.exists())

    def test_existing_reserved_input_never_queues_again(self):
        self.entries[0]["item"]["clientMessageId"] = NEXT
        with self.assertRaises(ValueError):
            self.call(self.send, self.fail)
        self.assertFalse(self.requests.exists())

    def test_mutation_between_reservation_and_release_withholds(self):
        def reserve():
            self.page["agent"]["labels"]["role"] = "other"
            self.write()

        self.assertEqual(self.call(self.send, reserve), {"withheld": True})
        self.assertFalse(self.requests.exists())

    def test_reused_goal_requires_exact_boundary_and_unique_inputs(self):
        self.answered()
        rows = self.entries
        for record, update in (
            (self.page, dict(hasOlder=True)), (self.page, dict(retirements=[{}])),
            (self.page, dict(epoch="other")), (self.page["agent"], dict(status="running")),
            (self.agent["persistence"], dict(sessionId="other")),
            (rows[0]["item"], dict(messageId=NEXT)), (rows[1], dict(turnId="next")),
            (rows[2]["item"], dict(text="Changed")), (rows[3], dict(rejected=True)),
            (rows[3]["sourceSeqRanges"][0], dict(startSeq=3)), (rows[4], dict(turnId="other")),
            (rows[3]["item"], dict(callId="paseo-system:" + NEXT)),
            (rows[3]["item"], dict(name="agent_message")),
            (rows[4]["item"], dict(messageId=None)), (rows[5]["item"], dict(messageId=None)),
            (rows[4]["item"], dict(text="Changed")), (rows[5]["item"], dict(clientMessageId="other")),
            (rows[5]["item"], dict(clientMessageId=None)), (rows[5], dict(seqStart=7)),
            (rows[5], dict(turnId="previous")), (self.reply, dict(reviewId=NEXT)),
            (self.reply, dict(window="prefix")), (self.reply, dict(following=["x", "y"])),
            (self.reply, dict(nextInput="other")), (self.reply, dict(predecessor=None)),
        ):
            with self.subTest(update=update), patch.dict(record, update), self.assertRaises(ValueError):
                self.call(self.reply)
        self.assertFalse(self.requests.exists())

    def test_later_resume_keeps_the_first_new_input_bound(self):
        self.answered()
        self.add("resume", "user_message", messageId="continued", text="Resume")
        self.finish("resume", "finished", "Result")
        self.reply["inputs"].append(["continued", d._sha("Resume")])
        self.assertEqual(self.call(self.reply)["turn"], "resume")
        self.entries[5]["item"].update(messageId="wrong")
        with self.assertRaises(ValueError):
            self.call(self.reply)

    def test_peer_cannot_initiate_a_reused_input(self):
        with patch.dict(os.environ, PASEO_AGENT_ID="peer"), self.assertRaises(ValueError):
            self.call(self.send, self.fail)
        self.assertFalse(self.requests.exists())

    def test_switched_reply_rechecks_source_session_at_boundary(self):
        self.answered()
        self.add(None, "provider_switch", fromSessionId="session", fromProvider="codex",
                 toProvider="claude", toSessionId="destination")
        self.page["activeSegmentStartSeq"] = 8
        for agent in (self.agent, self.page["agent"]):
            agent.update(provider="claude", model="alternate")
            agent["runtimeInfo"].update(provider="claude", sessionId="destination", model="alternate")
            agent["persistence"].update(provider="claude", sessionId="destination")
        self.add("switch", "user_message", messageId="moved", text="Handoff")
        self.finish("switch", "finished", "Result")
        self.reply["inputs"].append(["moved", d._sha("Handoff")])
        proof = self.call(self.reply)
        self.assertEqual(proof["session"], d.guidance._hash(["host", "agent", "destination", "epoch", 8]))
        for update in (dict(fromSessionId="other"), dict(toSessionId="other")):
            with self.subTest(update=update), patch.dict(self.entries[7]["item"], update):
                with self.assertRaises(ValueError):
                    self.call(self.reply)

    def test_prior_commit_and_client_identity_cannot_disappear(self):
        first, _, last = self.entries[2:]
        first["item"]["clientMessageId"] = "old"
        commit = d.guidance._hash([
            "paseo.completed-turn.v1", "agent", "epoch", 0, "session", "codex", "source",
            "previous", 3, "old", "old", "Verify", self.prior["input_sha256"],
            5, 5, "done", "Verified", [["Time", "1s", None]],
        ])
        last["turnCompletionSha256"] = self.prior["terminal_commit_sha256"] = commit
        for target, key, value in (
            (last, "turnCompletionSha256", None),
            (last, "turnCompletionSha256", d._sha("different")),
            (first["item"], "clientMessageId", None),
        ):
            with self.subTest(key=key, value=value), patch.dict(target):
                if value is None:
                    del target[key]
                else:
                    target[key] = value
                with self.assertRaises(ValueError):
                    self.call(self.send, self.fail)
        self.assertFalse(self.requests.exists())
        self.answered()
        self.assertEqual(self.call(self.reply)["turn"], "next")
        del last["turnCompletionSha256"]
        with self.assertRaises(ValueError):
            self.call(self.reply)

    def test_unfinished_tool_or_parent_change_prevents_reservation(self):
        for target, update in (
            (self.entries[3]["item"], dict(status="running")),
            (self.entries[3]["item"], dict(status="failed")),
            (self.agent, dict(parentAgentId="parent")),
            (self.page["agent"], dict(parentAgentId="parent")),
        ):
            with self.subTest(update=update), patch.dict(target, update), self.assertRaises(ValueError):
                self.call(self.send, self.fail)
        self.assertFalse(self.requests.exists())

        def reserve():
            self.agent["parentAgentId"] = "parent"
            self.write()

        self.assertEqual(self.call(self.send, reserve), {"withheld": True})
        self.assertFalse(self.requests.exists())

    def test_repaired_predecessor_requires_identical_rechecked_tools(self):
        self.entries.pop()
        shell = dict(type="shell", cwd="/work", command="python3 -I -B check.py")
        self.entries[3]["item"].update(
            name="shell", callId="fail", status="failed", detail=dict(shell, exitCode=1),
            error={"message": "Command exited with code 1"},
        )
        self.add("previous", "tool_call", name="shell", callId="pass", status="completed",
                 detail=dict(shell, exitCode=0))
        self.finish("previous", "done", "Verified")
        self.prior["rechecked_sha256"] = d.reply._rechecked_tools(
            [e["item"] for e in self.entries], "/work"
        )
        self.prior["through"] = self.reply["ready"] = self.send["seq"] = 6
        self.answered()
        self.assertEqual(self.call(self.reply)["turn"], "next")
        for target, update in (
            (self.entries[4]["item"], dict(callId="replaced")),
            (self.entries[4]["item"], dict(status="running")),
            (self.prior, dict(rechecked_sha256=None)),
        ):
            with self.subTest(update=update), patch.dict(target, update), self.assertRaises(ValueError):
                self.call(self.reply)

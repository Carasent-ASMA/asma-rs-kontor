"""The two sides of a correction must agree on a compacted readiness turn."""

import json
import os
import unittest
from copy import deepcopy
from unittest.mock import Mock, patch

import test_fleet_delivery as leases
from kontor_fleet import delegation, dispatch, guidance


class CompactedReadiness(unittest.TestCase):
    """Exercise the native and CLI projections of a single funded reservation."""

    def setUp(self):
        case = self.case = leases.DeliveryTests()
        case.setUp()
        self.addCleanup(case.doCleanups)
        h = self.h = case.h
        h.world.grant = "b" * 64
        case.grant = leases.authorize(
            h, case.job, case.place, limits=dict(financial=[2, 0, 1], compute=[2, 0, 1])
        )
        _, job, place = case.prepare_correction()
        self.files = job, place
        self.seat = h.world.agents[case.worker]

    def command(self, observe=False):
        h = self.h
        if not observe:
            return h.deliver(*self.files)
        return dispatch.dispatch(
            h.root, h.host, leases.fixture.BINDING_SWE, *self.files, (), (),
            lambda *_: None, observe=True,
        )

    def interrupt(self, *, sent=False):
        target, name = (dispatch.reply, "send") if sent else (dispatch, "_send_ready")
        issue = getattr(target, name)

        def lost(*args, **kwargs):
            issue(*args, **kwargs)
            self.h.world.process_requests()
            raise RuntimeError("reply interrupted")

        with patch.object(target, name, lost):
            with self.assertRaisesRegex(RuntimeError, "reply interrupted"):
                self.command()
        self.saved = self.h.state("fix")
        self.assertEqual(self.saved["phase"], "sending" if sent else "placing")
        self.assertEqual(self.case.charges(), 2)
        entries = self.seat["entries"]
        self.index, = (
            i + 1 for i, e in enumerate(entries)
            if e["item"].get("callId") == "paseo-agent-message:" + self.saved["correction_message_id"]
        )
        self.assertEqual(entries[self.index]["item"]["text"], "READY")
        self.tail = deepcopy(entries[self.index:])

    def project(self, *metadata):
        entries = self.seat["entries"]
        del entries[self.index:]
        for item in metadata:
            self.h.world.add_entry(self.seat, item, self.tail[0]["turnId"])
        for entry in self.tail:
            self.h.world.add_entry(self.seat, entry["item"], entry["turnId"])
        self.h.world.write()

    def observe(self, status):
        file = guidance._state_file(self.h.project, create=False)
        before = file.read_bytes(), self.h.world.requests()
        self.assertEqual(self.command(observe=True)["status"], status)
        self.assertEqual((file.read_bytes(), self.h.world.requests()), before)

    def accept(self):
        watcher = Mock()
        watcher.registration.return_value = self.h.world.grant
        with patch.dict(os.environ, PASEO_AGENT_ID=self.case.worker):
            return delegation.accept(self.h.root, "fix", watcher)

    def check_retry(self, sent, *metadata, restart=False):
        self.interrupt(sent=sent)
        self.project(*metadata)
        if restart:
            self.case.now += 301
        for _ in range(2):
            self.observe("accepted" if sent else "ready")
        for _ in range(2):
            self.assertEqual(self.command()["status"], "accepted")
        self.h.world.process_requests()
        state = self.h.state("fix")
        if restart:
            self.assertGreater(state["delivery"]["generation"], self.saved["delivery"]["generation"])
        self.assertEqual(self.case.charges(), 2)
        self.assertEqual(state["delivery"]["effect"], self.saved["delivery"]["effect"])
        self.assertEqual(len(state["attempts"]), 1)
        attempt = state["attempts"][0]
        self.assertEqual(attempt["ready_id"], self.saved["correction_message_id"])
        self.assertEqual(attempt["accepted_id"], self.saved["correction_order_message_id"])
        self.assertEqual(len(self.h.world.requests()), 3)
        self.assertEqual(self.accept()["assignment_id"], attempt["assignment_id"])

    def test_completed_checkpoint(self):
        # Restart the owner after the short lease has elapsed.
        self.check_retry(False, dict(type="compaction", status="completed"), restart=True)

    def test_loading_then_completed(self):
        self.check_retry(False, dict(type="compaction", status="loading"),
                         dict(type="compaction", status="completed"))
        self.seat["entries"][self.index]["turnId"] = "different"
        self.h.world.write()
        with self.assertRaises(ValueError):
            self.accept()

    def test_lost_order_return(self):
        self.check_retry(True, dict(type="compaction", status="loading"),
                         dict(type="compaction", status="completed"))

    def test_observation_rejects_ambiguous_compaction_and_closed_worker(self):
        self.interrupt()
        checkpoint = dict(type="compaction", status="completed")
        for items in (
            [dict(type="compaction", status="loading")],
            [checkpoint, checkpoint],
            [checkpoint, dict(type="tool_call", name="other", status="completed")],
            [checkpoint, dict(type="assistant_message", text="READY")],
            [dict(checkpoint, error="interrupted")],
        ):
            with self.subTest(items=items):
                self.project(*items)
                with self.assertRaises(ValueError):
                    self.command(observe=True)
        for changes in (
            dict(provider="other"), dict(turnId="other"), dict(rejected=True),
            dict(sourceSeqRanges=[]), dict(seqStart=0),
        ):
            with self.subTest(changes=changes):
                self.project(checkpoint)
                self.seat["entries"][self.index].update(changes)
                self.h.world.write()
                with self.assertRaises(ValueError):
                    self.command(observe=True)
        self.assertEqual(self.h.state("fix"), self.saved)
        self.project(checkpoint)
        self.observe("ready")
        self.h.world.close_worker(self.case.worker)
        self.h.world.write()
        for _ in range(2):
            with self.assertRaises(ValueError):
                self.command()
        self.assertEqual(self.case.charges(), 2)
        self.assertEqual(len(self.h.world.requests()), 2)
        self.assertEqual(set(self.h.world.agents), {self.case.worker})

    def test_revoked_after_compacted_readiness(self):
        self.interrupt()
        self.project(dict(type="compaction", status="completed"))
        self.observe("ready")
        grant = self.case.grant
        grant.write_text(json.dumps(dict(json.loads(grant.read_text()), status="revoked")))
        for _ in range(2):
            with self.assertRaisesRegex(ValueError, "revoked"):
                self.command()
            with self.assertRaises(ValueError):
                self.accept()
        self.assertEqual(self.case.charges(), 2)
        self.assertEqual(len(self.h.world.requests()), 2)


class ReleasedReadiness(unittest.TestCase):
    def setUp(self):
        h = self.h = leases.fixture.SupervisedCorrectionTests()
        h.setUp()
        self.addCleanup(h.doCleanups)

    def compact(self, executor):
        h = self.h
        worker = h.world.agents[executor]
        ready = worker["entries"].pop()
        self.assertEqual(ready["item"]["text"], "READY")
        h.world.add_entry(worker, dict(type="compaction", status="completed"), ready["turnId"])
        h.world.add_entry(worker, ready["item"], ready["turnId"])
        h.world.write()

    def test_closed_after_settled_unsent_compacted_probe(self):
        # Only a new authorization after a failed, proven-unsent reservation.
        h = self.h
        record = h.record

        def after_ready(goal, **fields):
            self.compact(fields["executor"])
            return record(goal, **fields)

        with patch.object(h, "record", side_effect=after_ready):
            h.retry_unsent(True, close=True)
        self.assertEqual(len(h.world.requests()), 3)

    def test_compacted_ready_retains_native_cursor_for_final_reply(self):
        h = self.h
        case = h.make_native_case(hints=())
        send = dispatch._send_ready

        def checkpoint(*args, **kwargs):
            result = send(*args, **kwargs)
            h.world.process_requests()
            self.compact(case["worker"])
            return result

        with patch.object(dispatch, "_send_ready", checkpoint):
            self.assertEqual(h.deliver(case["assignment"], case["placement"])["status"], "accepted")
        h.assert_final_reply(case)

    def test_replacement_retry_is_bound_to_original_authorized_seat(self):
        h = self.h
        deliver, send = h.deliver, dispatch._send_ready

        def interrupt(*args, **kwargs):
            send(*args, **kwargs)
            h.world.process_requests()
            worker, = [k for k, seat in h.world.agents.items() if seat["messages"]]
            self.compact(worker)
            raise RuntimeError("interrupted after readiness")

        def recover(*args, **kwargs):
            with patch.object(dispatch, "_send_ready", interrupt):
                with self.assertRaisesRegex(RuntimeError, "interrupted after readiness"):
                    deliver(*args, **kwargs)
            return deliver(*args, **kwargs)

        with patch.object(h, "deliver", recover):
            h.auto_builder("idle")
        self.assertEqual(len(h.world.requests()), 2)

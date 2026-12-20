"""Exercise owner notifications in the same ledger as the watched assignment."""

import json
import unittest
from contextlib import nullcontext
from copy import deepcopy
from types import SimpleNamespace
from unittest.mock import patch

import test_fleet_reply as fixture
from test_fleet_dispatch import PROMPT
from kontor_fleet import dispatch as d, review, supervision, watcher


class OwnerNotice(fixture.ReviewFixture):
    def setUp(self):
        self.token = d._sha("standing authorization for the review owner")
        self.recipient = dict(native_id="lead", session_id="s0")
        self.calls = []
        self.effects = []
        self.offers = []
        self.observed = False
        self.before = lambda: None
        self.after = lambda: dict(send_response_sha256=d._sha("matched queue response"))
        super().setUp()
        self.observe()
        self.bridge = d.continuation._native

    def review_target(self, event):
        self.calls.append(deepcopy(event))
        return self.recipient, self.token

    def transport(self, attempt, operation=None, *, reserve=None):
        if not operation or operation.get("step") != "owner-notice":
            return self.bridge(attempt, operation, reserve=reserve)
        self.assertEqual(attempt, dict(agent_id="lead"))
        self.assertEqual(operation["session"], "s0")
        self.assertNotIn(fixture.ANSWER, operation["text"])
        self.assertIn(self.start["assignment_sha256"], operation["text"])
        if reserve is None:
            self.assertEqual(operation, self.offers[-1])
            return {"observed": self.observed}
        self.offers.append(deepcopy(operation))
        confirm = reserve()
        self.assertEqual(self.seat.state()["review_notice"]["message_id"], operation["messageId"])
        self.before()
        try:
            release = confirm()
            if release:
                release()
        except ValueError:
            return {"withheld": True}
        self.effects.append(deepcopy(operation))
        return self.after()

    def sweep(self, *, grant=None, lookup=None):
        with patch.object(d.continuation, "_native", self.transport):
            result = supervision.sweep(
                self.seat.owner.root,
                lambda *_: None,
                lambda: None,
                watch_grant=grant or (lambda *_: self.seat.grant),
                review_target=lookup or self.review_target,
            )
        self.assertEqual(self.seat.owner.sends, [PROMPT])
        return [row["status"] for row in result]

    def checkpoint(self, reviewed, audit):
        helper = SimpleNamespace(
            locked=lambda _: nullcontext(1),
            current=lambda _: (
                dict(
                    owner=self.recipient,
                    epic=self.binding["epic"],
                    status="active",
                    bindings=dict(plan="plan", profile="profile"),
                ),
                "revision",
            ),
            source_bindings=lambda a, b: dict(plan=a, profile=b),
            read_direct_review=lambda *_: reviewed,
            read_review_disposition=lambda *_: audit,
            review_object=lambda _, kind, key: {
                "association": self.start,
                "evidence": self.archived,
            }[kind],
        )
        return review.Checkpoint(
            helper,
            self.seat.owner.root,
            self.recipient,
            lambda purpose, ref: d._sha(purpose + ref["goal_id"]),
        )

    def test_receipt_must_match_original_seal_even_on_second_read(self):
        audit = self.disposition(self.receive())
        record = dict(
            assignment=self.binding,
            association=self.association,
            evidence=audit["return_evidence_sha256"],
        )
        reviewed = SimpleNamespace(
            phase="received", record=record, handoff=self.archived, receipt=audit["receipt_sha256"]
        )
        cp = self.checkpoint(reviewed, audit)

        def retry():
            with patch.object(review.Checkpoint, "_run", return_value={"digest": "revision"}):
                return cp.receive(self.project, self.goal, watch_grant=lambda *_: self.seat.grant)

        self.assertEqual(retry()["receipt_sha256"], reviewed.receipt)
        reviewed.handoff = dict(self.archived, message_id="another")
        with self.assertRaises(ValueError):
            retry()
        reviewed.handoff = self.archived
        record.update(association=d._sha("another"))
        with self.assertRaises(ValueError):
            retry()

    def test_over_limit_live_or_archived_result_never_stages_the_association(self):
        audit = self.disposition(self.receive())
        pending = SimpleNamespace(
            phase="awaiting_association", record=dict(assignment=self.binding)
        )
        cp = self.checkpoint(pending, audit)

        def bounded(document, limit):
            data = (json.dumps(document, sort_keys=True, separators=(",", ":")) + "\n").encode()
            if len(data) > limit:
                raise ValueError("oversized owner packet")
            return data

        cp.helper.encoded = bounded
        cp.helper.MAX_SOURCE_BYTES = len(bounded(self.archived, 100000)) - 1
        cp.helper.review_receipt = lambda *args: audit["receipt_sha256"]
        with (
            patch.object(review.Checkpoint, "_run", return_value={"digest": "revision"}),
            patch.object(review.Checkpoint, "_commit", side_effect=AssertionError("partial write")),
        ):
            with self.assertRaisesRegex(ValueError, "oversized owner packet"):
                cp.receive(self.project, self.goal, watch_grant=lambda *_: self.seat.grant)
            self.assertTrue(watcher.pending(self.project))
            supervision.retire(self.project, self.goal)
            with self.assertRaisesRegex(ValueError, "oversized owner packet"):
                cp.receive_retired(self.project, self.goal, read_result=lambda: fixture.ANSWER)
        self.assertEqual(pending.phase, "awaiting_association")
        self.assertEqual(self.seat.owner.sends, [PROMPT])

    def test_withdrawn_before_receipt_uses_the_original_verified_archive(self):
        audit = self.disposition(self.receive())
        review_state = SimpleNamespace(
            phase="awaiting_association", record=dict(assignment=self.binding)
        )
        cp = self.checkpoint(review_state, audit)
        calls = []
        actions = []

        def permit(purpose, query):
            actions.append(purpose)
            self.assertEqual(query["assignment_id"], self.identity)
            self.assertEqual(query["review"]["assignment_sha256"], self.hash(self.binding))
            return self.token

        cp = review.Checkpoint(cp.helper, cp.folder, cp.owner, permit)
        cp.helper.review_receipt = lambda *args: audit["receipt_sha256"]
        cp.helper.encoded = lambda *_: b"checked"
        cp.helper.MAX_SOURCE_BYTES = 100000

        def settle(check, snap, assignment, kind, key, data, *args):
            check()
            calls.append(kind)
            if kind == "start":
                self.assertEqual(data, self.start)
                review_state.phase = "waiting"
                review_state.record["association"] = self.association
            else:
                self.assertEqual(data, self.archived)
                review_state.phase = "received"
                review_state.handoff = data
                review_state.record["evidence"] = self.hash(data)
                review_state.receipt = audit["receipt_sha256"]
            return snap

        def recover(source=lambda: fixture.ANSWER):
            return cp.receive_retired(self.project, self.goal, read_result=source)

        with (
            patch.object(review.Checkpoint, "_run", return_value={"digest": "revision"}),
            patch.object(review.Checkpoint, "_commit", side_effect=settle),
            patch.object(
                d, "_dispatch", side_effect=AssertionError("no supervisor or provider access")
            ),
        ):
            with self.assertRaises(ValueError):
                recover()
            supervision.retire(self.project, self.goal)
            with self.assertRaises(ValueError):
                recover(lambda: "a different answer")
            self.assertFalse(calls)
            with supervision.owner(self.project, self.goal) as held:
                self.assertTrue(held)
                with self.assertRaises(ValueError):
                    recover()
            self.assertTrue(self.outcome())

            # A crash after the association must resume only the missing return.
            def interrupt(*args):
                settle(*args)
                raise SystemExit()

            with patch.object(review.Checkpoint, "_commit", side_effect=interrupt):
                with self.assertRaises(SystemExit):
                    recover()
            self.assertEqual(review_state.phase, "waiting")
            first = recover()
            self.assertEqual(first, recover(self.fail))
            self.assertEqual(first["receipt_sha256"], audit["receipt_sha256"])
            self.assertFalse(first["delivery_effects_allowed"])
            self.assertEqual(calls, ["start", "return"])
            self.assertEqual(set(actions), {"receive_retired"})
            self.assertNotIn("review_disposition", self.seat.state())
            self.assertFalse(watcher.pending(self.project))
            review_state.phase = "disposed"
            self.assertTrue(cp.confirm_retired(self.project, self.goal)["recorded"])
        self.assertEqual(self.seat.owner.sends, [PROMPT])

    def test_withdrawal_requires_distinct_authority_for_an_archived_decision(self):
        audit = self.disposition(self.receive())
        cp = self.checkpoint(
            SimpleNamespace(phase="disposed", record=dict(assignment=self.binding)), audit
        )
        with self.assertRaises(ValueError):
            cp.confirm_retired(self.project, self.goal)
        supervision.retire(self.project, self.goal)

        def authorize(purpose, request):
            self.assertEqual(purpose, "confirm_retired")
            self.assertEqual(
                request["review"]["assignment_sha256"], self.start["assignment_sha256"]
            )
            return self.token

        from dataclasses import replace

        denied = replace(cp, authorize=lambda *_: None)
        with self.assertRaises(ValueError):
            denied.confirm_retired(self.project, self.goal)
        with self.assertRaises(ValueError):
            self.confirm(audit)
        approved = replace(cp, authorize=authorize)
        with patch.object(
            review.Checkpoint, "_run", side_effect=AssertionError("no owner operation")
        ):
            self.assertTrue(approved.confirm_retired(self.project, self.goal)["recorded"])
            self.assertFalse(approved.confirm_retired(self.project, self.goal)["recorded"])
        self.assertFalse(watcher.pending(self.project))
        self.assertEqual(self.seat.state()["review_disposition"], self.hash(audit))
        self.assertEqual(self.seat.state()["retired_confirmation_grant"], self.token)
        self.assertFalse(self.effects)

    def test_decision_recheck_after_retirement_is_passive(self):
        audit = self.disposition(self.receive())
        self.assertTrue(self.outcome())
        self.assertTrue(self.confirm(audit)["recorded"])
        self.assertEqual(self.sweep(), [])
        self.assertFalse(watcher.pending(self.project))
        previous = self.seat.state()
        cp = self.checkpoint(
            SimpleNamespace(phase="disposed", record=dict(assignment=self.binding)), audit
        )
        with patch.object(
            review.Checkpoint, "_run", side_effect=AssertionError("no owner publication")
        ):
            result = cp.receive(
                self.project, self.goal, watch_grant=lambda *_: self.fail("no new watch")
            )
            self.assertEqual(
                result,
                dict(
                    phase="disposed",
                    recorded=False,
                    disposition_sha256=previous["review_disposition"],
                ),
            )
            audit["disposition"]["next_disposition"] = "changed"
            with self.assertRaises(ValueError):
                cp.receive(
                    self.project, self.goal, watch_grant=lambda *_: self.fail("no new watch")
                )
        self.assertEqual(previous, self.seat.state())
        self.assertFalse(watcher.pending(self.project))

    def test_recover_goal_only_from_original_registered_notice(self):
        self.assertEqual(self.sweep(), ["review_notice_queued"])
        state = self.seat.state()
        event = state["review_notice"]["event"]
        self.assertIn(event, self.effects[0]["text"])
        cp = self.checkpoint(None, None)

        def grant(*_):
            return self.seat.grant

        with patch.object(review.Checkpoint, "receive") as receive:
            with self.assertRaises(ValueError):
                cp.receive_notice(self.project, d._sha("other"), watch_grant=grant)
            with self.assertRaisesRegex(ValueError, "^Cannot resolve review notice[.]$"):
                cp.receive_notice(d._sha("foreign-project"), event, watch_grant=grant)
            receive.assert_not_called()
            cp.receive_notice(self.project, event, watch_grant=grant)
            receive.assert_called_once_with(self.project, self.goal, watch_grant=grant)
            supervision.retire(self.project, self.goal)
            with self.assertRaises(ValueError):
                cp.receive_notice(self.project, event, watch_grant=grant)
            self.assertEqual(receive.call_count, 1)

    def test_checkpoint_assignment_recovers_without_notice_or_goal(self):
        audit = self.disposition(self.receive())
        self.assertTrue(self.outcome())
        self.assertEqual(self.sweep(), ["review_notice_queued"])
        record = dict(
            assignment=self.binding,
            association=self.association,
            evidence=audit["return_evidence_sha256"],
        )
        reviewed = SimpleNamespace(
            phase="received", record=record, handoff=self.archived, receipt=audit["receipt_sha256"]
        )
        cp = self.checkpoint(reviewed, audit)

        def resume(key=self.start["assignment_sha256"], *, grant=None):
            with patch.object(review.Checkpoint, "_run", return_value={"digest": "revision"}):
                return cp.receive_assignment(
                    self.project, key, watch_grant=grant or (lambda *_: self.seat.grant)
                )

        with self.assertRaises(ValueError):
            resume(d._sha("unrelated"))
        with self.assertRaises(ValueError):
            resume(grant=lambda *_: None)
        before = self.seat.state()
        self.assertEqual(resume()["receipt_sha256"], reviewed.receipt)
        self.assertEqual(before, self.seat.state())
        self.assertTrue(self.confirm(audit)["recorded"])
        self.assertEqual(self.sweep(), [])
        with self.assertRaises(ValueError):
            resume()
        self.assertEqual(len(self.effects), 1)

    def test_advisory_outcome_cannot_hide_pending_notification(self):
        self.assertTrue(self.outcome())
        self.assertEqual(self.sweep(), ["review_notice_queued"])
        self.assertEqual(len(self.effects), 1)
        self.assertEqual(self.calls[-1]["assignment_id"], self.identity)
        self.assertEqual(self.calls[-1]["scope"], self.state["scope"])
        self.assertEqual(self.calls[-1]["review"]["operation"], "qa-01")
        self.assertEqual(self.calls[-1]["review"]["assignment_sha256"], self.hash(self.binding))
        before = len(self.calls)
        self.assertEqual(self.sweep(), [])
        self.assertEqual(len(self.calls), before)
        self.assertTrue(watcher.pending(self.project))
        self.assertTrue(self.confirm(self.disposition(self.receive()))["recorded"])
        self.assertEqual(self.sweep(), [])
        self.assertFalse(watcher.pending(self.project))
        self.assertEqual(len(self.effects), 1)

    def test_crash_after_send_does_not_replay(self):
        def crash():
            raise SystemExit()

        self.after = crash
        with self.assertRaises(SystemExit):
            self.sweep()
        self.assertEqual(self.sweep(), ["review_notice_unconfirmed"])
        self.observed = True
        self.assertEqual(self.sweep(), ["review_notice_observed"])
        self.assertEqual(self.sweep(), [])
        self.assertEqual(len(self.effects), 1)
        self.assertEqual(self.seat.state()["review_notice"]["status"], "observed")
        self.assertNotIn("review_disposition", self.seat.state())

    def test_late_ack_cannot_transfer_the_delivery(self):
        self.after = lambda: {}
        self.assertEqual(self.sweep(), ["review_notice_unconfirmed"])
        self.recipient["session_id"] = "different"
        self.observed = True
        self.assertEqual(self.sweep(), ["held"])
        self.assertEqual(self.seat.state()["review_notice"]["status"], "reserved")
        self.assertEqual(len(self.offers), 1)

    def test_token_and_owner_revalidated_at_release(self):
        original = self.token
        self.before = lambda: setattr(self, "token", d._sha("new grant"))
        self.assertEqual(self.sweep(), ["review_notice_deferred"])
        self.assertNotIn("review_notice", self.seat.state())
        self.assertFalse(self.effects)
        self.assertEqual(self.sweep(), ["held"])
        self.token = original
        self.before = lambda: self.recipient.update(native_id="different")
        self.assertEqual(self.sweep(), ["review_notice_deferred"])
        self.assertFalse(self.effects)
        self.recipient.update(native_id="lead")
        self.before = lambda: None
        self.assertEqual(self.sweep(), ["review_notice_queued"])
        self.assertEqual(len(self.effects), 1)

    def test_withdrawn_native_commit_blocks_notification(self):
        self.before = lambda: self.seat.committed(
            alter=lambda doc: doc["page"]["entries"][-1].pop("turnCompletionSha256")
        )
        self.assertEqual(self.sweep(), ["review_notice_deferred"])
        self.assertFalse(self.effects)
        self.assertNotIn("review_notice", self.seat.state())

    def test_concurrent_disposition_before_notice(self):
        audit = self.disposition(self.receive())
        self.before = lambda: self.confirm(audit)
        self.assertEqual(self.sweep(), ["held"])
        self.assertIn("review_disposition", self.seat.state())
        self.assertEqual(self.sweep(), [])
        self.assertFalse(self.effects)

    def test_stopped_scan_after_reservation_defers_to_owner_without_rescanning(self):
        def slow(attempt, operation=None, *, reserve=None):
            if operation and operation.get("step") == "owner-notice":
                reserve()
                return dict(scan_timeout=True)
            return self.bridge(attempt, operation, reserve=reserve)

        self.transport = slow
        self.assertEqual(self.sweep(), ["review_owner_pull"])
        before = self.seat.state()
        self.assertEqual(before["review_notice"]["status"], "pull_only")
        self.assertEqual(self.sweep(), [])
        self.assertEqual(self.seat.state(), before)
        self.assertFalse(self.effects)

    def test_history_cap_defers_to_owner_without_rescanning(self):
        original = self.transport

        def limit(attempt, operation=None, *, reserve=None):
            if operation and operation.get("step") == "owner-notice":
                self.assertIsNotNone(reserve)
                return dict(window_exceeded=True)
            return original(attempt, operation, reserve=reserve)

        self.transport = limit
        self.assertEqual(self.sweep(), ["review_owner_pull"])
        self.transport = original
        self.assertEqual(self.sweep(), [])
        self.assertFalse(self.offers)
        self.assertFalse(self.effects)
        self.assertEqual(self.seat.state()["review_notice"]["status"], "pull_only")
        self.assertTrue(self.confirm(self.disposition(self.receive()))["recorded"])

    def test_history_cap_after_lost_ack_keeps_send_unconfirmed(self):
        self.after = lambda: {}
        self.assertEqual(self.sweep(), ["review_notice_unconfirmed"])
        original = self.transport
        pending = self.seat.state()["review_notice"]

        def limit(attempt, operation=None, *, reserve=None):
            if operation and operation.get("step") == "owner-notice":
                self.assertIsNone(reserve)
                return dict(window_exceeded=True)
            return original(attempt, operation, reserve=reserve)

        self.transport = limit
        self.assertEqual(self.sweep(), ["review_owner_pull"])
        self.transport = original
        self.assertEqual(self.sweep(), [])
        self.assertEqual(
            self.seat.state()["review_notice"], dict(pending, status="unconfirmed_pull_only")
        )
        self.assertEqual(len(self.effects), 1)

    def test_wrong_watch_or_active_sender_prevents_notice(self):
        self.assertEqual(self.sweep(grant=lambda *_: d._sha("different")), ["held"])
        with supervision.owner(self.project, self.goal) as acquired:
            self.assertTrue(acquired)
            self.assertEqual(self.sweep(), [])
        self.assertFalse(self.offers)

    def test_contention_while_withholding_does_not_lose_proven_no_call(self):
        from contextlib import contextmanager

        history = d.guidance._history
        busy = False

        def change():
            nonlocal busy
            busy = True
            self.token = d._sha("revoked")

        @contextmanager
        def transaction(project, *, wait=True):
            if busy and not wait:
                raise d.guidance.GuidanceError("Busy writer.")
            with history(project, wait=wait) as db:
                yield db

        self.before = change
        with patch.object(d.guidance, "_history", transaction):
            self.assertEqual(self.sweep(), ["review_notice_deferred"])
        self.assertNotIn("review_notice", self.seat.state())
        self.assertFalse(self.effects)

    def test_interrupt_suppresses_notification_even_after_sealing(self):
        with (
            patch.object(d, "_inspect", side_effect=KeyboardInterrupt),
            self.assertRaises(KeyboardInterrupt),
        ):
            self.seat.owner.deliver(
                supervise=True, require_watch=True, watch_grant=lambda *_: self.seat.grant
            )
        self.assertEqual(self.sweep(), [])
        self.assertFalse(self.offers)
        self.assertTrue(watcher.pending(self.project))
        supervision.retire(self.project, self.goal)
        self.assertFalse(watcher.pending(self.project))
        self.assertEqual(self.sweep(), [])

    def test_stopped_before_release_stays_stopped(self):
        self.before = lambda: supervision.retire(self.project, self.goal)
        self.assertEqual(self.sweep(), ["held"])
        self.assertFalse(self.effects)
        self.assertFalse(watcher.pending(self.project))
        self.assertEqual(self.sweep(), [])


class EarlierRegistration(fixture.ReviewFixture):
    def test_unnotified_owner_resolves_the_original_assignment_without_a_send(self):
        self.observe()
        cp = review.Checkpoint(None, None, self.binding["owner"], self.fail)
        with patch.object(review.Checkpoint, "receive") as receive:
            cp.receive_assignment(self.project, self.hash(self.binding), watch_grant=self.fail)
            receive.assert_called_once_with(self.project, self.goal, watch_grant=self.fail)
        self.assertNotIn("review_notice", self.seat.state())

    def test_original_registration_cannot_acquire_a_notice(self):
        self.observe()
        self.assertTrue(self.outcome())
        self.assertEqual(
            supervision.sweep(
                self.seat.owner.root,
                lambda *_: None,
                lambda: None,
                watch_grant=lambda *_: self.seat.grant,
                review_target=lambda _: self.fail("late delegation"),
            ),
            [],
        )
        self.assertNotIn("review_notice", self.seat.state())
        self.assertTrue(watcher.pending(self.project))


class CheckpointProtocol(unittest.TestCase):
    def test_journal_rollover_uses_current_digest_only_for_supported_checkpoints(self):
        stub = SimpleNamespace(
            MAX_EVENTS=2,
            MAX_SOURCE_BYTES=512,
            encoded=lambda *_: b"{}",
            hash_text=str,
            digest=lambda *_: "capture",
            immutable_file=lambda *_: None,
            read_review_capture=lambda *_: None,
            locked=lambda _: nullcontext(1),
        )
        state = dict(revision=14, events=dict(x=1, y=2), epic="work")
        from pathlib import Path

        cp = review.Checkpoint(stub, Path("private"), {}, self.fail)

        def commit():
            return cp._commit(
                lambda: None,
                (state, "parent", None),
                dict(operation="qa", generation=1),
                "return",
                "link",
                {},
                "--review-receive",
                "verified",
            )

        with self.assertRaisesRegex(ValueError, "journal migration"):
            commit()
        state["journal"] = {"index": "qualified"}
        with (
            patch.object(review.Checkpoint, "_state", return_value=(state, "parent")),
            patch.object(review.Checkpoint, "_run") as run,
            patch.object(review.Checkpoint, "_read") as read,
            patch.object(review.os, "fsync"),
        ):
            self.assertIs(commit(), read.return_value)
            self.assertEqual(
                run.call_args.args[1:6],
                ("settle", "--expected-revision", "14", "--expected-digest", "parent"),
            )
            self.assertEqual(
                run.call_args.args[-3:], ("--rollover", "--review-receive", "verified")
            )
            state["events"].pop("x")
            commit()
            self.assertNotIn("--rollover", run.call_args.args)

    def test_invalid_generation_does_not_begin_a_new_review(self):
        cp = review.Checkpoint(None, None, {}, self.fail)
        for generation in (False, True, 0, -1, 1.0, "1"):
            with self.subTest(generation=generation), self.assertRaises(ValueError):
                cp.binder(
                    dict(
                        operation="qa",
                        generation=generation,
                        gate="review",
                        original_base_head="h",
                        original_base_tree="t",
                        reviewed_head="r",
                        reviewed_tree="s",
                        packet_sha256="p",
                    )
                )

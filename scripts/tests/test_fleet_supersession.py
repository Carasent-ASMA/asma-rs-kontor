"""The current owner can retire an unanswered review without inventing a verdict."""

import json
from contextlib import nullcontext
from copy import deepcopy
from types import SimpleNamespace
from unittest.mock import patch

import test_fleet_reply as fixture
from test_fleet_dispatch import PROMPT
from kontor_fleet import dispatch as d, guidance, reply, review, supervision, watcher


class Supersede(fixture.ReviewFixture):
    with_checkpoint = True

    def setUp(self):
        super().setUp()
        self.state = self.seat.state()
        self.owner = self.binding["owner"]
        self.current = dict(
            owner=self.owner,
            epic=self.binding["epic"],
            status="active",
            events={},
            bindings=dict(plan="plan", profile="p"),
        )
        self.record = SimpleNamespace(
            phase="awaiting_association", record=dict(assignment=self.binding, association=None)
        )
        self.token = d._sha("independent permission")
        self.stopped = d._sha("verified stopped worker")
        self.captures = []
        self.audit = None

        def permitted(action, ref):
            self.assertEqual(action, "supersede")
            self.assertEqual(ref["owner"], self.owner)
            self.assertEqual(ref["goal_id"], self.goal)
            self.assertEqual(ref["assignment_id"], self.identity)
            self.assertEqual(ref["input_id"], self.state["review_input"])
            return self.token

        helper = SimpleNamespace(
            locked=lambda _: nullcontext(1),
            current=lambda _: (self.current, "current"),
            source_bindings=lambda a, b: dict(plan=a, profile=b),
            read_direct_review=lambda *_: self.record,
            read_review_supersession=lambda *_: deepcopy(self.audit),
            verify_reconciliation=lambda *_: None,
            no_pending_capture=lambda *_: None,
            MAX_SOURCE_BYTES=100000,
            MAX_EVENTS=2,
            encoded=lambda body, size: json.dumps(body, sort_keys=True).encode(),
            read_at=lambda *_: (_ for _ in ()).throw(FileNotFoundError()),
        )
        self.cp = review.Checkpoint(helper, self.seat.owner.root, self.owner, permitted)

    def close(self, verify=None):
        def commit(check, snapshot, assignment, kind, identity, capture, *args):
            check()
            self.assertEqual(kind, "reconciliation")
            self.assertEqual(identity, reply._canonical(self.binding))
            self.assertEqual(args, ("--review-supersede", reply._canonical(capture)))
            self.audit = dict(capture, phase="superseded", supersession_sha256=args[-1])
            self.captures.append(deepcopy(capture))
            self.record.phase = "superseded"

        with (
            patch.object(review.Checkpoint, "_run", return_value={"digest": "current"}),
            patch.object(review.Checkpoint, "_commit", side_effect=commit),
        ):
            return self.cp.supersede(
                self.project, self.goal, verify_worker=verify or (lambda ref: self.stopped)
            )

    def report(self, key, outcome="failed"):
        fields = dict(
            assignment_id=self.identity, executor="review", verifier="other", outcome=outcome
        )
        receipt = self.seat.owner.root / "failure.json"
        receipt.write_text(json.dumps(dict(fields, evidence=dict(review_supersession_sha256=key))))
        report = self.seat.owner.root / "outcome.json"
        report.write_text(json.dumps(dict(fields, evidence_path=str(receipt))))
        return guidance.record(self.seat.owner.root, report)

    def test_supersede_after_withdrawal_records_no_verdict_or_success(self):
        supervision.retire(self.project, self.goal)
        first = self.close()
        self.assertTrue(first["recorded"])
        self.assertFalse(first["delivery_effects_allowed"])
        second = self.close()
        self.assertEqual(second, dict(first, recorded=False))
        self.assertEqual(len(self.captures), 1)
        self.assertFalse(watcher.pending(self.project))
        self.assertNotIn("review_disposition", self.seat.state())
        key = first["supersession_sha256"]
        with self.assertRaises(ValueError):
            self.report(d._sha("another"))
        with self.assertRaises(ValueError):
            self.report(key, "verified")
        with self.assertRaises(ValueError):
            self.seat.owner.deliver(
                supervise=True, require_watch=True, watch_grant=lambda *_: self.seat.grant
            )
        self.assertTrue(self.report(key)["recorded"])
        self.assertFalse(self.report(key)["recorded"])
        with guidance._history(self.project) as db:
            self.assertFalse(supervision.pending_review(db, self.goal))
        self.assertEqual(self.seat.owner.sends, [PROMPT])

    def test_no_lease_or_unverified_or_changed_worker_cannot_replace(self):
        with supervision.owner(self.project, self.goal) as held:
            self.assertTrue(held)
            with self.assertRaises(ValueError):
                self.close()
        for invalid in (
            None,
            False,
            True,
            self.token,
            self.state.get("review_send_sha256"),
            self.identity,
        ):
            with self.assertRaises(ValueError):
                self.close(lambda _: invalid)
        changes = iter([self.stopped, d._sha("changed")])
        with self.assertRaises(ValueError):
            self.close(lambda _: next(changes))
        self.record.phase = "received"
        with self.assertRaises(ValueError):
            self.close()
        self.assertFalse(self.captures)
        self.assertEqual(self.seat.state(), self.state)
        self.assertTrue(watcher.pending(self.project))

    def test_older_owner_keeps_assignment_without_attempting_settlement(self):
        for api in ("verify_reconciliation", "no_pending_capture", "read_review_supersession"):
            with (
                patch.object(self.cp.helper, api, None),
                patch.object(review.Checkpoint, "_read") as read,
                self.assertRaisesRegex(ValueError, "owner helper.*supersession"),
            ):
                self.close()
            read.assert_not_called()
            self.assertEqual(self.seat.state(), self.state)

    def test_preexisting_captures_prevent_an_irreversible_intent(self):
        for field, response in (
            ("no_pending_capture", dict(side_effect=ValueError("pending"))),
            ("read_at", dict(return_value=b"changed evidence")),
        ):
            with patch.object(self.cp.helper, field, **response), self.assertRaises(ValueError):
                self.close()
            self.assertEqual(self.seat.state(), self.state)
            self.assertFalse(self.captures)
            self.assertTrue(watcher.pending(self.project))

    def test_intact_return_cannot_be_replaced_even_with_positive_callback(self):
        self.observe()
        with self.assertRaises(ValueError):
            self.close()
        self.assertTrue(self.outcome())
        with self.assertRaises(ValueError):
            self.close()
        self.assertFalse(self.captures)
        self.assertTrue(watcher.pending(self.project))

    def test_full_unqualified_journal_cannot_leak_a_fence(self):
        self.current["events"] = {"one": "a", "two": "b"}
        with self.assertRaisesRegex(ValueError, "journal migration"):
            self.close()
        self.assertEqual(self.seat.state(), self.state)
        self.assertFalse(self.captures)

    def test_ordinary_goal_cannot_cancel_a_review(self):
        with (
            patch.object(d, "_read_state", return_value={"review_required": False}),
            self.assertRaisesRegex(ValueError, "No unresolved attempt"),
        ):
            self.cp.cancel_supersession(self.project, self.goal)

    def test_prepublication_intent_requires_exact_scope_and_fresh_permission_to_cancel(self):
        with (
            patch.object(review.Checkpoint, "_run", return_value={"digest": "current"}),
            patch.object(review.Checkpoint, "_commit", side_effect=SystemExit),
            self.assertRaises(SystemExit),
        ):
            self.cp.supersede(self.project, self.goal, verify_worker=lambda _: self.stopped)
        saved = self.seat.state()

        def permission(action, ref):
            self.assertEqual(action, "cancel_supersession")
            self.assertEqual(ref["intent"], saved["supersession_intent"])
            return d._sha("current owner authorization")

        cp = review.Checkpoint(self.cp.helper, self.cp.folder, self.owner, permission)

        def cancel():
            return cp.cancel_supersession(self.project, self.goal)

        with patch.object(review.Checkpoint, "_run", return_value={"digest": "current"}):
            with (
                patch.object(cp.helper, "read_at", return_value=b"staged"),
                self.assertRaises(ValueError),
            ):
                cancel()
            with (
                patch.object(cp.helper, "no_pending_capture", side_effect=ValueError("pending")),
                self.assertRaisesRegex(ValueError, "pending"),
            ):
                cancel()
            self.record.phase = "superseded"
            with self.assertRaises(ValueError):
                cancel()
            self.assertEqual(self.seat.state(), saved)
            self.record.phase = "awaiting_association"
            self.assertTrue(cancel()["recorded"])
            self.assertFalse(cancel()["recorded"])
        updated = self.seat.state()
        self.assertNotIn("supersession_intent", updated)
        self.assertTrue(updated["review_paused"])
        self.assertNotIn("review_supersession", updated)
        self.assertNotIn("review_disposition", updated)
        with self.assertRaisesRegex(ValueError, "Paused review"):
            self.seat.deliver()
        self.assertTrue(self.close()["recorded"])
        self.assertEqual(self.seat.owner.sends, [PROMPT])

    def test_crash_after_owner_record_reconciles_exact_history_only(self):
        with (
            patch.object(self.cp.helper, "read_review_supersession", side_effect=SystemExit),
            self.assertRaises(SystemExit),
        ):
            self.close()
        self.assertTrue(watcher.pending(self.project))
        self.assertEqual(self.seat.scan()[0]["status"], "owner_reconciliation")
        self.state = self.seat.state()
        self.assertEqual(self.state["supersession_intent"], self.audit["supersession_sha256"])
        with self.assertRaises(ValueError):
            self.outcome()
        saved = deepcopy(self.audit)
        self.audit["operation"] = "other"
        with self.assertRaises(ValueError):
            self.close()
        self.assertEqual(self.state, self.seat.state())
        self.audit = saved
        self.assertTrue(self.close()["recorded"])
        self.assertEqual(len(self.captures), 1)
        self.assertFalse(watcher.pending(self.project))

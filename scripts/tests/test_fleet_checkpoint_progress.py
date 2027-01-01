"""A refused checkpoint stays safe and resumes when its exact receipt returns."""
import unittest
from types import SimpleNamespace

import test_fleet_checkpoint_recovery as fixture
import test_fleet_goal as goals
import test_fleet_handoff_progress as handoffs
from kontor_fleet import delivery


class CheckpointProgress(unittest.TestCase):
    history = handoffs.HandoffProgress.history
    restart = handoffs.HandoffProgress.restart
    orders = handoffs.HandoffProgress.orders

    def setUp(self):
        c = self.c = fixture.CheckpointRecovery()
        self.addCleanup(c.doCleanups)
        c.setUp()
        goals.delegate(c.grant(), c.place, deadline=None, route=True)
        self.h = c.host
        self.w = self.h.world
        self.case = SimpleNamespace(now=delivery.now())
        self.worker = c.case["worker"]
        self.original = c.rows("SELECT * FROM results")

    def restore(self):
        c = self.c
        expected = c.review.read_bytes()
        c.review.write_bytes(expected + b" ")
        decision = c.preview()
        self.assertEqual(decision["reason"], "checkpoint_mismatch")
        print("before watch", decision)
        try:
            self.h.deliver(c.job, c.place)
        except ValueError as error:
            self.assertIn("checkpoint_mismatch", str(error))
        self.restart()
        self.assertFalse(self.w.requests())
        self.assertEqual(self.history()["delivery_spend"], 0)
        self.assertEqual(c.rows("SELECT * FROM results"), self.original)
        c.review.write_bytes(expected)
        self.assertEqual(c.preview()["status"], "ready")

    def expect_order(self):
        self.restart()
        self.restart()
        self.assertEqual(len(self.orders(self.worker)), 1,
                         "An exact restored checkpoint left its authorized correction stranded")
        state = self.h.state("fresh")
        self.assertEqual(state["phase"], "accepted")
        self.assertEqual(state["correction_proof"]["checkpoint"], self.c.anchor)
        self.assertEqual(self.history()["delivery_spend"], 1)
        self.assertEqual(self.c.rows("SELECT * FROM results"), self.original)

    def test_checkpoint_recovery_after_restart(self):
        self.restore()
        self.expect_order()

    def test_explicit_recovery_control(self):
        self.restore()
        self.assertEqual(self.h.deliver(self.c.job, self.c.place)["status"], "accepted")
        self.w.process_requests()
        self.expect_order()

    def test_recovered_failure_remains_reviewable(self):
        import json
        from kontor_fleet import review_history

        self.assertEqual(self.h.deliver(self.c.job, self.c.place)["status"], "accepted")
        state = self.h.state("fresh")
        writer = state["attempts"][-1]["assignment_id"]
        anchor = state["correction_proof"]["checkpoint"]
        receipt = self.h.root / "old.failed-evidence.json"
        self.assertNotIn("revision", json.loads(receipt.read_bytes())["evidence"])
        bundle = self.h.root / "independent-review"
        links = bundle / "links"
        links.mkdir(parents=True)
        (links / "0001").symlink_to(receipt)
        corrected = self.h.commit_file("repair", "verified change")
        review = dict(writer=writer, role="QA", revision=corrected)
        with delivery._snapshot(self.h.project) as db:
            reports, pending = review_history.obligations(db, review, bundle)
            key, = pending
            self.assertEqual(pending[key]["source"], anchor["evidence"])
            self.assertEqual(reports[0]["revision"], anchor["revision"])
            self.assertTrue(pending[key]["changed"])
            _, same = review_history.obligations(db, dict(review, revision=anchor["revision"]), bundle)
            self.assertFalse(same[key]["changed"])
        self.assertEqual(self.h.git_at(self.h.cwd, "show", corrected + ":repair"), "verified change")
        actor = dict(agent_id="independent")
        decisions = {key: dict(outcome="fixed", check="Inspect repair at " + corrected, observed="verified change")}
        answer = "Review dispositions: " + json.dumps(decisions) + "\nPASS"
        with self.assertRaises(ValueError):
            review_history.dispositions(same, actor, answer)
        with self.assertRaises(ValueError):
            review_history.dispositions(pending, actor, "PASS")
        review_history.dispositions(pending, actor, answer)

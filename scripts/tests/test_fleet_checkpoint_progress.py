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

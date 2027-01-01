"""Reconcile an interrupted watcher order using its own authorized input form."""

import unittest

import test_fleet_handoff_progress as progress


class WatcherCompaction(unittest.TestCase):
    def test_restarted_supervisor_keeps_the_original_ready_boundary(self):
        case = progress.HandoffProgress("test_reconcile_correction_after_interrupted_readiness")
        self.addCleanup(case.doCleanups)
        case.setUp()
        case.reject()
        world, worker = case.w, case.case.worker
        world.crash_after_ready = True
        case.restart()
        self.assertFalse(world.crash_after_ready)
        self.assertEqual(len(case.orders(worker)), 1)
        seat = world.agents[worker]
        ready = seat["entries"].pop()
        probe = seat["entries"][-1]
        self.assertEqual(probe["item"]["type"], "user_message")
        self.assertEqual(ready["item"]["text"], "READY")
        self.assertEqual(probe["turnId"], ready["turnId"])
        identity = probe["item"]["messageId"]
        world.add_entry(seat, dict(type="compaction", status="completed"), ready["turnId"])
        world.add_entry(seat, ready["item"], ready["turnId"])
        world.write()

        case.restart()
        world.lose_order_ack = False
        case.restart()
        self.assertEqual(len(case.orders(worker)), 2)
        goal, = case.placed("SWE", case.s.commit)
        attempt = case.h.state(goal)["attempts"][-1]
        self.assertTrue(attempt["supervisor_input"])
        self.assertEqual((attempt["agent_id"], attempt["ready_id"]), (worker, identity))
        self.assertEqual(case.accept(worker, goal)["assignment_id"], attempt["assignment_id"])
        self.assertEqual(case.case.charges(), 3)
        self.assertEqual(world.parents[case.g.lead]["status"], "running")
        logs = world.agents[worker]["entries"]
        checkpoint, = [e for e in logs if e["item"]["type"] == "compaction"]
        checkpoint["turnId"] = "different"
        world.write()
        with self.assertRaises(ValueError):
            case.accept(worker, goal)
        self.assertEqual(case.case.charges(), 3)

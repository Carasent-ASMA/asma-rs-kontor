"""Exercise the final receiver's independence gate on a corrected revision."""

import json
import sqlite3
import unittest
from contextlib import closing

import test_fleet_handoff_progress as progress
from kontor_fleet import delegation, delivery


class CorrectedReview(unittest.TestCase):
    def test_receiver_rejects_the_fixer_on_the_same_revision(self):
        case = progress.HandoffProgress(
            "test_accepted_correction_returns_to_independent_qa"
        )
        self.addCleanup(case.doCleanups)
        case.setUp()
        case.manual_correction()
        case.expect_recheck()
        (goal,) = case.placed("QA", case.s.commit)
        project = case.h.project
        with closing(sqlite3.connect(":memory:")) as db:
            with delivery._snapshot(project) as original:
                original.backup(db)
            state = case.h.state(goal)
            attempt = state["attempts"][-1]
            review = state["delivery"]["review"]
            fixer = case.case.worker
            self.assertEqual(review["builder"], fixer)
            self.assertEqual(review["revision"], case.s.commit)
            self.assertNotEqual(attempt["agent_id"], fixer)
            # Prove all other gates against the exact issued reservation.
            actual, _, _ = delegation._read(db, project, goal, attempt["agent_id"])
            self.assertEqual(actual, state)
            # A material regression in placement may assign the builder to QA.
            # Substitute only that identity in the isolated copy, leaving both
            # the live fixture database and the actual accepted order intact.
            attempt["agent_id"] = fixer
            self.assertEqual(
                db.execute(
                    "UPDATE dispatch SET body=? WHERE goal=?",
                    (json.dumps(state, sort_keys=True), goal),
                ).rowcount,
                1,
            )
            with self.assertRaises(
                ValueError, msg="the fixer accepted its own corrected QA order"
            ):
                delegation._read(db, project, goal, fixer)
        self.assertEqual(case.case.charges(), 4)
        self.assertEqual(case.history()["results"], 3)

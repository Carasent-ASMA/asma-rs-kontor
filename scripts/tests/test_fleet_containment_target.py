"""Containment authorizes one exact successor, never another checkout owner."""

import json
import sqlite3
import unittest
from contextlib import closing

import test_fleet_containment as fixture
from kontor_fleet import delivery, handoff


class ProtectedTarget(unittest.TestCase):
    def test_only_the_protected_pair_may_share_the_path(self):
        case = fixture.Containment()
        self.addCleanup(case.doCleanups)
        case.setUp()
        case.protect()
        case.record()
        h, successor = case.h, case.replacement
        self.assertEqual(h.deliver(case.next_job, case.placement)["status"], "accepted")
        state = h.state(successor)
        with closing(sqlite3.connect(":memory:")) as db:
            with delivery._snapshot(h.project) as snapshot:
                snapshot.backup(db)
            handoff.target(db, successor, state)
            with self.assertRaisesRegex(delivery.Hold, "checkout_occupied"):
                handoff.target(db, "unapproved", state)
            with self.assertRaisesRegex(delivery.Hold, "containment_unproven"):
                handoff.target(db, successor, dict(state, slot="unapproved"))
            # An exact exception on the first row cannot skip a second clash.
            db.execute("INSERT INTO dispatch(goal,revision,body) VALUES(?,?,?)",
                       ("third", 1, json.dumps(dict(swe_identity=state["swe_identity"]))))
            with self.assertRaisesRegex(delivery.Hold, "checkout_occupied"):
                handoff.target(db, successor, state)
            db.execute("DELETE FROM dispatch WHERE goal='third'")
            case.targets["write"]["rejected"] = False
            case.publish()
            with self.assertRaisesRegex(delivery.Hold, "containment_unproven"):
                handoff.target(db, successor, state)
        self.assertEqual(case.c.charges(), 2)
        self.assertEqual(h.state(case.c.root), case.original)

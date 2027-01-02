"""Only the replacement's own, independently justified work may continue."""

import json
import os
import sqlite3
from contextlib import closing
import unittest
from unittest.mock import patch

import test_fleet_components as components
import test_fleet_containment as recovery
import test_fleet_handoff_progress as progress
from kontor_fleet import containment, delegation, delivery, guidance, handoff


class Continuation(unittest.TestCase):
    def setUp(self):
        self.r = r = recovery.Containment()
        r.setUp()
        self.addCleanup(r.doCleanups)
        self.g, self.h, self.c = r.g, r.h, r.c
        self.h.git_at(self.h.cwd, "remote", "add", "origin", "git@example.org:example/module.git")
        r.protect()
        self.assertEqual(r.record()["status"], "contained")
        self.assertEqual(self.h.deliver(r.next_job, r.placement)["status"], "accepted")
        self.h.world.process_requests()
        self.c.worker = self.h.state(r.replacement)["attempts"][-1]["agent_id"]
        with patch.dict(os.environ, PASEO_AGENT_ID=self.c.worker):
            self.assertEqual(delegation.accept(self.h.root, r.replacement, self.g.watch)["role"], "SWE")
        self.g.suite.settle(r.replacement, 0)
        self.assertEqual(self.c.charges(), 2)

    def assert_quarantine(self):
        self.assertEqual(self.h.state(self.c.root), self.r.original)
        with delivery._snapshot(self.h.project) as db:
            self.assertIsNone(guidance._settlement(db, self.r.assignment))
        self.assertEqual(self.r.probe(), 5)
        order = self.g.suite.writer
        state = self.h.state(order)
        token, attempt = state["delivery"], state["attempts"][-1]
        first = self.h.state(self.r.replacement)["attempts"][-1]["assignment_id"]
        with closing(sqlite3.connect(":memory:")) as db:
            with delivery._snapshot(self.h.project) as ledger:
                ledger.backup(db)
            handoff.target(db, order, state)
            for changed in (dict(state, slot="unrelated"),
                            dict(state, delivery=dict(token, task="SYN-9")),
                            dict(state, attempts=[dict(attempt, agent_id=self.r.checker)])):
                with self.assertRaisesRegex(delivery.Hold, "containment_unproven"):
                    handoff.target(db, order, changed)
            with self.assertRaisesRegex(delivery.Hold, "containment_unproven"):
                containment.fence(db, order, state, enrollment=dict(binding=components.BIND, grant="foreign"))
            db.execute("DELETE FROM results WHERE assignment_id=?", (first,))
            with self.assertRaisesRegex(delivery.Hold, "checkout_occupied"):
                handoff.target(db, order, state)
        self.r.targets["send"]["rejected"] = False
        self.r.publish()
        with delivery._snapshot(self.h.project) as db:
            with self.assertRaisesRegex(delivery.Hold, "containment_unproven"):
                containment.settlement(db, attempt["assignment_id"])

    def test_rejected_replacement(self):
        self.g.checked("QA", "reject", report=lambda _: progress.DEFECT + "\nREJECT")
        fix = progress.HandoffProgress()
        fix.case, fix.g, fix.s, fix.h, fix.w = self.c, self.g, self.g.suite, self.h, self.h.world
        plan = dict(reproduce="Read value", cause="Wrong literal", related="File exists",
                    test="Read value and compare to 1")
        with patch.object(fix.s, "settle", fix.correct_value):
            fix.s.correct(*self.g.reviewed, progress.DEFECT + "\nCorrection plan: " + json.dumps(plan))
        checked = self.g.checked("QA", report=fix.verify_value)
        self.assertEqual(json.loads(checked.read_text())["evidence"]["revision"], fix.s.commit)
        self.assertEqual(self.c.charges(), 5)
        self.assert_quarantine()

    def test_checked_replacement(self):
        h = self.h
        checks = [str(self.g.checked(role)) for role in ("QA", "AUD")]
        x = components.Components()
        x.h, x.c, x.src, x.roots = h, self.g, h.root / "source-repo", {"module": h.cwd}
        proof = dict(checks=checks, writer=str(self.g.suite.receipt), base=x.advance())
        h.git_at(h.cwd, "branch", "--set-upstream-to=origin/main")
        files = x.files("integrate", follows=proof)
        self.assertEqual(h.deliver(*files)["status"], "accepted")
        h.git_at(h.cwd, "merge", "-q", "--no-edit", proof["base"])
        x.settle("integrate", h.cwd)
        self.assertEqual(self.c.charges(), 7)
        self.assert_quarantine()

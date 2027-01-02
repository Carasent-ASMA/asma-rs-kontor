"""Changed protected readbacks require an independent disposition after restart."""

import json
import unittest
import uuid

import test_fleet_containment as fixture
from kontor_fleet import delivery, guidance, recovery_events


class LateEvidence(unittest.TestCase):
    def setUp(self):
        self.case = c = fixture.Containment()
        self.addCleanup(c.doCleanups)
        c.setUp()
        c.protect()
        self.assertEqual(c.record()["status"], "contained")

    def marker(self, observed):
        c = self.case
        text = "RECONCILE-ATTEMPT-V1 " + observed["challenge"]
        c.h.world.lead_chats[c.checker] = [
            dict(type="assistant_message", text=text, messageId=str(uuid.uuid4()))
        ]
        c.h.world.write()

    def reconcile(self, checker=None):
        c = self.case
        previous = c.request.read_text()
        c.request.write_text(json.dumps(dict(kind="reconcile-attempt-v1", assignment_id=c.assignment)))
        try:
            return c.record(checker)
        finally:
            c.request.write_text(previous)

    def writer(self):
        c = self.case
        with delivery._snapshot(c.h.project) as db:
            return delivery.lifecycle._writer(db, c.original["delivery"]["id"], "SYN-2")

    def test_changed_receipt_after_verified_replacement(self):
        c = self.case
        self.assertEqual(c.h.deliver(c.next_job, c.placement)["status"], "accepted")
        c.h.world.process_requests()
        c.c.worker = c.h.state(c.replacement)["attempts"][-1]["agent_id"]
        c.g.suite.settle(c.replacement, 1)
        writer = self.writer()
        self.assertEqual(writer[2], c.c.worker)
        c.sources["provider"]["receipt"] = "f" * 64
        c.publish()
        held = c.cold()
        self.assertEqual(held["reason"], "late_evidence")
        with self.assertRaises(delivery.Hold):
            self.writer()
        with delivery._snapshot(c.h.project) as db:
            notice = recovery_events.latest(db, c.c.root)
            self.assertEqual(notice.get("owner"), c.checker)
            self.assertEqual(notice["event"], held["event"])
        self.assertEqual(held["claim_count"], 1)
        self.assertEqual(held["disposition"], "revalidate")
        self.assertTrue(held["notify"])
        self.assertFalse(c.cold()["notify"])
        self.marker(held)
        restored = self.reconcile()
        self.assertEqual(restored["status"], "contained")
        self.assertEqual(restored["outcome"], "unknown")
        self.assertEqual(self.reconcile(), restored)
        self.assertEqual(c.cold(), restored)
        self.assertEqual(self.writer(), writer)
        self.assertEqual(c.h.state(c.c.root), c.original)
        with delivery._snapshot(c.h.project) as db:
            self.assertIsNone(guidance._settlement(db, c.assignment))
            self.assertEqual(db.execute("SELECT count(*) FROM late_evidence").fetchone(), (1,))
        self.assertEqual(c.c.charges(), 2)

    def test_revoke_confirm_and_reconcile_fresh_generation(self):
        c = self.case
        c.targets["charge"]["rejected"] = False
        c.publish()
        held = c.sweep()[0]
        self.assertEqual(held["owner"], c.checker)
        self.assertEqual(held["reason"], "late_evidence")
        self.assertEqual(c.preview()["status"], "held")
        self.assertEqual(c.cold()["reason"], "late_evidence")
        self.assertEqual(held.get("disposition"), "hold")
        self.marker(held)
        confirmed = self.reconcile()
        self.assertEqual(confirmed["status"], "held")
        self.assertTrue(confirmed["reviewed"])
        self.assertEqual(c.cold(), confirmed)
        c.targets["charge"]["rejected"] = True
        c.publish()
        # Restoring stale bytes cannot erase the intervening objection.
        replay = c.cold()
        self.assertEqual(replay["disposition"], "hold")
        self.assertNotEqual(replay["event"], held["event"])
        self.assertEqual(c.preview()["status"], "held")
        c.grant.update(reconciles=replay["event"], generation=3)
        for name, target in c.targets.items():
            target.update(generation=3, receipt=guidance._hash([name, 3]))
        c.grant["readback"] = guidance._hash([c.sources, c.targets])
        for name, doc in (("grant", c.grant), ("targets", c.targets)):
            (c.folder / (name + ".json")).write_text(json.dumps(doc))
        fresh = c.cold()
        self.assertEqual(fresh["disposition"], "revalidate")
        with self.assertRaises(ValueError):
            self.reconcile()
        self.marker(fresh)
        self.assertEqual(self.reconcile()["status"], "contained")
        self.assertEqual(c.cold()["outcome"], "unknown")
        self.assertEqual(c.preview()["status"], "ready")
        self.assertEqual(c.h.deliver(c.next_job, c.placement)["status"], "accepted")
        self.assertEqual(c.c.charges(), 2)

    def test_checker_route_cannot_be_replayed_or_rebound(self):
        c = self.case
        c.sources["native"]["receipt"] = "7" * 64
        c.publish()
        stale = c.cold()
        self.assertEqual(stale["reason"], "late_evidence")
        with self.assertRaises(ValueError):
            self.reconcile()
        self.marker(stale)
        for checker in (c.g.lead, c.c.worker):
            with self.assertRaises(ValueError):
                self.reconcile(checker)
        c.grant["next_scope"] = "3" * 64
        c.publish()
        self.marker(stale)
        with self.assertRaises(ValueError):
            self.reconcile()
        changed = c.cold()
        self.assertEqual(changed["disposition"], "hold")
        self.marker(changed)
        self.assertEqual(self.reconcile()["status"], "held")
        self.assertEqual(c.preview()["status"], "held")
        self.assertEqual(c.c.charges(), 1)

    def test_pause_and_changed_readback_before_record(self):
        from unittest.mock import patch
        from kontor_fleet import containment

        c = self.case
        c.sources["target"]["receipt"] = "c" * 64
        c.publish()
        observed = c.cold()
        self.marker(observed)
        c.g.tap("pause")
        with self.assertRaises(ValueError):
            self.reconcile()
        c.g.tap("resume")
        original = containment._witness

        def changed(*args):
            receipt = original(*args)
            c.sources["target"]["receipt"] = "d" * 64
            c.publish()
            return receipt

        with patch.object(containment, "_witness", changed), self.assertRaises(ValueError):
            self.reconcile()
        self.assertEqual(c.preview()["status"], "held")
        revised = c.cold()
        self.assertNotEqual(observed["challenge"], revised["challenge"])
        self.marker(revised)
        self.assertEqual(self.reconcile()["status"], "contained")
        self.assertEqual(c.preview()["status"], "ready")
        self.assertEqual(c.c.charges(), 1)

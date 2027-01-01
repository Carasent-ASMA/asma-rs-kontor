"""A consumer cannot rely on a writer settled before a late ancestor finding."""

import json
from pathlib import Path
import unittest

import test_fleet_successor as support
from kontor_fleet import delivery, guidance, integration, successor


class InputAncestry(unittest.TestCase):
    def test_late_ancestor_review_and_replacement(self):
        case = support.Refresh()
        self.addCleanup(case.doCleanups)
        case.setUp()
        h, x = case.h, case.x
        original = Path(case.module["checks"][0])
        first = case.original(0)
        case.move_module(case.module, "derived")
        files = x.files("integrate", "cli", follows=first)
        case.interrupt(files)
        token = h.state("integrate")["delivery"]
        inputs = token["follows"]["inputs"]
        derived = h.state("derived")
        self.assertEqual(inputs["module"]["writer"], derived["attempts"][-1]["assignment_id"])
        record = delivery._read(token["id"], envelope=True)
        part = integration.current(record, support.pair.TASK, "cli")
        before = x.counts()
        with delivery._snapshot(h.project) as db:
            self.assertEqual(integration.inputs(db, token["id"], record, support.pair.TASK, part), inputs)
            successor._validate_history(db, record, token, inputs, sending=True)

        # Reassess the ancestor's QA receipt through normal result intake.
        fields = json.loads(original.read_text())
        evidence = fields.pop("evidence")
        fields.update(outcome="failed", original_evidence_hash=support.pair.host.sha_file(original))
        adverse = h.root / "adverse-review.json"
        adverse.write_text(json.dumps(dict(fields, evidence=dict(
            role=evidence["role"], revision=evidence["revision"],
            verdict="reject", answer="A failing counterexample. REJECT"))))
        request = h.root / "later-verdict.json"
        request.write_text(json.dumps(dict(fields, evidence_path=str(adverse), original_evidence_path=str(original))))
        guidance.record(h.root, request)
        finding = {fields["assignment_id"]: support.pair.host.sha_file(adverse)}
        with delivery._snapshot(h.project) as db:
            self.assertEqual(successor.reassessments(db, derived["delivery"]), finding)
            successor._validate_history(db, record, token, inputs)
            with self.subTest("current"), self.assertRaisesRegex(ValueError, "writer_unsettled"):
                integration.inputs(db, token["id"], record, support.pair.TASK, part)
            with self.subTest("reserved"), self.assertRaisesRegex(ValueError, "writer_unsettled"):
                successor._validate_history(db, record, token, inputs, sending=True)
        with self.assertRaisesRegex(ValueError, "writer_unsettled"):
            h.deliver(*files)
        self.assertEqual(x.counts(), before)

        case.move_module(case.module, "replacement")
        fixed = h.state("replacement")
        self.assertEqual(fixed["delivery"]["follows"]["reassessments"], finding)
        with delivery._snapshot(h.project) as db:
            current = integration.inputs(db, token["id"], record, support.pair.TASK, part)
            self.assertEqual(current["module"]["writer"], fixed["attempts"][-1]["assignment_id"])
            self.assertNotEqual(current["module"]["revision"], inputs["module"]["revision"])
            successor._validate_history(db, record, token, inputs, sending=True)
        orders, debits, sends = x.counts()
        for _ in range(2):
            self.assertEqual(h.deliver(*files)["status"], "accepted")
            self.assertEqual(x.counts(), (orders, debits, sends + 1))
        self.assertEqual(h.state("integrate")["delivery"]["follows"], token["follows"])
        self.assertEqual(h.state("derived"), derived)
        self.assertEqual(support.pair.host.sha_file(original), fields["original_evidence_hash"])

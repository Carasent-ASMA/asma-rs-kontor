"""A consumer cannot rely on a writer settled before a late ancestor finding."""

import json
from pathlib import Path
import unittest

import test_fleet_successor as support
from kontor_fleet import delivery, guidance, integration, successor


class InputAncestry(unittest.TestCase):
    def test_late_ancestor_review_and_replacement(self):
        self.check_replacement(current=False)

    def test_untracked_rejection(self):
        """Old epic tasks have review obligations outside quality reporting."""
        from unittest.mock import patch
        from kontor_fleet import quality

        case = support.Refresh()
        self.addCleanup(case.doCleanups)
        # Reproduce a pre-quality epic and then use the current reader.
        with patch.object(quality, "plan", return_value={}):
            case.setUp()
        x, h = case.x, case.h
        first = case.original(0)
        checked = case.c.checked
        files = None

        def late_reject(role, verdict="pass", **options):
            nonlocal files
            if role == "QA":
                files = x.files("integrate", "cli", follows=first)
                case.interrupt(files)
                return checked(role, "reject", **options)
            return checked(role, verdict, **options)

        with patch.object(case.c, "checked", late_reject):
            case.move_module(case.module, "derived")
        receipt = json.loads(Path(case.module["checks"][0]).read_text())
        review = h.state(receipt["evidence"]["order"])
        self.assertIn("reply_proof", review)
        self.assertNotIn("review_end", review)
        self.assertNotIn("quality_tracking", review["delivery"])
        self.assertEqual(receipt["outcome"], "verified")
        self.assertEqual(receipt["evidence"]["verdict"], "reject")
        self.assertEqual(quality.report(h.project)["tasks"], [])
        token = h.state("integrate")["delivery"]
        record = delivery._read(token["id"], envelope=True)
        part = integration.current(record, support.pair.TASK, "cli")
        before = x.counts()
        with delivery._snapshot(h.project) as db:
            self.assertEqual(db.execute(
                "SELECT verdict, details FROM review_measures WHERE assignment_id=?",
                (receipt["assignment_id"],)).fetchone(), ("reject", "{}"))
            inputs = token["follows"]["inputs"]
            successor._validate_history(db, record, token, inputs)
            with self.subTest("new"), self.assertRaisesRegex(ValueError, "writer_unsettled"):
                integration.inputs(db, token["id"], record, support.pair.TASK, part)
            with self.subTest("reserved"), self.assertRaisesRegex(ValueError, "writer_unsettled"):
                successor._validate_history(db, record, token, inputs, sending=True)
        with self.subTest("send"), self.assertRaisesRegex(ValueError, "writer_unsettled"):
            h.deliver(*files)
        self.assertEqual(x.counts(), before)


    def test_unmeasured_history(self):
        """Reconcile an ambiguous old receipt through a checked successor."""
        from unittest.mock import patch
        from kontor_fleet import quality

        case = support.Refresh()
        self.addCleanup(case.doCleanups)
        with patch.object(quality, "plan", return_value={}), patch.object(quality, "capture"):
            case.setUp()
        x, h = case.x, case.h
        identity = h.state(case.c.case.root)["delivery"]["id"]
        record = delivery._read(identity, envelope=True)
        part = integration.current(record, support.pair.TASK, "cli")
        before = x.counts()
        with delivery._snapshot(h.project) as db:
            with self.assertRaisesRegex(ValueError, "writer_unsettled"):
                integration.inputs(db, identity, record, support.pair.TASK, part)
        self.assertEqual(x.counts(), before)
        case.move_module(case.module, "reconciled")
        with delivery._snapshot(h.project) as db:
            current = integration.inputs(db, identity, record, support.pair.TASK, part)
        self.assertEqual(current["module"]["revision"], case.module_head())
        self.assertEqual(quality.report(h.project)["tasks"], [])

    def test_current_review(self):
        self.check_replacement(current=True)

    def check_replacement(self, *, current):
        case = support.Refresh()
        self.addCleanup(case.doCleanups)
        case.setUp()
        h, x = case.h, case.x
        original = Path(case.module["checks"][0])
        first = case.original(0)
        case.move_module(case.module, "derived")
        if current:
            original = Path(case.module["checks"][1])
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

        # Reassess a verified review receipt through normal result intake.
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
            if not current:
                self.assertEqual(successor.reassessments(db, derived["delivery"]), finding)
            successor._validate_history(db, record, token, inputs)
            with self.subTest("current"), self.assertRaisesRegex(ValueError, "writer_unsettled"):
                integration.inputs(db, token["id"], record, support.pair.TASK, part)
            with self.subTest("reserved"), self.assertRaisesRegex(ValueError, "writer_unsettled"):
                successor._validate_history(db, record, token, inputs, sending=True)
        with self.assertRaisesRegex(ValueError, "writer_unsettled"):
            h.deliver(*files)
        self.assertEqual(x.counts(), before)

        if current:
            # A separate verifier confirms the actual defect in the module.
            writer = Path(case.module["writer"])
            data = json.loads(writer.read_text())
            failure = dict(assignment_id=data["assignment_id"], outcome="failed",
                           executor=data["executor"], verifier=json.loads(Path(
                               case.module["checks"][0]).read_text())["executor"],
                           original_evidence_hash=support.pair.host.sha_file(writer))
            receipt = h.root / "module-adverse-evidence.json"
            receipt.write_text(json.dumps(dict(failure, evidence=dict(
                revision=case.module_head(), check="late failure", reports=finding))))
            req = h.root / "module-adverse.json"
            req.write_text(json.dumps(dict(failure, original_evidence_path=str(writer),
                                           evidence_path=str(receipt))))
            guidance.record(h.root, req)
            case.repair_module("derived")
            fixed = h.state("fixed")
        else:
            def recheck(check):
                pending = check["delivery"]["review_findings"]
                key, = pending
                self.assertEqual(pending[key]["source"], finding[fields["assignment_id"]])
                revision = case.module_head()
                self.assertEqual(h.git_at(h.cwd, "show", revision + ":replacement"), "upstream replacement")
                observed = dict(outcome="fixed", check="Read replacement at " + revision,
                                observed="The derived module includes the upstream replacement.")
                return "Review dispositions: " + json.dumps({key: observed}) + "\nPASS"

            case.move_module(case.module, "replacement", report=recheck)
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

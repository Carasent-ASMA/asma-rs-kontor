"""Only the exact confirmed late report permits a repair at the same HEAD."""

import json
import unittest
from unittest.mock import patch

import test_fleet_ancestor_repair as ancestor
import test_fleet_successor as support
from kontor_fleet import delivery, guidance, lifecycle


class StartingFailure(unittest.TestCase):
    def test_no_report(self):
        self.incomplete(with_report=False)

    def test_extra_field(self):
        self.incomplete(with_report=True)

    def test_unsettled_duplicate_payload(self):
        case = ancestor.LateCounterexample()
        self.addCleanup(case.doCleanups)
        case.setUp()
        h = case.h
        report = case.adverse(case.primary)
        worker = h.state("integrate")["attempts"][-1]["agent_id"]
        h.finish(worker, "The starting commit failed a late check.")
        before = case.x.counts()
        with self.assertRaisesRegex(guidance.GuidanceError, "another assignment"):
            h.record("integrate", outcome="failed", executor=worker,
                     evidence=dict(revision=case.revision))
        request = json.loads((h.root / "integrate.result.json").read_text())
        with delivery._snapshot(h.project) as db:
            self.assertIsNone(db.execute(
                "SELECT outcome FROM results WHERE assignment_id=?",
                (request["assignment_id"],)).fetchone())
            self.assertEqual(db.execute(
                "SELECT evidence_hash FROM reassessments WHERE assignment_id=?",
                (case.ancestor,)).fetchone(), (report,))
        self.assertEqual(case.x.counts(), before)
        # A fresh file from the same independent verifier may settle the open assignment.
        precise = h.root / "precise.evidence.json"
        precise.write_text(json.dumps(dict(
            json.loads((h.root / "integrate.evidence.json").read_text()),
            evidence=dict(revision=case.revision, reassessment=report))))
        supplied = h.root / "precise-result.json"
        supplied.write_text(json.dumps(dict(request, evidence_path=str(precise))))
        failure = guidance.record(h.root, supplied)
        self.assertTrue(failure["recorded"])
        h.world.close_worker(worker)
        h.world.write()
        case.failed = failure["evidence_hash"]
        files = support.IntegrationRepair.repair_files(
            case, "repair", "integrate", case.revision, case.revision, failure, case.failed, worker)
        case.prove("repair", files, report)

    def incomplete(self, *, with_report):
        case = ancestor.LateCounterexample()
        self.addCleanup(case.doCleanups)
        case.setUp()
        h = case.h
        report = case.adverse(case.primary)
        worker = h.state("integrate")["attempts"][-1]["agent_id"]
        h.finish(worker, "The starting commit failed a late check.")
        evidence = dict(revision=case.revision, check="confirmed")
        if with_report:
            evidence["reassessment"] = report
        failure, digest = h.record("integrate", outcome="failed", executor=worker,
                                   evidence=evidence)
        h.world.close_worker(worker)
        h.world.write()
        files = support.IntegrationRepair.repair_files(
            case, "repair", "integrate", case.revision, case.revision, failure, digest, worker)
        before = case.x.counts()
        request = h.root / "integrate.result.json"
        guidance.record(h.root, request)
        original = h.root / "integrate.evidence.json"
        receipt = json.loads(original.read_text())
        amended = h.root / "amended.json"
        amended.write_text(json.dumps(dict(receipt, evidence=dict(
            revision=case.revision, reassessment=report))))
        amendment = h.root / "amendment.json"
        amendment.write_text(json.dumps(dict(json.loads(request.read_text()),
                                              evidence_path=str(amended))))
        with self.assertRaisesRegex(guidance.GuidanceError, "different result"):
            guidance.record(h.root, amendment)
        later = h.root / "additional-failure.json"
        later.write_text(json.dumps(dict(json.loads(amended.read_text()), original_evidence_hash=digest)))
        followup = h.root / "additional-result.json"
        followup.write_text(json.dumps(dict(json.loads(request.read_text()),
                                            original_evidence_hash=digest,
                                            original_evidence_path=str(original),
                                            evidence_path=str(later))))
        with self.assertRaisesRegex(guidance.GuidanceError, "original receipt"):
            guidance.record(h.root, followup)
        preview = delivery.preflight(h.root, support.pair.BIND, *files)
        self.assertEqual(preview["status"], "held")
        with self.assertRaises(ValueError) as refused:
            h.deliver(*files)
        self.assertEqual(case.x.counts(), before)
        with delivery._snapshot(h.project) as db:
            self.assertEqual(db.execute(
                "SELECT outcome,evidence_hash FROM results WHERE assignment_id=?",
                (failure["assignment_id"],)).fetchone(), ("failed", digest))
            self.assertEqual(db.execute(
                "SELECT evidence_hash FROM reassessments WHERE assignment_id=?",
                (case.ancestor,)).fetchone(), (report,))
        for action in (preview["action"], str(refused.exception)):
            with self.subTest(action=action):
                self.assertIn("revision and reassessment", action)
                self.assertIn("original owner", action)

    def test_companion(self):
        case = support.Refresh()
        self.addCleanup(case.doCleanups)
        case.setUp()
        x, h = case.x, case.h
        previous = case.original()
        case.move_module(case.module, "first")
        files = x.files("integrate", "cli", follows=previous)
        self.enterContext(patch.object(h, "cwd", x.cli))
        start = h.git_at(x.cli, "rev-parse", "HEAD")
        self.assertEqual(h.deliver(*files)["status"], "accepted")
        h.world.process_requests()
        original = h.state("companion")["attempts"][-1]["assignment_id"]
        h.reassess("companion")
        report = support.pair.host.sha_file(h.root / "later.json")
        worker = h.state("integrate")["attempts"][-1]["agent_id"]
        h.finish(worker, "Starting input failed independent recheck " + report)
        failure, digest = h.record("integrate", outcome="failed", executor=worker,
                                   evidence=dict(revision=start, reassessment=report))
        h.world.close_worker(worker)
        h.world.write()
        files = case.repair_files("repair", "integrate", start, start, failure,
                                  digest, worker, companion=True)
        self.assertEqual(start, h.git_at(x.cli, "rev-parse", "HEAD"))
        before = x.counts()
        for _ in range(2):
            self.assertEqual(h.deliver(*files)["status"], "accepted")
        self.assertEqual(x.counts(), tuple(n + 1 for n in before))
        state = h.state("repair")
        self.assertEqual(state["delivery"]["component"], "cli")
        self.assertEqual(state["delivery"]["follows"]["reassessments"], {original: report})
        with self.assertRaises(guidance.GuidanceError):
            lifecycle.writer_result(state, dict(revision=start))
        x.render(case.module_head())
        fresh = h.git_at(x.cli, "rev-parse", "HEAD")
        self.assertNotEqual(fresh, start)
        identity = state["attempts"][-1]["assignment_id"]
        proof = dict(scope=[identity, digest, fresh], examples="synthetic",
                     reproduction="Inspect the revision", cause="Missing update",
                     related="Check dependent pins", test="Verify contract",
                     before="Absent", after="Present")

        def recheck(check):
            pending = check["delivery"]["review_findings"]
            key, = pending
            self.assertEqual(pending[key]["source"], report)
            expected = case.module_head()
            self.assertEqual(h.git_at(x.cli, "show", fresh + ":pin"), expected)
            output = h.git_at(x.cli, "show", fresh + ":.agents/skills/check/SKILL.md")
            self.assertEqual(output, "generated " + expected)
            checks = {key: dict(outcome="fixed", check="Read pin and generated skill at " + fresh,
                                observed="Both reference the corrected module " + expected)}
            return "Review dispositions: " + json.dumps(checks) + "\nPASS"

        current = x.settle("repair", h.cwd, message="Correction proof: "+json.dumps(proof), report=recheck)
        with self.assertRaises(ValueError):
            x.publish("cli", case.module["checks"] + previous["checks"])
        checks = case.module["checks"] + current["checks"]
        self.assertEqual(x.publish("cli", checks)["status"], "verified")
        self.assertEqual(case.c.finish(*checks)["status"], "done")

"""Late counterexamples stay visible through fresh same-component repair."""
import json
from pathlib import Path
import unittest
from unittest.mock import patch

import test_fleet_successor as support
from kontor_fleet import delivery, guidance, lifecycle

pair = support.pair


class LateCounterexample(unittest.TestCase):
    prepare = support.IntegrationRepair.prepare

    def setUp(self):
        support.Successor.setUp(self)
        self.enterContext(patch.object(delivery, "now", pair.WALL_CLOCK))
        self.assertEqual(self.h.deliver(*self.files)["status"], "accepted")
        self.h.world.process_requests()
        self.revision = self.h.git_at(self.h.cwd, "rev-parse", "HEAD")
        self.primary = self.c.case.root
        self.ancestor = self.h.state(self.primary)["attempts"][-1]["assignment_id"]

    def adverse(self, name):
        self.h.reassess(name)
        return pair.host.sha_file(self.h.root / "later.json")

    def integrate(self):
        self.h.git_at(self.h.cwd, "merge", "-q", "--no-edit", self.proof["base"])
        self.revision = self.h.git_at(self.h.cwd, "rev-parse", "HEAD")

    def repair(self, invalidated=None):
        h, c = self.h, self.c
        worker = h.state("integrate")["attempts"][-1]["agent_id"]
        evidence = dict(revision=self.revision)
        findings = "Integration lacks the updated module contract."
        if invalidated:
            findings = "Starting input failed independent recheck " + invalidated
            evidence["reassessment"] = invalidated
        h.finish(worker, findings)
        receipt, digest = h.record("integrate", outcome="failed", executor=worker,
                                   evidence=evidence)
        h.world.close_worker(worker)
        h.world.write()
        history = [dict(assignment_id=receipt["assignment_id"], goal_id="integrate",
                        evidence=digest, rejected_commit=self.revision, findings=findings, round=1)]
        job, place, _ = h.native_bundle_and_intent(
            goal="repair", original_goal="integrate", original_route=h.route(),
            worker=worker, rejected_commit=self.revision, original_commit=c.suite.commit,
            findings=findings, title="SWE • SYN-2 • Repair", history=history,
            original_expires_at=c.case.hard, workspace_digest="1"*64, module_digest="2"*64)
        plan = dict(reproduce="Inspect the revision", cause="Missing update",
                    related="Check dependent pins", test="Verify the contract")
        spec = json.loads(job.read_text())
        spec["brief"] = spec["brief"].replace(
            "Findings:", "Correction plan: "+json.dumps(plan)+"\nFindings:")
        job.write_text(json.dumps(spec))
        raw = json.loads(place.read_text())
        raw.pop("expires_at")
        raw["correction"].pop("remaining_budget")
        raw["correction"].pop("original_expires_at")
        place.write_text(json.dumps(raw))
        self.failed = digest
        return job, place

    def test_finding_before_first_commit(self):
        """The checked starting revision was rejected before any new commit."""
        self.assertEqual(self.revision, self.c.suite.commit)
        digest = self.adverse(self.primary)
        files = self.repair(digest)
        self.assertEqual(self.revision, self.h.git_at(self.h.cwd, "rev-parse", "HEAD"))
        self.prove("repair", files, digest)

    def test_other_finding_cannot_reject_start(self):
        self.adverse(self.primary)
        files = self.repair("b" * 64)
        before = self.c.case.charges()
        with self.assertRaisesRegex(ValueError, "baseline must predate"):
            self.h.deliver(*files)
        self.assertEqual(self.c.case.charges(), before)

    def test_ancestor_reassessed_between_reservation_and_settlement(self):
        self.integrate()
        h, suite = self.h, self.c.suite
        worker = h.state("integrate")["attempts"][-1]["agent_id"]
        h.finish(worker, "Ready for review")
        h.record("integrate", outcome="verified", executor=worker, evidence={"revision": self.revision})
        h.world.close_worker(worker)
        h.world.write()
        suite.receipt = h.root / "integrate.evidence.json"
        suite.commit, suite.writer, self.c.case.worker = self.revision, "integrate", worker
        order = suite.propose("QA")
        job, place = suite.files(order)
        goal, binding = order["assignment"]["goal_id"], order["binding"]
        self.assertEqual(h.deliver(job, place, binding=binding, excluded=("red",))["status"], "accepted")
        h.world.process_requests()
        suite.terminal(job, place, binding, "PASS")
        sealed = h.state(goal)
        attempt = sealed["attempts"][-1]
        self.assertEqual(sealed["delivery"]["review_findings"], {})
        charges = self.c.case.charges()
        digest = self.adverse(self.primary)

        def record(outcome, verdict):
            return h.record(goal, outcome=outcome, executor=attempt["agent_id"], verifier=self.c.lead,
                            evidence=dict(revision=self.revision, role="QA", answer="PASS", verdict=verdict))[0]["recorded"]

        with self.assertRaisesRegex(guidance.GuidanceError, "reassessed"):
            record("verified", "pass")
        self.assertTrue(record("inconclusive", "unconfirmed"))
        self.assertFalse(record("inconclusive", "unconfirmed"))
        self.assertEqual(h.state(goal), sealed)
        self.assertEqual(self.c.case.charges(), charges)
        with delivery._snapshot(h.project) as db:
            key = (attempt["assignment_id"],)
            self.assertEqual(db.execute("SELECT outcome FROM results WHERE assignment_id=?", key).fetchone(), ("inconclusive",))
            self.assertEqual(db.execute("SELECT action FROM delivery_receipts WHERE assignment_id=?", key).fetchone(), (None,))
            self.assertEqual(db.execute("SELECT evidence_hash FROM reassessments WHERE assignment_id=?",
                                        (self.ancestor,)).fetchone(), (digest,))

        h.world.close_worker(attempt["agent_id"])
        h.world.write()
        fresh = suite.propose("QA")
        self.assertEqual(fresh["predecessor"], attempt["assignment_id"])
        self.assertIn(digest, fresh["assignment"]["brief"])
        self.assertIn(self.ancestor, fresh["assignment"]["brief"])
        self.assertEqual(fresh, suite.propose("QA"))
        self.assertEqual(self.c.case.charges(), charges)

        def recheck(state):
            pending = state["delivery"]["review_findings"]
            key, = pending
            self.assertEqual(pending[key]["source"], digest)
            self.assertNotEqual(state["attempts"][-1]["agent_id"], attempt["agent_id"])
            checked = {key: dict(outcome="refuted", check="Read the integration commit",
                                 observed="The integration includes the required update.")}
            return "Review dispositions: " + json.dumps(checked) + "\nPASS"

        suite.verify("QA", "pass", issued=fresh, report=recheck)
        self.assertEqual(self.c.case.charges(), charges + 1)

    def test_late_ancestor_before_correction(self):
        self.integrate()
        files = self.repair()
        digest = self.adverse(self.primary)
        self.prove("repair", files, digest)

    def test_late_ancestor_after_success(self):
        self.integrate()
        current = self.x.settle("integrate", self.h.cwd)
        digest = self.adverse(self.primary)
        with self.assertRaisesRegex(ValueError, "writer_unsettled"):
            self.x.publish("module", current["checks"])
        files = self.x.files("repair", follows=dict(current, base=self.proof["base"]))
        self.prove("repair", files, digest)

    def prove(self, goal, files, digest):
        h, x = self.h, self.x
        before = self.c.case.charges()
        for _ in range(2):
            self.assertEqual(h.deliver(*files)["status"], "accepted")
        self.assertEqual(self.c.case.charges(), before + 1)
        state = h.state(goal)
        attempt = state["attempts"][-1]
        self.assertEqual(state["delivery"]["follows"]["reassessments"], {self.ancestor:digest})
        with self.assertRaises(guidance.GuidanceError):
            lifecycle.writer_result(state, dict(revision=self.revision))
        if self.revision == self.c.suite.commit:
            self.integrate()
        rev = h.commit_file("change", "new verified fix")
        message = "Ready"
        if "correction_proof" in state:
            proof = dict(scope=[attempt["assignment_id"], self.failed, rev], examples="synthetic",
                         reproduction="Inspect the revision", cause="Missing update",
                         related="Check dependent pins", test="Verify contract", before="Absent", after="Present")
            message = "Correction proof: "+json.dumps(proof)
        def recheck(check):
            pending = check["delivery"]["review_findings"]
            sources = {digest}
            if "correction_proof" in state and "reassessment" not in json.loads(
                    (h.root / "integrate.evidence.json").read_bytes())["evidence"]:
                sources.add(self.failed)
            self.assertEqual({item["source"] for item in pending.values()}, sources)
            self.assertEqual(h.git_at(h.cwd, "show", rev + ":change"), "new verified fix")
            checked = {key: dict(outcome="fixed", check="Read change at " + rev,
                                 observed="The replacement contains new verified fix.") for key in pending}
            return "Review dispositions: " + json.dumps(checked) + "\nPASS"

        fresh = x.settle(goal, h.cwd, message=message, report=recheck)
        actors = [attempt["agent_id"], *[json.loads(Path(path).read_text())["executor"]
                                         for path in fresh["checks"]]]
        for actor in actors:
            orders = [m for m in h.world.agents[actor]["messages"] if m["kind"] == "order"]
            self.assertIn(self.ancestor, orders[-1]["text"])
            self.assertIn(digest, orders[-1]["text"])
        for insufficient in (fresh["checks"][:1], self.proof["checks"]):
            with self.assertRaises(ValueError):
                x.publish("module", insufficient)
        self.assertEqual(x.publish("module", fresh["checks"])["status"], "verified")
        with delivery._snapshot(h.project) as db:
            self.assertEqual(db.execute("SELECT evidence_hash FROM reassessments WHERE assignment_id=?",
                                        (self.ancestor,)).fetchone(), (digest,))
        original = Path(self.proof["checks"][0])
        fields = json.loads(original.read_text())
        evidence = fields.pop("evidence")
        fields.update(outcome="failed", original_evidence_hash=pair.host.sha_file(original))
        adverse = h.root / "adverse-review.json"
        adverse.write_text(json.dumps(dict(fields, evidence=dict(
            role=evidence["role"], revision=evidence["revision"],
            verdict="reject", answer="Another regression. REJECT"))))
        request = h.root / "reassess-review.json"
        request.write_text(json.dumps(dict(fields, evidence_path=str(adverse), original_evidence_path=str(original))))
        guidance.record(h.root, request)
        with self.assertRaisesRegex(ValueError, "writer_unsettled"):
            x.publish("module", fresh["checks"])

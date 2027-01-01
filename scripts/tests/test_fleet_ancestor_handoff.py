"""A late reassessment must survive automatic correction of a successor."""

import json
import unittest

import test_fleet_ancestor_repair as ancestor
import test_fleet_handoff_progress as progress
from kontor_fleet import delivery, lifecycle, watcher


class AncestorHandoff(unittest.TestCase):
    def test_rejected_successor_returns_to_its_own_writer(self):
        case = ancestor.LateCounterexample()
        self.addCleanup(case.doCleanups)
        case.setUp()
        case.integrate()
        h, c, x = case.h, case.c, case.x
        before = h.state("integrate")
        worker = before["attempts"][-1]["agent_id"]
        active = c.goal()["id"]
        mandate = before["delivery"]["id"]
        self.assertEqual(mandate, h.state(case.primary)["delivery"]["id"])
        h.finish(worker, "Ready for review")
        h.record("integrate", outcome="verified", executor=worker, evidence={"revision": case.revision})
        h.world.close_worker(worker)
        h.world.write()
        c.suite.receipt = h.root / "integrate.evidence.json"
        c.suite.commit, c.suite.writer, c.case.worker = case.revision, "integrate", worker

        def busy():
            h.world.parents = {c.lead: h.world.parents[c.lead]}
            h.world.parents[c.lead].update(status="running")
            h.world.write()

        c.checked("QA", "reject", during=busy)
        self.assertNotIn(c.reviewed[0], (worker, c.lead))
        digest = case.adverse(case.primary)
        charges = c.case.charges()
        cold = progress.HandoffProgress()
        cold.h, cold.g, cold.case, cold.w, cold.s = h, c, c.case, h.world, c.suite
        c.case.now = delivery.now()

        def intake(role, revision):
            native = sum(len(cold.orders(actor)) for actor in h.world.agents)
            h.world.lose_order_ack = True
            cold.restart()
            h.world.lose_order_ack = False
            cold.restart()
            goal, = cold.placed(role, revision)
            state = h.state(goal)
            self.assertEqual(state["delivery"]["id"], mandate)
            attempt = state["attempts"][-1]
            actor = attempt["agent_id"]
            history = cold.history()
            orders = cold.orders(actor)
            self.assertIn(digest, orders[-1]["text"])
            self.assertIn(case.ancestor, orders[-1]["text"])
            cold.restart()
            self.assertEqual(cold.history(), history)
            self.assertEqual(cold.orders(actor), orders)
            self.assertEqual(sum(len(cold.orders(a)) for a in h.world.agents), native + 1)
            self.assertEqual(list(cold.placed(role, revision)), [goal])
            self.assertEqual(h.world.parents[c.lead]["status"], "running")
            self.assertEqual(c.goal()["id"], active)
            self.assertNotEqual(c.goal()["status"], "done")
            accepted = cold.accept(actor, goal)
            self.assertEqual((accepted["parent"], accepted["delivery_id"]), (c.lead, mandate))
            self.assertEqual((accepted["role"], accepted["revision"], accepted["assignment_id"]),
                             (role, revision, attempt["assignment_id"]))
            return goal, state

        goal, state = intake("SWE", case.revision)
        self.assertEqual(state["correction_proof"]["failed_assignment_id"], before["attempts"][-1]["assignment_id"])
        self.assertEqual(state["delivery"]["follows"],
                         dict(before["delivery"]["follows"], reassessments={case.ancestor: digest}))
        self.assertEqual(state["attempts"][-1]["agent_id"], worker)
        self.assertEqual(c.case.charges(), charges + 1)
        failure = state["correction_proof"]["evidence"]
        repair = state["attempts"][-1]["assignment_id"]
        rev = h.commit_file("change", "repaired ancestor")
        proof = dict(scope=[repair, failure, rev],
                     examples="synthetic", reproduction="Inspect the revision", cause="Missing update",
                     related="Check dependent pins", test="Verify contract", before="Absent", after="Present")
        h.finish(worker, "Correction proof: " + json.dumps(proof))
        h.record(goal, outcome="verified", executor=worker, evidence={"revision": rev})
        h.world.close_worker(worker)
        h.world.write()
        c.suite.commit = rev
        h.world.observe_review = True
        _, state = intake("QA", rev)
        self.assertNotIn(state["attempts"][-1]["agent_id"], (worker, c.lead))
        review = state["delivery"]["review"]
        self.assertEqual(review["writer"], repair)
        self.assertEqual(review["reassessments"], {case.ancestor: digest})
        self.assertEqual((review["role"], review["revision"]), ("QA", rev))
        self.assertEqual(c.case.charges(), charges + 2)
        def verify_ancestor(issued):
            obligations = issued["delivery"].get("review_findings", {})
            with self.assertRaisesRegex(ValueError, "prior finding"):
                lifecycle.dispositions(obligations, issued["attempts"][-1], "PASS")
            key, = [name for name, item in obligations.items() if item["source"] == digest]
            self.assertIn(key, cold.orders(issued["attempts"][-1]["agent_id"])[-1]["text"])
            self.assertEqual(h.git_at(h.cwd, "show", rev + ":change"), "repaired ancestor")
            answer = {key: dict(outcome="fixed", check="Read the repaired input at " + rev,
                                observed="The change file contains repaired ancestor.")}
            return "Review dispositions: " + json.dumps(answer) + "\nPASS"

        cold.record_service_review(charges + 2, retained=True, report=verify_ancestor)
        self.assertEqual(h.world.parents[c.lead]["status"], "running")
        self.assertEqual(c.goal()["id"], active)
        # The settled review owes the original lead one notice, never a new order.
        self.assertTrue(watcher.pending(h.project))
        totals = cold.history()
        count = len(h.world.requests())
        pending, = cold.restart()
        event = pending["recovery"]
        self.assertEqual((event["reason"], event["notice"]), ("review_settled", "pending"))
        self.assertEqual(len(h.world.requests()), count)
        self.assertEqual(cold.history(), totals)

        # Add the original owner's idle, empty timeline to the synthetic SDK.
        h.world.parents[c.lead].update(status="idle", waitingOn=0)
        h.world.write()
        sdk = h.cli / "node_modules/@getpaseo/client/fixture.js"
        original = sdk.read_text()
        point = "    return doc.pages?.[id] ?? doc.page;"
        self.assertIn(point, original)
        sdk.write_text(original.replace(point, """
    if (id===%s) return {agentId:id,agent:doc.agents[id],projection:"projected",direction:"tail",
      epoch:"fixture",activeSegmentStartSeq:0,retirements:[],staleCursor:false,gap:false,reset:false,
      hasNewer:false,hasOlder:false,error:null,entries:[],window:{minSeq:0,maxSeq:0,nextSeq:1}};
""" % json.dumps(c.lead) + point))
        try:
            settled, = cold.restart()
            self.assertEqual(settled["recovery"], dict(event, notice="queued"))
            self.assertEqual(cold.restart(), [])
        finally:
            sdk.write_text(original)
        notice, = h.world.requests()[count:]
        self.assertEqual(notice["id"], c.lead)
        self.assertIn(event["event"], notice["text"])
        self.assertEqual(cold.history(), dict(totals, supervised=0))
        self.assertFalse(watcher.pending(h.project))
        with delivery._snapshot(h.project) as db:
            findings = dict(db.execute("SELECT assignment_id,evidence_hash FROM reassessments"))
            self.assertEqual(findings, {case.ancestor: digest, before["attempts"][-1]["assignment_id"]: failure})
        with self.assertRaises(ValueError):
            x.publish("module", case.proof["checks"])

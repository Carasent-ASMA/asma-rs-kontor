"""Recording a sealed review does not require authority to launch the next one."""
import unittest

import test_fleet_handoff_progress as progress
from kontor_fleet import delivery, guidance, watcher


class ReturnedReview(unittest.TestCase):
    def returned(self, decision, audit=True):
        method = "test_required_audit_follows_qa" if audit else "test_qa_pass_never_generates_correction"
        c = progress.HandoffProgress(method)
        self.addCleanup(c.doCleanups)
        c.setUp()
        c.case.start()
        c.s.settle(c.case.root, 0)
        proposal = c.s.propose("QA")
        job, place = c.s.files(proposal)
        goal = proposal["assignment"]["goal_id"]
        binding = proposal["binding"]
        self.assertEqual(c.h.deliver(job, place, binding=binding, excluded=("red",))["status"], "accepted")
        c.w.process_requests()
        attempt = c.h.state(goal)["attempts"][-1]
        actor = attempt["agent_id"]
        c.s.terminal(job, place, binding, "pass")
        if decision == "done":
            self.assertEqual(c.g.finish()["status"], "needs")
        c.g.tap(decision)
        result, digest = c.h.record(goal, outcome="verified", executor=actor,
                                    evidence=dict(revision=c.s.commit, verdict="pass", role="QA",
                                                  answer="PASS", order=goal))
        self.assertTrue(result["recorded"])
        self.assertFalse(guidance.record(c.h.root, c.h.root / (goal+".result.json"))["recorded"])
        c.w.close_worker(actor)
        c.w.write()
        with delivery._snapshot(c.h.project) as db:
            self.assertEqual(db.execute("SELECT outcome,evidence_hash FROM results WHERE assignment_id=?",
                                        (attempt["assignment_id"],)).fetchall(), [("verified", digest)])
            self.assertEqual(db.execute("SELECT verdict,revision FROM review_measures WHERE assignment_id=?",
                                        (attempt["assignment_id"],)).fetchall(), [("pass", c.s.commit)])
        c.restart()
        self.assertEqual(c.case.charges(), 2)
        self.assertFalse(list(c.placed("AUD", c.s.commit)))
        self.assertEqual(c.g.goal()["status"], dict(pause="paused", stop="stopped", done="done")[decision])
        return c

    def assert_one_audit(self, c):
        c.restart()
        c.restart()
        goal, = c.placed("AUD", c.s.commit)
        auditor = c.h.state(goal)["attempts"][-1]["agent_id"]
        self.assertEqual(c.accept(auditor, goal)["role"], "AUD")
        self.assertEqual(c.case.charges(), 3)

    def test_pause_then_resume(self):
        c = self.returned("pause")
        c.g.tap("resume")
        self.assert_one_audit(c)

    def test_start_after_stop(self):
        c = self.returned("stop")
        c.g.tap("start")
        self.assert_one_audit(c)

    def test_reopen_after_close_without_proof(self):
        c = self.returned("done")
        goal = c.g.goal()
        draft = {key: goal[key] for key in ("name", "result", "merge", "release", "limit")}
        c.g.tap("save", draft=draft)
        self.assert_one_audit(c)

    def test_stop(self):
        c = self.returned("stop")
        c.restart()
        self.assertEqual(c.case.charges(), 2)

    def test_stop_with_no_handoff_retires_the_settled_watch(self):
        c = self.returned("stop", audit=False)
        with delivery._snapshot(c.h.project) as db:
            self.assertEqual(db.execute("SELECT notice FROM recovery_events").fetchall(), [("local",)])
        self.assertEqual(c.restart(), [])
        self.assertFalse(watcher.pending(c.h.project))
        self.assertEqual(c.history()["results"], 2)
        self.assertEqual(c.case.charges(), 2)

    def test_no_audit_due(self):
        c = self.returned("pause", audit=False)
        c.g.tap("resume")
        row, = c.restart()
        self.assertEqual(row["recovery"]["reason"], "review_settled")
        self.assertEqual(c.case.charges(), 2)
        self.assertFalse(list(c.placed("AUD", c.s.commit)))

    def test_close_without_proof(self):
        c = self.returned("done")
        self.assertFalse(c.g.goal()["proven"])

    def test_handed_over_correction_needs_its_own_result(self):
        c = progress.HandoffProgress("test_required_audit_follows_qa")
        self.addCleanup(c.doCleanups)
        c.setUp()
        c.reject(record=False)
        c.restart()
        c.w.lose_order_ack = False
        correction, = c.placed("SWE", c.s.commit)
        c.correct_value(correction, 1, record=False)
        c.w.observe_review = True
        c.expect_recheck()
        rows = c.record_service_review(4, retained=True, pending_writer=True, report=c.verify_value)
        wait, = [r for r in rows if r.get("reason") == "writer_unsettled"]
        self.assertEqual((wait["owner"], wait["task"]), (c.g.lead, "SYN-2"))
        self.assertFalse(list(c.placed("AUD", c.s.commit)))
        c.h.record(correction, outcome="verified", executor=c.case.worker, evidence={"revision": c.s.commit})
        c.restart()
        c.restart()
        audit, = c.placed("AUD", c.s.commit)
        self.assertEqual(c.h.state(audit)["delivery"]["review"]["writer"],
                         c.h.state(correction)["attempts"][-1]["assignment_id"])
        self.assertEqual(c.case.charges(), 5)

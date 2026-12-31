"""A finished pre-goal builder keeps its own order and gets ordinary independent reviews."""
import os
import unittest
from unittest.mock import patch

import test_fleet_lead_goal as fixture
import test_fleet_lead_corrections as native
from kontor_fleet import delegation, delivery, dispatch, guidance, lifecycle, team


class PriorWriter(unittest.TestCase):
    def prepare(self, *, started=False):
        f = self.f = fixture.LeadGoal()
        f.setUp()
        self.addCleanup(f.doCleanups)
        self.h = h = f.h
        if started:
            f.begin(epic="SYN-1", merge=True, release="this Mac")
        self.state = f.case.start()
        self.assignment = self.state["attempts"][-1]["assignment_id"]
        h.finish(f.case.worker, "Ready for review")
        self.commit = h.commit_file("new.txt", "ready")
        self.frozen = h.root / "frozen"
        h.git_at(h.cwd, "worktree", "add", "-qb", "verify", str(self.frozen), self.commit)
        if not started:
            f.begin(epic="SYN-1", merge=True, release="this Mac")
        self.order = dict(f.order, initial_qa={"SYN-2": dict(cwd=str(self.frozen), workspace_id="w2")})
        self.enterContext(patch.object(team, "_supervisor", return_value=f.watch))

    def test_check_then_audit(self):
        self.check_then_audit(started=False)

    def test_direct_between_start_and_plan_can_reach_release(self):
        self.check_then_audit(started=True)

    def check_then_audit(self, started):
        self.prepare(started=started)
        f, h, frozen, commit = self.f, self.h, self.frozen, self.commit
        result = f.plan(self.order)
        self.assertEqual(result["status"], "active", result)
        self.assertEqual(result["started_before"], ["SYN-2"])
        placement = dict(delivery_id=result["delivery_id"], task="SYN-2")
        with self.assertRaisesRegex(ValueError, "existing_order"):
            delivery.task_terms(placement)
        self.assertEqual(h.state(f.case.root), self.state)
        with self.assertRaisesRegex(ValueError, "independent_revision_required"):
            h.record(f.case.root, outcome="verified", executor=f.case.worker, evidence=dict(revision=commit))
        brief = h.root / "brief"
        brief.write_text("QA • SYN-2 • Review the frozen result\nVerify the file.")
        bundle = h.root / "check-bundle"
        bundle.mkdir(mode=0o700)
        (bundle / "links").mkdir(mode=0o700)
        (bundle / "links/0001").symlink_to(os.path.relpath(brief, bundle / "links"))
        (bundle / "QA.md").write_text(
            f"Verified QA v1\nCheckout: {frozen}\nCommit: {commit}\nRead links/0001.\n"
        )
        (bundle / "QA.md").chmod(0o600)
        proposal = lifecycle.cycle(h.root, "SYN-1", "SYN-2", "QA", brief, bundle, None,
                                   pending_writer=self.assignment)
        self.assertEqual(proposal["placement"]["expires_at"], f.case.hard)
        job, place = f.suite.files(proposal)
        goal = proposal["assignment"]["goal_id"]
        listed = dispatch._listed

        def spaces(*args):
            result = listed(*args)
            if args == ("workspace", "ls"):
                result.append(dict(name="ASW • SYN-2 • INITIAL QA", project=native.PROJECT_NAME,
                                   workspaceId="w2", isolation="worktree", cwd=str(frozen)))
            return result

        with patch.object(dispatch, "_listed", side_effect=spaces):
            self.assertEqual(h.deliver(job, place, binding=proposal["binding"], excluded=("red",))["status"], "accepted")
            reviewer = h.state(goal)["attempts"][-1]["agent_id"]
            h.world.process_requests()
            with patch.dict(os.environ, PASEO_AGENT_ID=reviewer):
                self.assertEqual(delegation.accept(h.root, goal, f.watch)["executor"], reviewer)
            f.suite.terminal(job, place, proposal["binding"], "pass")
        h.record(goal, outcome="verified", executor=reviewer,
                 evidence=dict(revision=commit, role="QA", verdict="pass", answer="PASS"))
        qa = h.root / (goal + ".evidence.json")
        self.assertEqual(h.state(f.case.root), self.state)
        settled, _ = h.record(f.case.root, outcome="verified", executor=f.case.worker, verifier=reviewer,
                              evidence=dict(revision=commit, initial_qa_receipt=str(qa)))
        self.assertTrue(settled["recorded"])
        h.world.close_worker(f.case.worker)
        h.world.close_worker(reviewer)
        h.world.write()
        self.assertIn("independent audit", f.finish(qa)["action"])
        f.suite.writer = f.case.root
        f.suite.receipt = h.root / (f.case.root + ".evidence.json")
        f.suite.commit = commit
        with self.assertRaises(ValueError):
            fixture.lead_goal.release_check(f.watch, "SYN-2", commit, [str(qa)])
        audit = f.checked("AUD")
        for place in (None, "this Mac"):
            approval = fixture.lead_goal.release_check(f.watch, "SYN-2", commit, [str(qa), str(audit)], place)
            self.assertEqual(approval["status"], "verified")
        self.assertEqual(f.finish(qa, audit)["status"], "done")

    def test_extend_after_direct_order_under_this_goal(self):
        self.prepare(started=True)
        f = self.f
        self.assertEqual(self.state["attempts"][-1]["goal_run"], f.goal()["id"])
        other = f.plan(dict(f.order, tasks=f.second_task()))
        self.assertEqual(other["started_before"], ["SYN-2"])
        self.assertEqual(f.plan()["reason"], "existing_order")
        result = f.plan(self.order)
        self.assertEqual(result["status"], "active", result)
        self.assertEqual(f.plan(self.order)["delivery_id"], other["delivery_id"])
        self.assertEqual(team.inspect(self.h.root, "SYN-1", "SYN-2", f.watch)["bindings"].keys(), {"QA", "AUD"})
        self.assertEqual(self.h.state(f.case.root), self.state)

    def test_requires_original_owner_clean_revision_and_finished_session(self):
        self.prepare()
        f, h = self.f, self.h
        writer = h.world.agents[f.case.worker]
        writer["status"] = "running"
        h.world.write()
        self.assertEqual(f.plan(self.order)["status"], "held")
        writer["status"] = "idle"
        h.world.write()
        changed = dict(self.order["tasks"]["SYN-2"], baseline=self.commit)
        self.assertEqual(f.plan(dict(self.order, tasks={"SYN-2": changed}))["reason"], "writer_unsettled")
        dirty = self.frozen / "untracked"
        dirty.write_text("wrong checkout")
        self.assertEqual(f.plan(self.order)["status"], "held")
        dirty.unlink()
        with patch.object(delivery, "now", return_value=delivery._utc(f.case.hard)):
            self.assertEqual(f.plan(self.order)["reason"], "hard_deadline")
        f.watch.read_grant.return_value = ({}, "e" * 64)
        self.assertEqual(f.plan(self.order)["reason"], "missing_authority")
        self.assertFalse(f.records())
        self.assertEqual(h.state(f.case.root), self.state)

    def test_preserve_stop_and_recheck_order_watch_and_slot(self):
        self.prepare()
        f, h = self.f, self.h
        result = f.plan(self.order)
        identity = result["delivery_id"]

        def pending():
            with delivery._snapshot(h.project) as db:
                return team.pending(db, identity, "SYN-2", self.assignment, self.commit)

        self.assertEqual(pending()["writer"], self.assignment)
        f.tap("pause")
        with self.assertRaisesRegex(ValueError, "paused"):
            pending()
        f.tap("resume")
        self.assertEqual(pending()["writer"], self.assignment)
        with guidance._history(h.project) as db:
            for statement in (
                "DELETE FROM supervised",
                "DELETE FROM slots",
                """UPDATE dispatch SET body=json_set(body,'$.attempts[#-1].parent_input.owner','other')""",
                """INSERT INTO dispatch(goal,revision,body)
                   SELECT 'later',revision,json_set(body,'$.phase','placing') FROM dispatch""",
            ):
                with self.subTest(statement=statement), self.assertRaises(ValueError):
                    db.execute("SAVEPOINT change")
                    try:
                        db.execute(statement)
                        team.pending(db, identity, "SYN-2", self.assignment, self.commit)
                    finally:
                        db.execute("ROLLBACK TO change")
                        db.execute("RELEASE change")
        self.assertEqual(h.state(f.case.root), self.state)

    def test_settled_writer_stays_outside(self):
        self.prepare()
        f = self.f
        self.h.record(f.case.root, outcome="verified", executor=f.case.worker, evidence=dict(revision=self.commit))
        self.assertEqual(f.plan(self.order)["status"], "held")
        self.assertFalse(f.records())

"""Executor overlap must be observable in separate worktrees, not inferred from queue counts."""
import json
import threading
import unittest
from concurrent.futures import ThreadPoolExecutor
from unittest.mock import patch

import test_fleet_lead_goal as goals
import test_fleet_supervised_corrections as host
from kontor_fleet import lead_goal, lifecycle


def overlap(test, world, roots, start, finishes):
    """Launch worker one, then require worker two to act before the first may finish."""
    barrier = threading.Barrier(2, timeout=65)
    done = threading.Event()
    started = threading.Event()
    events = []

    def execute(key, worker):
        agent = world.agents[worker]
        test.assertEqual(agent["status"], "running")
        test.assertEqual(agent["cwd"], str(roots[key]))
        order, = (item for item in agent["messages"] if item["kind"] == "order")
        path = roots[key] / "generated"
        path.write_text(order["message_id"])
        events.append(("start", key))
        started.set()
        barrier.wait()
        if finishes[1] == key:
            test.assertTrue(done.wait(10))
        test.assertEqual(agent["status"], "running")
        test.assertEqual(path.read_text(), order["message_id"])
        events.append(("finish", key))
        done.set()

    with ThreadPoolExecutor(max_workers=2) as pool:
        jobs = []
        try:
            for key in roots:
                worker = start(key)
                jobs.append(pool.submit(execute, key, worker))
                test.assertTrue(started.wait(5))
            for job in jobs:
                job.result()
        finally:
            barrier.abort()
    test.assertEqual(events, [("start", k) for k in roots] + [("finish", k) for k in finishes])
    print("executor events", events)


def with_sibling(world):
    native = world.paseo

    def workspaces(args):
        response = native(args)
        if args[:2] == ["workspace", "ls"]:
            row, = json.loads(response.stdout)
            sibling = dict(row, name="TSW • SYN-3", workspaceId="other", cwd=world.sibling)
            response.stdout = json.dumps([row, sibling])
        return response

    return workspaces


class DeliveryOverlap(unittest.TestCase):
    def setUp(self):
        g = self.g = goals.LeadGoal()
        self.addCleanup(g.doCleanups)
        g.setUp()
        h = self.h = g.h
        self.other = h.root / "sibling"
        h.git_at(h.cwd, "worktree", "add", "-qb", "sibling", str(self.other))
        self.roots = {"SYN-2": h.cwd, "SYN-3": self.other}
        self.binding = "team/north/implement"
        policy = h.config / "fleet.yml"
        policy.write_text(policy.read_text().replace(
            "rules:", "  team/north/implement: build\n  team/north/check: check\nrules:"))
        h.world.sibling = str(self.other)
        self.enterContext(patch.object(h.world, "paseo", with_sibling(h.world)))
        g.begin()
        g.order["tasks"]["SYN-3"] = dict(g.order["tasks"]["SYN-2"], binding=self.binding,
                                           cwd=str(self.other), workspace_id="other")
        plan = g.plan()
        self.assertEqual(plan["status"], "active", plan)
        bundle = h.root / "sibling-bundle"
        digest, directive = host.write_swe_bundle(bundle, cwd=self.other, commit=h.original_commit,
                                                  workspace=h.workspace, workspace_commit=h.workspace_commit)
        self.job = h.write_assignment("second", "SWE", "implementation", "consequential",
                                      "SWE • SYN-3 • Do independent work\n" + directive)
        self.place = h.write_placement("second", task="SYN-3", commit=h.original_commit,
                                       bundle=bundle, digest=digest, expires=g.case.hard)
        self.place.write_text(json.dumps(dict(json.loads(self.place.read_text()), cwd=str(self.other),
                                              workspace_id="other")))

    def start(self, task):
        if task == "SYN-2":
            state = self.g.case.start()
            plan = lifecycle.extension(state["delivery"]["id"])
            self.assertEqual(lifecycle.reviewers(plan, "SYN-3").keys(), {"QA"})
            return self.g.case.worker
        result = self.h.deliver(self.job, self.place, binding=self.binding)
        self.assertEqual(result["status"], "accepted")
        self.h.world.process_requests()
        return self.h.state("second")["attempts"][-1]["agent_id"]

    def test_two_teams_progress_with_one_open_question(self):
        question = "Should the first ticket also include the optional view?"
        lead_goal.submit("say", dict(kind="needs", text=question))
        overlap(self, self.h.world, self.roots, self.start, ("SYN-3", "SYN-2"))
        self.assertEqual(self.g.goal()["now"], question)
        self.assertEqual(self.g.case.charges(), 2)

    def test_wait_for_one_review_leaves_other_task_running(self):
        answer = lead_goal.submit("say", dict(kind="waiting", text="Check the first ticket.",
                                              epic="SYN-1", task="SYN-2", role="QA"))
        self.assertEqual(answer["status"], "waiting")
        overlap(self, self.h.world, self.roots, self.start, ("SYN-2", "SYN-3"))
        self.assertEqual(self.g.case.charges(), 2)

    def test_other_ticket_can_publish_but_same_ticket_and_global_holds_block(self):
        g = self.g
        g.tap("save", draft=dict(goals.DRAFT, merge=True))
        g.case.start()
        g.suite.settle(g.case.root, 0)
        qa = g.checked("QA")

        def check():
            return lead_goal.release_check(g.watch, "SYN-2", g.suite.commit, [str(qa)])

        for task in ("SYN-3", "SYN-2"):
            result = lead_goal.submit("say", dict(kind="needs", task=task, text="Which layout?"))
            self.assertEqual(result["status"], "needs")
            if task == "SYN-3":
                self.assertEqual(check()["status"], "verified")
            else:
                with self.assertRaisesRegex(ValueError, "goal_waiting"):
                    check()
            g.tap("answered")
        lead_goal.submit("say", dict(kind="waiting", epic="SYN-1", task="SYN-3", role="QA", text="Other review."))
        self.assertEqual(check()["status"], "verified")
        g.tap("pause")
        with self.assertRaises(ValueError):
            check()

    def test_interrupted_sibling_does_not_hold_ready_revision(self):
        g = self.g
        g.tap("save", draft=dict(goals.DRAFT, merge=True))
        self.start("SYN-2")
        second = self.start("SYN-3")
        self.h.world.usage_limit(second)
        g.suite.settle(g.case.root, 0)
        qa = g.checked("QA")
        self.assertEqual(lead_goal.release_check(g.watch, "SYN-2", g.suite.commit,
                                                 [str(qa)])["status"], "verified")
        self.assertNotEqual(g.finish(qa)["status"], "done")
        self.assertEqual(g.case.charges(), 3)
        self.assertEqual(len(self.h.state("second")["attempts"]), 1)

    def test_last_run_cannot_be_spent_twice(self):
        self.g.tap("save", draft=dict(goals.DRAFT, limit=dict(runs=1)))
        self.start("SYN-2")
        with self.assertRaisesRegex(ValueError, "goal_limit"):
            self.start("SYN-3")
        self.assertEqual(self.g.case.charges(), 1)
        self.assertEqual(len(self.h.world.agents), 1)

    def test_workspace_alias_and_shared_branch_are_exclusive(self):
        from kontor_fleet import delivery, handoff
        self.start("SYN-2")
        state = self.h.state(self.g.case.root)
        alias = self.h.root / "alias"
        alias.symlink_to(self.h.cwd, target_is_directory=True)
        old = state["swe_identity"]
        shared = self.h.git_at(self.other, "rev-parse", "--absolute-git-dir")
        with delivery._snapshot(self.h.project) as db:
            for root, ref in ((alias, "refs/heads/sibling"), (self.other, old["ref"])):
                sibling = dict(state, slot="another", swe_identity=dict(old, root=str(root), git_dir=shared, ref=ref))
                with self.assertRaisesRegex(ValueError, "checkout_occupied"):
                    handoff.target(db, "second", sibling)
            sibling["swe_identity"]["ref"] = "refs/heads/sibling"
            handoff.target(db, "second", sibling)
        self.assertEqual(self.g.case.charges(), 1)

    def test_sibling_start_cannot_strand_the_only_fundable_review(self):
        g = self.g
        g.tap("save", draft=dict(goals.DRAFT, limit=dict(runs=2)))
        self.start("SYN-2")
        g.suite.settle(g.case.root, 0)
        with self.assertRaisesRegex(ValueError, "review_budget"):
            self.start("SYN-3")
        self.assertEqual(g.case.charges(), 1)
        g.checked("QA")
        self.assertEqual(g.case.charges(), 2)

    def test_identical_question_reuses_answer_only_for_unchanged_scope(self):
        first = dict(kind="needs", text="Which layout?", task="SYN-2")
        self.assertEqual(lead_goal.submit("say", first)["status"], "needs")
        previous = self.g.goal()
        self.assertEqual(lead_goal.submit("say", first)["status"], "needs")
        self.assertEqual(previous, self.g.goal())
        self.g.tap("answered")
        answered = self.g.goal()
        self.assertEqual(lead_goal.submit("say", first)["status"], "answer_available")
        self.assertEqual(answered, self.g.goal())
        self.assertEqual(lead_goal.submit("say", dict(first, task="SYN-3"))["status"], "needs")
        self.g.tap("answered")
        self.g.tap("save", draft=dict(goals.DRAFT, result="An updated result."))
        self.assertEqual(lead_goal.submit("say", first)["status"], "needs")
        self.assertFalse(self.g.goal()["release"])

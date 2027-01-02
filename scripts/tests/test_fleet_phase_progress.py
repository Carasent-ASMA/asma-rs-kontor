"""Scheduling transitions with actual Direct order receipts on disposable targets."""

import json
import os
import unittest
import uuid
from unittest.mock import patch

from test_fleet_delivery_overlap import overlap
import test_fleet_handoff_progress as handoffs
import test_fleet_lead_goal as goals
from kontor_fleet import delivery, lead_goal


class Phases(unittest.TestCase):
    def prepare(self, runs, *, audit=False, start=True, capacity=False, role=None):
        case = self.case = handoffs.HandoffProgress("test_busy_lead_rejection_and_independent_sibling_check")
        self.addCleanup(case.doCleanups)
        original = goals.LeadGoal.plan

        def plan(g, order=None):
            # The owner must already hold this role when the plan binds it.
            if role:
                g.h.world.parents[g.lead].setdefault("labels", {})["role"] = role
                g.h.world.write()
            if capacity:
                g.order["tasks"].update(g.second_task("SYN-4"))
            if audit:
                file = g.h.config / "fleet.yml"
                file.write_text(file.read_text().replace("rules:", "  team/north/audit: check\nrules:"))
                order = dict(g.order, required_audits=["SYN-2", "SYN-3"])
            return original(g, order)

        with patch.object(goals.LeadGoal, "plan", plan):
            case.setUp()
        self.g, self.x, self.h = case.g, case.overlap, case.h
        self.limit(runs)
        self.assertTrue(self.g.goal()["merge"])
        self.assertEqual(self.g.goal()["limit"]["runs"], runs)
        if start:
            self.g.case.start()
            self.assertEqual(self.g.case.charges(), 1)

    def limit(self, runs):
        self.g.tap("save", draft=dict(goals.DRAFT, merge=True, limit=dict(runs=runs)))

    def sent(self):
        return sum(m["kind"] == "order" for a in self.h.world.agents.values() for m in a["messages"])

    def resumed(self, count):
        for _ in range(2):
            self.case.restart()
            self.assertEqual(self.g.case.charges(), count)
            self.assertEqual(self.sent(), count)
            worker = self.h.state("second")["attempts"][-1]["agent_id"]
            self.assertEqual(len(self.case.orders(worker)), 1)
            self.assertEqual(self.h.world.agents[worker]["status"], "running")
        self.case.accept(worker, "second")

    def test_four_runs_finish_one_then_resume_with_six(self):
        self.prepare(4, audit=True)
        with self.assertRaisesRegex(ValueError, "review_budget"):
            self.x.start("SYN-3")
        self.assertEqual(self.sent(), 1)
        self.g.suite.settle(self.g.case.root, 0)
        qa = self.g.checked("QA")
        aud = self.g.checked("AUD")
        self.assertEqual(lead_goal.release_check(
            self.g.watch, "SYN-2", self.g.suite.commit, [str(qa), str(aud)])["status"], "verified")
        self.case.restart()
        self.assertEqual(self.g.case.charges(), 3)
        self.limit(6)
        self.resumed(4)

    def test_one_run_restarts_after_limit_returns(self):
        self.prepare(1)
        with self.assertRaisesRegex(ValueError, "goal_limit"):
            self.x.start("SYN-3")
        self.case.restart()
        self.assertEqual(self.g.case.charges(), 1)
        self.limit(4)
        self.resumed(2)

    def test_running_occupant_releases_the_only_available_seat(self):
        self.prepare(6)
        occupied = str(uuid.uuid4())
        row = self.h.world.worker(occupied, "Occupied", dict(role="QA"),
                                  provider="codex", model="model-r", mode="default")
        row.update(workspaceId="other", cwd=str(self.x.other), status="running")
        with self.assertRaises(ValueError):
            self.x.start("SYN-3")
        self.case.restart()
        self.assertEqual(self.g.case.charges(), 1)
        self.assertEqual(self.sent(), 1)
        self.h.world.close_worker(occupied)
        self.resumed(2)

    def test_reserved_filing_answer_survives_another_question(self):
        self.prepare(6)
        first = dict(kind="needs", task="SYN-3",
                     text="Should I file a separate issue for the lost proof and refused lookup?")
        self.assertEqual(lead_goal.submit("say", first)["status"], "needs")
        self.g.tap("answered")
        other = dict(first, text="Is physical device verification required?")
        self.assertEqual(lead_goal.submit("say", other)["status"], "needs")
        self.g.tap("answered")
        self.case.restart()
        self.assertEqual(lead_goal.submit("say", first)["status"], "answer_available")
        self.assertFalse(self.g.goal()["release"])

    def test_six_runs_fund_both_executors_with_audits(self):
        self.prepare(6, audit=True, start=False)
        self.assertEqual(list(self.h.world.parents), [self.g.lead])
        self.h.world.parents[self.g.lead]["status"] = "running"

        def start(task):
            if task == "SYN-2":
                self.g.case.start()
                return self.g.case.worker
            return self.x.start(task)

        overlap(self, self.h.world, self.x.roots, start, ("SYN-3", "SYN-2"))
        self.assertEqual(self.g.case.charges(), 2)
        self.assertEqual(self.sent(), 2)
        self.assertEqual(self.g.goal()["status"], "working")

    def test_blocked_front_batch_cannot_hide_a_funded_order_after_restart(self):
        self.prepare(6)
        # These original requests cannot be replayed after the assignment
        # files change. Cursor rotation must still reach the unchanged fifth.
        self.h.world.grant = None
        fields = json.loads(self.x.job.read_text())
        for i in range(4):
            held = self.h.write_assignment(**dict(
                goal=f"held-{i}", **{k: v for k, v in fields.items() if k != "goal_id"}))
            with self.assertRaisesRegex(ValueError, "watcher grant"):
                self.h.deliver(held, self.x.place, binding=self.x.binding)
            held.write_text("changed after refusal")
        with self.assertRaisesRegex(ValueError, "watcher grant"):
            self.x.start("SYN-3")
        self.h.world.grant = goals.GRANT
        rows = self.case.restart()
        blocked = [row for row in rows if row.get("reason") == "checkpoint_mismatch"]
        self.assertEqual(len(blocked), 4)
        self.assertTrue(all(row["owner"] == self.g.lead for row in blocked))
        self.assertEqual(self.sent(), 1)
        self.resumed(2)

    def test_successor_binds_its_own_chat_after_stop(self):
        self.prepare(6, start=False, role="TPM")
        self.g.tap("stop")
        self.assertEqual(self.g.goal()["status"], "stopped")
        w = self.h.world
        other = handoffs.host.LEAD_OTHER
        w.parents[other] = dict(w.parent(other, "next-session"), labels=dict(role="LSA"))
        w.write()
        with patch.dict(os.environ, PASEO_AGENT_ID=other), patch.object(self.g, "lead", other):
            self.g.begin()
            proposal = self.g.plan()
            self.assertEqual(proposal["status"], "active", proposal)
            self.assertEqual(self.sent(), 0)
            self.x.start("SYN-3")
            self.assertEqual(self.sent(), 1)
            self.assertEqual(self.g.case.charges(), 1)

    def test_busy_direct_owner_and_competing_lead(self):
        self.prepare(6, start=False, role="TPM")
        w = self.h.world
        owner = self.g.lead
        self.assertEqual(w.parents[owner]["labels"]["role"], "TPM")
        w.parents[owner].update(status="running")
        other = handoffs.host.LEAD_OTHER
        w.parents[other] = dict(w.parent(other, "competing-session"), labels=dict(role="LSA"))
        w.write()
        with patch.dict(os.environ, PASEO_AGENT_ID=other), patch.object(self.g, "lead", other):
            self.g.begin()
            proposal = self.g.plan()
            if proposal["status"] == "active":
                self.x.start("SYN-3")
            self.assertEqual(self.sent(), 0, "a competing LSA dispatched the incumbent's work")
            self.assertEqual(proposal.get("reason"), "overlapping_goals", proposal)
            with self.assertRaises(ValueError):
                self.x.start("SYN-3")
        self.assertEqual(self.sent(), 0)
        self.assertEqual(self.case.history().get("delivery_spend", 0), 0)
        self.x.start("SYN-3")
        self.assertEqual(self.sent(), 1)
        self.assertEqual(self.g.case.charges(), 1)

    def test_device_decision_leaves_phase_and_delegated_session_work_open(self):
        self.prepare(6, role="LSA")
        w = self.h.world
        other = handoffs.host.LEAD_OTHER
        w.parents[other] = dict(w.parent(other, "closed-coordinator"), status="closed", labels=dict(role="TPM"))
        w.parents[self.g.lead].update(status="running")
        self.g.suite.settle(self.g.case.root, 0)
        qa = self.g.checked("QA")

        def release(destination=None):
            return lead_goal.release_check(self.g.watch, "SYN-2", self.g.suite.commit, [str(qa)], destination)

        question = dict(kind="needs", task="SYN-3", text="Which physical device is approved for session review?")
        self.assertEqual(lead_goal.submit("say", question)["status"], "needs")
        asked = self.g.goal()
        self.assertEqual(release()["status"], "verified")
        with self.assertRaisesRegex(ValueError, "release_not_approved"):
            release("this Mac")
        self.g.tap("pause")
        with self.assertRaises(ValueError):
            release()
        with self.assertRaises(ValueError):
            self.x.start("SYN-3")
        self.assertEqual(self.sent(), 2)
        self.g.tap("resume")
        self.assertEqual(release()["status"], "verified")
        self.x.start("SYN-3")
        self.case.restart()
        self.assertEqual(self.sent(), 3)
        self.assertEqual(self.g.case.charges(), 3)
        self.assertEqual(self.g.goal().get("question_key"), asked["question_key"])
        self.assertNotEqual(self.g.finish(qa)["status"], "done")
        with delivery._snapshot(self.h.project) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM results").fetchone()[0], 2)

    def test_budget_increase_cannot_revive_previous_objective(self):
        self.prepare(1)
        with self.assertRaisesRegex(ValueError, "goal_limit"):
            self.x.start("SYN-3")
        self.g.tap("save", draft=dict(goals.DRAFT, result="Review session evidence only.", limit=dict(runs=6)))
        rows = self.case.restart()
        self.assertEqual(self.sent(), 1)
        self.assertEqual(self.g.case.charges(), 1)
        held, = [r for r in rows if r["goal_id"] == "second"]
        self.assertEqual((held["reason"], held["owner"]), ("goal_changed", self.g.lead))

    def test_two_prepared_orders_race_the_last_run(self):
        self.prepare(1, start=False)
        save = handoffs.dispatch._save
        winners = []

        def race(project, goal, state, phase, **options):
            # Interleave two real dispatches immediately before the first CAS.
            if goal == self.g.case.root and phase == "placing" and options.get("pins") and not winners:
                winners.append(self.x.start("SYN-3"))
            return save(project, goal, state, phase, **options)

        with patch.object(handoffs.dispatch, "_save", race), self.assertRaisesRegex(ValueError, "goal_limit"):
            self.g.case.start()
        self.assertEqual(len(winners), 1)
        self.case.restart()
        self.assertEqual(self.sent(), 1)
        self.assertEqual(self.g.case.charges(), 1)
        self.limit(4)
        self.case.restart()
        self.case.restart()
        self.assertEqual(self.sent(), 2)
        self.assertEqual(self.g.case.charges(), 2)
        self.assertEqual(self.h.state(self.g.case.root)["phase"], "accepted")

    def test_reserved_issue_draft_does_not_become_the_next_step_for_other_tickets(self):
        self.prepare(6, capacity=True, start=False)
        draft = "Keep the Capacity proof loss and refused lookup together in a single unsent draft."
        question = dict(kind="needs", task="SYN-4", recommendation=draft,
                        text="Should I file a separate issue for the lost proof and refused lookup?")
        self.assertEqual(lead_goal.submit("say", question)["status"], "needs")
        asked = self.g.goal()
        self.assertEqual(asked["recommendation"], draft)
        self.assertEqual(lead_goal.status(self.g.watch, "SYN-1", "SYN-4")["next"], question["text"])
        for task in ("SYN-2", "SYN-3"):
            answer = lead_goal.status(self.g.watch, "SYN-1", task)
            self.assertTrue(answer["mandate"]["yours"])
            self.assertNotIn(question["text"], answer["next"])
            self.assertIn(task, answer["next"])
        self.g.case.start()
        worker = self.x.start("SYN-3")
        self.case.restart()
        self.assertEqual(lead_goal.submit("say", question)["status"], "needs")
        self.assertEqual(self.g.goal(), asked)
        self.assertEqual(self.sent(), 2)
        self.assertEqual(self.h.world.agents[worker]["status"], "running")
        self.g.tap("answered")
        self.assertEqual(lead_goal.submit("say", question)["status"], "answer_available")
        with self.assertRaisesRegex(ValueError, "check_unproven"):
            lead_goal.release_check(self.g.watch, "SYN-4", self.h.original_commit, [])
        self.assertEqual(self.g.case.charges(), 2)

    def test_existing_owned_issue_reused_while_busy_lead_hands_over_correction(self):
        self.prepare(6, capacity=True)
        w = self.h.world
        supplied = dict(type="user_message", messageId=str(uuid.uuid4()),
                        text="Use the existing SYN-4 Capacity issue for the lost proof and refused lookup.")
        w.lead_chats[self.g.lead] = [supplied]
        before = self.g.goal()
        original = lead_goal.status(self.g.watch, "SYN-1", "SYN-4")["mandate"]
        self.assertTrue(original["yours"])
        sibling = self.x.start("SYN-3")
        self.case.reject(start=False, record=False)
        self.case.restart()
        w.lose_order_ack = False
        self.case.restart()
        self.assertEqual(handoffs.dispatch._paseo("logs", self.g.lead)["items"], [supplied])
        self.assertEqual(lead_goal.status(self.g.watch, "SYN-1", "SYN-4")["mandate"], original)
        self.assertEqual(self.g.goal(), before)
        self.assertEqual(len(self.case.orders(self.g.case.worker)), 2)
        self.assertEqual(len(self.case.orders(sibling)), 1)
        self.assertEqual(w.agents[sibling]["status"], "running")
        with self.assertRaisesRegex(ValueError, "check_unproven"):
            lead_goal.release_check(self.g.watch, "SYN-4", self.h.original_commit, [])
        self.assertEqual(self.g.case.charges(), 4)
